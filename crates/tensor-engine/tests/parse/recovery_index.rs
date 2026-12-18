use crate::control::{Invocation, Phase, Refusal, RefusalKind, Work};
use crate::language::Language;
use crate::recipe::{self, Recipe};

pub(super) fn compile_fixture(grammar_json: &str, scanner_json: Option<&str>) -> Language {
    recipe::compile(
        &Recipe {
            grammar_json,
            scanner_json,
            abi: None,
            version: None,
            query_packs: &[],
        },
        recipe::offline_limits(),
    )
    .expect("recovery test fixture compiles")
    .0
}

pub(super) fn symbol_id(language: &Language, name: &str) -> u16 {
    u16::try_from(
        (0..language.symbol_count())
            .find(|&s| language.symbol_name(u16::try_from(s).expect("symbol id")) == name)
            .expect("symbol name"),
    )
    .expect("symbol id fits u16")
}

pub(super) fn fixture() -> Language {
    compile_fixture(
        include_str!("synth_layout_conflict/grammar.json"),
        Some(include_str!("synth_layout_conflict/scanner.json")),
    )
}

#[test]
fn interruption_does_not_publish_partial_recovery_groups() {
    let compiled = fixture();
    let loaded = Language::from_bytes(&compiled.to_bytes()).unwrap();
    let work = Work::new(None, Phase::Recover);
    for language in [&compiled, &loaded] {
        let index = language.recovery_index(work, 0).unwrap();
        let lhs = language.productions[0].lhs;
        for _ in 0..2 {
            let denied = Invocation::new(1);
            let short = Work::new(Some(&denied), Phase::Recover);
            let error = index.end_states(language, short, 17).unwrap_err();
            assert_eq!(
                (error.kind, error.phase, error.byte),
                (RefusalKind::Fuel, Phase::Recover, 17)
            );
            let denied = Invocation::new(1);
            let short = Work::new(Some(&denied), Phase::Recover);
            let error = index
                .productions_of(language, lhs, short, 19)
                .err()
                .unwrap();
            assert_eq!(
                (error.kind, error.phase, error.byte),
                (RefusalKind::Fuel, Phase::Recover, 19)
            );
        }
        let ends = index.end_states(language, work, 17).unwrap();
        assert!(
            ends.iter()
                .map(|r| r.state)
                .eq((0..language.table.state_count()).filter_map(|i| {
                    let state = u32::try_from(i).unwrap();
                    (!language
                        .table
                        .actions(state, crate::language::END)
                        .is_empty())
                    .then_some(state)
                }))
        );
        assert!(
            index
                .productions_of(language, lhs, work, 19)
                .unwrap()
                .eq(language.productions.iter().filter(|p| p.lhs == lhs))
        );
    }
}

#[test]
fn recovery_index_is_lazy_on_a_clean_parse() {
    let compiled = fixture();
    let image = compiled.to_bytes();
    let loaded = Language::from_bytes(&image).expect("v10 fixture loads");
    let source = include_bytes!("synth_layout_conflict/route.txt");
    for language in [&compiled, &loaded] {
        assert!(!crate::parse::parse(language, source).root().has_error());
        assert!(language.derived.3.get().is_none());
    }
}

#[test]
fn recovery_index_agrees_across_v10_backings_after_a_refused_build() {
    let compiled = fixture();
    let image = compiled.to_bytes();
    let loaded = Language::from_bytes(&image).expect("v10 fixture loads");
    let invocation = Invocation::new(1);
    let refusal = loaded
        .recovery_index(Work::new(Some(&invocation), Phase::Recover), 0)
        .expect_err("one unit cannot derive all parser rows");
    assert!(matches!(
        refusal,
        Refusal {
            kind: RefusalKind::Fuel,
            phase: Phase::Recover,
            ..
        }
    ));
    assert!(loaded.derived.3.get().is_none());
    let work = Work::new(None, Phase::Recover);
    let expected = compiled.recovery_index(work, 0).expect("unlimited build");
    assert_eq!(loaded.recovery_index(work, 0), Ok(expected));
    assert!(!expected
        .missing_candidates(&compiled, compiled.table.start(), work, 0)
        .expect("missing candidates")
        .is_empty());
    assert_eq!(compiled.to_bytes(), image);
}

#[test]
fn recovery_row_summaries_agree_with_direct_table_evidence() {
    use crate::language::END;
    use crate::parse::actions::same_node;
    use crate::table::Action;

    let compiled = fixture();
    let image = compiled.to_bytes();
    let loaded = Language::from_bytes(&image).expect("load");
    let work = Work::new(None, Phase::Recover);
    for language in [&compiled, &loaded] {
        let index = language.recovery_index(work, 0).unwrap();
        let table = &language.table;
        let ends = index.end_states(language, work, 0).unwrap();
        let mut ending = ends.iter();
        let mut checked = 0;
        for i in 0..table.state_count() {
            let state = u32::try_from(i).unwrap();
            let cells: Vec<_> = table.action_cells(state).collect();
            let gotos: Vec<_> = table.goto_cells(state).collect();
            for s in 0..language.symbol_count() {
                let symbol = u16::try_from(s).unwrap();
                let listed = cells
                    .iter()
                    .find(|(id, _)| *id == symbol)
                    .map_or(&[][..], |a| a.1);
                assert_eq!(listed, table.actions(state, symbol));
                let next = gotos.iter().find(|(id, _)| *id == symbol).map(|a| a.1);
                assert_eq!(next, table.goto(state, symbol));
            }
            let actions = cells.iter().flat_map(|(_, cell)| cell.iter().copied());
            let summary = index.summary(language, state, work, 0).unwrap();
            assert_eq!(
                summary.has_extra,
                actions.clone().any(
                    |a| matches!(a, Action::Shift { state: dst, extra: true } if dst != state)
                )
            );
            let mut main = actions.filter(|a| !matches!(a, Action::Shift { extra: true, .. }));
            let single = main.next_back().filter(|&a| {
                matches!(
                    a,
                    Action::Reduce {
                        child_count: 1..,
                        ..
                    }
                ) && main.all(|b| same_node(language, a, b))
            });
            assert_eq!(summary.single_reduction, single);
            if let Some(action) = single {
                checked += 1;
                for row in ends {
                    let expected = table
                        .actions(row.state, END)
                        .iter()
                        .any(|&a| same_node(language, a, action));
                    assert_eq!(row.reduces_to(language, action, work, 0).unwrap(), expected);
                }
            }
            if !table.actions(state, END).is_empty() {
                assert_eq!(ending.next().unwrap().state, state);
            }
        }
        assert!(ending.next().is_none());
        assert!(checked > 0);
    }
}

#[test]
fn end_reachability_accepts_a_direct_witness_but_not_a_partial_negative() {
    let language = compile_fixture(
        r#"{"name":"probe","rules":{
            "root":{"type":"CHOICE","members":[
                {"type":"SYMBOL","name":"item"},
                {"type":"SEQ","members":[{"type":"SYMBOL","name":"label"},{"type":"SYMBOL","name":"value"}]}
            ]},
            "item":{"type":"SEQ","members":[{"type":"STRING","value":"i"},{"type":"STRING","value":"."}]},
            "label":{"type":"SEQ","members":[{"type":"STRING","value":"l"},{"type":"STRING","value":":"}]},
            "value":{"type":"SEQ","members":[{"type":"STRING","value":"v"},{"type":"STRING","value":"!"}]}
        }}"#,
        None,
    );
    let image = language.to_bytes();
    let loaded = Language::from_bytes(&image).unwrap();
    let work = Work::new(None, Phase::Recover);
    for lang in [&language, &loaded] {
        let index = lang.recovery_index(work, 0).unwrap();
        let direct = symbol_id(lang, "item");
        let label = symbol_id(lang, "label");
        let nested = symbol_id(lang, "value");
        let one = Invocation::new(1);
        assert_eq!(
            index.lhs_can_end(lang, direct, Work::new(Some(&one), Phase::Recover), 0),
            Ok(true)
        );
        let refused = Invocation::new(1);
        assert!(
            index
                .lhs_can_end(lang, label, Work::new(Some(&refused), Phase::Recover), 0)
                .is_err()
        );
        assert_eq!(index.lhs_can_end(lang, nested, work, 0), Ok(true));
        assert_eq!(index.lhs_can_end(lang, label, work, 0), Ok(false));
    }
}

#[test]
fn interrupted_peer_lookup_never_publishes_a_partial_group() {
    let compiled = fixture();
    let loaded = Language::from_bytes(&compiled.to_bytes()).unwrap();
    let work = Work::new(None, Phase::Recover);
    for language in [&compiled, &loaded] {
        let origins = &language.public_states.origins;
        let index = language.recovery_index(work, 0).unwrap();
        let halfway = 1 + language.public_states.len().div_ceil(64) + origins.len() / 2;
        let denied = Invocation::new(u64::try_from(halfway).unwrap());
        let short = Work::new(Some(&denied), Phase::Recover);
        assert!(
            index
                .peer_rows(language, language.table.start(), short, 0)
                .is_err()
        );
        for (i, &origin) in origins.iter().enumerate() {
            if origin == crate::states::PublicState::INVALID {
                continue;
            }
            let state = u32::try_from(i).unwrap();
            let mut peers: Vec<_> = index.peer_rows(language, state, work, 0).unwrap().collect();
            peers.sort_unstable();
            let expected: Vec<_> = origins
                .iter()
                .enumerate()
                .filter(|&(j, other)| i != j && *other == origin)
                .map(|(j, _)| u32::try_from(j).unwrap())
                .collect();
            assert_eq!(peers, expected);
        }
    }
}

#[test]
fn warm_unit_budget() {
    use crate::parse::{actions::UnitRows, input::Input};
    use crate::lexer::Token;
    use crate::control::Control;
    let compiled = compile_fixture(r#"{"name":"units","rules":{
      "root":{"type":"CHOICE","members":[
        {"type":"SEQ","members":[{"type":"SYMBOL","name":"_u"},{"type":"STRING","value":"!"}]},
        {"type":"SEQ","members":[{"type":"SYMBOL","name":"_s"},{"type":"STRING","value":";"}]}]},
      "_u":{"type":"SYMBOL","name":"_s"},
      "_s":{"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"STRING","value":"b"}]}
    }}"#, None);
    let loaded = Language::from_bytes(&compiled.to_bytes()).unwrap();
    for l in [&compiled, &loaded] {
        let s = Token { symbol: symbol_id(l, "_s"), start: 0, end: 2 };
        let t = Token { symbol: symbol_id(l, "!"), start: 2, end: 3 };
        let base = l.table.start;
        let from = l.table.goto(base, s.symbol).unwrap();
        let a = l.table.actions(from, t.symbol)[0];
        assert!(crate::parse::actions::transparent_unit(l, a));
        let fuel = Invocation::new(1024);
        let input = Input::with_ranges_and_control(l, b"ab!", &[], Some(&fuel)).unwrap();
        let mut rows = UnitRows::default();
        let mut check = || rows.caller_unit_continues(l, &input, from,
            (base, l.public_states.origin(base)), a, s, t, std::iter::empty());
        assert!(check());
        assert!(fuel.charge(Phase::Recognize, 2, (1024 - fuel.work()) as usize));
        assert!(!check() && input.refused());
    }
}

#[test]
fn returned_unit_checks_scanner_budget() {
    use crate::parse::{input::Input, deferred::ProbeCursor};
    use crate::table::Action;
    let lang = fixture();
    let [Action::Shift { state: caller, extra: false }] = lang.table.actions(lang.table.start(), symbol_id(&lang, "(")) else { panic!() };
    let unit = symbol_id(&lang, "address");
    let receiver = lang.table.goto(*caller, unit).unwrap();
    let symbol = symbol_id(&lang, ")");
    assert!(matches!(lang.table.actions(receiver, symbol), [Action::Shift { extra: false, .. }]));
    let meter = Invocation::unlimited();
    drop(Input::with_ranges_and_control(&lang, b"(a)", &[], Some(&meter)).unwrap());
    let budget = Invocation::new(meter.work());
    let mut input = Input::with_ranges_and_control(&lang, b"(a)", &[], Some(&budget)).unwrap();
    let from = ProbeCursor { pos: 2, snapshot: 0 };
    let look = super::Observation {
        token: crate::lexer::Token { symbol, start: 2, end: 3 },
        after: ProbeCursor { pos: 3, ..from },
        provenance: super::ObsOrigin::StateLexer(0),
        receiver, origin: lang.public_states.origin(receiver), keyword_fallback: None,
    };
    assert!(!input.refused());
    assert!(input.completed_return_literal(from, look, *caller, unit).is_none());
    assert!(input.refused());
}
