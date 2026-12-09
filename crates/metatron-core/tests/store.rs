use std::{fs, path::Path, process::Command};

use metatron_core::store::{CheckpointStore, StoreError};
use tempfile::{Builder, TempDir};

fn tempdir() -> std::io::Result<TempDir> {
    let mut builder = Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir()
}

#[test]
fn create_never_clobbers_an_existing_checkpoint() {
    let dir = tempdir().unwrap();
    let store = CheckpointStore::new(dir.path()).unwrap();
    assert!(matches!(store.read::<u64>(), Err(StoreError::NotFound)));
    store.create(&42_u64).unwrap();
    assert!(matches!(
        store.create(&99_u64),
        Err(StoreError::AlreadyExists)
    ));
    assert_eq!(store.read::<u64>().unwrap(), 42);
}

#[test]
fn rejected_compare_and_set_does_not_publish_mutations() {
    let dir = tempdir().unwrap();
    let store = CheckpointStore::new(dir.path()).unwrap();
    store.create(&42_u64).unwrap();
    let result = store.update(|value: &mut u64| {
        let observed = *value;
        *value = 99;
        if observed != 41 {
            return Err(StoreError::Conflict);
        }
        Ok(())
    });
    assert!(matches!(result, Err(StoreError::Conflict)));
    assert_eq!(store.read::<u64>().unwrap(), 42);
}

const CHILD_DIR: &str = "METATRON_STORE_TEST_CHILD_DIR";

#[test]
fn competing_updates_from_processes_do_not_lose_increments() {
    if let Some(dir) = std::env::var_os(CHILD_DIR) {
        let store = CheckpointStore::new(Path::new(&dir)).unwrap();
        for _ in 0..16 {
            store
                .update(|value: &mut u64| {
                    std::thread::yield_now();
                    *value += 1;
                    Ok(())
                })
                .unwrap();
        }
        return;
    }

    let dir = tempdir().unwrap();
    let store = CheckpointStore::new(dir.path()).unwrap();
    store.create(&0_u64).unwrap();
    let exe = std::env::current_exe().unwrap();
    let children: Vec<_> = (0..3)
        .map(|_| {
            Command::new(&exe)
                .args([
                    "--exact",
                    "competing_updates_from_processes_do_not_lose_increments",
                ])
                .env(CHILD_DIR, dir.path())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    assert_eq!(store.read::<u64>().unwrap(), 48);
}

#[test]
fn checkpoint_json_has_an_inclusive_one_mib_byte_limit() {
    let dir = tempdir().unwrap();
    let store = CheckpointStore::new(dir.path()).unwrap();
    let at_limit = "a".repeat(1024 * 1024 - 2);
    let too_large = format!("{at_limit}a");
    assert!(matches!(
        store.create(&too_large),
        Err(StoreError::TooLarge)
    ));
    store.create(&at_limit).unwrap();
    assert!(matches!(
        store.update(|value: &mut String| {
            value.push('a');
            Ok(())
        }),
        Err(StoreError::TooLarge)
    ));
    assert_eq!(store.read::<String>().unwrap(), at_limit);
    fs::write(
        dir.path().join("checkpoint.json"),
        format!("\"{too_large}\""),
    )
    .unwrap();
    assert!(matches!(store.read::<String>(), Err(StoreError::TooLarge)));
}

#[test]
fn store_directory_must_already_exist() {
    let dir = tempdir().unwrap();
    let missing = dir.path().join("missing");
    assert!(CheckpointStore::new(&missing).is_err());
    assert!(!missing.exists());
}

#[cfg(unix)]
#[test]
fn symlink_entries_and_nonregular_entries_are_rejected() {
    use std::os::unix::fs::symlink;

    let dir = tempdir().unwrap();
    let parent = tempdir().unwrap();
    let link = parent.path().join("link");
    symlink(dir.path(), &link).unwrap();
    assert!(CheckpointStore::new(link.join("")).is_err());

    let foreign = parent.path().join("foreign");
    fs::write(&foreign, b"41").unwrap();
    symlink(&foreign, dir.path().join("checkpoint.json")).unwrap();
    let store = CheckpointStore::new(dir.path()).unwrap();
    assert!(matches!(
        store.read::<u64>(),
        Err(StoreError::InvalidPath(_))
    ));
    assert!(matches!(
        store.create(&99_u64),
        Err(StoreError::InvalidPath(_))
    ));
    assert!(matches!(
        store.update(|_: &mut u64| Ok(())),
        Err(StoreError::InvalidPath(_))
    ));
    assert_eq!(fs::read(&foreign).unwrap(), b"41");

    for basename in ["checkpoint.lock", "checkpoint.json"] {
        let dir = tempdir().unwrap();
        symlink(dir.path().join("missing"), dir.path().join(basename)).unwrap();
        let store = CheckpointStore::new(dir.path()).unwrap();
        assert!(matches!(
            store.create(&99_u64),
            Err(StoreError::InvalidPath(_))
        ));
        assert!(!dir.path().join("missing").exists());

        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join(basename)).unwrap();
        let store = CheckpointStore::new(dir.path()).unwrap();
        assert!(matches!(
            store.create(&99_u64),
            Err(StoreError::InvalidPath(_))
        ));
    }
}

#[cfg(unix)]
#[test]
fn unix_store_requires_private_directory_and_keeps_a_private_stable_lock() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let dir = tempdir().unwrap();
    let public = dir.path().join("public");
    fs::create_dir(&public).unwrap();
    fs::set_permissions(&public, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        CheckpointStore::new(public),
        Err(StoreError::InvalidPath(_))
    ));

    let store = CheckpointStore::new(dir.path()).unwrap();
    store.create(&0_u64).unwrap();
    let lock = dir.path().join("checkpoint.lock");
    let original = fs::metadata(&lock).unwrap();
    store
        .update(|value: &mut u64| {
            let contender = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&lock)
                .unwrap();
            assert!(matches!(
                contender.try_lock(),
                Err(fs::TryLockError::WouldBlock)
            ));
            *value += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(fs::metadata(lock).unwrap().ino(), original.ino());
    assert_eq!(original.mode() & 0o077, 0);
    assert_eq!(
        fs::metadata(dir.path().join("checkpoint.json"))
            .unwrap()
            .mode()
            & 0o077,
        0
    );
}
