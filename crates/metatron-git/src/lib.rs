//! Read-only observations for a trusted local checkout on Linux. An owner
//! provisions the linked worktree and supplies its expected baseline and host
//! location. The caller serializes access, enforces one attempt per checkout,
//! and establishes quiescence before candidate inspection. This is not
//! confinement or an atomic filesystem snapshot.
//!
//! Uses `/usr/bin/git` with optional locks and lazy fetching disabled. The
//! supported profile is an ordinary linked checkout with absolute Git
//! pointers, no submodule index entries and a restricted local configuration.
//! Cleanliness is Git-visible, not an inventory of empty directories or a
//! check against deliberate manipulation of Git metadata or stat caches.

#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]

mod git;

use std::{
    ffi::OsStr,
    fmt, fs,
    io::Read,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

use metatron_core::{
    lifecycle::{ArtifactFingerprint, ObjectFormat},
    plan::validate_scope,
    worktree::{
        MAX_INSPECTED_SCOPES, MAX_JOINED_PATH_BYTES, ScopeDiff, ScopeObservation,
        diff_against_scopes, inspect_scopes,
    },
};
use sha2::{Digest, Sha256};

use git::{git, line, records, text};

#[derive(Debug)]
pub enum Error {
    /// Complete Git-visible dirty path list; not a core settlement event.
    Dirty(Vec<String>),
    /// Identity or evidence could not be authenticated completely.
    Unknown(&'static str),
    /// The authenticated candidate touched paths outside declared writes.
    OutOfScope(ScopeDiff),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dirty(paths) => write!(f, "worktree is dirty ({} paths)", paths.len()),
            Self::Unknown(reason) => write!(f, "unknown worktree state: {reason}"),
            Self::OutOfScope(_) => f.write_str("candidate is outside the declared writes"),
        }
    }
}

impl std::error::Error for Error {}

use Error::Unknown;

#[derive(Debug, PartialEq, Eq)]
struct Directory {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl Directory {
    fn read(path: &Path) -> Result<Self, Error> {
        if path.as_os_str().len() > MAX_JOINED_PATH_BYTES
            || !path.is_absolute()
            || fs::canonicalize(path)
                .map_err(|_| Unknown("cannot resolve directory"))?
                .as_os_str()
                != path.as_os_str()
        {
            return Err(Unknown("expected an exact canonical directory"));
        }
        let meta = fs::symlink_metadata(path).map_err(|_| Unknown("cannot stat directory"))?;
        if !meta.is_dir() {
            return Err(Unknown("expected a directory"));
        }
        Ok(Self {
            path: path.into(),
            device: meta.dev(),
            inode: meta.ino(),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Identity {
    root: Directory,
    common: Directory,
    admin: Directory,
    format: ObjectFormat,
}

impl Identity {
    fn read(root: &Path) -> Result<Self, Error> {
        let root = Directory::read(root)?;
        let output = git(
            &root.path,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--git-common-dir",
                "--absolute-git-dir",
                "--show-object-format",
                "--is-inside-work-tree",
                "--is-bare-repository",
            ],
        )?;
        let Some(output) = output.strip_suffix(b"\n") else {
            return Err(Unknown("incomplete checkout identity"));
        };
        let fields: Vec<_> = output.split(|b| *b == b'\n').collect();
        let [top, common, admin, format, b"true", b"false"] = fields.as_slice() else {
            return Err(Unknown("unsupported checkout identity"));
        };
        if *top != root.path.as_os_str().as_bytes() {
            return Err(Unknown("not the checkout top-level"));
        }
        let path = |bytes| Path::new(OsStr::from_bytes(bytes));
        Ok(Self {
            root,
            common: Directory::read(path(common))?,
            admin: Directory::read(path(admin))?,
            format: match *format {
                b"sha1" => ObjectFormat::Sha1,
                b"sha256" => ObjectFormat::Sha256,
                _ => return Err(Unknown("unsupported object format")),
            },
        })
    }
}

/// The two checkouts and immutable baseline bound at admission.
#[derive(Debug)]
pub struct Worktree {
    source: Identity,
    assigned: Identity,
    baseline: ArtifactFingerprint,
    comparison_base: ArtifactFingerprint,
}

impl Worktree {
    /// Requires canonical roots and an owner-provisioned, clean, detached
    /// linked worktree at the full expected baseline commit.
    pub fn bind(source: &Path, assigned: &Path, baseline: &str) -> Result<Self, Error> {
        let tree = Self::identity(source, assigned, baseline)?;
        tree.observe(&tree.assigned.root.path, &tree.baseline, || Ok(()))?;
        Ok(tree)
    }

    /// Recheck the linked checkout for recovery, even if a worker has edited
    /// files or moved its detached HEAD. The caller must match the binding ID
    /// against the checkpoint. This establishes neither readiness nor a clean diff.
    pub fn reopen(
        source: &Path,
        assigned: &Path,
        baseline: &str,
    ) -> Result<(Self, ArtifactFingerprint), Error> {
        let tree = Self::identity(source, assigned, baseline)?;
        let actual = git(assigned, &["rev-parse", "--verify", "HEAD"])?;
        let head = oid(line(&actual)?, tree.object_format())?;
        tree.revalidate(assigned, &head)?;
        Ok((tree, head))
    }

    fn identity(source: &Path, assigned: &Path, baseline: &str) -> Result<Self, Error> {
        let source = Identity::read(source)?;
        let assigned = Identity::read(assigned)?;
        let baseline = oid(baseline, assigned.format)?;
        Ok(Self {
            source,
            assigned,
            comparison_base: baseline.clone(),
            baseline,
        })
    }

    pub fn object_format(&self) -> ObjectFormat {
        self.assigned.format
    }

    pub fn baseline(&self) -> &ArtifactFingerprint {
        &self.baseline
    }

    /// Select a serial chain from replay, without changing the original binding
    /// or touching HEAD. Divergent histories require independent integration.
    pub fn with_verified_chain<'a>(
        mut self,
        commits: impl IntoIterator<Item = &'a ArtifactFingerprint>,
    ) -> Result<Self, Error> {
        for commit in commits {
            self.require_descendant(commit)?;
            self.comparison_base = commit.clone();
        }
        Ok(self)
    }

    pub fn comparison_base(&self) -> &ArtifactFingerprint {
        &self.comparison_base
    }

    /// Normal-mode handoff requires ancestry in addition to a scoped diff.
    /// Plain inspection also supports comparisons in the reverse direction.
    pub fn require_descendant(&self, commit: &ArtifactFingerprint) -> Result<(), Error> {
        if commit != &self.comparison_base {
            let root = &self.assigned.root.path;
            let commit = oid(commit.as_str(), self.object_format())?;
            if git(root, &["cat-file", "-t", commit.as_str()])? != b"commit\n" {
                return Err(Unknown("expected a commit in the verified chain"));
            }
            git(
                root,
                &[
                    "merge-base",
                    "--is-ancestor",
                    self.comparison_base.as_str(),
                    commit.as_str(),
                ],
            )?;
        }
        Ok(())
    }

    /// Returns a lowercase SHA-256 ID for the recorded local Git binding.
    /// This uses the identity captured at bind time and does not revalidate it.
    pub fn binding_id(&self) -> String {
        let mut hash = Sha256::new();
        let mut frame = |bytes: &[u8]| {
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        };
        frame(b"metatron-git/worktree-binding/v1");
        for directory in self.directories() {
            frame(directory.path.as_os_str().as_bytes());
            frame(&directory.device.to_be_bytes());
            frame(&directory.inode.to_be_bytes());
        }
        frame(match self.object_format() {
            ObjectFormat::Sha1 => b"sha1",
            ObjectFormat::Sha256 => b"sha256",
        });
        frame(self.baseline.as_str().as_bytes());
        let mut id = String::with_capacity(64);
        let hex = b"0123456789abcdef";
        for byte in hash.finalize() {
            id.push(char::from(hex[usize::from(byte >> 4)]));
            id.push(char::from(hex[usize::from(byte & 0xf)]));
        }
        id
    }

    /// Returns whether `canonical_path` is a bound checkout or Git directory,
    /// or lies beneath one. The caller must supply a canonical absolute path;
    /// this component-wise comparison does not consult the filesystem.
    pub fn contains_managed_path(&self, canonical_path: &Path) -> bool {
        self.directories()
            .into_iter()
            .any(|directory| canonical_path.starts_with(&directory.path))
    }

    fn directories(&self) -> [&Directory; 6] {
        [
            &self.source.root,
            &self.source.common,
            &self.source.admin,
            &self.assigned.root,
            &self.assigned.common,
            &self.assigned.admin,
        ]
    }

    /// Rechecks readiness for submission, including the runtime-observed
    /// effective host root and the caller's validated plan scopes.
    pub fn check_ready(
        &self,
        host_root: &Path,
        reads: &[String],
        writes: &[String],
        planning: bool,
    ) -> Result<(), Error> {
        self.observe(host_root, &self.comparison_base, || {
            self.scopes(reads, writes, planning)
        })
    }

    /// After the caller authenticates terminal quiescence, inspects the full
    /// candidate commit at the current detached HEAD. Success requires a clean
    /// checkout and an in-scope delta. Planning writes match exact Markdown
    /// paths, never their descendants. This does not verify an integration.
    pub fn inspect_candidate(
        &self,
        host_root: &Path,
        candidate: &str,
        reads: &[String],
        writes: &[String],
        planning: bool,
    ) -> Result<Vec<Change>, Error> {
        let candidate = oid(candidate, self.object_format())?;
        self.observe(host_root, &candidate, || {
            self.scopes(reads, writes, planning)?;
            let changes = self.changes(&self.comparison_base, &candidate)?;
            check_delta(&changes, writes, planning)?;
            Ok(changes)
        })
    }

    /// Compare a clean detached merge to the exact union of its parents'
    /// file deltas. No merge is performed and no verification is granted.
    pub fn inspect_join(
        &self,
        head: &ArtifactFingerprint,
        parents: &[ArtifactFingerprint],
        mut expected: Vec<Change>,
    ) -> Result<Vec<Change>, Error> {
        let root = &self.assigned.root.path;
        self.observe(root, head, || {
            let raw = git(root, &["cat-file", "commit", head.as_str()])?;
            let mut actual = raw
                .split(|b| *b == b'\n')
                .take_while(|line| !line.is_empty())
                .filter_map(|line| line.strip_prefix(b"parent "))
                .map(|id| oid(text(id)?, self.object_format()))
                .collect::<Result<Vec<_>, Error>>()?;
            actual.sort();
            if actual.len() < 2 || actual.windows(2).any(|p| p[0] == p[1]) || actual != parents {
                return Err(Unknown("expected the sorted verified parents"));
            }
            expected.sort_unstable_by(|a, b| a.path.cmp(&b.path));
            if self.changes(&self.baseline, head)? != expected {
                return Err(Unknown("unexpected joined delta"));
            }
            Ok(expected)
        })
    }

    /// Recheck each inherited step against its own writes before exporting
    /// the cumulative baseline delta. Inputs must be quiescent.
    pub fn delivery_delta<'a>(
        &self,
        steps: impl IntoIterator<Item = (&'a ArtifactFingerprint, &'a [String], bool)>,
    ) -> Result<Vec<Change>, Error> {
        self.observe(&self.assigned.root.path, &self.comparison_base, || {
            let mut base = &self.baseline;
            for (tip, writes, planning) in steps {
                check_delta(&self.changes(base, tip)?, writes, planning)?;
                base = tip;
            }
            if base != &self.comparison_base {
                return Err(Unknown("unmatched delivery tip"));
            }
            self.changes(&self.baseline, base)
        })
    }

    fn changes(
        &self,
        base: &ArtifactFingerprint,
        candidate: &ArtifactFingerprint,
    ) -> Result<Vec<Change>, Error> {
        let output = git(
            &self.assigned.root.path,
            &[
                "diff-tree",
                "--raw",
                "-z",
                "-r",
                "-t",
                "--no-renames",
                "--no-abbrev",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=none",
                "--no-commit-id",
                base.as_str(),
                candidate.as_str(),
                "--",
            ],
        )?;
        delta(&output, self.object_format())
    }

    fn observe<T>(
        &self,
        host_root: &Path,
        head: &ArtifactFingerprint,
        inspect: impl FnOnce() -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.revalidate(host_root, head)?;
        let observation = self.clean().and_then(|()| inspect());
        self.revalidate(host_root, head)?;
        observation
    }

    fn revalidate(&self, host_root: &Path, head: &ArtifactFingerprint) -> Result<(), Error> {
        let assigned = &self.assigned;
        let root = &assigned.root.path;
        let source = &self.source.root.path;
        if self.source.root == assigned.root
            || self.source.admin == assigned.admin
            || self.source.common != assigned.common
            || self.source.format != assigned.format
            || assigned.admin.path.parent()
                != Some(assigned.common.path.join("worktrees").as_path())
            || Directory::read(host_root)? != assigned.root
            || Identity::read(root)? != *assigned
            || Identity::read(source)? != self.source
        {
            return Err(Unknown("checkout identity mismatch"));
        }
        let marker = root.join(".git");
        check_pointer(&marker, b"gitdir: ", &assigned.admin.path)?;
        check_pointer(&assigned.admin.path.join("gitdir"), b"", &marker)?;
        git::check_config(root)?;
        let listed = git(source, &["worktree", "list", "--porcelain", "-z"])?;
        check_registration(&listed, root, head)?;
        let actual = git(root, &["rev-parse", "--verify", "HEAD"])?;
        if line(&actual)? != head.as_str()
            || git(root, &["cat-file", "-t", self.baseline.as_str()])? != b"commit\n"
            || (head != &self.baseline
                && git(root, &["cat-file", "-t", head.as_str()])? != b"commit\n")
        {
            return Err(Unknown("HEAD or commit identity mismatch"));
        }
        Ok(())
    }

    fn clean(&self) -> Result<(), Error> {
        let root = &self.assigned.root.path;
        let index = git(root, &["ls-files", "-v", "--stage", "-z", "--"])?;
        let index = index_paths(&index, self.object_format())?;
        let status = git(
            root,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--no-renames",
                "--untracked-files=all",
                "--ignored=traditional",
                "--ignore-submodules=none",
            ],
        )?;
        let mut dirty = status_paths(&status)?;
        no_aliases(index.into_iter().chain(dirty.iter().copied()))?;
        dirty.sort_unstable();
        dirty.dedup();
        if !dirty.is_empty() {
            return Err(Error::Dirty(dirty.into_iter().map(str::to_owned).collect()));
        }
        Ok(())
    }

    fn scopes(&self, reads: &[String], writes: &[String], planning: bool) -> Result<(), Error> {
        if reads.len().saturating_add(writes.len()) > MAX_INSPECTED_SCOPES {
            return Err(Unknown("too many declared scopes"));
        }
        no_aliases(reads.iter().chain(writes).map(String::as_str))?;
        let root = &self.assigned.root.path;
        for (scope, write) in reads
            .iter()
            .map(|p| (p, false))
            .chain(writes.iter().map(|p| (p, true)))
        {
            if !write && scope == "." {
                continue;
            }
            validate_scope(scope).map_err(|_| Unknown("invalid literal scope"))?;
            if scope
                .split('/')
                .any(|part| part.eq_ignore_ascii_case(".git"))
            {
                return Err(Unknown("Git metadata is not a project scope"));
            }
            let [observation] = inspect_scopes(root, std::slice::from_ref(scope))
                .map_err(|_| Unknown("scope filesystem inspection failed"))?
                .try_into()
                .map_err(|_| Unknown("incomplete scope observation"))?;
            if !matches!(
                observation,
                ScopeObservation::RegularFile
                    | ScopeObservation::Directory
                    | ScopeObservation::Missing
            ) {
                return Err(Unknown("ambiguous or unsupported scope path"));
            }
            exact_components(root, scope, write && planning)?;
            if write
                && planning
                && (!scope.ends_with(".md") || observation == ScopeObservation::Directory)
            {
                return Err(Unknown("planning writes require exact Markdown files"));
            }
        }
        Ok(())
    }
}

fn check_pointer(file: &Path, prefix: &[u8], target: &Path) -> Result<(), Error> {
    let invalid = Unknown("invalid linked-worktree pointer");
    if !fs::symlink_metadata(file).is_ok_and(|meta| meta.is_file()) {
        return Err(invalid);
    }
    let mut bytes = Vec::new();
    fs::File::open(file)
        .map_err(|_| Unknown("cannot open linked-worktree pointer"))?
        .take((MAX_JOINED_PATH_BYTES + 10) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| Unknown("cannot read linked-worktree pointer"))?;
    if bytes
        .strip_prefix(prefix)
        .and_then(|bytes| bytes.strip_suffix(b"\n"))
        != Some(target.as_os_str().as_bytes())
    {
        return Err(invalid);
    }
    Ok(())
}

fn exact_components(root: &Path, scope: &str, existing_parent: bool) -> Result<(), Error> {
    let mut current = root.to_path_buf();
    let mut components = scope.split('/').peekable();
    while let Some(component) = components.next() {
        let entries = fs::read_dir(&current).map_err(|_| Unknown("cannot inspect scope parent"))?;
        let mut present = false;
        for (index, entry) in entries.enumerate() {
            if index == 16_384 {
                return Err(Unknown("scope parent listing exceeds bound"));
            }
            let entry = entry.map_err(|_| Unknown("cannot inspect scope component"))?;
            let name = entry.file_name();
            if name.eq_ignore_ascii_case(OsStr::new(component)) {
                if name != component {
                    return Err(Unknown("scope component has a case alias"));
                }
                present = true;
            }
        }
        if !present {
            return if existing_parent && components.peek().is_some() {
                Err(Unknown("planning write has a missing parent"))
            } else {
                Ok(())
            };
        }
        current.push(component);
    }
    Ok(())
}

fn check_registration(output: &[u8], root: &Path, head: &ArtifactFingerprint) -> Result<(), Error> {
    let mut records = records(output)?;
    let mut found = false;
    while let Some(header) = records.next() {
        let path = header
            .strip_prefix(b"worktree ")
            .filter(|p| p.starts_with(b"/"))
            .ok_or(Unknown("invalid worktree registration"))?;
        let mut fields = records.by_ref().take_while(|field| !field.is_empty());
        if path == root.as_os_str().as_bytes() {
            if found
                || fields.next().and_then(|field| field.strip_prefix(b"HEAD "))
                    != Some(head.as_str().as_bytes())
                || fields.next() != Some(b"detached")
            {
                return Err(Unknown(
                    "assigned checkout is not uniquely registered and detached",
                ));
            }
            if let Some(field) = fields.next()
                && ((!matches!(field, b"locked") && !field.starts_with(b"locked "))
                    || fields.next().is_some())
            {
                return Err(Unknown("unsupported assigned worktree registration"));
            }
            found = true;
        } else {
            fields.for_each(drop);
        }
    }
    if !found || !output.ends_with(b"\0\0") {
        return Err(Unknown("missing complete worktree registration"));
    }
    Ok(())
}

fn oid(value: &str, format: ObjectFormat) -> Result<ArtifactFingerprint, Error> {
    if value.bytes().all(|byte| byte == b'0') {
        return Err(Unknown("null object ID"));
    }
    ArtifactFingerprint::parse_bound(value, format).map_err(|_| Unknown("invalid full object ID"))
}

fn evidence_path(bytes: &[u8]) -> Result<&str, Error> {
    let path = text(bytes)?;
    // Core's whole-root scope covers exactly its supported evidence grammar.
    if diff_against_scopes(&[".".into()], &[path.into()]) != ScopeDiff::InScope
        || path
            .split('/')
            .any(|part| part.eq_ignore_ascii_case(".git"))
    {
        return Err(Unknown("unrepresentable evidence path"));
    }
    Ok(path)
}

fn no_aliases<'a>(paths: impl Iterator<Item = &'a str>) -> Result<(), Error> {
    let mut sorted: Vec<_> = paths
        .map(|path| (path.to_ascii_lowercase(), path))
        .collect();
    sorted.sort_unstable_by(|a, b| a.0.split('/').cmp(b.0.split('/')));
    for pair in sorted.windows(2) {
        for (left, right) in pair[0].1.split('/').zip(pair[1].1.split('/')) {
            if !left.eq_ignore_ascii_case(right) {
                break;
            }
            if left != right {
                return Err(Unknown("case-aliasing evidence paths"));
            }
        }
    }
    Ok(())
}

fn index_paths(output: &[u8], format: ObjectFormat) -> Result<Vec<&str>, Error> {
    records(output)?
        .map(|record| {
            let record = text(record)?;
            let (header, path) = record
                .split_once('\t')
                .ok_or(Unknown("invalid index record"))?;
            let fields: Vec<_> = header.split(' ').collect();
            let ["H", "100644" | "100755" | "120000", id, "0"] = fields.as_slice() else {
                return Err(Unknown("unsupported index mode, flags or stage"));
            };
            oid(id, format)?;
            evidence_path(path.as_bytes())
        })
        .collect()
}

fn status_paths(output: &[u8]) -> Result<Vec<&str>, Error> {
    records(output)?
        .map(|record| match record {
            [b'?' | b'!', second, b' ', path @ ..] if record[0] == *second => evidence_path(path),
            [
                x @ (b' ' | b'A' | b'M' | b'D' | b'T'),
                y @ (b' ' | b'A' | b'M' | b'D' | b'T'),
                b' ',
                path @ ..,
            ] if (*x, *y) != (b' ', b' ') => evidence_path(path),
            _ => Err(Unknown("unsupported Git status record")),
        })
        .collect()
}

/// One supported Git tree entry in the structural delta.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    mode: u32,
    oid: ArtifactFingerprint,
}

impl Entry {
    pub fn mode(&self) -> u32 {
        self.mode
    }

    pub fn oid(&self) -> &ArtifactFingerprint {
        &self.oid
    }
}

/// A path and its old/new tree entries. Renames are not inferred.
#[derive(Debug, PartialEq, Eq)]
pub struct Change {
    path: String,
    before: Option<Entry>,
    after: Option<Entry>,
}

impl Change {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn before(&self) -> Option<&Entry> {
        self.before.as_ref()
    }

    pub fn after(&self) -> Option<&Entry> {
        self.after.as_ref()
    }
}

fn check_delta(changes: &[Change], writes: &[String], planning: bool) -> Result<(), Error> {
    let mut paths: Vec<_> = changes.iter().map(|change| change.path.clone()).collect();
    let comparison = diff_against_scopes(writes, &paths);
    if matches!(comparison, ScopeDiff::AmbiguousCase { .. }) {
        return Err(Unknown("ambiguous candidate scope"));
    }
    let comparison = if planning {
        paths.retain(|path| !writes.contains(path));
        diff_against_scopes(&[], &paths)
    } else {
        comparison
    };
    match comparison {
        ScopeDiff::InScope => Ok(()),
        outside => Err(Error::OutOfScope(outside)),
    }
}

fn delta(output: &[u8], format: ObjectFormat) -> Result<Vec<Change>, Error> {
    let mut records = records(output)?;
    let mut changes = Vec::new();
    // Git hashes the empty tree as `tree 0\0` in the repository's object format.
    let empty_tree = match format {
        ObjectFormat::Sha1 => "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        ObjectFormat::Sha256 => "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
    };
    let parse_entry = |mode, id: &str| match mode {
        "000000" if id.len() == format.hex_len() && id.bytes().all(|b| b == b'0') => Ok(None),
        _ => {
            let mode = match mode {
                "040000" if id == empty_tree => return Err(Unknown("explicit empty tree delta")),
                "040000" => 0o040000,
                "100644" => 0o100644,
                "100755" => 0o100755,
                _ => return Err(Unknown("unsupported delta mode or object ID")),
            };
            Ok(Some(Entry {
                mode,
                oid: oid(id, format)?,
            }))
        }
    };
    while let Some(header) = records.next() {
        let fields: Vec<_> = text(header)?.split(' ').collect();
        let [old_mode, new_mode, old_id, new_id, kind] = fields.as_slice() else {
            return Err(Unknown("invalid raw tree delta"));
        };
        let before = parse_entry(
            old_mode
                .strip_prefix(':')
                .ok_or(Unknown("invalid delta header"))?,
            old_id,
        )?;
        let after = parse_entry(new_mode, new_id)?;
        if !matches!(
            (*kind, &before, &after),
            ("A", None, Some(_)) | ("D", Some(_), None) | ("M", Some(_), Some(_))
        ) || before == after
        {
            return Err(Unknown("unsupported delta classification"));
        }
        let path = evidence_path(records.next().ok_or(Unknown("missing delta path"))?)?;
        // `-t` exposes explicit empty trees as well as ordinary parent trees.
        // Nonempty tree records describe parent structure, not file writes.
        if before
            .iter()
            .chain(&after)
            .all(|entry| entry.mode == 0o040000)
        {
            continue;
        }
        changes.push(Change {
            path: path.into(),
            before,
            after,
        });
    }
    no_aliases(changes.iter().map(|change| change.path.as_str()))?;
    changes.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    if changes.windows(2).any(|pair| pair[0].path == pair[1].path) {
        return Err(Unknown("duplicate delta path"));
    }
    Ok(changes)
}
