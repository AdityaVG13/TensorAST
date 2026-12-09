//! Dev-only measurement harness.
//!
//! Prints layout sizes, allocation counts and wall times for the parse,
//! identity, workspace, relation, lens, cache and snapshot paths on the frozen
//! perf corpus. Its counting allocator is a dev-only unsafe boundary; this crate
//! is never a product dependency or part of the shipped package.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;
use tensor_cache::Cache;
use tensor_identity::Index;
use tensor_index::Workspace;
use tensor_lens::Lens;
use tensor_relation::RelationStore;
use tensor_syntax::{Language, StreamingIterator};

mod complete;

struct Counting;

static ALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static FREES: AtomicU64 = AtomicU64::new(0);
static COUNTING: AtomicBool = AtomicBool::new(true);

// SAFETY: Forwards every allocation operation verbatim to `std::alloc::System`
// after updating lock-free atomic telemetry counters.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
            BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        // SAFETY: `layout` satisfies the caller contract of `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
            BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        // SAFETY: `layout` satisfies the caller contract of `GlobalAlloc::alloc_zeroed`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if COUNTING.load(Ordering::Relaxed) {
            FREES.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: `ptr` and `layout` satisfy the caller contract of `GlobalAlloc::dealloc`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
            BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        }
        // SAFETY: `ptr`, `layout`, and `new_size` satisfy `GlobalAlloc::realloc`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

struct Measured<T> {
    value: T,
    allocs: u64,
    bytes: u64,
    nanos: u128,
}

fn measure<T>(f: impl FnOnce() -> T) -> Measured<T> {
    let allocs = ALLOCS.load(Ordering::Relaxed);
    let bytes = BYTES.load(Ordering::Relaxed);
    let start = Instant::now();
    let value = f();
    let nanos = start.elapsed().as_nanos();
    Measured {
        value,
        allocs: ALLOCS.load(Ordering::Relaxed) - allocs,
        bytes: BYTES.load(Ordering::Relaxed) - bytes,
        nanos,
    }
}

struct Input {
    language: String,
    path: String,
    text: String,
}

fn sorted_entries(dir: &Path, keep: impl Fn(&Path) -> bool) -> std::io::Result<Vec<PathBuf>> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)?
        .map(|entry| entry.map(|item| item.path()))
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .filter(|path| keep(path))
        .collect();
    entries.sort();
    Ok(entries)
}

fn corpus(root: &Path) -> std::io::Result<Vec<Input>> {
    let mut out = Vec::new();
    for dir in sorted_entries(root, std::path::Path::is_dir)? {
        let language = dir
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "corpus language directory must have a UTF-8 name",
                )
            })?
            .to_owned();
        let files = sorted_entries(&dir, |path| {
            let name = path.to_string_lossy();
            path.is_file() && !name.ends_with(".ts2") && !name.ends_with(".sha256")
        })?;
        for path in files {
            let text = fs::read_to_string(&path)?;
            let relative = path
                .strip_prefix(root)
                .map_err(std::io::Error::other)?
                .to_string_lossy()
                .into_owned();
            out.push(Input {
                language: language.clone(),
                path: relative,
                text,
            });
        }
    }
    Ok(out)
}

fn main() -> std::io::Result<()> {
    if std::env::var("TENSOR_MEASURE_COUNT").as_deref() == Ok("0") {
        COUNTING.store(false, Ordering::Relaxed);
    }
    if std::env::args().nth(1).as_deref() == Some("--complete") {
        if let Err(error) = complete::run() {
            eprintln!("COMPLETE-REFUSED: {error}");
            std::process::exit(2);
        }
        return Ok(());
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpora/engine-perf-v1");
    let inputs = corpus(&root)?;
    let languages: BTreeSet<&str> = inputs.iter().map(|input| input.language.as_str()).collect();
    println!(
        "# host os={} arch={} model={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        model()
    );
    println!(
        "# corpus files={} languages={}",
        inputs.len(),
        languages.len()
    );
    sizes();
    let loaded = load_languages(&inputs);
    parse(&inputs, &loaded);
    repeat(&inputs, &loaded);
    facade(&inputs, &loaded);
    tags_split(&inputs, &loaded);
    tags_repeat(&inputs, &loaded);
    let indexes = identity(&inputs, &loaded);
    let workspace = workspace(&inputs, &loaded);
    fingerprint(&workspace)?;
    relation(&workspace);
    lens(&workspace);
    snapshots(&indexes, &workspace)?;
    Ok(())
}

fn model() -> String {
    let text = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut fields = Vec::new();
    for key in [
        "model name",
        "Hardware",
        "Model",
        "CPU implementer",
        "CPU part",
    ] {
        if let Some(value) = text
            .lines()
            .find(|line| line.starts_with(key))
            .and_then(|line| line.split(':').nth(1))
        {
            fields.push(format!("{key}={}", value.trim()));
        }
    }
    if fields.is_empty() {
        "unknown".to_owned()
    } else {
        fields.join(" ")
    }
}

fn sizes() {
    println!("# sizes");
    println!("type\tbytes");
    println!(
        "engine_tree\t{}",
        std::mem::size_of::<tensor_engine::Tree<'static>>()
    );
    println!("identity_index\t{}", std::mem::size_of::<Index>());
    println!(
        "identity_orbit\t{}",
        std::mem::size_of::<tensor_identity::Orbit>()
    );
    println!(
        "identity_reference\t{}",
        std::mem::size_of::<tensor_identity::Reference>()
    );
    println!(
        "identity_worldline\t{}",
        std::mem::size_of::<tensor_identity::Worldline>()
    );
    println!(
        "identity_evidence\t{}",
        std::mem::size_of::<tensor_identity::Evidence>()
    );
    println!(
        "relation_edge\t{}",
        std::mem::size_of::<tensor_relation::Edge>()
    );
    println!(
        "relation_field\t{}",
        std::mem::size_of::<tensor_relation::FieldValue>()
    );
    println!("relation_store\t{}", std::mem::size_of::<RelationStore>());
    println!("lens_node\t{}", std::mem::size_of::<tensor_lens::Node>());
    println!("lens_edge\t{}", std::mem::size_of::<tensor_lens::Edge>());
    println!("lens_view\t{}", std::mem::size_of::<tensor_lens::View>());
    println!(
        "receipt\t{}",
        std::mem::size_of::<tensor_receipt::Receipt>()
    );
    println!(
        "identity_receipt\t{}",
        std::mem::size_of::<tensor_receipt::IdentityReceipt>()
    );
}

fn load_languages(inputs: &[Input]) -> Vec<(String, Language)> {
    println!("# activate");
    println!("language\tns\tallocs\talloc_bytes");
    let mut loaded = Vec::new();
    for input in inputs {
        if loaded.iter().any(|(name, _)| name == &input.language) {
            continue;
        }
        let Some(spec) = Language::named(&input.language) else {
            continue;
        };
        let measured = measure(|| spec.activate());
        let Ok(language) = measured.value else {
            continue;
        };
        println!(
            "{}\t{}\t{}\t{}",
            input.language, measured.nanos, measured.allocs, measured.bytes
        );
        loaded.push((input.language.clone(), language));
    }
    loaded
}

fn language<'a>(loaded: &'a [(String, Language)], name: &str) -> Option<&'a Language> {
    loaded
        .iter()
        .find(|(candidate, _)| candidate == name)
        .map(|(_, language)| language)
}

fn parse(inputs: &[Input], loaded: &[(String, Language)]) {
    println!("# parse warm");
    println!("language\tfile\tbytes\tnodes\tns\tallocs\talloc_bytes");
    for input in inputs {
        let Some(language) = language(loaded, &input.language) else {
            continue;
        };
        let tree = language.parse(&input.text);
        let measured = measure(|| language.parse(&input.text));
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}",
            input.language,
            input.path,
            input.text.len(),
            measured.value.root_node().descendant_count(),
            measured.nanos,
            measured.allocs,
            measured.bytes
        );
        drop(tree);
    }
}

fn repeat(inputs: &[Input], loaded: &[(String, Language)]) {
    let Some(input) = inputs.iter().max_by_key(|input| input.text.len()) else {
        return;
    };
    let Some(language) = language(loaded, &input.language) else {
        return;
    };
    println!("# parse repeat");
    println!("file\tbytes\titeration\tns");
    for iteration in 0..5 {
        let measured = measure(|| language.parse(&input.text));
        println!(
            "{}\t{}\t{}\t{}",
            input.path,
            input.text.len(),
            iteration,
            measured.nanos
        );
    }
}

fn facade(inputs: &[Input], loaded: &[(String, Language)]) {
    println!("# facade");
    println!("language\tfile\tdefs_ns\tdefs_allocs\tcalls_ns\tcalls_allocs\ttags_ns\ttags_allocs");
    for input in inputs {
        let Some(language) = language(loaded, &input.language) else {
            continue;
        };
        let tree = language.parse(&input.text);
        let defs = measure(|| tree.defs());
        let calls = measure(|| tree.calls());
        let tags = measure(|| tree.tags());
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            input.language,
            input.path,
            defs.nanos,
            defs.allocs,
            calls.nanos,
            calls.allocs,
            tags.nanos,
            tags.allocs
        );
    }
}

fn tags_split(inputs: &[Input], loaded: &[(String, Language)]) {
    println!("# tags split");
    println!("language\tfile\tcompile_ns\tcompile_allocs\texec_ns\texec_allocs\tmatches");
    for input in inputs {
        let Some(language) = language(loaded, &input.language) else {
            continue;
        };
        let tree = language.parse(&input.text);
        let compiled = measure(|| language.query_pack("tags"));
        let Some(Ok(query)) = compiled.value else {
            continue;
        };
        let executed = measure(|| {
            tensor_syntax::QueryCursor::new()
                .matches(&query, tree.root_node(), input.text.as_bytes())
                .count()
        });
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}",
            input.language,
            input.path,
            compiled.nanos,
            compiled.allocs,
            executed.nanos,
            executed.allocs,
            executed.value
        );
    }
}

fn tags_repeat(inputs: &[Input], loaded: &[(String, Language)]) {
    let Some((input, language)) = inputs
        .iter()
        .filter_map(|input| Some((input, language(loaded, &input.language)?)))
        .max_by_key(|(input, _)| input.text.len())
    else {
        return;
    };
    let tree = language.parse(&input.text);
    println!("# tags repeat");
    println!("file\tcall\tns\tallocs");
    for call in 0..3 {
        let measured = measure(|| tree.tags());
        println!(
            "{}\ttags{}\t{}\t{}",
            input.path, call, measured.nanos, measured.allocs
        );
    }
    for call in 0..3 {
        let measured = measure(|| tree.defs());
        println!(
            "{}\tdefs{}\t{}\t{}",
            input.path, call, measured.nanos, measured.allocs
        );
    }
}

fn identity(inputs: &[Input], loaded: &[(String, Language)]) -> Vec<(String, Index)> {
    println!("# identity");
    println!("language\tfile\torbits\treferences\trelations\tns\tallocs\talloc_bytes");
    let mut indexes = Vec::new();
    for input in inputs {
        let Some(language) = language(loaded, &input.language) else {
            continue;
        };
        let tree = language.parse(&input.text);
        let measured = measure(|| Index::build(&input.path, &tree, input.text.as_bytes()));
        let Ok(index) = measured.value else {
            continue;
        };
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            input.language,
            input.path,
            index.orbits().len(),
            index.references().len(),
            index.relations().len(),
            measured.nanos,
            measured.allocs,
            measured.bytes
        );
        indexes.push((input.path.clone(), index));
    }
    indexes
}

fn workspace(inputs: &[Input], loaded: &[(String, Language)]) -> Workspace {
    println!("# workspace");
    println!("files\torbits\treferences\trelations\tns\tallocs\talloc_bytes");
    let measured = measure(|| {
        let mut workspace = Workspace::new();
        let mut files = 0;
        for input in inputs {
            let Some(language) = language(loaded, &input.language) else {
                continue;
            };
            if workspace.ingest(&input.path, language, &input.text).is_ok() {
                files += 1;
            }
        }
        (workspace, files)
    });
    let (workspace, files) = measured.value;
    let mut orbits = 0;
    let mut references = 0;
    let mut relations = 0;
    for (_, file) in workspace.files() {
        orbits += file.index().orbits().len();
        references += file.index().references().len();
        relations += file.index().relations().len();
    }
    println!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}",
        files, orbits, references, relations, measured.nanos, measured.allocs, measured.bytes
    );
    workspace
}

fn fingerprint(workspace: &Workspace) -> std::io::Result<()> {
    println!("# fingerprint");
    println!("op\tnanos\tallocs\talloc_bytes");
    let cold = measure(|| workspace.fingerprint());
    println!("cold\t{}\t{}\t{}", cold.nanos, cold.allocs, cold.bytes);
    let warm = measure(|| workspace.fingerprint());
    println!("warm\t{}\t{}\t{}", warm.nanos, warm.allocs, warm.bytes);
    let changed = measure(|| workspace.changed_files(workspace));
    println!(
        "changed\t{}\t{}\t{}",
        changed.nanos, changed.allocs, changed.bytes
    );

    let mut updated = workspace.clone();
    let first = updated.files().next().map(|(path, file)| {
        (
            path.to_owned(),
            file.source().to_owned(),
            file.language().to_owned(),
        )
    });
    if let Some((path, source, language_name)) = first
        && let Some(language) = Language::named(&language_name)
    {
        updated
            .update(&path, &language, &source)
            .map_err(|error| std::io::Error::other(format!("one-file update: {error}")))?;
        let measured = measure(|| updated.fingerprint());
        println!(
            "update_fingerprint\t{}\t{}\t{}",
            measured.nanos, measured.allocs, measured.bytes
        );
        let measured = measure(|| updated.changed_files(workspace));
        println!(
            "update_changed\t{}\t{}\t{}",
            measured.nanos, measured.allocs, measured.bytes
        );
    }
    Ok(())
}

fn relation(workspace: &Workspace) {
    println!("# relation");
    println!("edges\tfields\tabsences\tencoded_bytes\tns\tallocs\talloc_bytes");
    let measured = measure(|| RelationStore::from_workspace(workspace));
    let store = measured.value;
    println!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}",
        store.edges().len(),
        store.fields().len(),
        store.absences().len(),
        store.encode().len(),
        measured.nanos,
        measured.allocs,
        measured.bytes
    );

    println!("# join");
    println!("pair\tresults\tns\tallocs");
    for (first, second) in [
        ("bind", "bind"),
        ("bind", "invoke"),
        ("invoke", "bind"),
        ("invoke", "invoke"),
        ("candidate", "bind"),
    ] {
        let measured = measure(|| store.join(first, second));
        println!(
            "{first}-{second}\t{}\t{}\t{}",
            measured.value.len(),
            measured.nanos,
            measured.allocs
        );
    }

    println!("# edges_to");
    println!("calls\tresults\tns\tallocs\talloc_bytes");
    let ids: Vec<_> = workspace
        .files()
        .flat_map(|(_, file)| file.index().orbits().iter().map(tensor_identity::Orbit::id))
        .collect();
    let measured = measure(|| {
        let mut results = 0;
        for id in &ids {
            results += store.edges_to(*id, None).len();
        }
        results
    });
    println!(
        "{}\t{}\t{}\t{}\t{}",
        ids.len(),
        measured.value,
        measured.nanos,
        measured.allocs,
        measured.bytes
    );
}

fn lens(workspace: &Workspace) {
    let mut names = BTreeSet::new();
    for (_, file) in workspace.files() {
        for orbit in file.index().orbits() {
            names.insert(orbit.name().to_owned());
            if names.len() >= 50 {
                break;
            }
        }
        if names.len() >= 50 {
            break;
        }
    }
    let names: Vec<String> = names.into_iter().collect();

    println!("# lens");
    println!("names\tviews\tedges\tns\tallocs\talloc_bytes");
    let measured = measure(|| {
        let mut views = 0;
        let mut edges = 0;
        for name in &names {
            if let Ok(view) = Lens::Calls.materialize(workspace, name, 64) {
                views += 1;
                edges += view.edges.len();
            }
        }
        (views, edges)
    });
    println!(
        "{}\t{}\t{}\t{}\t{}\t{}",
        names.len(),
        measured.value.0,
        measured.value.1,
        measured.nanos,
        measured.allocs,
        measured.bytes
    );

    println!("# cache");
    println!("names\thits\tmisses\tns\tallocs\talloc_bytes");
    let mut cache = Cache::new();
    for name in &names {
        let _ = cache.get_or_materialize(workspace, Lens::Calls, name, 64);
    }
    let measured = measure(|| {
        for name in &names {
            let _ = cache.get_or_materialize(workspace, Lens::Calls, name, 64);
        }
    });
    let stats = cache.stats();
    println!(
        "{}\t{}\t{}\t{}\t{}\t{}",
        names.len(),
        stats.hits,
        stats.misses,
        measured.nanos,
        measured.allocs,
        measured.bytes
    );
}

fn snapshots(indexes: &[(String, Index)], workspace: &Workspace) -> std::io::Result<()> {
    let Some((path, index)) = indexes.iter().max_by_key(|(_, index)| index.source_len()) else {
        return Ok(());
    };
    println!("# snapshot");
    println!("file\tindex_bytes\tencode_ns\tencode_allocs\tdecode_ns\tdecode_allocs");
    let encoded = measure(|| index.encode());
    let decoded = measure(|| Index::decode(&encoded.value));
    println!(
        "{}\t{}\t{}\t{}\t{}\t{}",
        path,
        encoded.value.len(),
        encoded.nanos,
        encoded.allocs,
        decoded.nanos,
        decoded.allocs
    );
    decoded
        .value
        .map_err(|error| std::io::Error::other(format!("snapshot round-trip: {error}")))?;

    println!("# relation snapshot");
    println!("bytes\tsave_ns\tsave_allocs\topen_ns\topen_allocs");
    let store = RelationStore::from_workspace(workspace);
    let directory = std::env::temp_dir().join(format!("ta-measure-{}", std::process::id()));
    let saved = measure(|| store.save(&directory));
    let saved_value = saved
        .value
        .map_err(|error| std::io::Error::other(format!("relation save: {error}")))?;
    let opened = measure(|| RelationStore::open(&directory, saved_value.digest()));
    let bytes = fs::metadata(saved_value.path()).map_or(0, |meta| meta.len());
    println!(
        "{}\t{}\t{}\t{}\t{}",
        bytes, saved.nanos, saved.allocs, opened.nanos, opened.allocs
    );
    let _ = fs::remove_dir_all(&directory);
    Ok(())
}
