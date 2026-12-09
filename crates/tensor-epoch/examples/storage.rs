//! Storage probe for the vault/epoch layer.
//!
//! Prints measured wall-clock times, bytes touched and cardinality for the cold
//! and hot paths. It states no performance claim of its own; the `host` line is
//! the provenance for any number taken from the output.
#![allow(clippy::expect_used, clippy::panic)]

use std::time::Instant;
use tensor_epoch::{Catalog, EpochStore};

const KIB: usize = 1024;

fn main() {
    let directory = std::env::temp_dir().join(format!("ta-storage-probe-{}", std::process::id()));
    let store = EpochStore::new(&directory).expect("store");
    println!(
        "host os={} arch={} model={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        model()
    );
    println!("op state bytes nanos");
    for size in [4 * KIB, 64 * KIB, 1024 * KIB] {
        let bytes = vec![0xA5_u8; size];
        let start = Instant::now();
        let id = store.vault().put(&bytes).expect("cold put");
        println!("put cold {size} {}", start.elapsed().as_nanos());
        let start = Instant::now();
        store.vault().put(&bytes).expect("hot put");
        println!("put hot {size} {}", start.elapsed().as_nanos());
        let start = Instant::now();
        let read = store.vault().get(id).expect("get");
        assert_eq!(read.len(), size);
        println!("get hot {size} {}", start.elapsed().as_nanos());
    }

    let segment = store.vault().put(b"segment").expect("segment");
    let receipt = store.vault().put(b"receipt").expect("receipt");
    let vault_root = store.vault().put(b"vault").expect("vault");
    let segments = Catalog::new(vec![segment]).expect("segments");
    let packs = Catalog::new(Vec::new()).expect("packs");
    let mut previous = None;
    let commits = 64_u128;
    let mut manifest_bytes = 0_u64;
    let start = Instant::now();
    for _ in 0..commits {
        let root = store
            .root(previous, vault_root, &segments, &packs, receipt)
            .expect("root");
        manifest_bytes += root.encode().len() as u64;
        previous = Some(store.commit(&root, previous).expect("commit"));
    }
    let elapsed = start.elapsed().as_nanos();
    println!(
        "commit warm chain={commits} manifest_bytes={manifest_bytes} nanos={elapsed} per_commit_nanos={}",
        elapsed / commits
    );
    let audit = store.audit().expect("audit");
    println!(
        "audit roots={} chain={} forks={} unreadable={}",
        audit.roots.len(),
        audit.is_chain(),
        audit.forks.len(),
        audit.unreadable.len()
    );
    let _ = std::fs::remove_dir_all(&directory);
}

fn model() -> String {
    let text = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut fields = Vec::new();
    for key in ["model name", "Hardware", "Model", "CPU implementer", "CPU part"] {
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
