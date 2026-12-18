use crate::parse::Grammar;
use crate::parse::{assert_cached_dumps, cached_pair, recovery_gates, sha256_hex};
use tensor_engine::control::{Invocation, Phase, Progress, RefusalKind};
use tensor_engine::dump::dump2;
use tensor_engine::parse::{parse, parse_with_control};

#[test]
fn an_empty_quote_tail_needs_a_strict_price_advantage() {
    assert_cached_dumps(
        Grammar::PythonV0_20_4,
        &[
            (
                "with x.'''\n\n\n\n\n\n\n\naaaaaaa\\n\"\"\"\"\"",
                "b0b57cde8005b33fdc07ca09cf7632ef181c71fef6da62d3ef2febc7801ff4df",
            ),
            (
                "with x.'''\n\n\n\n\n\n\n\naaaaaaaa\\n\"\"\"\"\"",
                "4ffe6699e7216fb6151c67693e211bbfeb53c88af396605295c2d491f7f63498",
            ),
            (
                "with x.'''\n\n\n\n\n\n\n\naaaaaaaa\\n\"\"\"''",
                "8cfd5c1715881dfb95418d42b6bc68742bfbc1374af4a0336c00fda663010d2a",
            ),
            (
                "with x.'''\n\n\n\n\n\n\n\naaaaaaaa\\n\"\"\"\n\n",
                "b50086c250e27004890b3dba68e6e1a24b905f4622023591c481237d77e29c82",
            ),
            (
                "x.'''\n\n\n\n\n\n\n\naaaaaaa\\n\"\"\"\"\"\n",
                "53d2fa1be17bf7f731652654ff335e60667181ab439320ae6f9518e26d5ebef3",
            ),
            (
                "x.'''\n\n\n\n\n\n\n\naaaaaaaa\\n\"\"\"\"\"\n",
                "eca5f27349d4cfe5ed85341979d352109370739e26b9b22f266abec55674f9c9",
            ),
            (
                "x.'''\n\n\n\n\n\n\n\naaaaaaaa\\n\"\"\"\"\"\n#",
                "5526701d15be0858e04f48f29468603f111f4894d4a78e506a2cf4fa67663620",
            ),
            (
                "x.'''\n\n\n\n\n\n\n\naaaaaaaa\\n\"\"\"\"\"\\n\"\"\"",
                "a244ca23459f5088fbe188d624fbb0ad20f2ee6af710d197b31a4c7e3a62b4f6",
            ),
        ],
    );
}

#[test]
fn refusing_the_last_quote_probe_cannot_publish_a_partial_repair() {
    let source = b".\"\"\"\n\n\n\n\n\n\n\n\\\n'''''";
    let (compiled, loaded) = cached_pair(Grammar::PythonV0_20_4);
    for language in [compiled, loaded] {
        let mut permit =
            |p: &Progress| p.phase != Phase::Recover || p.byte as usize != source.len() - 1;
        let denied = Invocation::unlimited().with_progress(&mut permit);
        let refusal = parse_with_control(language, source, &[], None, &denied).unwrap_err();
        assert_eq!(refusal.kind, RefusalKind::Callback);
        let dump = dump2(&parse(language, source));
        assert_eq!(
            sha256_hex(&dump),
            "f99433782b2a1f72f52d7dae86534a52a53515beef15bdae0423b0c1370e33f4",
            "{dump}"
        );
        recovery_gates::assert_fuel_edges(language, source, &dump);
    }
}

#[test]
fn a_full_window_preserves_quote_recovery() {
    let (compiled, loaded) = cached_pair(Grammar::PythonV0_20_4);
    let source = b"x.'''\n\n\n\n\n\n\n\naaaaaaaa\\n\"\"\"\"\"\n";
    let all = tensor_engine::tree::Range {
        start_byte: 0,
        start_point: (0, 0),
        end_byte: u32::MAX,
        end_point: (u32::MAX, u32::MAX),
    };
    for language in [compiled, loaded] {
        let mut permit = |p: &Progress| p.phase != Phase::Recover || p.byte != 28;
        let invocation = Invocation::unlimited().with_progress(&mut permit);
        let refusal = parse_with_control(language, source, &[], None, &invocation).unwrap_err();
        assert_eq!(
            (refusal.kind, refusal.byte, refusal.point),
            (RefusalKind::Callback, 28, (8, 15))
        );
        let expected = dump2(&parse(language, source));
        assert_eq!(
            sha256_hex(&expected),
            "eca5f27349d4cfe5ed85341979d352109370739e26b9b22f266abec55674f9c9"
        );
        let tree =
            parse_with_control(language, source, &[all], None, &Invocation::unlimited()).unwrap();
        assert_eq!(tree.included_ranges(), [all]);
        assert_eq!(dump2(&tree), expected);
        let units: Vec<_> = source.iter().copied().map(u16::from).collect();
        let read = |ranges: &[tensor_engine::tree::Range]| {
            tensor_engine::parse::parse_utf16_with_control(
                language,
                &units,
                tensor_engine::parse::Endian::Little,
                ranges,
                None,
                &Invocation::unlimited(),
            )
            .unwrap()
        };
        assert_eq!(dump2(&read(&[all])), dump2(&read(&[])));
    }
}
