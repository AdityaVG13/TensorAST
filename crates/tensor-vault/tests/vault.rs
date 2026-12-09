//! Content-addressed byte-vault round-trip and corruption refusal tests.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use std::io;
use tensor_digest::{hex, sha256};
use tensor_vault::{BlobId, Vault};

fn directory(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "ta-vault-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos())
    ))
}

#[test]
fn blobs_round_trip_exactly_and_stay_content_addressed() {
    let vault = Vault::new(directory("roundtrip")).expect("vault");
    let empty = vault.put(b"").expect("empty put");
    assert_eq!(vault.get(empty).expect("empty get"), b"");
    assert_eq!(empty.hex(), hex(&sha256(b"")));

    let bytes = b"hello\0world\nwith exact bytes";
    let first = vault.put(bytes).expect("put");
    let second = vault.put(bytes).expect("idempotent put");
    assert_eq!(first, second);
    assert_eq!(first.bytes(), sha256(bytes));
    assert_eq!(first.hex(), hex(&sha256(bytes)));
    assert_eq!(first.to_string(), first.hex());
    assert_eq!(vault.get(first).expect("get"), bytes);
    assert!(vault.contains(first));
    assert_ne!(vault.put(b"different").expect("different"), first);
}

#[test]
fn missing_and_corrupt_blobs_fail_closed() {
    let root = directory("corrupt");
    let vault = Vault::new(&root).expect("vault");
    let missing = BlobId::from_bytes(sha256(b"missing"));
    assert_eq!(
        vault.get(missing).expect_err("missing").kind(),
        io::ErrorKind::NotFound
    );
    let id = vault.put(b"good bytes").expect("put");
    std::fs::write(root.join(id.hex()), b"tampered").expect("tamper");
    assert_eq!(
        vault.get(id).expect_err("corrupt").kind(),
        io::ErrorKind::InvalidData
    );
    assert!(matches!(
        vault.put(b"good bytes"),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists
    ));
}
