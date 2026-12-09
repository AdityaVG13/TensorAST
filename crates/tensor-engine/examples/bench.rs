//! Full-call latency, with compilation and file I/O outside the timed region.
//! `bench [--samples 101] [--langfiles DIR] [--write-langfiles DIR]`
//! `      [--storage all|copy|owned|static] [--all-corpora] [LANG ...]`.
//! --langfiles (prebuilt `LANG.tlang` language files) permits runtime-only (--no-default-features) measurement. The default
//! corpus is engine-perf-v1 when indexed/present, otherwise the full frozen index.
//!
//! Cost hypotheses, not measurements: the language file shares defaulted parser rows, masks and
//! action sets and keeps sparse DFA transitions byte-backed. Owned/static loads
//! avoid the borrowed-input copy; all paths still validate before use. Runtime
//! compares packed lookup, scanner snapshot copies, reductions and tree arenas.
//! Stage quantiles, per-byte costs and CV below are evidence; no timing is inferred
//! from the representation. Resident bytes are not a process-cold/cache-cold run.
#[cfg(feature = "compiler")]
use std::io::ErrorKind;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    hint::black_box,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};
use tensor_engine::{parse::parse, Language};

#[path = "../tests/support/ts2.rs"]
mod ts2;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy)]
enum Storage {
    Copy,
    Owned,
    Static,
}
impl Storage {
    fn name(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Owned => "owned",
            Self::Static => "static",
        }
    }
    fn prepare(self, langfile: &[u8]) -> Option<Vec<u8>> {
        matches!(self, Self::Owned).then(|| langfile.to_vec())
    }
    fn load(self, langfile: &'static [u8], owned: Option<Vec<u8>>) -> Result<Language> {
        Ok(match self {
            Self::Copy => Language::from_bytes(langfile),
            Self::Owned => {
                Language::from_owned_bytes(owned.ok_or("missing owned language-file buffer")?)
            }
            Self::Static => Language::from_static_bytes(langfile),
        }?)
    }
}

struct Options {
    samples: usize,
    storages: Vec<Storage>,
    all_corpora: bool,
    langfiles: Option<PathBuf>,
    write_langfiles: Option<PathBuf>,
    languages: BTreeSet<String>,
}

fn options() -> Result<Options> {
    let mut o = Options {
        samples: 101,
        storages: vec![Storage::Copy, Storage::Owned, Storage::Static],
        all_corpora: false,
        langfiles: None,
        write_langfiles: None,
        languages: BTreeSet::new(),
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--samples" => {
                o.samples = args
                    .next()
                    .ok_or("--samples requires an integer")?
                    .parse()?;
            }
            "--all-corpora" => o.all_corpora = true,
            "--storage" => {
                o.storages = match args
                    .next()
                    .ok_or("--storage requires all|copy|owned|static")?
                    .as_str()
                {
                    "all" => vec![Storage::Copy, Storage::Owned, Storage::Static],
                    "copy" => vec![Storage::Copy],
                    "owned" => vec![Storage::Owned],
                    "static" => vec![Storage::Static],
                    _ => return Err("--storage requires all|copy|owned|static".into()),
                };
            }
            "--langfiles" => {
                o.langfiles = Some(
                    args.next()
                        .ok_or("--langfiles requires a directory")?
                        .into(),
                );
            }
            "--write-langfiles" => {
                o.write_langfiles = Some(
                    args.next()
                        .ok_or("--write-langfiles requires a directory")?
                        .into(),
                );
            }
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag}").into()),
            _ => {
                o.languages.insert(arg);
            }
        }
    }
    if o.samples == 0 || o.samples > 100_000 {
        return Err("samples must be 1..=100000".into());
    }
    Ok(o)
}

fn langfile(root: &Path, language: &str, options: &Options) -> Result<Vec<u8>> {
    let file = format!("{}.tlang", langfile_name(language));
    let bytes = if let Some(dir) = &options.langfiles {
        fs::read(dir.join(&file))?
    } else {
        compile_langfile(root, language)?
    };
    if let Some(dir) = &options.write_langfiles {
        fs::create_dir_all(dir)?;
        fs::write(dir.join(&file), &bytes)?;
    }
    Ok(bytes)
}

/// Shipped language file name for a grammar directory, as in the `tensor_syntax`
/// roster: `ocaml/ocaml-interface` -> `ocaml_interface`, `go/v0.20.0` ->
/// `go_v0_20_0`, `rust` -> `rust`.
fn langfile_name(grammar: &str) -> String {
    let mut parts = grammar.rsplit('/');
    let last = parts.next().unwrap_or(grammar);
    let pinned = last
        .strip_prefix('v')
        .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()));
    match parts.next() {
        Some(family) if pinned => format!("{family}_{}", last.replace('.', "_")),
        _ => last.replace('-', "_"),
    }
}

#[cfg(feature = "compiler")]
fn compile_langfile(root: &Path, language: &str) -> Result<Vec<u8>> {
    let dir = root.join("grammars").join(language);
    let grammar = fs::read_to_string(dir.join("grammar.json"))?;
    let scanner = match fs::read_to_string(dir.join("scanner.json")) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    Ok(tensor_engine::compile_grammar_json(&grammar, scanner.as_deref())?.to_bytes())
}

#[cfg(not(feature = "compiler"))]
fn compile_langfile(_: &Path, _: &str) -> Result<Vec<u8>> {
    Err("runtime-only benchmark requires --langfiles DIR".into())
}

fn command(name: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(name).args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn fingerprint() -> String {
    let cpu = if cfg!(target_os = "macos") {
        command("sysctl", &["-n", "machdep.cpu.brand_string"])
    } else {
        fs::read_to_string("/proc/cpuinfo").ok().and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("model name")
                    .and_then(|v| v.split_once(':'))
                    .map(|v| v.1.trim().to_owned())
            })
        })
    };
    format!(
        "os={} arch={} kernel={} cpu={} cores={} profile={} crate={} allocator=system",
        env::consts::OS,
        env::consts::ARCH,
        command("uname", &["-sr"])
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("_"),
        cpu.unwrap_or_else(|| "unknown".to_owned())
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("_"),
        std::thread::available_parallelism().map_or(1, usize::from),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        env!("CARGO_PKG_VERSION")
    )
}

#[derive(Default)]
struct Samples {
    load: Vec<u128>,
    first: Vec<u128>,
    cold: Vec<u128>,
    warm: Vec<u128>,
}

fn measure(
    langfile: &'static [u8],
    source: &[u8],
    count: usize,
    storage: Storage,
    switch: Option<(&Language, &[u8])>,
) -> Result<Samples> {
    let mut out = Samples {
        load: Vec::with_capacity(count),
        first: Vec::with_capacity(count),
        cold: Vec::with_capacity(count),
        warm: Vec::with_capacity(count),
    };
    let mut warm_language = None;
    for _ in 0..count {
        if let Some((other, bytes)) = switch {
            black_box(parse(black_box(other), black_box(bytes)));
        }
        // Ownership preparation is not a loader operation: the caller already
        // owns this buffer. The copy API's copy remains inside its timed call.
        let owned = storage.prepare(langfile);
        let start = Instant::now();
        let language = storage.load(black_box(langfile), black_box(owned))?;
        let loaded = Instant::now();
        let tree = parse(black_box(&language), black_box(source));
        black_box(&tree);
        let parsed = Instant::now();
        out.load.push(loaded.duration_since(start).as_nanos());
        out.first.push(parsed.duration_since(loaded).as_nanos());
        out.cold.push(parsed.duration_since(start).as_nanos());
        drop(tree);
        drop(language); // destruction is not part of a call returning a tree
        if warm_language.is_none() {
            let language = storage.load(langfile, storage.prepare(langfile))?;
            black_box(parse(&language, source)); // one untimed warmup, after the first cold sample
            warm_language = Some(language);
        }
        let hot = warm_language.as_ref().ok_or("missing warm language")?;
        let start = Instant::now();
        let tree = parse(black_box(hot), black_box(source));
        black_box(&tree);
        out.warm.push(start.elapsed().as_nanos());
    }
    for values in [&mut out.load, &mut out.first, &mut out.cold, &mut out.warm] {
        values.sort_unstable();
    }
    Ok(out)
}

fn percentile(sorted: &[u128], percent: usize) -> u128 {
    sorted[(sorted.len() * percent).div_ceil(100).saturating_sub(1)]
}

#[allow(clippy::cast_precision_loss)]
fn per_byte(ns: u128, bytes: usize) -> String {
    if bytes == 0 {
        "-".to_owned()
    } else {
        format!("{:.2}", ns as f64 / bytes as f64)
    }
}

#[allow(clippy::cast_precision_loss)]
fn cv_percent(samples: &[u128]) -> f64 {
    let mean = samples.iter().map(|&n| n as f64).sum::<f64>() / samples.len() as f64;
    if mean == 0.0 {
        return 0.0;
    }
    let variance = samples
        .iter()
        .map(|&n| (n as f64 - mean).powi(2))
        .sum::<f64>()
        / samples.len() as f64;
    100.0 * variance.sqrt() / mean
}

#[allow(clippy::too_many_lines)]
fn main() -> Result<()> {
    let options = options()?;
    println!("# {}", fingerprint());
    println!(
        "# samples={} units=ns quantiles=nearest-rank cold=fresh-Language-load+first-parse warm=retained-Language",
        options.samples
    );
    println!(
        "# cold includes validation+allocations; resident language-file/source bytes; no disk I/O, process reset or CPU-cache flush; drops excluded"
    );
    println!(
        "# storage=copy includes input copy; owned moves a prepared caller buffer; static uses embedded-lifetime bytes; all paths validate"
    );
    println!(
        "# switch=untimed parse in previous distinct language, then timed fresh target load+parse; '-' denotes no predecessor; row order=language,row,path,storage"
    );
    println!(
        "# cost-audit=hypotheses-only:packed-lookup,scanner-snapshots,tree-arenas,extra-stack-moves; CV is population stdev/mean, percent"
    );
    println!(
        "language\trow\tfile\tstorage\tbytes\tlangfile_bytes\tlangfile_version\tload_p50\tload_p99\tload_max\tfirst_parse_p50\tfirst_parse_p99\tcold_p50\tcold_p99\tcold_max\twarm_p50\twarm_p99\twarm_max\tfirst_ns_per_byte\tcold_ns_per_byte_p50\tcold_ns_per_byte_p99\tcold_ns_per_byte_max\twarm_ns_per_byte_p50\twarm_ns_per_byte_p99\twarm_ns_per_byte_max\tcold_cv_pct\twarm_cv_pct\tbudget"
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut corpora = ts2::corpora(&root);
    let perf = |c: &ts2::Corpus| Path::new(&c.directory).starts_with("corpora/engine-perf-v1");
    if !options.all_corpora
        && root.join("corpora/engine-perf-v1").is_dir()
        && corpora.iter().any(perf)
    {
        corpora.retain(perf);
        println!(
            "# corpus=engine-perf-v1 genuine multi-KB files; actual sizes reported, no repeated/padded tiny inputs"
        );
    } else {
        println!("# corpus=all-indexed (explicit --all-corpora or perf corpus unavailable)");
    }
    corpora.sort_by(|a, b| (&a.language, &a.row).cmp(&(&b.language, &b.row)));
    let mut langfiles = BTreeMap::new();
    let mut refused = BTreeSet::new();
    let mut rows = 0;
    let mut previous: Option<(String, Language, Vec<u8>)> = None;
    let mut current: Option<(String, Language, Vec<u8>)> = None;
    for corpus in corpora {
        if !options.languages.is_empty() && !options.languages.contains(&corpus.language) {
            continue;
        }
        if refused.contains(&corpus.language) {
            continue;
        }
        if !langfiles.contains_key(&corpus.language) {
            match langfile(&root, &corpus.language, &options) {
                Ok(bytes) => {
                    let embedded: &'static [u8] = Box::leak(bytes.into_boxed_slice());
                    langfiles.insert(corpus.language.clone(), embedded);
                }
                Err(e) => {
                    eprintln!("BENCH-REFUSED {}: {e}", corpus.language);
                    refused.insert(corpus.language);
                    continue;
                }
            }
        }
        let langfile = langfiles[&corpus.language];
        let fixtures = ts2::fixtures(&root, &corpus);
        if current.as_ref().is_none_or(|v| v.0 != corpus.language) {
            previous = current.take();
            let first = fixtures.first().ok_or("empty corpus")?;
            current = Some((
                corpus.language.clone(),
                Language::from_static_bytes(langfile)?,
                fs::read(&first.source)?,
            ));
            println!(
                "# switch-from={} into={}",
                previous.as_ref().map_or("-", |v| v.0.as_str()),
                corpus.language
            );
        }
        for fixture in fixtures {
            let source = fs::read(&fixture.source)?;
            let switch = previous
                .as_ref()
                .map(|(_, language, source)| (language, source.as_slice()));
            for &storage in &options.storages {
                let s = measure(langfile, &source, options.samples, storage, switch)?;
                let cold_max = percentile(&s.cold, 100);
                let warm_max = percentile(&s.warm, 100);
                let version = u32::from_le_bytes(langfile[8..12].try_into()?);
                let columns = [
                    corpus.language.clone(),
                    corpus.row.clone(),
                    fixture.source.strip_prefix(&root)?.display().to_string(),
                    storage.name().to_owned(),
                    source.len().to_string(),
                    langfile.len().to_string(),
                    version.to_string(),
                    percentile(&s.load, 50).to_string(),
                    percentile(&s.load, 99).to_string(),
                    percentile(&s.load, 100).to_string(),
                    percentile(&s.first, 50).to_string(),
                    percentile(&s.first, 99).to_string(),
                    percentile(&s.cold, 50).to_string(),
                    percentile(&s.cold, 99).to_string(),
                    cold_max.to_string(),
                    percentile(&s.warm, 50).to_string(),
                    percentile(&s.warm, 99).to_string(),
                    warm_max.to_string(),
                    per_byte(percentile(&s.first, 50), source.len()),
                    per_byte(percentile(&s.cold, 50), source.len()),
                    per_byte(percentile(&s.cold, 99), source.len()),
                    per_byte(cold_max, source.len()),
                    per_byte(percentile(&s.warm, 50), source.len()),
                    per_byte(percentile(&s.warm, 99), source.len()),
                    per_byte(warm_max, source.len()),
                    format!("{:.2}", cv_percent(&s.cold)),
                    format!("{:.2}", cv_percent(&s.warm)),
                    if cold_max < 1_000_000 && warm_max < 1_000_000 {
                        "<1ms"
                    } else {
                        ">=1ms"
                    }
                    .to_owned(),
                ];
                println!("{}", columns.join("\t"));
                rows += 1;
            }
        }
    }
    if rows == 0 {
        return Err("no compilable/available selected language corpus".into());
    }
    Ok(())
}
