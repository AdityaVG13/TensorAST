//! `cargo run -p tensor-engine --example dump -- LANG FILE`: compile
//! `grammars/LANG` and print the TSDUMP/2 of FILE (the oracle's `--dump2` twin).
//! LANG may instead be a prebuilt `*.tlang` language file, loaded without compiling.
//! The optional third argument writes the compiled language file, carrying the
//! grammar's query packs (`queries/*.scm`, see [`pack_dir`]) prepared against it.

use std::{env, fs, num::NonZeroU16, path::Path, process::ExitCode, time::Duration};
use tensor_engine::recipe::{self, Recipe};
use tensor_engine::{CompileLimits, Language};

struct CliArgs {
    positional: Vec<String>,
    shadow_mode: Option<String>,
    shadow_json: bool,
    shadow_strict: bool,
}

fn parse_cli(raw: impl Iterator<Item = String>) -> Result<CliArgs, ExitCode> {
    let mut out = CliArgs {
        positional: Vec::new(),
        shadow_mode: None,
        shadow_json: false,
        shadow_strict: false,
    };
    let mut iter = raw;
    while let Some(arg) = iter.next() {
        if arg == "--shadow-json" {
            out.shadow_json = true;
        } else if arg == "--shadow-strict" {
            out.shadow_strict = true;
        } else if arg == "--shadow" {
            let Some(val) = iter.next() else {
                eprintln!("--shadow requires <end-cell|masked-dfa|recovery-dag>");
                return Err(ExitCode::from(2));
            };
            out.shadow_mode = Some(val);
        } else if let Some(val) = arg.strip_prefix("--shadow=") {
            out.shadow_mode = Some(val.to_owned());
        } else if arg.starts_with('-') {
            eprintln!("unknown option: {arg}");
            return Err(ExitCode::from(2));
        } else {
            out.positional.push(arg);
        }
    }
    if out.positional.len() < 2 || out.positional.len() > 3 {
        eprintln!(
            "usage: dump [--shadow MODE] [--shadow-json] [--shadow-strict] LANG FILE [LANGFILE_OUT]"
        );
        return Err(ExitCode::from(2));
    }
    Ok(out)
}

#[cfg(feature = "shadow_audit")]
fn run_shadow_parse<'l>(
    language: &'l Language,
    source: &[u8],
    mode_flag: &str,
    as_json: bool,
    strict: bool,
) -> Result<tensor_engine::Tree<'l>, ExitCode> {
    let Some(mode) = tensor_engine::parse::ShadowMode::from_flag(mode_flag) else {
        eprintln!(
            "invalid --shadow mode '{mode_flag}'; expected end-cell, masked-dfa, or recovery-dag"
        );
        return Err(ExitCode::from(2));
    };
    let (tree, report) = tensor_engine::parse::parse_with_shadow(language, source, mode);
    if as_json {
        let mode_s = json_escape(report.mode.as_str());
        let base_s = json_escape(&report.baseline_sha256);
        let cand_s = json_escape(&report.candidate_sha256);
        eprintln!(
            "{{\"ev\":\"shadow\",\"mode\":{mode_s},\"matched\":{},\"base_sha\":{base_s},\"cand_sha\":{cand_s},\"base_err\":{},\"cand_err\":{},\"base_nodes\":{},\"cand_nodes\":{},\"mismatches\":{}}}",
            report.matched,
            report.baseline_has_error,
            report.candidate_has_error,
            report.baseline_node_count,
            report.candidate_node_count,
            report.mismatches.len(),
        );
        for m in &report.mismatches {
            let path_s = json_escape(&m.path);
            let detail_s = json_escape(&m.detail);
            eprintln!(
                "{{\"ev\":\"shadow_mismatch\",\"path\":{path_s},\"base_span\":[{},{}],\"cand_span\":[{},{}],\"detail\":{detail_s}}}",
                m.baseline_start, m.baseline_end, m.candidate_start, m.candidate_end,
            );
        }
    } else {
        eprintln!(
            "SHADOW mode={} matched={} base_sha={} cand_sha={} base_err={} cand_err={} base_nodes={} cand_nodes={} mismatches={}",
            report.mode.as_str(),
            report.matched,
            &report.baseline_sha256[..16],
            &report.candidate_sha256[..16],
            report.baseline_has_error,
            report.candidate_has_error,
            report.baseline_node_count,
            report.candidate_node_count,
            report.mismatches.len(),
        );
        for m in &report.mismatches {
            eprintln!(
                "SHADOW_MISMATCH path={} base={}..{} cand={}..{} {}",
                m.path,
                m.baseline_start,
                m.baseline_end,
                m.candidate_start,
                m.candidate_end,
                m.detail,
            );
        }
    }
    if strict && !report.matched {
        return Err(ExitCode::from(3));
    }
    Ok(tree)
}

#[cfg(not(feature = "shadow_audit"))]
fn run_shadow_parse<'l>(
    _language: &'l Language,
    _source: &[u8],
    _mode_flag: &str,
    _as_json: bool,
    _strict: bool,
) -> Result<tensor_engine::Tree<'l>, ExitCode> {
    eprintln!("--shadow requires compiling with `--features shadow_audit`");
    Err(ExitCode::from(2))
}

fn main() -> ExitCode {
    let cli = match parse_cli(env::args().skip(1)) {
        Ok(cli) => cli,
        Err(code) => return code,
    };
    let (lang, file) = (&cli.positional[0], &cli.positional[1]);
    // A prebuilt `.tlang` skips compilation (runtime and recovery probes).
    let language = if Path::new(lang)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tlang"))
    {
        load(lang)
    } else {
        compile(lang, cli.positional.get(2))
    };
    let language = match language {
        Ok(language) => language,
        Err(code) => return code,
    };
    let source = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("{file}: {e}");
            return ExitCode::from(2);
        }
    };
    let tree = if let Some(mode_flag) = cli.shadow_mode.as_deref() {
        match run_shadow_parse(
            &language,
            &source,
            mode_flag,
            cli.shadow_json,
            cli.shadow_strict,
        ) {
            Ok(tree) => tree,
            Err(code) => return code,
        }
    } else {
        let trace_mode = env::var("TA_TRACE").ok();
        if matches!(trace_mode.as_deref(), Some("1" | "json")) {
            let (tree, trace) = tensor_engine::parse::parse_with_recovery_trace(&language, &source);
            print_trace(&language, &trace, trace_mode.as_deref() == Some("json"));
            tree
        } else {
            tensor_engine::parse::parse(&language, &source)
        }
    };
    print!("{}", tensor_engine::dump::dump2(&tree));
    // Profiling aids (sampled by a profiler, nothing printed): reload the
    // language file TA_LOADREPEAT times, then reparse TA_REPEAT times.
    if let Some(n) = env::var("TA_LOADREPEAT")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
    {
        let Ok(raw) = fs::read(lang) else {
            return ExitCode::from(2);
        };
        let bytes: &'static [u8] = Box::leak(raw.into_boxed_slice());
        for _ in 0..n {
            let Ok(reloaded) = Language::from_static_bytes(bytes) else {
                return ExitCode::from(2);
            };
            std::hint::black_box(reloaded);
        }
    }
    let repeat: usize = env::var("TA_REPEAT")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    for _ in 0..repeat {
        std::hint::black_box(tensor_engine::parse::parse(&language, &source));
    }
    ExitCode::SUCCESS
}

fn json_escape(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            ch if (ch as u32) < 0x20 => {
                let b = ch as u8;
                out.push_str("\\u00");
                out.push(char::from(HEX[usize::from(b >> 4)]));
                out.push(char::from(HEX[usize::from(b & 0x0f)]));
            }
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn print_trace(language: &Language, trace: &tensor_engine::parse::RecoveryTrace, as_json: bool) {
    for ev in &trace.events {
        if as_json {
            print_trace_json(language, *ev);
        } else {
            print_trace_text(language, *ev);
        }
    }
}

fn print_trace_json(language: &Language, ev: tensor_engine::parse::RecoveryEvent) {
    use tensor_engine::parse::RecoveryEvent;
    match ev {
        RecoveryEvent::EnterRecovery { pos, state, look, at_end, in_extra } => {
            let sym = json_escape(look.map_or("none", |s| language.symbol_name(s)));
            eprintln!(
                "{{\"ev\":\"enter_recovery\",\"pos\":{pos},\"state\":{state},\"look\":{sym},\"at_end\":{at_end},\"in_extra\":{in_extra}}}"
            );
        }
        RecoveryEvent::ExhaustedOutcome { pos, law, matched, top_sym, height } => {
            let sym = json_escape(language.symbol_name(top_sym));
            let law_s = json_escape(law.as_str());
            eprintln!(
                "{{\"ev\":\"exhausted\",\"pos\":{pos},\"law\":{law_s},\"matched\":{matched},\"top\":{sym},\"height\":{height}}}"
            );
        }
        RecoveryEvent::MissingNominated { pos, symbol, pre_reduces, cost_delta, at_end } => {
            let sym = json_escape(language.symbol_name(symbol));
            eprintln!(
                "{{\"ev\":\"missing_nom\",\"pos\":{pos},\"symbol\":{sym},\"pre_reduces\":{pre_reduces},\"cost_delta\":{cost_delta},\"at_end\":{at_end}}}"
            );
        }
        RecoveryEvent::ReturnDecision { pos, target_state, depth, is_empty_root, cost, admitted, law } => {
            let law_s = json_escape(law.as_str());
            eprintln!(
                "{{\"ev\":\"return\",\"pos\":{pos},\"target_state\":{target_state},\"depth\":{depth},\"empty_root\":{is_empty_root},\"cost\":{cost},\"admitted\":{admitted},\"law\":{law_s}}}"
            );
        }
        RecoveryEvent::RetainEofReachable { pos, before_pasts, after_pasts, versions_len, cap } => {
            eprintln!(
                "{{\"ev\":\"retain_eof\",\"pos\":{pos},\"before\":{before_pasts},\"after\":{after_pasts},\"versions\":{versions_len},\"cap\":{cap}}}"
            );
        }
        RecoveryEvent::EofArbitration { pos, halted_cost, accepted_cost, equal_price, winner_halt, law } => {
            let law_s = json_escape(law.as_str());
            eprintln!(
                "{{\"ev\":\"eof_arb\",\"pos\":{pos},\"halted\":{halted_cost},\"accepted\":{accepted_cost},\"tie\":{equal_price},\"winner_halt\":{winner_halt},\"law\":{law_s}}}"
            );
        }
        RecoveryEvent::EofMissingProbe { pos, symbol, pre_reduces, slot, verdict } => {
            let sym = json_escape(language.symbol_name(symbol));
            let slot_s = json_escape(slot);
            let verdict_s = json_escape(verdict);
            eprintln!(
                "{{\"ev\":\"eof_miss_probe\",\"pos\":{pos},\"symbol\":{sym},\"pre_reduces\":{pre_reduces},\"slot\":{slot_s},\"verdict\":{verdict_s}}}"
            );
        }
        RecoveryEvent::SessionWinner { pos, cost, eof_halt, rounds, pops_emitted } => {
            eprintln!(
                "{{\"ev\":\"winner\",\"pos\":{pos},\"cost\":{cost},\"eof_halt\":{},\"rounds\":{rounds},\"pops\":{pops_emitted}}}",
                eof_halt.map_or_else(|| "null".to_string(), |b| b.to_string())
            );
        }
    }
}

fn print_trace_text(language: &Language, ev: tensor_engine::parse::RecoveryEvent) {
    use tensor_engine::parse::RecoveryEvent;
    match ev {
        RecoveryEvent::EnterRecovery { pos, state, look, at_end, in_extra } => {
            let sym = look.map_or("none", |s| language.symbol_name(s));
            eprintln!(
                "TRACE enter_recovery pos={pos} state={state} look={sym} at_end={at_end} in_extra={in_extra}"
            );
        }
        RecoveryEvent::ExhaustedOutcome { pos, law, matched, top_sym, height } => {
            let sym = language.symbol_name(top_sym);
            eprintln!(
                "TRACE exhausted pos={pos} law={} matched={matched} top={sym} height={height}",
                law.as_str()
            );
        }
        RecoveryEvent::MissingNominated { pos, symbol, pre_reduces, cost_delta, at_end } => {
            let sym = language.symbol_name(symbol);
            eprintln!(
                "TRACE missing_nom pos={pos} symbol={sym} pre_reduces={pre_reduces} cost_delta={cost_delta} at_end={at_end}"
            );
        }
        RecoveryEvent::ReturnDecision { pos, target_state, depth, is_empty_root, cost, admitted, law } => {
            eprintln!(
                "TRACE return pos={pos} target={target_state} depth={depth} empty_root={is_empty_root} cost={cost} admitted={admitted} law={}",
                law.as_str()
            );
        }
        RecoveryEvent::RetainEofReachable { pos, before_pasts, after_pasts, versions_len, cap } => {
            eprintln!(
                "TRACE retain_eof pos={pos} before={before_pasts} after={after_pasts} versions={versions_len} cap={cap}"
            );
        }
        RecoveryEvent::EofArbitration { pos, halted_cost, accepted_cost, equal_price, winner_halt, law } => {
            eprintln!(
                "TRACE eof_arb pos={pos} halted={halted_cost} accepted={accepted_cost} tie={equal_price} winner_halt={winner_halt} law={}",
                law.as_str()
            );
        }
        RecoveryEvent::EofMissingProbe { pos, symbol, pre_reduces, slot, verdict } => {
            let sym = language.symbol_name(symbol);
            eprintln!(
                "TRACE eof_miss_probe pos={pos} symbol={sym} pre={pre_reduces} slot={slot} verdict={verdict}"
            );
        }
        RecoveryEvent::SessionWinner { pos, cost, eof_halt, rounds, pops_emitted } => {
            eprintln!(
                "TRACE winner pos={pos} cost={cost} eof_halt={eof_halt:?} rounds={rounds} pops={pops_emitted}"
            );
        }
    }
}

fn load(lang: &str) -> Result<Language, ExitCode> {
    match fs::read(lang).map(Language::from_owned_bytes) {
        Ok(Ok(language)) => Ok(language),
        Ok(Err(e)) => {
            eprintln!("{lang}: {e}");
            Err(ExitCode::from(1))
        }
        Err(e) => {
            eprintln!("{lang}: {e}");
            Err(ExitCode::from(2))
        }
    }
}

fn compile(lang: &str, out: Option<&String>) -> Result<Language, ExitCode> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../grammars")
        .join(lang);
    let grammar = match fs::read_to_string(dir.join("grammar.json")) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("{}: {e}", dir.display());
            return Err(ExitCode::from(2));
        }
    };
    let scanner = fs::read_to_string(dir.join("scanner.json")).ok();
    let (abi, version) = origin(lang).map_err(|error| {
        eprintln!("{error}");
        ExitCode::from(1)
    })?;
    // A language-file build runs under the offline recipe limits, the same
    // call `tensorast add` makes, so both paths write identical bytes.
    let mut limits = if out.is_some() {
        recipe::offline_limits()
    } else {
        CompileLimits::default()
    };
    if let Some(seconds) = env::var("TENSOR_ENGINE_COMPILE_SECS")
        .ok()
        .and_then(|seconds| seconds.parse::<u64>().ok())
    {
        limits.max_duration = Duration::from_secs(seconds.max(1));
    }
    let texts = match (out, pack_dir(&dir)) {
        (Some(_), Some(packs)) => read_packs(&packs).map_err(|error| {
            eprintln!("{error}");
            ExitCode::from(1)
        })?,
        _ => Vec::new(),
    };
    let packs: Vec<(&str, &str)> = texts
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    let recipe = Recipe {
        grammar_json: &grammar,
        scanner_json: scanner.as_deref(),
        abi,
        version,
        query_packs: &packs,
    };
    let (language, stats) = match recipe::compile(&recipe, limits) {
        Ok(compiled) => compiled,
        Err(e) => {
            eprintln!("{e}");
            return Err(ExitCode::from(1));
        }
    };
    if let Some(path) = out {
        // Language-file builds report charged work per stage against the
        // public default limits, so budget regressions are visible.
        let defaults = CompileLimits::default();
        for (index, usage) in stats.stages.iter().enumerate() {
            eprintln!(
                "STAGE {} work={} default_limit={} cells={} allocation={}",
                usage.stage,
                usage.work,
                defaults.max_stage_work[index],
                usage.table_cells,
                usage.allocation_bytes
            );
        }
        eprintln!(
            "TOTAL work={}/{} cells={}/{} bytes={}/{}",
            stats.work,
            defaults.max_work,
            stats.table_cells,
            defaults.max_table_cells,
            stats.allocation_bytes,
            defaults.max_allocation_bytes
        );
        if let Err(e) = fs::write(path, language.to_bytes()) {
            eprintln!("{path}: {e}");
            return Err(ExitCode::from(2));
        }
    }
    Ok(language)
}

/// The grammar's declared ABI and version from `grammars/origins.json`, if listed.
fn origin(grammar: &str) -> Result<(Option<NonZeroU16>, Option<[u8; 3]>), String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../grammars/origins.json");
    let bytes = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let origins: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    let origins = origins
        .as_object()
        .ok_or_else(|| "origins.json: expected an object".to_owned())?;
    let Some(origin) = origins.get(grammar) else {
        return Ok((None, None));
    };
    let abi = origin
        .get("abi")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u16::try_from(value).ok())
        .and_then(NonZeroU16::new)
        .ok_or_else(|| format!("{grammar}: invalid origin ABI"))?;
    let version = origin
        .get("version")
        .map(|value| {
            let values = value
                .as_array()
                .filter(|values| values.len() == 3)
                .ok_or_else(|| format!("{grammar}: expected three version components"))?;
            let mut version = [0; 3];
            for (slot, value) in version.iter_mut().zip(values) {
                *slot = value
                    .as_u64()
                    .and_then(|value| u8::try_from(value).ok())
                    .ok_or_else(|| format!("{grammar}: invalid version component"))?;
            }
            Ok::<_, String>(version)
        })
        .transpose()?;
    Ok((Some(abi), version))
}

/// A pin directory is named by its upstream version tag (`v0.2.0`) or full
/// commit hash; sibling directories without those formats belong to subgrammars.
fn is_pin(name: &str) -> bool {
    let tag = name
        .strip_prefix('v')
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    tag || (name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The grammar's `queries` directory, else the first (sorted) pin directory's
/// `queries` beside the grammar or beside its shared family directory.
fn pack_dir(grammar: &Path) -> Option<std::path::PathBuf> {
    let own = grammar.join("queries");
    if own.is_dir() {
        return Some(own);
    }
    let family = grammar.parent();
    for base in [Some(grammar), family].into_iter().flatten() {
        let mut pins: Vec<_> = fs::read_dir(base)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(is_pin)
                    && !path.join("grammar.json").exists()
                    && path.join("queries").is_dir()
            })
            .collect();
        pins.sort();
        if let Some(pin) = pins.first() {
            return Some(pin.join("queries"));
        }
    }
    None
}

/// Every `<name>.scm` in `dir` as `(name, text)`, sorted by path.
fn read_packs(dir: &Path) -> Result<Vec<(String, String)>, String> {
    let mut files: Vec<_> = fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "scm"))
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|file| {
            let name = file
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or_else(|| format!("{}: query pack name is not UTF-8", file.display()))?;
            let text =
                fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            Ok((name.to_owned(), text))
        })
        .collect()
}
