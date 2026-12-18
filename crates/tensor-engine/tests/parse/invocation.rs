use super::{Grammar, cached_language};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use tensor_engine::control::{Invocation, Phase, Progress, RefusalKind};
use tensor_engine::dump::dump2;
use tensor_engine::parse::{Endian, parse, parse_utf16_with_control, parse_with_control, parse_with_reader_and_control};

#[test]
fn invocation_refusal_is_private_sticky_and_retry_preserves_syntax_recovery() {
    let language = cached_language(Grammar::Json);
    let old = parse(language, b"[1,true]");
    let frozen = dump2(&old);
    let damaged = b"[1,]";
    let expected = dump2(&parse(language, damaged));
    assert!(parse(language, damaged).root().has_error());

    let exhausted = Invocation::new(0);
    let refusal = parse_with_control(language, damaged, &[], Some(&old), &exhausted)
        .expect_err("zero caller fuel cannot publish a recovery tree");
    assert_eq!(refusal.kind, RefusalKind::Fuel);
    assert!(parse_with_control(language, b"[]", &[], None, &exhausted).is_err());
    let flag = AtomicUsize::new(1);
    let cancelled = Invocation::unlimited().with_cancellation(&flag);
    assert_eq!(
        parse_with_control(language, b"[]", &[], Some(&old), &cancelled)
            .unwrap_err()
            .kind,
        RefusalKind::Cancelled
    );
    let retry = Invocation::unlimited();
    let tree = parse_with_control(language, damaged, &[], Some(&old), &retry).unwrap();
    assert_eq!(dump2(&tree), expected);
    assert_eq!(dump2(&old), frozen);
}

#[test]
fn cold_recovery_cancellation_preserves_the_split_comment_and_missing_closer_on_retry() {
    let language = cached_language(Grammar::Moonbit).clone();
    let source = format!("{}f( //β", " ".repeat(250));
    let run = |control: &Invocation<'_>| {
        parse_with_control(&language, source.as_bytes(), &[], None, control)
    };
    let flag = AtomicUsize::new(0);
    let mut cancel = |event: &Progress| {
        if event.phase == Phase::Recover {
            flag.store(1, Ordering::Relaxed);
        }
        true
    };
    let denied = Invocation::unlimited()
        .with_cancellation(&flag)
        .with_progress(&mut cancel);
    let err = run(&denied).unwrap_err();
    assert_eq!(
        (err.kind, err.phase),
        (RefusalKind::Cancelled, Phase::Recover)
    );
    assert_eq!(err.point, (0, err.byte));
    flag.store(0, Ordering::Relaxed);
    assert_eq!(run(&denied).unwrap_err(), err);
    assert_eq!(flag.load(Ordering::Relaxed), 0);
    let retry = run(&Invocation::unlimited()).unwrap();
    assert_eq!(retry.source_len(), source.len());
    assert_eq!(retry.canonical_source(), Some(source.as_str()));
    assert_eq!(
        crate::parse::sha256_hex(&dump2(&retry)),
        "58f684b6679893b6989de1695c4c82cced5a36ff29db3ddddd63373149949716"
    );
}

#[test]
fn bounded_phase_callbacks_cannot_publish_even_after_recognition_succeeds() {
    let language = cached_language(Grammar::Json);
    let source = format!("[\"{}\",{}true]", "μ🙂".repeat(1024), "0,".repeat(1024));
    let retained = parse(language, source.as_bytes());
    let frozen = dump2(&retained);
    for phase in [
        Phase::Input,
        Phase::Decode,
        Phase::Lex,
        Phase::Recognize,
        Phase::Publish,
    ] {
        let denied = Cell::new(false);
        let mut progress = |event: &Progress| {
            assert!(event.byte as usize <= source.len());
            assert_eq!(event.point, (0, event.byte));
            let stop = event.phase == phase;
            denied.set(denied.get() || stop);
            !stop
        };
        let invocation = Invocation::unlimited().with_progress(&mut progress);
        let result = parse_with_control(
            language,
            source.as_bytes(),
            &[],
            Some(&retained),
            &invocation,
        );
        assert!(denied.get(), "phase {phase:?} must ask permission");
        let refusal = result.expect_err("no partial tree after any denied phase");
        assert_eq!(refusal.kind, RefusalKind::Callback);
        assert_eq!(refusal.phase, phase);
        assert_eq!(dump2(&retained), frozen);
    }
    let mut late_decode = |event: &Progress| !(event.phase == Phase::Decode && event.byte >= 256);
    let invocation = Invocation::unlimited().with_progress(&mut late_decode);
    let refusal = parse_with_control(language, source.as_bytes(), &[], None, &invocation)
        .err()
        .unwrap();
    assert_eq!(refusal.phase, Phase::Decode);
    assert!(
        refusal.byte < 768,
        "decoder must poll inside a long scalar stream"
    );
    let expired = Invocation::unlimited().with_deadline(std::time::Instant::now());
    assert_eq!(
        parse_with_control(language, b"[]", &[], None, &expired)
            .err()
            .unwrap()
            .kind,
        RefusalKind::Timeout
    );
    let retry = Invocation::unlimited();
    assert_eq!(
        dump2(
            &parse_with_control(language, source.as_bytes(), &[], Some(&retained), &retry)
                .unwrap()
        ),
        frozen
    );
    let exhausted = Invocation::new(0);
    assert!(
        retained
            .changed_ranges_with_control(&retained, &exhausted)
            .is_err()
    );
    let mut refuse_comparison = |event: &Progress| event.phase != Phase::Reconcile;
    let refused = Invocation::unlimited().with_progress(&mut refuse_comparison);
    assert!(
        retained
            .changed_ranges_with_control(&retained, &refused)
            .is_err()
    );
    // Entry/exit polls alone cannot interrupt a long structural comparison.
    let interior = Cell::new(false);
    let mut stop_inside = |event: &Progress| {
        let stop = event.phase == Phase::Reconcile && event.work >= 512;
        interior.set(interior.get() || stop);
        !stop
    };
    let comparison = Invocation::unlimited().with_progress(&mut stop_inside);
    let refusal = retained
        .changed_ranges_with_control(&retained, &comparison)
        .err()
        .expect("interior reconciliation denial cannot publish ranges");
    assert!(interior.get());
    assert_eq!(refusal.kind, RefusalKind::Callback);
    assert_eq!(refusal.phase, Phase::Reconcile);
    assert!(
        refusal.work <= 768,
        "comparison must poll within owned work"
    );
    assert_eq!(dump2(&retained), frozen);
    assert_eq!(
        retained
            .changed_ranges_with_control(&retained, &Invocation::unlimited())
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn callback_chunks_and_utf16_decode_report_original_bytes_and_refuse_after_eof() {
    let language = cached_language(Grammar::Json);
    let source = "[\r\n  \"μ🙂\",7,true\r\n]";
    let expected = dump2(&parse(language, source.as_bytes()));
    for size in [1, 2, 3, 5, 256] {
        let mut read = |byte: u32, origin| {
            assert_eq!(
                origin,
                source.as_bytes()[..byte as usize]
                    .iter()
                    .fold((0, 0), |(row, col), &b| if b == b'\n' {
                        (row + 1, 0)
                    } else {
                        (row, col + 1)
                    })
            );
            &source.as_bytes()[byte as usize..(byte as usize + size).min(source.len())]
        };
        let invocation = Invocation::unlimited();
        let tree =
            parse_with_reader_and_control(language, &mut read, &[], None, &invocation).unwrap();
        assert_eq!(dump2(&tree), expected);
    }
    let flag = AtomicUsize::new(0);
    let mut eof_read = |byte: u32, _| {
        if byte as usize == source.len() {
            flag.store(1, Ordering::Relaxed);
        }
        &source.as_bytes()[byte as usize..]
    };
    let invocation = Invocation::unlimited().with_cancellation(&flag);
    let refusal = parse_with_reader_and_control(language, &mut eof_read, &[], None, &invocation)
        .expect_err("cancellation after host EOF cannot publish");
    assert_eq!(refusal.kind, RefusalKind::Cancelled);
    assert_eq!(refusal.phase, Phase::Input);
    assert_eq!(refusal.byte as usize, source.len());
    assert_eq!(refusal.point, (2, 1));

    let source = format!("[\"μ🙂\",\r\n\"{}\"]", "μ🙂".repeat(1024));
    let units: Vec<_> = source.encode_utf16().map(u16::to_le).collect();
    let denied = Cell::new(false);
    let mut progress = |event: &Progress| {
        assert!(event.byte as usize <= units.len() * 2);
        let at = event.byte as usize / 2;
        let prefix = &units[..at];
        let last_lf = prefix
            .iter()
            .rposition(|&u| u16::from_le(u) == 10)
            .map_or(0, |i| i + 1);
        assert_eq!(
            event.point,
            (
                u32::try_from(prefix.iter().filter(|&&u| u16::from_le(u) == 10).count()).unwrap(),
                u32::try_from((at - last_lf) * 2).unwrap()
            )
        );
        let stop = event.phase == Phase::Decode && event.byte >= 256;
        denied.set(denied.get() || stop);
        !stop
    };
    let invocation = Invocation::unlimited().with_progress(&mut progress);
    let refusal =
        parse_utf16_with_control(language, &units, Endian::Little, &[], None, &invocation)
            .expect_err("UTF-16 decoder must poll internally");
    assert!(denied.get());
    assert_eq!(refusal.phase, Phase::Decode);
    assert!(refusal.byte < 768);
}

#[test]
fn observed_parse_matches_unobserved_tree_and_half_fuel_refuses() {
    let grammar = r#"{
        "name": "probe_long_rival",
        "extras": [{ "type": "PATTERN", "value": "[ \\n]+" }],
        "rules": {
            "prog": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "item" } },
            "item": { "type": "CHOICE", "members": [
                { "type": "SEQ", "members": [{ "type": "STRING", "value": "a" }, { "type": "SYMBOL", "name": "id" }] },
                { "type": "SEQ", "members": [{ "type": "STRING", "value": "b" }, { "type": "SYMBOL", "name": "blob" }] }
            ] },
            "id": { "type": "PATTERN", "value": "[x-z]+" },
            "blob": { "type": "PATTERN", "value": "x[^;]*;" }
        }
    }"#;
    let compiled = super::compile_grammar_json(grammar, None).expect("compile");
    let reloaded = tensor_engine::Language::from_bytes(&compiled.to_bytes()).expect("reload");
    let clean = "a x\n".repeat(2000);
    let broken = format!("{}a a x\n{}", "a x\n".repeat(1000), "a x\n".repeat(1000));
    for language in [&compiled, &reloaded] {
        for source in [&clean, &broken] {
            let expected = dump2(&parse(language, source.as_bytes()));
            let metered = Invocation::unlimited()
                .with_deadline(std::time::Instant::now() + std::time::Duration::from_secs(600));
            let tree = parse_with_control(language, source.as_bytes(), &[], None, &metered)
                .expect("an observed parse publishes");
            assert_eq!(dump2(&tree), expected);
            assert!(
                metered.work() < 400 * source.len() as u64,
                "work {} for {} bytes",
                metered.work(),
                source.len()
            );
            let starved = Invocation::new(metered.work() / 2);
            let refusal = parse_with_control(language, source.as_bytes(), &[], None, &starved)
                .expect_err("half the measured work refuses");
            assert_eq!(refusal.kind, RefusalKind::Fuel);
        }
    }
}

#[test]
fn one_charge_reports_one_origin_even_when_its_logger_parses() {
    use tensor_engine::control::Control;
    let language = cached_language(Grammar::Json);
    let slot = Cell::new(None::<&Invocation<'_>>);
    let busy = Cell::new(false);
    let points = std::cell::RefCell::new(Vec::new());
    let logger = |progress: &Progress| {
        if busy.get() {
            return;
        }
        points.borrow_mut().push(progress.point);
        if points.borrow().len() == 1 {
            busy.set(true);
            parse_with_control(language, b"\n0", &[], None, slot.get().expect("bound"))
                .expect("nested parse");
            busy.set(false);
        }
    };
    let invocation = Invocation::unlimited().with_logger(&logger);
    slot.set(Some(&invocation));
    assert!(invocation.charge(Phase::Lex, 2, 512));
    let points = points.borrow();
    assert_eq!(points.len(), 2, "{points:?}");
    assert_eq!(points[0], points[1], "{points:?}");
}
