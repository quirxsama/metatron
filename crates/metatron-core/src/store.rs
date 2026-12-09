//! Bounded JSON persistence, independent of the checkpoint schema and lifecycle.

use std::{
    fmt,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

use serde::{Serialize, de::DeserializeOwned};
use tempfile::NamedTempFile;

const CHECKPOINT: &str = "checkpoint.json";
const LOCK: &str = "checkpoint.lock";
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Debug)]
pub enum StoreError {
    InvalidPath(PathBuf),
    NotFound,
    AlreadyExists,
    TooLarge,
    Encode,
    Decode,
    /// A caller's compare-and-set precondition failed.
    Conflict,
    Io(io::Error),
    /// The new checkpoint was published, but crash durability is unconfirmed.
    /// Re-read and reconcile; do not retry the mutation blindly.
    DurabilityUncertain(io::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath(path) => {
                write!(f, "invalid checkpoint store path: {}", path.display())
            }
            Self::NotFound => f.write_str("checkpoint does not exist"),
            Self::AlreadyExists => f.write_str("checkpoint already exists"),
            Self::TooLarge => write!(f, "checkpoint exceeds {MAX_BYTES} JSON bytes"),
            Self::Encode => f.write_str("could not encode checkpoint JSON"),
            Self::Decode => f.write_str("invalid checkpoint JSON or schema"),
            Self::Conflict => f.write_str("checkpoint update precondition failed"),
            Self::Io(err) => write!(f, "checkpoint I/O failed: {err}"),
            Self::DurabilityUncertain(err) => {
                write!(f, "checkpoint published but directory sync failed: {err}")
            }
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) | Self::DurabilityUncertain(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for StoreError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// One checkpoint (up to 1 MiB of JSON) in an existing private local directory.
///
/// The caller must control the directory and trust its ancestors, including
/// any ancestor aliases, to remain stable. Symlinks at the directory itself
/// and symlinks or nonregular files at the two reserved names are rejected.
/// Path checks are not protection against concurrent hostile replacement,
/// same-account tampering, or a process ignoring advisory locking. Only this
/// store should manage `checkpoint.json` and `checkpoint.lock`; never remove or
/// replace the lock file while the store can be used.
///
/// Use only a local filesystem with working advisory locks, atomic hard-link
/// creation and atomic same-directory replacement. Network filesystems and
/// filesystems without these semantics are outside the contract; probing
/// whether a mount provides those semantics is the caller's responsibility.
/// Unsupported operations fail without a non-atomic fallback. Unix requires no
/// group/other mode bits and synchronizes the parent directory after publication.
/// The caller must durably provision the directory itself if its path must
/// survive a crash; the store does not sync ancestor directories.
/// Elsewhere the caller must provide private ACLs and there is no parent-directory
/// crash-durability guarantee. Filesystem and hardware guarantees still apply;
/// an interruption can leave a private orphan temporary file.
#[derive(Debug)]
pub struct CheckpointStore {
    dir: PathBuf,
}

impl CheckpointStore {
    /// Bind an existing directory, not an individual checkpoint filename.
    pub fn new(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        // Normalize trailing separators and `/.` before checking the leaf.
        let path = path.as_ref().components().collect::<PathBuf>();
        check_dir(&path)?;
        Ok(Self {
            dir: path.canonicalize()?,
        })
    }

    pub fn create<T: Serialize>(&self, value: &T) -> Result<(), StoreError> {
        let _lock = self.lock()?;
        let path = self.dir.join(CHECKPOINT);
        if regular_metadata(&path)?.is_some() {
            return Err(StoreError::AlreadyExists);
        }
        self.publish(&path, value, false)
    }

    pub fn read<T: DeserializeOwned>(&self) -> Result<T, StoreError> {
        let _lock = self.lock()?;
        read_checkpoint(&self.dir.join(CHECKPOINT))
    }

    /// Compare an expected revision/state and mutate it in `f`. The exclusive
    /// lock covers reading, checking, and publishing the new state. An error
    /// from `f` leaves the checkpoint unchanged.
    ///
    /// Keep `f` short and free of side effects: no host calls, and no re-entry
    /// into this store. Serialization and deserialization run under the lock
    /// too and must not call the host or the store.
    pub fn update<T: DeserializeOwned + Serialize, R>(
        &self,
        f: impl FnOnce(&mut T) -> Result<R, StoreError>,
    ) -> Result<R, StoreError> {
        let _lock = self.lock()?;
        let path = self.dir.join(CHECKPOINT);
        let mut value = read_checkpoint(&path)?;
        let result = f(&mut value)?;
        self.publish(&path, &value, true)?;
        Ok(result)
    }

    fn lock(&self) -> Result<File, StoreError> {
        check_dir(&self.dir)?;
        let path = self.dir.join(LOCK);
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        #[cfg(unix)]
        options.mode(0o600);

        let file = if regular_metadata(&path)?.is_some() {
            options.open(&path)?
        } else {
            match options.clone().create_new(true).open(&path) {
                Ok(file) => file,
                // A cooperating opener can win the first creation race.
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                    regular_metadata(&path)?.ok_or(err)?;
                    options.open(&path)?
                }
                Err(err) => return Err(err.into()),
            }
        };
        check_regular(&path, &file.metadata()?)?;
        file.lock()?;
        Ok(file)
    }

    fn publish<T: Serialize>(
        &self,
        path: &Path,
        value: &T,
        replace: bool,
    ) -> Result<(), StoreError> {
        let mut json = BoundedJson::default();
        let encoded = serde_json::to_writer(&mut json, value);
        if json.exceeded {
            return Err(StoreError::TooLarge);
        }
        encoded.map_err(|_| StoreError::Encode)?;

        let mut temp = NamedTempFile::new_in(&self.dir)?;
        temp.write_all(&json.bytes)?;
        temp.flush()?;
        temp.as_file().sync_all()?;
        #[cfg(unix)]
        let parent = File::open(&self.dir)?;
        #[cfg(all(test, unix))]
        tests::run_hook(tests::PublishPoint::BeforePublish, path)?;

        if replace {
            temp.persist(path).map_err(|err| err.error)?;
        } else {
            // A hard link publishes the complete inode in one no-clobber step.
            match fs::hard_link(temp.path(), path) {
                Ok(()) => drop(temp),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(StoreError::AlreadyExists);
                }
                Err(err) => return Err(err.into()),
            }
        }

        #[cfg(unix)]
        {
            let sync_parent = || {
                #[cfg(test)]
                tests::run_hook(tests::PublishPoint::SyncParent, path)?;
                parent.sync_all()
            };
            sync_parent().map_err(StoreError::DurabilityUncertain)?;
        }
        Ok(())
    }
}

fn check_dir(path: &Path) -> Result<(), StoreError> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || !private(&metadata) {
        return Err(StoreError::InvalidPath(path.into()));
    }
    Ok(())
}

fn private(metadata: &Metadata) -> bool {
    #[cfg(unix)]
    {
        metadata.permissions().mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

fn check_regular(path: &Path, metadata: &Metadata) -> Result<(), StoreError> {
    if !metadata.is_file() || !private(metadata) {
        return Err(StoreError::InvalidPath(path.into()));
    }
    Ok(())
}

fn regular_metadata(path: &Path) -> Result<Option<Metadata>, StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            check_regular(path, &metadata)?;
            Ok(Some(metadata))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn read_checkpoint<T: DeserializeOwned>(path: &Path) -> Result<T, StoreError> {
    regular_metadata(path)?.ok_or(StoreError::NotFound)?;
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    check_regular(path, &metadata)?;
    if metadata.len() > MAX_BYTES as u64 {
        return Err(StoreError::TooLarge);
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(StoreError::TooLarge);
    }
    serde_json::from_slice(&bytes).map_err(|_| StoreError::Decode)
}

#[derive(Default)]
struct BoundedJson {
    bytes: Vec<u8>,
    exceeded: bool,
}

impl Write for BoundedJson {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > MAX_BYTES - self.bytes.len() {
            self.exceeded = true;
            return Err(io::Error::other("checkpoint JSON byte limit"));
        }
        self.bytes.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{cell::Cell, process::Command};

    pub(super) enum PublishPoint {
        BeforePublish,
        SyncParent,
    }

    type Hook = fn(PublishPoint, &Path) -> io::Result<()>;

    thread_local! {
        static HOOK: Cell<Option<Hook>> = const { Cell::new(None) };
    }

    pub(super) fn run_hook(point: PublishPoint, path: &Path) -> io::Result<()> {
        HOOK.get().map_or(Ok(()), |hook| hook(point, path))
    }

    #[test]
    fn interrupted_writer_preserves_previous_checkpoint_and_releases_lock() {
        const CHILD_DIR: &str = "METATRON_STORE_INTERRUPT_TEST_DIR";
        const INTERRUPTED: i32 = 79;
        if let Some(dir) = std::env::var_os(CHILD_DIR) {
            HOOK.set(Some(|point, path| match point {
                PublishPoint::BeforePublish => {
                    let lock = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(path.with_file_name(LOCK))?;
                    assert!(matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)));
                    std::process::exit(INTERRUPTED)
                }
                PublishPoint::SyncParent => Ok(()),
            }));
            let store = CheckpointStore::new(dir).unwrap();
            store
                .update(|value: &mut u64| {
                    *value = 43;
                    Ok(())
                })
                .unwrap();
            panic!("writer did not exit before publishing");
        }

        let dir = private_tempdir();
        let store = CheckpointStore::new(dir.path()).unwrap();
        store.create(&42_u64).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "store::tests::interrupted_writer_preserves_previous_checkpoint_and_releases_lock",
            ])
            .env(CHILD_DIR, dir.path())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(INTERRUPTED));

        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.path().join(LOCK))
            .unwrap();
        lock.try_lock().unwrap();
        drop(lock);
        assert_eq!(store.read::<u64>().unwrap(), 42);
        assert!(
            fs::read_dir(dir.path())
                .unwrap()
                .map(|entry| entry.unwrap())
                .filter(|entry| entry.file_name() != LOCK && entry.file_name() != CHECKPOINT)
                .any(|entry| fs::read(entry.path()).unwrap() == b"43")
        );
    }

    #[test]
    fn failed_parent_sync_reports_uncertainty_after_publishing() {
        let dir = private_tempdir();
        let store = CheckpointStore::new(dir.path()).unwrap();
        store.create(&42_u64).unwrap();

        HOOK.set(Some(|point, path| {
            if let PublishPoint::SyncParent = point {
                assert_eq!(fs::read(path).unwrap(), b"43");
                return Err(io::Error::from(io::ErrorKind::Unsupported));
            }
            Ok(())
        }));
        let result = store.update(|value: &mut u64| {
            *value = 43;
            Ok(())
        });
        HOOK.set(None);

        assert!(matches!(
            result,
            Err(StoreError::DurabilityUncertain(err))
                if err.kind() == io::ErrorKind::Unsupported
        ));
        assert_eq!(store.read::<u64>().unwrap(), 43);
    }

    fn private_tempdir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }
}
