//! Stage 0 storage behavior: catalogs, the crash window, the lease and recovery.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant, SystemTime};
use tensor_digest::sha256;
use tensor_epoch::{Catalog, EpochId, EpochRoot, EpochStore, RootError, JOURNAL_FILE, LEASE_FILE};
use tensor_vault::BlobId;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        // A failing test keeps its store on disk so it can be inspected.
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<std::ffi::OsStr> for Scratch {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.0.as_os_str()
    }
}

fn directory(label: &str) -> Scratch {
    let path = std::env::temp_dir().join(format!(
        "ta-epoch-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos())
    ));
    fs::create_dir(&path).expect("reserve a fresh epoch test directory");
    Scratch(path)
}

fn root_with(store: &EpochStore, parent: Option<EpochId>, marker: &[u8]) -> EpochRoot {
    let segment = store.vault().put(marker).expect("segment");
    let vault_root = store.vault().put(b"vault").expect("vault root");
    let receipt = store.vault().put(b"receipt").expect("receipt");
    store
        .root(
            parent,
            vault_root,
            &Catalog::new(vec![segment]).expect("segment catalog"),
            &Catalog::new(Vec::new()).expect("pack catalog"),
            receipt,
        )
        .expect("root")
}

/// Publish `root` while `JOURNAL` cannot be appended, as when the best-effort
/// journal write after the pointer rename fails.
fn publish_unjournaled(
    directory: &Path,
    store: &EpochStore,
    root: &EpochRoot,
    expected: Option<EpochId>,
) -> EpochId {
    let journal = directory.join(JOURNAL_FILE);
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&journal)
        .expect("journal");
    let mut permissions = fs::metadata(&journal).expect("journal").permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&journal, permissions.clone()).expect("deny journal writes");
    assert!(
        fs::OpenOptions::new().append(true).open(&journal).is_err(),
        "journal appends cannot be denied; run as a user without write override"
    );
    let id = store.commit(root, expected);
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&journal, permissions).expect("allow journal writes");
    id.expect("the published pointer is authoritative")
}

/// Restores a file's mode when a test that made it unreadable ends.
#[cfg(unix)]
struct RestorePermissions<'a>(&'a Path);

#[cfg(unix)]
impl Drop for RestorePermissions<'_> {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o644));
    }
}

#[test]
fn commits_publish_catalogs_and_parent_chain_is_immutable() {
    let root = directory("commit");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    assert_eq!(first.parent(), None);
    let segments = Catalog::decode(&store.vault().get(first.segment_catalog()).expect("catalog"))
        .expect("decoded catalog");
    assert_eq!(segments.len(), 1);
    assert_ne!(segments.members()[0], first.pack_catalog());

    let first_id = store.commit(&first, None).expect("first commit");
    assert_eq!(store.current().expect("current"), Some(first_id));
    assert_eq!(store.load(first_id).expect("load"), first);

    let second = root_with(&store, Some(first_id), b"second segment");
    assert!(matches!(
        store.commit(&second, None),
        Err(RootError::Conflict)
    ));
    assert_eq!(store.current().expect("current"), Some(first_id));

    let second_id = store.commit(&second, Some(first_id)).expect("second");
    assert_eq!(store.current().expect("current"), Some(second_id));
    assert_eq!(store.load(first_id).expect("old root"), first);
    assert_eq!(store.load(second_id).expect("new root"), second);
    let mut bytes = first.encode();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    assert!(EpochRoot::decode(&bytes).is_err());
}

#[test]
fn catalogs_are_all_or_nothing_and_reject_damage() {
    let root = directory("catalog");
    let store = EpochStore::new(&root).expect("store");
    let segment = store.vault().put(b"segment").expect("segment");
    let packs = Catalog::new(Vec::new()).expect("packs");

    let missing = BlobId::from_bytes(sha256(b"missing"));
    let hollow = store
        .root(
            None,
            store.vault().put(b"vault").expect("vault"),
            &Catalog::new(vec![missing]).expect("catalog"),
            &packs,
            store.vault().put(b"receipt").expect("receipt"),
        )
        .expect("root");
    assert!(matches!(
        store.commit(&hollow, None),
        Err(RootError::MissingMember(id)) if id == missing
    ));
    assert_eq!(store.current().expect("current"), None);

    assert!(matches!(
        Catalog::new(vec![segment, segment]),
        Err(RootError::DuplicateMember(id)) if id == segment
    ));

    let mut bytes = Catalog::new(vec![segment]).expect("catalog").encode();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    assert!(Catalog::decode(&bytes).is_err());

    let not_catalog = store.vault().put(b"not a catalog").expect("blob");
    let damaged = EpochRoot::new(
        None,
        store.vault().put(b"vault").expect("vault"),
        not_catalog,
        store.vault().put(&packs.encode()).expect("packs"),
        store.vault().put(b"receipt").expect("receipt"),
    );
    assert!(matches!(
        store.commit(&damaged, None),
        Err(RootError::Decode(_))
    ));
    assert_eq!(store.current().expect("current"), None);
}

#[test]
fn member_damage_is_not_a_metadata_failure() {
    let dir = directory("member-damage");
    let store = EpochStore::new(&dir).unwrap();
    let a = store.commit(&root_with(&store, None, b"old"), None).unwrap();
    let next = root_with(&store, Some(a), b"new");
    let b = store.commit(&next, Some(a)).unwrap();
    let member = store.vault().root().join(BlobId::from_bytes(sha256(b"new")).hex());
    #[cfg(unix)]
    {
        let saved = member.with_extension("saved");
        fs::rename(&member, &saved).unwrap();
        std::os::unix::fs::symlink(&member, &member).unwrap();
        assert!(matches!(store.repair(), Err(RootError::Io(_))));
        assert_eq!(store.current().unwrap(), Some(b));
        fs::rename(saved, &member).unwrap();
    }
    fs::write(member, b"bad").unwrap();
    assert!(store.load(b).is_err());
    fs::rename(dir.join("CURRENT"), dir.join("old-pointer")).unwrap();
    assert_eq!(store.repair().unwrap().unwrap().id, a);
}

#[test]
fn kill_between_stage_and_publish_keeps_previous_root() {
    if let Ok(dir) = std::env::var("TA_EPOCH_CRASH_CHILD") {
        crash_child(Path::new(&dir));
    }
    let root = directory("crash");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");

    let mut child = Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "kill_between_stage_and_publish_keeps_previous_root"])
        .env("TA_EPOCH_CRASH_CHILD", &root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("child");
    let marker = root.join("STAGED");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !marker.is_file() {
        assert!(
            Instant::now() < deadline,
            "child never reached the crash window"
        );
        assert!(
            child.try_wait().expect("try_wait").is_none(),
            "child exited before the crash window"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let staged = parse_hex(&fs::read_to_string(&marker).expect("marker"));

    child.kill().expect("kill");
    let status = child.wait().expect("wait");
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&status),
        Some(9),
        "publisher was not killed by SIGKILL"
    );
    #[cfg(not(unix))]
    assert!(!status.success(), "publisher was not killed");

    assert_eq!(store.current().expect("current"), Some(first_id));
    assert_eq!(store.load(first_id).expect("old root"), first);
    let staged_root = store.load(staged).expect("staged manifest");
    assert_eq!(staged_root.parent(), Some(first_id));
    let recovery = store.recover().expect("recover").expect("root");
    assert_eq!(recovery.id, first_id);
    assert!(recovery.current);
}

fn crash_child(root: &Path) -> ! {
    let store = EpochStore::new(root).expect("store");
    let current = store.current().expect("current").expect("published");
    let staged = store
        .stage(&root_with(&store, Some(current), b"second segment"))
        .expect("stage");
    let pending = root.join("STAGED.tmp");
    fs::write(&pending, staged.hex()).expect("write marker");
    fs::rename(pending, root.join("STAGED")).expect("publish marker");
    for _ in 0..120 {
        std::thread::sleep(Duration::from_secs(1));
    }
    std::process::exit(1)
}

#[cfg(unix)]
#[test]
fn unsyncable_vault_cannot_advance_pointer() {
    use std::os::unix::fs::PermissionsExt;

    let dir = directory("vault-barrier");
    let store = EpochStore::new(&dir).unwrap();
    let a = store.commit(&root_with(&store, None, b"a"), None).unwrap();
    let next = root_with(&store, Some(a), b"b");
    let b = store.stage(&next).unwrap();
    let path = store.vault().root();
    let original = fs::metadata(path).unwrap().permissions();
    fs::set_permissions(path, fs::Permissions::from_mode(0o111)).unwrap();
    let denied = fs::File::open(path).is_err();
    let result = store.publish(b, Some(a));
    fs::set_permissions(path, original).unwrap();
    if denied {
        assert!(matches!(result, Err(RootError::Io(_))));
        assert_eq!(store.current().unwrap(), Some(a));
    }
}

#[test]
fn exclusive_lease_blocks_until_released() {
    let root = directory("lease");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");
    let second = root_with(&store, Some(first_id), b"second segment");

    let lease = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(LEASE_FILE))
        .expect("lease file");
    lease.try_lock().expect("test holds the lease");
    assert!(matches!(
        store.commit(&second, Some(first_id)),
        Err(RootError::Busy)
    ));
    assert_eq!(store.current().expect("current"), Some(first_id));

    lease.unlock().expect("release the lease");
    let second_id = store.commit(&second, Some(first_id)).expect("released");
    assert_eq!(store.current().expect("current"), Some(second_id));
}

#[test]
fn concurrent_process_spawn_does_not_leak_lease_across_commits() {
    if std::env::var_os("TA_EPOCH_SPAWN_NOOP").is_some() {
        return;
    }
    let root = directory("spawn-lease");
    let store = EpochStore::new(&root).expect("store");
    let segment = store.vault().put(b"segment").expect("segment");
    let vault_root = store.vault().put(b"vault").expect("vault root");
    let receipt = store.vault().put(b"receipt").expect("receipt");
    let segments = Catalog::new(vec![segment]).expect("segments");
    let packs = Catalog::new(Vec::new()).expect("packs");
    let base = store
        .root(None, vault_root, &segments, &packs, receipt)
        .expect("base root");
    let segment_catalog = base.segment_catalog();
    let pack_catalog = base.pack_catalog();

    let exe = std::env::current_exe().expect("test binary");
    let barrier = Arc::new(Barrier::new(2));
    let done = Arc::new(AtomicBool::new(false));
    let spawns = Arc::new(AtomicUsize::new(0));

    let spawner_barrier = Arc::clone(&barrier);
    let spawner_done = Arc::clone(&done);
    let spawner_count = Arc::clone(&spawns);
    let spawner = std::thread::spawn(move || {
        spawner_barrier.wait();
        while !spawner_done.load(Ordering::Acquire) {
            let status = Command::new(&exe)
                .args([
                    "--exact",
                    "concurrent_process_spawn_does_not_leak_lease_across_commits",
                ])
                .env("TA_EPOCH_SPAWN_NOOP", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("spawn noop child");
            assert!(status.success(), "noop child failed: {status}");
            spawner_count.fetch_add(1, Ordering::Release);
        }
    });

    barrier.wait();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut previous = None;
    let mut commits = 0_usize;
    while commits < 64 || (spawns.load(Ordering::Acquire) < 8 && Instant::now() < deadline) {
        let next = EpochRoot::new(
            previous,
            vault_root,
            segment_catalog,
            pack_catalog,
            receipt,
        );
        let id = store
            .commit(&next, previous)
            .unwrap_or_else(|error| panic!("commit {commits} failed: {error}"));
        previous = Some(id);
        commits += 1;
        if commits >= 64 && spawns.load(Ordering::Acquire) < 8 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    done.store(true, Ordering::Release);
    spawner.join().expect("spawner thread");

    assert!(
        spawns.load(Ordering::Acquire) >= 8,
        "spawner did not exercise concurrent process creation in time"
    );
    assert_eq!(store.current().expect("current"), previous);
    assert!(store.audit().expect("audit").is_chain());
}

#[test]
fn corruption_falls_back_to_prior_root_and_repair_rewrites_pointer() {
    let root = directory("recover");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");
    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = store.commit(&second, Some(first_id)).expect("second");

    fs::write(store.vault().root().join(second_id.hex()), b"garbage").expect("corrupt");
    assert!(store.load(second_id).is_err());
    let recovery = store.recover().expect("recover").expect("fallback");
    assert_eq!(recovery.id, first_id);
    assert_eq!(recovery.superseded, Some(second_id));
    assert!(!recovery.current);
    assert_eq!(store.current().expect("current"), Some(second_id));

    let repaired = store.repair().expect("repair").expect("repaired");
    assert_eq!(repaired.id, first_id);
    assert!(repaired.current);
    assert_eq!(store.current().expect("current"), Some(first_id));
    assert_eq!(store.load(first_id).expect("prior root"), first);
}

#[test]
fn head_names_the_newest_publication_even_when_it_is_damaged() {
    let root = directory("head");
    let store = EpochStore::new(&root).expect("store");
    let pointer = root.join("CURRENT");
    assert_eq!(store.head().expect("empty store"), None);
    let mut ids = Vec::new();
    let mut pointers = Vec::new();
    for marker in [b"one", b"two", b"six"] {
        let next = root_with(&store, ids.last().copied(), marker);
        ids.push(store.commit(&next, ids.last().copied()).expect("commit"));
        pointers.push(fs::read_to_string(&pointer).expect("pointer"));
        assert_eq!(store.head().expect("head"), ids.last().copied());
    }
    let newest = ids[2];

    // A lost rename: the journal line after the surviving pointer decides.
    fs::write(&pointer, &pointers[0]).expect("older pointer");
    assert_eq!(store.head().expect("older pointer"), Some(newest));
    fs::remove_file(&pointer).expect("lost pointer");
    assert_eq!(store.head().expect("lost pointer"), Some(newest));
    // A corrupt pointer is followed only while it leaves no doubt.
    for cut in [0, 6, 16, 64] {
        fs::write(&pointer, &newest.hex()[..cut]).expect("cut pointer");
        assert_eq!(store.head().expect("cut pointer"), Some(newest), "{cut} digits");
    }

    // One damaged journal line cannot hide an intact pointer.
    fs::write(&pointer, &pointers[2]).expect("intact pointer");
    let journal = root.join(JOURNAL_FILE);
    let intact = fs::read_to_string(&journal).expect("journal");
    let flipped = if newest.hex().starts_with('0') { '1' } else { '0' };
    let start = intact.len() - 65;
    let damaged = format!("{}{flipped}{}", &intact[..start], &intact[start + 1..]);
    fs::write(&journal, damaged).expect("damage the last line");
    assert_eq!(store.head().expect("damaged line"), Some(newest));
    fs::write(&journal, intact).expect("restore journal");

    // Damage to the newest root is reported, never replaced by its parent.
    let blob = store.vault().root().join(newest.hex());
    fs::write(&blob, b"garbage").expect("damage the newest root");
    assert_eq!(store.recover().expect("recover").expect("parent").id, ids[1]);
    for text in &pointers {
        fs::write(&pointer, text).expect("valid pointer");
        assert_eq!(store.head().expect("damaged head"), Some(newest));
    }
    for cut in [0, 6, 16, 64] {
        fs::write(&pointer, &newest.hex()[..cut]).expect("cut pointer");
        assert!(
            matches!(store.head(), Err(RootError::Decode(_))),
            "{cut} digits must not step back"
        );
    }
    fs::remove_file(&pointer).expect("lost pointer");
    assert_eq!(store.head().expect("damaged and lost"), Some(newest));

    // A holder of the damaged parent can still publish a complete child.
    fs::write(&pointer, &pointers[2]).expect("restore pointer");
    let child = root_with(&store, Some(newest), b"ten");
    let id = store.commit_recovered(&child, Some(newest)).expect("child");
    assert_eq!(store.head().expect("head"), Some(id));
    let stale = root_with(&store, Some(ids[1]), b"old");
    assert!(matches!(
        store.commit_recovered(&stale, Some(ids[1])),
        Err(RootError::Conflict)
    ));
}

#[test]
fn missing_pointer_recovers_from_journal_and_repairs() {
    let root = directory("missing-pointer");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");

    fs::remove_file(root.join("CURRENT")).expect("remove pointer");
    assert_eq!(store.current().expect("current"), None);

    let recovery = store
        .recover()
        .expect("recover")
        .expect("journal fallback");
    assert_eq!(recovery.id, first_id);
    assert!(!recovery.current);
    assert_eq!(recovery.superseded, None);
    assert_eq!(store.current().expect("current"), None);

    let repaired = store.repair().expect("repair").expect("repaired");
    assert_eq!(repaired.id, first_id);
    assert!(repaired.current);
    assert_eq!(store.current().expect("current"), Some(first_id));
    assert_eq!(store.load(first_id).expect("root"), first);

    let pointer = fs::read_to_string(root.join("CURRENT")).expect("pointer");
    let (id, rest) = pointer.split_at(64);
    fs::write(root.join("CURRENT"), format!("{}{rest}", id.to_ascii_uppercase()))
        .expect("uppercase pointer");
    assert_eq!(store.current().expect("uppercase current"), Some(first_id));
    fs::write(root.join("CURRENT"), "not-hex\n").expect("corrupt pointer");
    assert!(matches!(store.current(), Err(RootError::Decode(_))));
}

#[test]
fn corrupt_pointer_recovers_from_journal_and_repairs() {
    let root = directory("corrupt-pointer");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");
    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = store.commit(&second, Some(first_id)).expect("second commit");

    // Truncated hex pointer recovers from journal without rewriting CURRENT until repair.
    let truncated = &second_id.hex()[..12];
    fs::write(root.join("CURRENT"), truncated).expect("write truncated pointer");
    assert!(matches!(store.current(), Err(RootError::Decode(_))));
    let recovery = store
        .recover()
        .expect("recover truncated")
        .expect("journal fallback");
    assert_eq!(recovery.id, second_id);
    assert!(!recovery.current);
    assert_eq!(recovery.superseded, None);
    assert!(matches!(store.current(), Err(RootError::Decode(_))));

    let repaired = store.repair().expect("repair truncated").expect("repaired");
    assert_eq!(repaired.id, second_id);
    assert!(repaired.current);
    assert_eq!(repaired.superseded, None);
    assert_eq!(store.current().expect("current"), Some(second_id));
    assert_eq!(store.load(second_id).expect("root"), second);
    assert!(store.audit().expect("audit").is_chain());

    // Empty pointer file recovers from journal as well.
    fs::write(root.join("CURRENT"), b"").expect("write empty pointer");
    assert!(matches!(store.current(), Err(RootError::Decode(_))));
    let recovery = store
        .recover()
        .expect("recover empty")
        .expect("journal fallback");
    assert_eq!(recovery.id, second_id);
    assert!(!recovery.current);
    assert_eq!(recovery.superseded, None);

    // Non-UTF-8 bytes in CURRENT recover and repair cleanly.
    fs::write(root.join("CURRENT"), [0xff_u8, 0xfe, 0x00]).expect("write non-utf8 pointer");
    assert!(matches!(store.current(), Err(RootError::Decode(_))));
    let recovery = store
        .recover()
        .expect("recover non-utf8")
        .expect("journal fallback");
    assert_eq!(recovery.id, second_id);
    assert!(!recovery.current);
    assert_eq!(recovery.superseded, None);

    let repaired = store.repair().expect("repair non-utf8").expect("repaired");
    assert_eq!(repaired.id, second_id);
    assert!(repaired.current);
    assert_eq!(repaired.superseded, None);
    assert_eq!(store.current().expect("current"), Some(second_id));
    assert!(store.audit().expect("audit").is_chain());

    // Corrupt CURRENT paired with a corrupt newest journaled manifest falls back to the prior root.
    fs::write(store.vault().root().join(second_id.hex()), b"garbage").expect("corrupt second root");
    fs::write(root.join("CURRENT"), "corrupt\n").expect("write corrupt pointer");
    let recovery = store
        .recover()
        .expect("recover fallback")
        .expect("prior journal entry");
    assert_eq!(recovery.id, first_id);
    assert!(!recovery.current);
    assert_eq!(recovery.superseded, None);

    let repaired = store.repair().expect("repair fallback").expect("repaired");
    assert_eq!(repaired.id, first_id);
    assert!(repaired.current);
    assert_eq!(repaired.superseded, None);
    assert_eq!(store.current().expect("current"), Some(first_id));
    assert_eq!(store.load(first_id).expect("prior root"), first);
}

#[test]
fn corrupt_pointer_without_journal_fallback_returns_error() {
    let root = directory("corrupt-pointer-no-journal");
    let store = EpochStore::new(&root).expect("store");
    fs::write(root.join("CURRENT"), "not-hex\n").expect("write corrupt pointer");
    assert!(matches!(store.recover(), Err(RootError::Decode(_))));
    assert!(matches!(store.repair(), Err(RootError::Decode(_))));

    fs::write(root.join("CURRENT"), [0xff_u8, 0xfe]).expect("write non-utf8 pointer");
    assert!(matches!(store.recover(), Err(RootError::Decode(_))));

    let with_journal = directory("corrupt-pointer-corrupt-journal-target");
    let with_journal_store = EpochStore::new(&with_journal).expect("store");
    let first = root_with(&with_journal_store, None, b"first segment");
    let first_id = with_journal_store
        .commit(&first, None)
        .expect("first commit");
    fs::write(
        with_journal_store.vault().root().join(first_id.hex()),
        b"garbage",
    )
    .expect("corrupt first root");
    fs::write(with_journal.join("CURRENT"), "not-hex\n").expect("write corrupt pointer");
    assert!(matches!(
        with_journal_store.recover(),
        Err(RootError::Decode(_))
    ));
    assert!(matches!(
        with_journal_store.repair(),
        Err(RootError::Decode(_))
    ));
}

#[cfg(unix)]
#[test]
fn unreadable_pointer_fails_closed_without_overwriting() {
    use std::os::unix::fs::PermissionsExt;

    let root = directory("unreadable-pointer");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");
    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = store
        .commit(&second, Some(first_id))
        .expect("second commit");

    // Keep only the older root in JOURNAL so an accidental fallback would roll back CURRENT.
    fs::write(root.join(JOURNAL_FILE), format!("{}\n", first_id.hex()))
        .expect("rewrite journal");

    let pointer = root.join("CURRENT");
    let restore = RestorePermissions(&pointer);
    fs::set_permissions(&pointer, fs::Permissions::from_mode(0o000)).expect("chmod 000");
    if fs::read(&pointer).is_ok() {
        // Effective user bypasses mode 000 (for example, root).
        return;
    }

    assert!(matches!(store.current(), Err(RootError::Io(_))));
    assert!(matches!(store.recover(), Err(RootError::Io(_))));
    assert!(matches!(store.repair(), Err(RootError::Io(_))));

    drop(restore);
    assert_eq!(store.current().expect("current intact"), Some(second_id));
    assert_eq!(store.load(second_id).expect("second root"), second);
}

#[test]
fn truncated_pointer_restores_an_unjournaled_newest_root() {
    let root = directory("truncated-unjournaled");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");
    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = publish_unjournaled(&root, &store, &second, Some(first_id));

    // Negative control: text that is not hex carries no evidence, so the
    // journal fallback still picks the older root.
    fs::write(root.join("CURRENT"), "not-hex\n").expect("write garbage");
    assert_eq!(
        store.recover().expect("recover").expect("journal").id,
        first_id
    );

    // Fifteen digits could match a root by chance, so they cannot pick the
    // newest root; falling back to the journal would roll it back instead.
    let short = format!("{}\n", &second_id.hex()[..15]);
    fs::write(root.join("CURRENT"), &short).expect("cut pointer short");
    assert!(matches!(store.recover(), Err(RootError::Decode(_))));
    assert!(matches!(store.repair(), Err(RootError::Decode(_))));
    assert_eq!(
        fs::read(root.join("CURRENT")).expect("pointer kept"),
        short.as_bytes()
    );

    // Sixteen digits identify the newest root, in either case.
    let truncated = second_id.hex()[..16].to_ascii_uppercase();
    fs::write(root.join("CURRENT"), format!("{truncated}\n")).expect("truncate pointer");
    let recovery = store.recover().expect("recover").expect("prefix match");
    assert_eq!(recovery.id, second_id, "must not roll back to the journal");
    assert!(!recovery.current);
    assert_eq!(recovery.superseded, None);

    let repaired = store.repair().expect("repair").expect("repaired");
    assert_eq!(repaired.id, second_id);
    assert!(repaired.current);
    assert_eq!(store.current().expect("current"), Some(second_id));
    assert_eq!(store.load(second_id).expect("newest root"), second);
    assert!(store.audit().expect("audit").is_chain());
}

#[test]
fn truncated_pointer_restores_a_first_root_the_journal_never_saw() {
    let root = directory("truncated-first");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = publish_unjournaled(&root, &store, &first, None);

    // The tail was overwritten rather than cut: the digits before it still
    // identify the root.
    fs::write(
        root.join("CURRENT"),
        format!("{}\0\0\0", &first_id.hex()[..20]),
    )
    .expect("corrupt pointer tail");
    let recovery = store.recover().expect("recover").expect("prefix match");
    assert_eq!(recovery.id, first_id);
    assert!(!recovery.current);

    let repaired = store.repair().expect("repair").expect("repaired");
    assert_eq!(repaired.id, first_id);
    assert_eq!(store.current().expect("current"), Some(first_id));
}

#[test]
fn short_truncated_pointer_never_promotes_an_unpublished_root() {
    let root = directory("short-prefix-staged");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");
    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = publish_unjournaled(&root, &store, &second, Some(first_id));
    let digit = second_id.hex()[..1].to_owned();

    // A sibling staged by a publisher that never published it shares the
    // only digit the pointer kept, and the root the pointer named is damaged.
    let staged_id = (0..=u8::MAX)
        .map(|index| {
            store
                .stage(&root_with(&store, Some(first_id), &[b's', index]))
                .expect("stage sibling")
        })
        .find(|id| id.hex().starts_with(&digit))
        .expect("a staged sibling shares the digit");
    assert!(store.load(staged_id).is_ok());
    fs::write(store.vault().root().join(second_id.hex()), b"garbage").expect("corrupt newest");

    fs::write(root.join("CURRENT"), &digit).expect("cut pointer short");
    assert!(matches!(store.recover(), Err(RootError::Decode(_))));
    assert!(matches!(store.repair(), Err(RootError::Decode(_))));
    assert_eq!(
        fs::read(root.join("CURRENT")).expect("pointer kept"),
        digit.as_bytes()
    );

    // Sixteen digits name the damaged root, which the staged sibling does not
    // match, so the journal fallback applies as for any unreadable root.
    fs::write(root.join("CURRENT"), &second_id.hex()[..16]).expect("longer pointer");
    assert_eq!(
        store.recover().expect("recover").expect("journal").id,
        first_id
    );
}

#[test]
fn short_truncated_pointer_never_restores_an_older_root() {
    let root = directory("short-prefix-older");
    let store = EpochStore::new(&root).expect("store");
    // Seventeen journaled roots: some first digit is shared by two of them.
    let mut parent = None;
    let mut ids = Vec::new();
    for index in 0..17_u8 {
        let next = root_with(&store, parent, &[b'r', index]);
        let id = store.commit(&next, parent).expect("commit");
        ids.push(id);
        parent = Some(id);
    }
    let newest = ids[16];
    let mut digits: Vec<String> = ids.iter().map(|id| id.hex()[..1].to_owned()).collect();
    digits.sort();
    digits.dedup();
    assert!(digits.len() < ids.len());

    // A digit naming one older root, several, or the newest: none of them can
    // be a publish the journal missed, so the journal's newest root stands.
    for digit in &digits {
        fs::write(root.join("CURRENT"), digit).expect("cut pointer short");
        assert_eq!(
            store.recover().expect("recover").expect("journal").id,
            newest,
            "pointer cut to {digit}"
        );
    }
    let older = ids[..16]
        .iter()
        .find(|id| id.hex()[..1] != newest.hex()[..1])
        .expect("an older root starts with another digit");
    fs::write(root.join("CURRENT"), &older.hex()[..1]).expect("cut pointer short");
    assert_eq!(
        store.repair().expect("repair").expect("repaired").id,
        newest
    );
    assert_eq!(store.current().expect("current"), Some(newest));
}

#[test]
fn short_truncated_pointer_never_rolls_back_a_new_first_root() {
    let root = directory("short-prefix-new-lineage");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    store.commit(&first, None).expect("first commit");

    // With CURRENT gone, a publisher may start a new history, and its
    // journal append fails, so the new first root shares no journaled
    // ancestor with the journal.
    fs::remove_file(root.join("CURRENT")).expect("remove pointer");
    let restart = root_with(&store, None, b"restarted segment");
    let restart_id = publish_unjournaled(&root, &store, &restart, None);

    let digit = restart_id.hex()[..1].to_owned();
    fs::write(root.join("CURRENT"), &digit).expect("cut pointer short");
    assert!(matches!(store.recover(), Err(RootError::Decode(_))));
    assert!(matches!(store.repair(), Err(RootError::Decode(_))));
    assert_eq!(
        fs::read(root.join("CURRENT")).expect("pointer kept"),
        digit.as_bytes()
    );
}

#[cfg(unix)]
#[test]
fn short_truncated_pointer_never_rolls_back_a_root_published_after_a_repair() {
    use std::os::unix::fs::PermissionsExt;

    let root = directory("short-prefix-after-repair");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");
    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = store
        .commit(&second, Some(first_id))
        .expect("second commit");

    // The second root is damaged and repair moves CURRENT back to the first,
    // but the repair's journal append fails, so the journal still ends with
    // the damaged root.
    fs::write(store.vault().root().join(second_id.hex()), b"garbage").expect("corrupt second");
    let journal = root.join(JOURNAL_FILE);
    let restore = RestorePermissions(&journal);
    fs::set_permissions(&journal, fs::Permissions::from_mode(0o444)).expect("chmod 444");
    if fs::OpenOptions::new().append(true).open(&journal).is_ok() {
        // Effective user bypasses mode 444 (for example, root).
        return;
    }
    let repaired = store.repair().expect("repair").expect("repaired");
    assert_eq!(repaired.id, first_id);
    drop(restore);

    // A later publish builds on the first root and is not journaled either,
    // so its ancestry meets an older journal entry, not the newest one.
    let third = root_with(&store, Some(first_id), b"third segment");
    let third_id = publish_unjournaled(&root, &store, &third, Some(first_id));

    let digit = third_id.hex()[..1].to_owned();
    fs::write(root.join("CURRENT"), &digit).expect("cut pointer short");
    assert!(matches!(store.recover(), Err(RootError::Decode(_))));
    assert!(matches!(store.repair(), Err(RootError::Decode(_))));
    assert_eq!(
        fs::read(root.join("CURRENT")).expect("pointer kept"),
        digit.as_bytes()
    );
}

#[test]
fn unreadable_journal_fails_closed_instead_of_reporting_an_empty_store() {
    let root = directory("unreadable-journal");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    store.commit(&first, None).expect("first commit");

    fs::remove_file(root.join("CURRENT")).expect("remove pointer");
    fs::remove_file(root.join(JOURNAL_FILE)).expect("remove journal");
    fs::create_dir(root.join(JOURNAL_FILE)).expect("journal that cannot be read");
    assert!(matches!(store.recover(), Err(RootError::Io(_))));
    assert!(matches!(store.repair(), Err(RootError::Io(_))));
    assert!(!root.join("CURRENT").exists());
}

#[cfg(unix)]
#[test]
fn unreadable_manifest_fails_closed_instead_of_rolling_back() {
    use std::os::unix::fs::PermissionsExt;

    let root = directory("unreadable-manifest");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");
    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = store
        .commit(&second, Some(first_id))
        .expect("second commit");

    let manifest = store.vault().root().join(second_id.hex());
    let restore = RestorePermissions(&manifest);
    fs::set_permissions(&manifest, fs::Permissions::from_mode(0o000)).expect("chmod 000");
    if fs::read(&manifest).is_ok() {
        // Effective user bypasses mode 000 (for example, root).
        return;
    }

    // Denied access says nothing about whether the root is damaged.
    assert!(matches!(store.recover(), Err(RootError::Io(_))));
    assert!(matches!(store.repair(), Err(RootError::Io(_))));

    drop(restore);
    let recovery = store.recover().expect("recover").expect("current root");
    assert_eq!(recovery.id, second_id);
    assert!(recovery.current);
}

/// A repair that read `JOURNAL` before a concurrent publisher appended its
/// root must not roll that root back once it holds the lease. `JOURNAL` is a
/// FIFO for the repair's first read, which forces the interleaving: the
/// publisher's append lands while the repair is reading the older journal.
#[cfg(unix)]
#[test]
fn repair_never_rolls_back_a_root_journaled_after_it_looked() {
    let root = directory("repair-stale-journal");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");
    let journal = root.join(JOURNAL_FILE);
    let before_append = fs::read(&journal).expect("journal of the first root");
    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = store
        .commit(&second, Some(first_id))
        .expect("second commit");

    fs::remove_file(root.join("CURRENT")).expect("pointer lost after the second rename");
    let appended = root.join("JOURNAL.appended");
    fs::rename(&journal, &appended).expect("set the second append aside");
    let made = Command::new("mkfifo")
        .arg(&journal)
        .status()
        .expect("mkfifo");
    assert!(made.success());

    let (path, fifo) = (PathBuf::from(&root), journal.clone());
    let racing = std::thread::spawn(move || {
        let outcome = EpochStore::new(&path).expect("second handle").repair();
        // Unblocks the writer below if the repair never opened the journal.
        let _ = fs::OpenOptions::new().read(true).write(true).open(&fifo);
        outcome.map(|found| found.map(|recovery| recovery.id))
    });
    let mut first_look = fs::OpenOptions::new()
        .write(true)
        .open(&journal)
        .expect("the repair opens the journal");
    fs::rename(&appended, &journal).expect("the second append lands");
    first_look
        .write_all(&before_append)
        .expect("the repair reads the journal before the append");
    drop(first_look);
    let repaired = racing.join().expect("repair thread");

    assert_ne!(
        store.current().expect("current"),
        Some(first_id),
        "repair rolled back a journaled root"
    );
    assert!(matches!(repaired, Err(RootError::Conflict)), "{repaired:?}");
    assert!(!root.join("CURRENT").exists());
    let retried = store.repair().expect("retry").expect("repaired");
    assert_eq!(retried.id, second_id);
    assert_eq!(store.current().expect("current"), Some(second_id));
}

/// A power loss can undo the rename of an acknowledged publish while its
/// synced journal line survives. `CURRENT` records where its own journal line
/// begins, so recovery restores the newest publication after it, a root
/// published again later is ordered by its new line, and a pointer whose
/// order can no longer be read is refused rather than trusted.
#[test]
fn recovery_restores_the_newest_publication_after_a_lost_rename() {
    let root = directory("lost-rename");
    let store = EpochStore::new(&root).expect("store");
    let pointer = root.join("CURRENT");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");
    let first_pointer = fs::read(&pointer).expect("first pointer");
    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = store.commit(&second, Some(first_id)).expect("second commit");

    fs::write(&pointer, &first_pointer).expect("second rename lost");
    let recovery = store.recover().expect("recover").expect("root");
    assert_eq!(
        (recovery.id, recovery.current, recovery.superseded),
        (second_id, false, Some(first_id))
    );
    assert!(!store.audit().expect("audit").is_chain());

    // The check, not the newline, proves the pointer whole. A pointer whose
    // position no longer verifies names a journaled root that may predate the
    // newest line, so it is refused rather than made current.
    let cut = &first_pointer[..first_pointer.len() - 1];
    fs::write(&pointer, cut).expect("newline lost");
    assert_eq!(store.recover().expect("recover").expect("root").id, second_id);
    let text = String::from_utf8(first_pointer.clone()).expect("pointer text");
    let moved = text.replacen(" 0 ", " 999999 ", 1);
    assert_ne!(moved, text, "the first publish starts at journal offset 0");
    fs::write(&pointer, &moved).expect("damaged pointer");
    assert!(matches!(store.recover(), Err(RootError::Decode(_))));
    assert!(matches!(store.repair(), Err(RootError::Decode(_))));
    assert_eq!(fs::read_to_string(&pointer).expect("pointer kept"), moved);

    fs::write(&pointer, &first_pointer).expect("old pointer again");
    assert_eq!(store.repair().expect("repair").expect("root").id, second_id);
    assert_eq!(store.current().expect("current"), Some(second_id));
    assert!(store.audit().expect("audit").is_chain());
    let second_pointer = fs::read(&pointer).expect("repaired pointer");

    // The pointer is lost, a restart publishes the first root again, and that
    // rename is lost too: the journal still ranks the republish newest.
    fs::remove_file(&pointer).expect("pointer lost");
    assert_eq!(store.commit(&first, None).expect("republish"), first_id);
    fs::remove_file(&pointer).expect("republish rename lost");
    assert_eq!(store.recover().expect("recover").expect("root").id, first_id);
    for older in [&first_pointer, &second_pointer] {
        fs::write(&pointer, older).expect("older pointer restored");
        assert_eq!(store.recover().expect("recover").expect("root").id, first_id);
        assert!(!store.audit().expect("audit").is_chain());
    }

    // An unjournaled publish outranks every line before its position.
    let third = root_with(&store, Some(first_id), b"third segment");
    fs::write(&pointer, &first_pointer).expect("first root current again");
    let third_id = publish_unjournaled(&root, &store, &third, Some(first_id));
    let recovery = store.recover().expect("recover").expect("root");
    assert_eq!((recovery.id, recovery.current), (third_id, true));
}

#[test]
fn a_torn_journal_append_does_not_hide_later_roots() {
    let root = directory("torn-journal");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");
    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = store
        .commit(&second, Some(first_id))
        .expect("second commit");
    // A publisher killed after writing an id but before its newline.
    let journal = root.join(JOURNAL_FILE);
    let entries = fs::read(&journal).expect("journal");
    fs::write(&journal, &entries[..entries.len() - 1]).expect("torn append");
    let third = root_with(&store, Some(second_id), b"third segment");
    let third_id = store
        .commit(&third, Some(second_id))
        .expect("third commit");

    let ids = [first_id, second_id, third_id].map(EpochId::hex);
    assert_eq!(
        fs::read_to_string(&journal)
            .expect("journal")
            .lines()
            .collect::<Vec<_>>(),
        ids.iter().map(String::as_str).collect::<Vec<_>>()
    );
    fs::remove_file(root.join("CURRENT")).expect("pointer lost");
    let recovery = store.recover().expect("recover").expect("root");
    assert_eq!(recovery.id, third_id);
}

#[cfg(unix)]
#[test]
fn corrupt_pointer_scan_reads_only_manifests() {
    use std::os::unix::fs::PermissionsExt;

    let root = directory("prefix-scan");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");

    // A large blob that shares the pointer's digit but cannot be read: the
    // scan must skip it by length instead of opening it.
    let large = store.vault().put(&vec![7_u8; 1 << 20]).expect("large blob");
    let digit = large.hex()[..1].to_owned();
    let blob = store.vault().root().join(large.hex());
    let restore = RestorePermissions(&blob);
    fs::set_permissions(&blob, fs::Permissions::from_mode(0o000)).expect("chmod 000");
    if fs::read(&blob).is_ok() {
        // Effective user bypasses mode 000 (for example, root).
        return;
    }

    fs::write(root.join("CURRENT"), &digit).expect("cut pointer short");
    assert_eq!(
        store.recover().expect("recover").expect("journal").id,
        first_id
    );
    drop(restore);
}

#[test]
fn journal_failure_does_not_fail_a_published_pointer() {
    let root = directory("journal-failure");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first commit");

    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = publish_unjournaled(&root, &store, &second, Some(first_id));
    assert_eq!(store.current().expect("current"), Some(second_id));
    let recovery = store.recover().expect("recover").expect("root");
    assert_eq!((recovery.id, recovery.current), (second_id, true));

    let audit = store.audit().expect("audit");
    assert_eq!(audit.current, Some(second_id));
    assert!(!audit.current_journaled);
    assert!(!audit.is_chain(), "an unwritten journal cannot prove the chain");
}

#[test]
fn audit_rejects_disconnected_histories() {
    let dir = directory("two-first-roots");
    let store = EpochStore::new(&dir).unwrap();
    let a = store.commit(&root_with(&store, None, b"a"), None).unwrap();
    fs::rename(dir.join("CURRENT"), dir.join("old-pointer")).unwrap();
    let b = store.commit(&root_with(&store, None, b"b"), None).unwrap();
    let audit = store.audit().unwrap();
    assert_eq!(audit.roots, vec![a, b]);
    assert_eq!(audit.current, Some(b));
    assert!(!audit.is_chain());
}

#[test]
fn audit_rejects_a_journal_that_extends_past_current() {
    let root = directory("audit-tail");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first");
    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = store.commit(&second, Some(first_id)).expect("second");

    let third = root_with(&store, Some(second_id), b"third segment");
    let third_id = store.stage(&third).expect("stage");
    let mut journal = fs::OpenOptions::new()
        .append(true)
        .open(root.join(JOURNAL_FILE))
        .expect("journal");
    writeln!(journal, "{}", third_id.hex()).expect("append");
    drop(journal);

    let audit = store.audit().expect("audit");
    assert_eq!(audit.roots, vec![first_id, second_id, third_id]);
    assert!(audit.forks.is_empty());
    assert!(audit.dangling.is_empty());
    assert!(audit.current_journaled);
    assert_eq!(audit.current, Some(second_id));
    assert!(
        !audit.is_chain(),
        "CURRENT must be the last distinct journaled root"
    );
}

#[test]
fn audit_proves_one_chain_and_detects_a_fork() {
    let root = directory("audit");
    let store = EpochStore::new(&root).expect("store");
    let first = root_with(&store, None, b"first segment");
    let first_id = store.commit(&first, None).expect("first");
    let second = root_with(&store, Some(first_id), b"second segment");
    let second_id = store.commit(&second, Some(first_id)).expect("second");
    let third = root_with(&store, Some(second_id), b"third segment");
    let third_id = store.commit(&third, Some(second_id)).expect("third");

    let audit = store.audit().expect("audit");
    assert!(audit.is_chain());
    assert_eq!(audit.roots, vec![first_id, second_id, third_id]);
    assert_eq!(audit.current, Some(third_id));
    assert!(audit.current_journaled);

    // A second child of the first root cannot come from a leased publish, so
    // record one through the journal to prove the audit sees the fork.
    let forked = root_with(&store, Some(first_id), b"forked segment");
    let forked_id = store.stage(&forked).expect("stage");
    let mut journal = fs::OpenOptions::new()
        .append(true)
        .open(root.join(JOURNAL_FILE))
        .expect("journal");
    writeln!(journal, "{}", forked_id.hex()).expect("append");
    drop(journal);

    let audit = store.audit().expect("audit");
    assert!(!audit.is_chain());
    assert_eq!(audit.forks, vec![(first_id, vec![second_id, forked_id])]);
    assert_eq!(audit.roots.len(), 4);

    fs::write(store.vault().root().join(second_id.hex()), b"garbage").expect("corrupt");
    let audit = store.audit().expect("audit");
    assert_eq!(audit.unreadable, vec![second_id]);
    assert!(!audit.is_chain());
}

fn parse_hex(text: &str) -> EpochId {
    let text = text.trim();
    assert_eq!(text.len(), 64, "not a digest: {text}");
    let mut bytes = [0_u8; 32];
    for (index, slot) in bytes.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).expect("hex");
    }
    EpochId::from(BlobId::from_bytes(bytes))
}

#[cfg(unix)]
#[test]
fn write_only_journal_preserves_publishes_with_or_without_a_torn_line() {
    use std::os::unix::fs::PermissionsExt;

    for (label, tail) in [("write-only", ""), ("write-only-torn", "01234567")] {
        let root = directory(label);
        let store = EpochStore::new(&root).expect("store");
        let first = root_with(&store, None, b"first");
        let first_id = store.commit(&first, None).expect("publish first");
        let journal = root.join(JOURNAL_FILE);
        fs::OpenOptions::new()
            .append(true)
            .open(&journal)
            .expect("journal")
            .write_all(tail.as_bytes())
            .expect("set journal tail");
        let restore = RestorePermissions(&journal);
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o200)).expect("write only");
        if fs::read(&journal).is_ok() {
            // Effective user can read a write-only file.
            return;
        }
        fs::OpenOptions::new()
            .append(true)
            .open(&journal)
            .expect("publisher has append access");
        let second = root_with(&store, Some(first_id), b"second");
        let second_id = store
            .commit(&second, Some(first_id))
            .expect("publish second");
        assert_eq!(store.current().unwrap(), Some(second_id));
        fs::remove_file(root.join("CURRENT")).expect("lose pointer");
        assert!(matches!(store.recover(), Err(RootError::Io(_))));
        assert!(matches!(store.repair(), Err(RootError::Io(_))));
        assert!(!root.join("CURRENT").exists());
        drop(restore);
        assert_eq!(store.recover().unwrap().unwrap().id, second_id, "{label}");
        assert_eq!(store.repair().unwrap().unwrap().id, second_id);
        assert!(store.audit().unwrap().is_chain());
    }
}
