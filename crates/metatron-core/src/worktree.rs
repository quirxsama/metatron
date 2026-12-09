//! Planning-time filesystem and structural scope inspection.
//!
//! Everything here detects and reports. Nothing here enforces: a clean report
//! does not confine a worker, and an out-of-scope report does not undo a write.
//! Confinement is a runtime/host property (permissions, an OS sandbox, a
//! separate checkout); see the threat model. The runtime must treat an
//! inspection error or [`ScopeObservation::Unknown`] as unknown state and block
//! progress rather than as clean.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::plan::{ScopeError, validate_scope};

/// Maximum number of declared scopes one inspection call will examine.
pub const MAX_INSPECTED_SCOPES: usize = 512;
/// Maximum number of paths returned by [`diff_against_scopes`].
pub const MAX_REPORTED_DIFF_PATHS: usize = 64;
/// Defensive bound on a joined `run root + scope` path, in encoded bytes.
pub const MAX_JOINED_PATH_BYTES: usize = 8192;

/// What one declared scope resolves to on the real filesystem.
///
/// The caller applies policy: a planning-role `.md` write must be
/// [`Self::RegularFile`], while an ordinary scope may legitimately be a
/// [`Self::Directory`]. [`Self::Special`] exists so a FIFO, socket or device is
/// never mistaken for the exact regular file a planning write must target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopeObservation {
    /// An existing regular file.
    RegularFile,
    /// A link whose canonical target is outside the canonical run root.
    SymlinkEscape { resolved: String },
    /// The declared path resolves through a link whose canonical target stays
    /// inside the run root. Still reported because the declared path is an
    /// alias of another location.
    Symlink { resolved: String },
    /// The declared path does not exist. Absence is not the same as safe.
    Missing,
    /// The declared path exists and is a directory. The whole-root read
    /// sentinel `.` also reports this, because the root is a directory.
    Directory,
    /// An existing entry that is neither a regular file, a directory nor a
    /// link: `fifo`, `socket`, `block_device`, `char_device` or `other`.
    Special { kind: &'static str },
    /// Another declared scope differs from this one only by ASCII case. The
    /// check is textual, so it is independent of the local filesystem's
    /// sensitivity; scope text is ASCII-only, so Unicode normalization cannot
    /// make two accepted scopes collide without also colliding here. The nested
    /// observation is what this alias resolves to on disk on its own.
    AmbiguousCase {
        other: String,
        observed: Box<ScopeObservation>,
    },
    /// The entry changed between the first metadata read and the canonical
    /// resolution. No classification is trustworthy; treat this as unknown.
    Unknown,
}

/// A scope inspection that could not produce one observation per scope.
///
/// Every variant means "unknown", never "clean".
#[derive(Debug)]
pub enum InspectionError {
    /// More scopes were supplied than [`MAX_INSPECTED_SCOPES`].
    TooManyScopes { count: usize },
    /// The declared scope is not a literal repository-relative path.
    InvalidScope { scope: String, error: ScopeError },
    /// The joined path would exceed [`MAX_JOINED_PATH_BYTES`].
    PathTooLong { scope: String },
    /// The run root could not be canonicalized.
    Root(io::Error),
    /// The canonical run root is not a directory.
    RootNotDirectory,
    /// The filesystem answered with an error other than "not found".
    Io { scope: String, error: io::Error },
}

impl fmt::Display for InspectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyScopes { count } => {
                write!(f, "{count} scopes exceed {MAX_INSPECTED_SCOPES}")
            }
            Self::InvalidScope { scope, error } => write!(f, "invalid scope {scope:?}: {error}"),
            Self::PathTooLong { scope } => write!(f, "scope {scope:?} exceeds the path bound"),
            Self::Root(error) => write!(f, "run root cannot be canonicalized: {error}"),
            Self::RootNotDirectory => f.write_str("run root is not a directory"),
            Self::Io { scope, error } => write!(f, "scope {scope:?}: {error}"),
        }
    }
}

impl std::error::Error for InspectionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Root(error) | Self::Io { error, .. } => Some(error),
            Self::InvalidScope { error, .. } => Some(error),
            Self::TooManyScopes { .. } | Self::PathTooLong { .. } | Self::RootNotDirectory => None,
        }
    }
}

/// Inspects declared scopes beneath `run_root` and reports one outcome each.
///
/// The root is canonicalized once and every existing declared path is resolved
/// with [`fs::canonicalize`] only to decide in-root versus escape; the canonical
/// result is reported, never read. The target must stay strictly beneath the
/// canonical root, so a link back to the root itself is also an escape. When the
/// leaf is absent, the nearest existing ancestor is resolved instead, and a link
/// anywhere in the declared path is reported, so an absent leaf beneath a
/// symlinked parent is not called missing.
///
/// `.` is accepted as the whole-repository read sentinel and reports
/// [`ScopeObservation::Directory`]; every other scope must pass
/// [`validate_scope`]. Case aliasing is decided from the declared text before
/// the filesystem is consulted, so it is reported even when neither path
/// exists, together with the alias's own filesystem observation.
///
/// The scope count and path lengths are bounded. An invalid scope or an
/// unreadable entry is an error, not a clean result. A link whose target cannot
/// be resolved is an error: its target cannot be classified. The entry is
/// re-read after resolution; a mismatch is [`ScopeObservation::Unknown`], never
/// [`ScopeObservation::RegularFile`].
pub fn inspect_scopes(
    run_root: &Path,
    scopes: &[String],
) -> Result<Vec<ScopeObservation>, InspectionError> {
    if scopes.len() > MAX_INSPECTED_SCOPES {
        return Err(InspectionError::TooManyScopes {
            count: scopes.len(),
        });
    }
    for scope in scopes {
        if scope != "." {
            validate_scope(scope).map_err(|error| InspectionError::InvalidScope {
                scope: scope.clone(),
                error,
            })?;
        }
        if run_root.as_os_str().len() + scope.len() > MAX_JOINED_PATH_BYTES {
            return Err(InspectionError::PathTooLong {
                scope: scope.clone(),
            });
        }
    }

    let root = fs::canonicalize(run_root).map_err(InspectionError::Root)?;
    if !fs::metadata(&root).map_err(InspectionError::Root)?.is_dir() {
        return Err(InspectionError::RootNotDirectory);
    }

    let aliases = case_aliases(scopes);
    let mut observations = Vec::with_capacity(scopes.len());
    for (index, scope) in scopes.iter().enumerate() {
        if scope == "." {
            observations.push(ScopeObservation::Directory);
            continue;
        }
        if let Some(other) = aliases[index].clone() {
            observations.push(ScopeObservation::AmbiguousCase {
                other,
                observed: Box::new(inspect_one(&root, scope)?),
            });
            continue;
        }
        observations.push(inspect_one(&root, scope)?);
    }
    Ok(observations)
}

fn inspect_one(root: &Path, scope: &str) -> Result<ScopeObservation, InspectionError> {
    let candidate = root.join(scope);
    let io_error = |error| InspectionError::Io {
        scope: scope.into(),
        error,
    };
    let metadata = match fs::symlink_metadata(&candidate) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(io_error(error)),
    };
    // An absent leaf still resolves through its parents' links, so anchor on the
    // nearest existing ancestor rather than on the leaf.
    let anchor = match &metadata {
        Some(_) => candidate.clone(),
        None => match nearest_existing(root, &candidate) {
            Some(anchor) => anchor,
            None => return Ok(ScopeObservation::Missing),
        },
    };
    let suffix = candidate.strip_prefix(&anchor).unwrap_or(Path::new(""));
    let mut resolved = fs::canonicalize(&anchor).map_err(io_error)?;
    if !suffix.as_os_str().is_empty() {
        resolved.push(suffix);
    }
    if !inside(root, &resolved) {
        return Ok(ScopeObservation::SymlinkEscape {
            resolved: resolved.to_string_lossy().into_owned(),
        });
    }
    if path_has_link(root, &candidate) {
        return Ok(ScopeObservation::Symlink {
            resolved: resolved.to_string_lossy().into_owned(),
        });
    }
    // Resolution looked at the entry again. A swap between the two lookups must
    // not be reported as a regular file.
    match fs::symlink_metadata(&candidate) {
        Ok(second) => match &metadata {
            Some(first) if same_entry(first, &second) => {}
            Some(_) => return Ok(ScopeObservation::Unknown),
            // The leaf appeared after the first read.
            None => return Ok(ScopeObservation::Unknown),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if metadata.is_some() {
                return Ok(ScopeObservation::Unknown);
            }
        }
        Err(error) => return Err(io_error(error)),
    }
    let Some(metadata) = metadata else {
        return Ok(ScopeObservation::Missing);
    };
    let file_type = metadata.file_type();
    Ok(if file_type.is_file() {
        ScopeObservation::RegularFile
    } else if file_type.is_dir() {
        ScopeObservation::Directory
    } else {
        ScopeObservation::Special {
            kind: special_kind(file_type),
        }
    })
}

fn nearest_existing(root: &Path, candidate: &Path) -> Option<PathBuf> {
    candidate
        .ancestors()
        .skip(1)
        .take_while(|path| path.starts_with(root))
        .find(|path| fs::symlink_metadata(path).is_ok())
        .map(Path::to_path_buf)
}

/// A link anywhere between the root and the leaf makes the declaration an alias.
fn path_has_link(root: &Path, candidate: &Path) -> bool {
    let Ok(relative) = candidate.strip_prefix(root) else {
        return true;
    };
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        if fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

fn inside(root: &Path, resolved: &Path) -> bool {
    resolved
        .strip_prefix(root)
        .is_ok_and(|rest| !rest.as_os_str().is_empty())
}

fn same_entry(first: &fs::Metadata, second: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        first.dev() == second.dev()
            && first.ino() == second.ino()
            && first.file_type() == second.file_type()
    }
    #[cfg(not(unix))]
    {
        first.file_type() == second.file_type() && first.len() == second.len()
    }
}

#[cfg(unix)]
fn special_kind(file_type: fs::FileType) -> &'static str {
    use std::os::unix::fs::FileTypeExt;
    if file_type.is_fifo() {
        "fifo"
    } else if file_type.is_socket() {
        "socket"
    } else if file_type.is_block_device() {
        "block_device"
    } else if file_type.is_char_device() {
        "char_device"
    } else {
        "other"
    }
}

#[cfg(not(unix))]
fn special_kind(_file_type: fs::FileType) -> &'static str {
    "other"
}

fn case_aliases(scopes: &[String]) -> Vec<Option<String>> {
    let mut aliases = vec![None; scopes.len()];
    for (index, scope) in scopes.iter().enumerate() {
        // Lowest matching index wins, so the report is deterministic.
        for (other_index, other) in scopes.iter().enumerate() {
            if index != other_index && scope != other && scope.eq_ignore_ascii_case(other) {
                aliases[index] = Some(other.clone());
                break;
            }
        }
    }
    aliases
}

/// Result of comparing declared writes with observed changed paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopeDiff {
    /// Every observed path is beneath a declared write scope with exact case.
    InScope,
    /// Observed paths outside every declared scope. `paths` retains the smallest
    /// [`MAX_REPORTED_DIFF_PATHS`] distinct paths; `total` counts distinct
    /// out-of-scope paths, so `total > paths.len()` means the list was
    /// truncated. Once the list is full, repeats of a dropped path may be
    /// counted again; the result is then already known to be truncated.
    OutOfScope { paths: Vec<String>, total: usize },
    /// At least one observed path matched a declared scope only when case was
    /// ignored, or the declared set itself aliases by ASCII case. This is not an
    /// approval: the caller must resolve the alias or refuse. Ambiguity takes
    /// precedence over plain out-of-scope paths.
    AmbiguousCase { paths: Vec<String>, total: usize },
}

/// Compares declared write scopes with observed repository-relative changes.
///
/// The caller supplies observed paths from the runtime's own structural Git
/// inspection; this function never invokes Git. A rename must be expanded by
/// the caller into its delete and add halves (see [`expand_rename`]) so both
/// paths are checked. An empty observation is [`ScopeDiff::InScope`].
///
/// A path is in scope only when it equals a declared scope or lies beneath it
/// with **exact** `/`-separated components; `"."` covers everything. A path
/// that matches only when case is ignored is [`ScopeDiff::AmbiguousCase`], not
/// in scope, because a case-insensitive filesystem could alias a different
/// file. Absolute paths and empty, `.` or `..` components never match.
///
/// Memory is bounded: only the smallest [`MAX_REPORTED_DIFF_PATHS`] distinct
/// paths are retained, and `total` reports how many distinct paths were seen so
/// a truncated list is detectable.
pub fn diff_against_scopes(declared: &[String], observed: &[String]) -> ScopeDiff {
    let mut ambiguous = BoundedPaths::new();
    for (index, alias) in case_aliases(declared).iter().enumerate() {
        if alias.is_some() {
            ambiguous.insert(&declared[index]);
        }
    }
    let mut outside = BoundedPaths::new();
    for path in observed {
        match relation(declared, path) {
            Relation::InScope => {}
            Relation::Ambiguous => ambiguous.insert(path),
            Relation::Outside => outside.insert(path),
        }
    }
    if ambiguous.total > 0 {
        let (paths, total) = ambiguous.into_parts();
        ScopeDiff::AmbiguousCase { paths, total }
    } else if outside.total > 0 {
        let (paths, total) = outside.into_parts();
        ScopeDiff::OutOfScope { paths, total }
    } else {
        ScopeDiff::InScope
    }
}

/// Expands a rename into the delete and add paths a structural diff must check.
pub fn expand_rename(from: &str, to: &str) -> [String; 2] {
    [from.into(), to.into()]
}

enum Relation {
    InScope,
    Ambiguous,
    Outside,
}

fn relation(declared: &[String], path: &str) -> Relation {
    // Try textual matching before any shape rule: a declared scope covers a
    // legal path even when the plan-scope grammar would refuse its characters,
    // so `docs` covers `docs/Türkçe.md`.
    let exact = declared.iter().any(|scope| covers(scope, path, false));
    let folded = declared.iter().any(|scope| covers(scope, path, true));
    // The evidence grammar is the only shape rule applied, and it rejects
    // merely the forms that can never name an entry below the root. Discarding
    // a match it rejects stops a `.` scope from covering `../x` or `/abs`.
    if !evidence_path(path) {
        return Relation::Outside;
    }
    if exact {
        Relation::InScope
    } else if folded {
        Relation::Ambiguous
    } else {
        Relation::Outside
    }
}

fn covers(scope: &str, path: &str, ignore_case: bool) -> bool {
    if scope == "." {
        return true;
    }
    let mut scope = scope.split('/');
    let mut path = path.split('/');
    loop {
        match (scope.next(), path.next()) {
            (Some(expected), Some(actual)) => {
                let equal = if ignore_case {
                    expected.eq_ignore_ascii_case(actual)
                } else {
                    expected == actual
                };
                if !equal {
                    return false;
                }
            }
            (Some(_), None) => return false,
            (None, _) => return true,
        }
    }
}

/// Whether `path` can be a repository-relative path observed on disk.
///
/// This is the evidence grammar, deliberately weaker than [`validate_scope`],
/// which is the declared-plan grammar. It accepts every legal Linux filename:
/// non-ASCII text, glob metacharacters (`*`, `?`, `[`, `]`), `~`, `:`, `"`,
/// `\`, spaces, reserved device names and trailing dots. Those are ordinary
/// path characters here; nothing is interpreted as a pattern or reserved name.
///
/// It rejects only forms that can never name an entry below the root: empty
/// input, input longer than [`MAX_JOINED_PATH_BYTES`], an absolute path, a
/// Windows drive letter, NUL or any other control character, a `.`, `..` or
/// empty component, and a trailing separator.
pub(crate) fn evidence_path(path: &str) -> bool {
    if path.is_empty() || path.len() > MAX_JOINED_PATH_BYTES {
        return false;
    }
    let bytes = path.as_bytes();
    if bytes[0] == b'/' {
        return false;
    }
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    if path.ends_with('/') {
        return false;
    }
    if path.chars().any(char::is_control) {
        return false;
    }
    path.split('/')
        .all(|component| !component.is_empty() && component != "." && component != "..")
}

struct BoundedPaths {
    paths: BTreeSet<String>,
    total: usize,
}

impl BoundedPaths {
    fn new() -> Self {
        Self {
            paths: BTreeSet::new(),
            total: 0,
        }
    }

    fn insert(&mut self, path: &str) {
        // Repeats of a retained path are the same observation for the caller.
        if self.paths.contains(path) {
            return;
        }
        self.total += 1;
        if self.paths.len() == MAX_REPORTED_DIFF_PATHS {
            let Some(largest) = self.paths.last().cloned() else {
                return;
            };
            if path >= largest.as_str() {
                return;
            }
            self.paths.remove(&largest);
        }
        self.paths.insert(path.to_owned());
    }

    fn into_parts(self) -> (Vec<String>, usize) {
        (self.paths.into_iter().collect(), self.total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_is_component_wise_and_root_aware() {
        assert!(covers("src", "src", false));
        assert!(covers("src", "src/one.rs", false));
        assert!(!covers("src", "SRC/One.rs", false));
        assert!(covers("src", "SRC/One.rs", true));
        assert!(covers(".", "anything", false));
        assert!(!covers("src", "srcfoo", false));
        assert!(!covers("src/one.rs", "src", false));
        assert!(covers("src/one", "src/one/two", false));
        assert!(!covers("src/one/two", "src/one", false));
    }

    #[test]
    fn evidence_paths_admit_every_legal_relative_name() {
        for path in [
            "",
            "/abs",
            "C:/abs",
            "c:relative",
            "a//b",
            "./a",
            "a/../b",
            "a/",
            "a\u{0}b",
            "a\u{7}b",
            "a\u{7f}b",
            "a:b",
        ] {
            assert!(!evidence_path(path), "{path:?}");
        }
        for path in [
            "src",
            "src/one.rs",
            ".gitignore",
            "docs/Türkçe.md",
            "docs/*.md",
            "docs/file?.md",
            "docs/[a].md",
            "~",
            "con",
            "aux.txt",
            "with space/name .",
            "trailing.dot",
            "ab:c",
            "quote\"and\\backslash",
        ] {
            assert!(evidence_path(path), "{path:?}");
        }
        assert!(!evidence_path(&format!(
            "a/{}",
            "x".repeat(MAX_JOINED_PATH_BYTES)
        )));
    }

    #[test]
    fn same_entry_distinguishes_two_different_files() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        fs::write(&first, b"one").unwrap();
        fs::write(&second, b"a different length").unwrap();
        let first = fs::symlink_metadata(&first).unwrap();
        let again = fs::symlink_metadata(directory.path().join("first")).unwrap();
        let second = fs::symlink_metadata(&second).unwrap();
        assert!(same_entry(&first, &again));
        assert!(!same_entry(&first, &second));
    }

    #[test]
    fn bounded_paths_keep_the_smallest_prefix_and_count_observations() {
        let mut bounded = BoundedPaths::new();
        for index in 0..(MAX_REPORTED_DIFF_PATHS + 10) {
            bounded.insert(&format!("p/{index:03}"));
        }
        let (paths, total) = bounded.into_parts();
        assert_eq!(total, MAX_REPORTED_DIFF_PATHS + 10);
        assert_eq!(paths.len(), MAX_REPORTED_DIFF_PATHS);
        assert_eq!(paths[0], "p/000");
        assert_eq!(
            paths[MAX_REPORTED_DIFF_PATHS - 1],
            format!("p/{:03}", MAX_REPORTED_DIFF_PATHS - 1)
        );
    }
}
