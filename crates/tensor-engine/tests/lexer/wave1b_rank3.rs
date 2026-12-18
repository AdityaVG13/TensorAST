use super::{build_with_unified_limits, donors, unified_dfa::PartitionLimits, ModeBuild};
use super::{Automaton, Budget, LrAction, PreparedGrammar, Rule, Sym, SymKind, SymbolId};
use crate::compile::{compile_grammar_json, control::STAGES, CompileErrorKind, CompileLimits};
use crate::dump::dump2;
use crate::grammar::{load, prepare};
use crate::language::Language;
use crate::lexer::{next_token, Token};
use crate::lr::LrState;
use crate::parse::{parse_with_recovery_trace, RecoveryEvent, RecoveryTrace};
use crate::scan::{self, ScannerConfig};
use crate::vocab::{self, Vocab};

#[test]
fn separator_reachability_obeys_both_budgets() -> Result<(), Box<dyn std::error::Error>> {
    let grammar = r#"{"name":"reach","extras":[{"type":"PATTERN","value":" +"}],"rules":{
        "root":{"type":"SYMBOL","name":"long"},
        "long":{"type":"STRING","value":" xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"}}}"#;
    let compiled = compile_grammar_json(grammar, None)?;
    let loaded = Language::from_bytes(&compiled.to_bytes())?;
    for image in [&compiled, &loaded] {
        let mode = image.table.modes(image.table.start()).ok_or("missing mode")?.0;
        let control = crate::control::Invocation::new(8);
        let _ = crate::lexer::next_token_unified_direct(
            &image.lexer, mode, b" ", 0, Some(&control), None,
        );
        assert!(control.failure().is_some());
    }
    let budget = Budget::new(CompileLimits {
        max_allocation_bytes: 0,
        ..CompileLimits::default()
    });
    let result = super::unified_dfa::verify_fast_path_equivalence(&compiled.lexer, &budget);
    assert!(matches!(result, Err(error) if error.kind == CompileErrorKind::Resource));
    Ok(())
}

const GRAMMAR: &str = r##"{
  "name":"g", "externals":[{"type":"SYMBOL","name":"e0"}],
  "extras":[{"type":"PATTERN","value":" +"},{"type":"SYMBOL","name":"p2"}],
  "rules":{
    "g0":{"type":"CHOICE","members":[
      {"type":"SYMBOL","name":"g1"},
      {"type":"SEQ","members":[{"type":"STRING","value":"v"},{"type":"STRING","value":"n"},
                                {"type":"SYMBOL","name":"p1"}]},
      {"type":"SYMBOL","name":"g3"}
    ]},
    "g1":{"type":"CHOICE","members":[
      {"type":"SEQ","members":[{"type":"STRING","value":"{"},{"type":"STRING","value":"}"}]},
      {"type":"SEQ","members":[{"type":"STRING","value":"{"},{"type":"SYMBOL","name":"g2"},
                                {"type":"SYMBOL","name":"e0"},{"type":"STRING","value":"}"}]},
      {"type":"SEQ","members":[{"type":"STRING","value":"{"},{"type":"SYMBOL","name":"g2"},
                                {"type":"STRING","value":"m"},{"type":"STRING","value":"}"}]},
      {"type":"SEQ","members":[{"type":"STRING","value":"{"},{"type":"STRING","value":"m"},
                                {"type":"SYMBOL","name":"e0"},{"type":"STRING","value":"}"}]},
      {"type":"SEQ","members":[{"type":"STRING","value":"{"},{"type":"STRING","value":"\""},
                                {"type":"SYMBOL","name":"e0"},{"type":"STRING","value":"}"}]}
    ]},
    "g2":{"type":"CHOICE","members":[
      {"type":"SEQ","members":[{"type":"STRING","value":"n"},{"type":"STRING","value":"o"}]},
      {"type":"SEQ","members":[{"type":"STRING","value":"\""},{"type":"SYMBOL","name":"p0"},
                                {"type":"STRING","value":"\""}]}
    ]},
    "g3":{"type":"CHOICE","members":[
      {"type":"SEQ","members":[{"type":"STRING","value":"["},{"type":"STRING","value":"]"}]},
      {"type":"SEQ","members":[{"type":"STRING","value":"["},{"type":"STRING","value":"m"},
                                @SEPARATOR@ {"type":"STRING","value":"]"}]}
    ]},
    "p0":{"type":"IMMEDIATE_TOKEN","content":{"type":"PATTERN","value":"[a-z}]+"}},
    "p1":{"type":"IMMEDIATE_TOKEN","content":{"type":"PATTERN","value":"~+"}},
    "p2":{"type":"PATTERN","value":"#+"}
  }
}"##;

const REPEAT_GRAMMAR: &str = r#"{
  "name":"r", "externals":[{"type":"SYMBOL","name":"e0"}],
  "extras":[{"type":"PATTERN","value":" +"}],
  "rules":{
    "r0":{"type":"CHOICE","members":[
      {"type":"SEQ","members":[
        {"type":"STRING","value":"{"},
        {"type":"REPEAT","content":{"type":"SEQ","members":[
          {"type":"STRING","value":"a"},{"type":"SYMBOL","name":"e0"}
        ]}},
        {"type":"STRING","value":"}"}
      ]},
      {"type":"SEQ","members":[{"type":"STRING","value":"["},{"type":"STRING","value":"]"}]},
      {"type":"SEQ","members":[
        {"type":"STRING","value":"["},
        {"type":"SYMBOL","name":"r1"},
        @CONFLICT@
        {"type":"STRING","value":"]"}
      ]}
    ]},
    "r1":{"type":"CHOICE","members":[
      {"type":"STRING","value":"a"},
      {"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"STRING","value":"a"},{"type":"STRING","value":")"}]}
    ]}
  }
}"#;

const SCANNER: &str = r#"{"version":1,"tokens":[
  {"external":"e0","primitive":"literal","text":";"},
  {"external":"e0","primitive":"terminator"}
]}"#;
const LITERAL_ONLY: &str = r#"{"version":1,"tokens":[{"external":"e0","primitive":"literal","text":";"}]}"#;

#[derive(Clone, Copy)]
enum Reading {
    Loan,
    Quoted,
    Unowned,
    Disabled,
}

struct Fixture {
    grammar: PreparedGrammar,
    automaton: Automaton,
    vocab: Vocab,
    scanner: ScannerConfig,
    modes: ModeBuild,
    compiled: Language,
    loaded: Language,
}

impl Fixture {
    fn new(conflicting: bool, scanner_data: &str) -> Result<Self, String> {
        let separator = if conflicting {
            r#"{"type":"SYMBOL","name":"e0"},"#
        } else {
            ""
        };
        Self::from_json(&GRAMMAR.replace("@SEPARATOR@", separator), scanner_data)
    }

    fn from_json(json: &str, scanner_data: &str) -> Result<Self, String> {
        let budget = Budget::default();
        let input = load::from_json(json, &budget).map_err(display)?;
        let grammar = prepare::prepare(&input, &budget).map_err(display)?;
        let vocab = vocab::number(&grammar, &budget).map_err(display)?;
        let (automaton, deferred) =
            crate::resolve::build_with_vocab(&grammar, &vocab, &budget).map_err(display)?;
        let scanner =
            scan::configure(&grammar, &vocab, Some(scanner_data), &budget).map_err(display)?;
        let modes = build_with_unified_limits(
            &grammar,
            &automaton,
            &vocab,
            Some(&scanner),
            Some(&deferred),
            PartitionLimits::default(),
            &budget,
        )
        .map_err(display)?;
        let compiled = compile_grammar_json(json, Some(scanner_data)).map_err(display)?;
        let loaded = Language::from_bytes(&compiled.to_bytes()).map_err(display)?;
        Ok(Self {
            grammar,
            automaton,
            vocab,
            scanner,
            modes,
            compiled,
            loaded,
        })
    }

    fn literal(&self, spelling: &str) -> Result<Sym, String> {
        self.grammar
            .tokens
            .iter()
            .position(|spec| matches!(&spec.rule, Rule::String(s) if s.as_ref() == spelling))
            .and_then(|index| u16::try_from(index).ok())
            .map(Sym::terminal)
            .ok_or_else(|| format!("no literal {spelling:?}"))
    }

    fn id(&self, sym: Sym) -> Result<SymbolId, String> {
        self.vocab
            .id(sym)
            .ok_or_else(|| format!("no id for {sym:?}"))
    }

    fn state_after(&self, prefix: &[&str]) -> Result<usize, String> {
        prefix.iter().try_fold(0, |state, spelling| {
            let symbol = self.literal(spelling)?;
            match actions(&self.automaton.states[state], symbol) {
                [LrAction::Shift {
                    state: next,
                    extra: false,
                }] => Ok(*next as usize),
                other => Err(format!("expected a shift on {spelling:?}: {other:?}")),
            }
        })
    }

    fn check_mode(&self, prefix: &[&str], closer: &str, reading: Reading) -> Result<usize, String> {
        let state = self.state_after(prefix)?;
        let mode = self.modes.lex.state_modes[state];
        let external = self.id(Sym::external(0))?;
        let owned = (!matches!(reading, Reading::Unowned)).then_some(external);
        let close = self.literal(closer)?;
        self.check_spec(mode, close.index, owned, matches!(reading, Reading::Loan))?;
        let expected = match reading {
            Reading::Loan => Some(self.id(close)?),
            Reading::Quoted => Some(
                self.compiled
                    .id_for_kind("p0", true)
                    .ok_or("no content id")?,
            ),
            Reading::Unowned | Reading::Disabled => None,
        };
        self.check_legacy(mode, closer.as_bytes(), expected)?;
        Ok(state)
    }

    fn check_spec(
        &self,
        mode: u16,
        closer: u16,
        owner: Option<SymbolId>,
        loan: bool,
    ) -> Result<(), String> {
        let spec = &self.modes.mode_specs[usize::from(mode)];
        equal(
            "external mask",
            &spec.external_mask.as_slice(),
            &owner.as_slice(),
        )?;
        equal(
            "closer has no parse action",
            &spec.strict_valid.contains(&closer),
            &false,
        )?;
        for tokens in [&spec.start_tokens, &spec.after_tokens] {
            equal(
                "closer membership",
                &tokens.iter().any(|t| t.token_idx == closer),
                &loan,
            )?;
        }
        Ok(())
    }

    fn check_legacy(
        &self,
        mode: u16,
        probe: &[u8],
        expected: Option<SymbolId>,
    ) -> Result<(), String> {
        let lex = &self.modes.lex.tables;
        let built_mode = lex
            .modes
            .get(usize::from(mode))
            .ok_or("missing legacy mode")?;
        let token = expected.map(|symbol| Token {
            symbol,
            start: 0,
            end: 1,
        });
        for tables in [lex, &self.compiled.lexer, &self.loaded.lexer] {
            equal(
                "legacy mode",
                &tables.modes.get(usize::from(mode)),
                &Some(built_mode),
            )?;
            equal(
                "legacy observation",
                &next_token(tables, mode, probe, 0),
                &token,
            )?;
        }
        Ok(())
    }

    fn round_trip(&self, source: &[u8], has_error: bool) -> Result<RecoveryTrace, String> {
        let (compiled, trace) = parse_with_recovery_trace(&self.compiled, source);
        let (loaded, loaded_trace) = parse_with_recovery_trace(&self.loaded, source);
        equal("error status", &compiled.root().has_error(), &has_error)?;
        equal("tree round trip", &dump2(&compiled), &dump2(&loaded))?;
        equal("trace round trip", &trace, &loaded_trace)?;
        Ok(trace)
    }
}

fn display(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn equal<T: std::fmt::Debug + PartialEq>(
    label: &str,
    actual: &T,
    expected: &T,
) -> Result<(), String> {
    if actual == expected {
        Ok(())
    } else {
        Err(format!("{label}: expected {expected:?}, got {actual:?}"))
    }
}

fn actions(state: &LrState, symbol: Sym) -> &[LrAction] {
    state
        .actions
        .iter()
        .find_map(|(sym, cells)| (*sym == symbol).then_some(cells.as_slice()))
        .unwrap_or_default()
}

fn rejected_closer(fixture: &Fixture, source: &[u8]) -> Result<(), String> {
    let trace = fixture.round_trip(source, true)?;
    let look = trace.events.iter().find_map(|event| match event {
        RecoveryEvent::EnterRecovery { pos, look, .. } => Some((*pos, *look)),
        _ => None,
    });
    let pos = u32::try_from(source.len().saturating_sub(1)).map_err(display)?;
    let closer = fixture.id(fixture.literal("}")?)?;
    equal("first rejected token", &look, &Some((pos, Some(closer))))
}

#[test]
fn separator_lends_to_reduced_and_extras_only_modes() -> Result<(), String> {
    let fixture = Fixture::new(false, SCANNER)?;
    let reduced = fixture.check_mode(&["{", "n", "o"], "}", Reading::Loan)?;
    let reduced_row = &fixture.automaton.states[reduced];
    equal(
        "reduced item",
        &matches!(
            actions(reduced_row, Sym::external(0)),
            [LrAction::Reduce { .. }]
        ),
        &true,
    )?;
    equal(
        "ordinary lookahead",
        &actions(reduced_row, fixture.literal("m")?).is_empty(),
        &false,
    )?;
    let direct = fixture.check_mode(&["{", "m"], "}", Reading::Loan)?;
    let direct_row = &fixture.automaton.states[direct];
    equal(
        "native separator",
        &matches!(
            actions(direct_row, Sym::external(0)),
            [LrAction::Shift { extra: false, .. }]
        ),
        &true,
    )?;
    let terminals: Vec<_> = direct_row
        .actions
        .iter()
        .filter_map(|(s, _)| (s.kind == SymKind::Terminal).then_some(*s))
        .collect();
    equal(
        "extras-only receiver",
        &terminals,
        &fixture.grammar.extra_symbols,
    )?;
    rejected_closer(&fixture, b"{n o}")?;
    rejected_closer(&fixture, b"{m}")
}

#[test]
fn separator_does_not_steal_quoted_content_or_cross_masks() -> Result<(), String> {
    let fixture = Fixture::new(false, SCANNER)?;
    fixture.check_mode(&["{", "\""], "}", Reading::Quoted)?;
    fixture.check_mode(&["v", "n"], "}", Reading::Unowned)?;
    fixture.round_trip(b"{\"a}b\";}", false)?;
    fixture.round_trip(b"{\"a}b", true)?;
    fixture.round_trip(b"v n}", true)?;
    Ok(())
}

#[test]
fn separator_does_not_lend_without_a_unique_terminator_close() -> Result<(), String> {
    let conflicting = Fixture::new(true, SCANNER)?;
    conflicting.check_mode(&["{", "n", "o"], "}", Reading::Disabled)?;
    conflicting.check_mode(&["[", "m"], "]", Reading::Disabled)?;
    conflicting.round_trip(b"{n o}", true)?;
    conflicting.round_trip(b"[m]", true)?;
    let literal = Fixture::new(false, LITERAL_ONLY)?;
    literal.check_mode(&["{", "m"], "}", Reading::Disabled)?;
    literal.round_trip(b"{m}", true)?;
    Ok(())
}

#[test]
fn separator_close_analysis_refuses_work_and_allocation() -> Result<(), String> {
    let fixture = Fixture::new(false, SCANNER)?;
    let external_ids = [fixture.id(Sym::external(0))?];
    let context = super::SeparatorCloseContext {
        grammar: &fixture.grammar,
        automaton: &fixture.automaton,
        scanner: Some(&fixture.scanner),
        external_ids: &external_ids,
    };
    let mut paired = vec![false; fixture.grammar.tokens.len()];
    paired[usize::from(fixture.literal("}")?.index)] = true;
    let stage = STAGES
        .iter()
        .position(|&s| s == "lexgen")
        .ok_or("no lexgen stage")?;
    let mut work = CompileLimits::default();
    work.max_stage_work[stage] = 1;
    let storage = CompileLimits {
        max_allocation_bytes: 0,
        ..CompileLimits::default()
    };
    for limits in [work, storage] {
        let error = donors::separator_closes(&context, &paired, &Budget::new(limits))
            .err()
            .ok_or("separator close analysis published a map past its limit")?;
        equal("resource kind", &error.kind, &CompileErrorKind::Resource)?;
        equal("refusing stage", &error.stage, &"lexgen")?;
    }
    Ok(())
}

fn row(symbol: Sym, action: LrAction) -> LrState {
    LrState {
        actions: vec![(symbol, vec![action])],
        ..LrState::default()
    }
}

fn shift(state: u32) -> LrAction {
    LrAction::Shift {
        state,
        extra: false,
    }
}

#[test]
fn separator_end_veto_is_sticky_and_probe_rows_are_ignored() -> Result<(), String> {
    let fixture = Fixture::new(false, SCANNER)?;
    let external = Sym::external(0);
    let external_ids = [fixture.id(external)?];
    let close = fixture.literal("}")?;
    let mut paired = vec![false; fixture.grammar.tokens.len()];
    paired[usize::from(close.index)] = true;
    let states = vec![
        row(external, shift(1)),
        row(close, shift(0)),
        row(external, shift(3)),
        row(Sym::END, LrAction::Accept),
        row(external, shift(1)),
    ];
    for (decision_base, expected) in [(2, Some(close.index)), (5, None)] {
        let automaton = Automaton {
            states: states.clone(),
            decision_base,
            ..Automaton::default()
        };
        let context = super::SeparatorCloseContext {
            grammar: &fixture.grammar,
            automaton: &automaton,
            scanner: Some(&fixture.scanner),
            external_ids: &external_ids,
        };
        let budget = Budget::default();
        let loans = donors::separator_closes(&context, &paired, &budget).map_err(display)?;
        equal(
            "sticky END veto",
            &loans.get(&external_ids[0]).copied(),
            &Some(expected),
        )?;
        equal(
            "single map allocation",
            &budget.stats().allocation_bytes,
            &size_of::<(SymbolId, Option<u16>)>(),
        )?;
    }
    Ok(())
}

#[test]
fn separator_lends_through_repeat_reduce_closer_exit() -> Result<(), String> {
    let fixture = Fixture::from_json(&REPEAT_GRAMMAR.replace("@CONFLICT@", ""), SCANNER)?;
    let state = fixture.check_mode(&["{", "a"], "}", Reading::Loan)?;
    let target = match actions(&fixture.automaton.states[state], Sym::external(0)) {
        [LrAction::Shift {
            state: next,
            extra: false,
        }] => *next as usize,
        other => return Err(format!("expected separator shift: {other:?}")),
    };
    let close = fixture.literal("}")?;
    equal(
        "repeat reduction on closer",
        &matches!(
            actions(&fixture.automaton.states[target], close),
            [LrAction::Reduce { .. }]
        ),
        &true,
    )?;
    rejected_closer(&fixture, b"{ a}")?;

    let conflict = Fixture::from_json(
        &REPEAT_GRAMMAR.replace("@CONFLICT@", r#"{"type":"SYMBOL","name":"e0"},"#),
        SCANNER,
    )?;
    conflict.check_mode(&["{", "a"], "}", Reading::Disabled)?;
    conflict.round_trip(b"{ a}", true)?;
    Ok(())
}
