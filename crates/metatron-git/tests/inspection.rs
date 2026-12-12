#![cfg(target_os = "linux")]

use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use metatron_core::lifecycle::ObjectFormat;
use metatron_git::{Error, Worktree};

fn git(root: &Path, args: &[&str]) -> String {
    git_with_input(root, args, "")
}

fn git_with_input(root: &Path, args: &[&str], input: &str) -> String {
    let mut child = Command::new("/usr/bin/git")
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim_end().into()
}

#[test]
fn native_symlink_type_change_is_dirty_even_when_local_config_disables_symlinks() {
    let repo = Repo::new("sha1");
    let path = repo.assigned.join("link");
    std::os::unix::fs::symlink("docs/original.md", &path).unwrap();
    git(&repo.assigned, &["add", "link"]);
    git(&repo.assigned, &["commit", "-m", "track native symlink"]);
    let head = git(&repo.assigned, &["rev-parse", "HEAD"]);
    git(&repo.assigned, &["config", "core.symlinks", "false"]);
    let tree = Worktree::bind(&repo.source, &repo.assigned, &head).unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(path, "docs/original.md").unwrap();
    assert!(matches!(
        tree.inspect_candidate(&repo.assigned, &head, &[], &[], false),
        Err(Error::Dirty(paths)) if paths == ["link"]
    ));
}

#[test]
fn candidate_cannot_hide_addition_or_removal_of_a_nested_empty_tree() {
    for format in ["sha1", "sha256"] {
        let repo = Repo::new(format);
        let original = repo.bind().unwrap();
        let root = &repo.assigned;
        let empty = git(root, &["mktree"]);
        let nested = git_with_input(root, &["mktree"], &format!("040000 tree {empty}\tinner\n"));
        let entries = git(root, &["ls-tree", "HEAD"]);
        let new_tree = git_with_input(
            root,
            &["mktree"],
            &format!("{entries}\n040000 tree {nested}\toutside\n"),
        );
        let candidate = git(
            root,
            &[
                "commit-tree",
                &new_tree,
                "-p",
                &repo.baseline,
                "-m",
                "add explicit tree",
            ],
        );
        git(root, &["switch", "--detach", &candidate]);
        assert!(matches!(
            original.inspect_candidate(root, &candidate, &[], &["docs".into()], false),
            Err(Error::Unknown(_))
        ));
        let with_empty_tree = Worktree::bind(&repo.source, root, &candidate).unwrap();
        git(root, &["switch", "--detach", &repo.baseline]);
        assert!(matches!(
            with_empty_tree.inspect_candidate(root, &repo.baseline, &[], &["docs".into()], false),
            Err(Error::Unknown(_))
        ));
    }
}

#[test]
fn planning_write_cannot_cover_a_deleted_child_of_a_markdown_named_directory() {
    let repo = Repo::new("sha1");
    let root = &repo.assigned;
    fs::create_dir(root.join("docs/manual.md")).unwrap();
    fs::write(root.join("docs/manual.md/chapter.md"), "chapter\n").unwrap();
    git(root, &["add", "docs/manual.md/chapter.md"]);
    git(root, &["commit", "-m", "add chapter"]);
    let baseline = git(root, &["rev-parse", "HEAD"]);
    let tree = Worktree::bind(&repo.source, root, &baseline).unwrap();
    git(root, &["switch", "--detach", &repo.baseline]);
    assert!(matches!(
        tree.inspect_candidate(root, &repo.baseline, &[], &["docs/manual.md".into()], true),
        Err(Error::OutOfScope(_))
    ));
    assert!(
        tree.inspect_candidate(
            root,
            &repo.baseline,
            &[],
            &["docs/manual.md/chapter.md".into()],
            false,
        )
        .is_ok()
    );
}

#[test]
fn candidate_symlink_entries_are_unsupported_even_inside_declared_writes() {
    let repo = Repo::new("sha1");
    let tree = repo.bind().unwrap();
    let root = &repo.assigned;
    std::os::unix::fs::symlink("original.md", root.join("docs/link")).unwrap();
    git(root, &["add", "docs/link"]);
    git(root, &["commit", "-m", "add symlink"]);
    let candidate = git(root, &["rev-parse", "HEAD"]);
    assert!(matches!(
        tree.inspect_candidate(root, &candidate, &[], &["docs".into()], false),
        Err(Error::Unknown(_))
    ));
}

#[test]
fn candidate_gitlink_entries_are_unsupported_even_inside_declared_writes() {
    let repo = Repo::new("sha1");
    let tree = repo.bind().unwrap();
    let root = &repo.assigned;
    let entry = format!("160000,{},docs/link", repo.baseline);
    git(root, &["update-index", "--add", "--cacheinfo", &entry]);
    git(root, &["commit", "-m", "add gitlink"]);
    let candidate = git(root, &["rev-parse", "HEAD"]);
    assert!(matches!(
        tree.inspect_candidate(root, &candidate, &[], &["docs".into()], false),
        Err(Error::Unknown(_))
    ));
}

struct Repo {
    _temp: tempfile::TempDir,
    source: std::path::PathBuf,
    assigned: std::path::PathBuf,
    baseline: String,
}

impl Repo {
    fn new(format: &str) -> Self {
        Self::init(format, false)
    }

    fn init(format: &str, separate_git_dir: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        let common = temp.path().join("external-git");
        let mut init = vec!["init", "--object-format", format];
        if separate_git_dir {
            init.extend(["--separate-git-dir", common.to_str().unwrap()]);
        }
        git(&source, &init);
        fs::write(source.join(".gitignore"), "*.ignored\n").unwrap();
        fs::create_dir(source.join("docs")).unwrap();
        fs::write(source.join("docs/original.md"), "original\n").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-m", "baseline"]);
        let baseline = git(&source, &["rev-parse", "HEAD"]);
        let assigned = temp.path().join("assigned worktree");
        git(
            &source,
            &[
                "worktree",
                "add",
                "--detach",
                assigned.to_str().unwrap(),
                &baseline,
            ],
        );
        Self {
            _temp: temp,
            source,
            assigned,
            baseline,
        }
    }

    fn bind(&self) -> Result<Worktree, Error> {
        Worktree::bind(&self.source, &self.assigned, &self.baseline)
    }
}

#[test]
fn managed_paths_include_checkout_and_external_git_children_but_not_siblings() {
    let repo = Repo::init("sha1", true);
    let tree = repo.bind().unwrap();
    let common = repo._temp.path().join("external-git");
    let admin = git(&repo.assigned, &["rev-parse", "--absolute-git-dir"]);
    for path in [
        repo.source.clone(),
        repo.source.join("docs/original.md"),
        repo.assigned.clone(),
        repo.assigned.join("docs/original.md"),
        common.clone(),
        common.join("objects"),
        Path::new(&admin).join("HEAD"),
    ] {
        assert!(tree.contains_managed_path(&fs::canonicalize(path).unwrap()));
    }
    for name in [
        "source-sibling",
        "assigned worktree-sibling",
        "external-git-sibling",
    ] {
        let sibling = repo._temp.path().join(name);
        fs::create_dir(&sibling).unwrap();
        assert!(!tree.contains_managed_path(&fs::canonicalize(sibling).unwrap()));
    }
}

#[test]
fn binding_id_is_stable_for_the_same_binding_and_changes_with_the_baseline() {
    for format in ["sha1", "sha256"] {
        let repo = Repo::new(format);
        let id = repo.bind().unwrap().binding_id();
        assert_eq!(id.len(), 64);
        assert!(
            id.bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        );
        assert_eq!(repo.bind().unwrap().binding_id(), id);

        git(
            &repo.assigned,
            &["commit", "--allow-empty", "-m", "new baseline"],
        );
        let head = git(&repo.assigned, &["rev-parse", "HEAD"]);
        let rebound = Worktree::bind(&repo.source, &repo.assigned, &head).unwrap();
        assert_ne!(rebound.binding_id(), id);
    }
}

#[test]
fn binding_id_changes_when_the_checkout_is_recreated_at_the_same_path() {
    use std::os::unix::fs::MetadataExt;

    let repo = Repo::new("sha1");
    let original = repo.bind().unwrap();
    let admin = git(&repo.assigned, &["rev-parse", "--absolute-git-dir"]);
    let parked = repo._temp.path().join("parked");
    // Keep the old directory alive so its inode cannot be reused. Keep the
    // same Git registration and baseline to isolate the checkout identity.
    fs::rename(&repo.assigned, &parked).unwrap();
    fs::create_dir(&repo.assigned).unwrap();
    fs::copy(parked.join(".git"), repo.assigned.join(".git")).unwrap();
    git(&repo.assigned, &["checkout-index", "--all"]);
    assert_eq!(
        git(&repo.assigned, &["rev-parse", "--absolute-git-dir"]),
        admin
    );
    assert_ne!(
        fs::metadata(parked).unwrap().ino(),
        fs::metadata(&repo.assigned).unwrap().ino()
    );

    let rebound = repo.bind().unwrap();
    assert_ne!(rebound.binding_id(), original.binding_id());
}

#[test]
fn binds_full_oid_in_either_format_and_rechecks_host_location() {
    for (name, format) in [
        ("sha1", ObjectFormat::Sha1),
        ("sha256", ObjectFormat::Sha256),
    ] {
        let repo = Repo::new(name);
        let tree = repo.bind().unwrap();
        assert_eq!(tree.object_format(), format);
        assert_eq!(tree.baseline().as_str(), repo.baseline);
        assert!(
            tree.check_ready(&repo.assigned, &[".".into()], &["docs/new.md".into()], true)
                .is_ok()
        );
        assert!(tree.check_ready(&repo.source, &[], &[], false).is_err());
        assert!(Worktree::bind(&repo.source, &repo.assigned, &repo.baseline[..12]).is_err());
        assert!(Worktree::bind(&repo.source, &repo.source, &repo.baseline).is_err());
        assert!(Worktree::bind(&repo.source, &repo.assigned.join("docs"), &repo.baseline).is_err());
    }
}

#[test]
fn rejects_other_repo_alias_attached_head_and_lost_registration() {
    let repo = Repo::new("sha1");
    let other = Repo::new("sha1");
    let alias = repo._temp.path().join("alias");
    std::os::unix::fs::symlink(&repo.assigned, &alias).unwrap();
    assert!(Worktree::bind(&repo.source, &alias, &repo.baseline).is_err());
    assert!(Worktree::bind(&other.source, &repo.assigned, &repo.baseline).is_err());
    let tree = repo.bind().unwrap();
    git(&repo.assigned, &["switch", "-c", "attached"]);
    assert!(tree.check_ready(&repo.assigned, &[], &[], false).is_err());
    git(&repo.assigned, &["switch", "--detach"]);
    let admin = git(&repo.assigned, &["rev-parse", "--absolute-git-dir"]);
    fs::write(Path::new(&admin).join("gitdir"), "/nonexistent/.git\n").unwrap();
    assert!(tree.check_ready(&repo.assigned, &[], &[], false).is_err());
}

#[test]
fn whole_checkout_cleanliness_includes_staged_unstaged_untracked_and_ignored() {
    for (path, staged) in [
        ("dirty.ignored", false),
        ("untracked", false),
        ("docs/original.md", false),
        ("docs/original.md", true),
    ] {
        let repo = Repo::new("sha1");
        let tree = repo.bind().unwrap();
        fs::write(repo.assigned.join(path), "changed\n").unwrap();
        if staged {
            git(&repo.assigned, &["add", "--", path]);
        }
        assert!(matches!(
            tree.check_ready(&repo.assigned, &[], &["some-other-scope".into()], false),
            Err(Error::Dirty(paths)) if paths == [path]
        ));
        assert!(matches!(repo.bind(), Err(Error::Dirty(_))));
    }
}

#[test]
fn recovery_preserves_the_original_binding_without_declaring_the_tree_ready() {
    let repo = Repo::new("sha256");
    let original = repo.bind().unwrap();
    let recover = || Worktree::reopen(&repo.source, &repo.assigned, &repo.baseline);
    fs::write(repo.assigned.join("docs/original.md"), "changed\n").unwrap();
    let (dirty, head) = recover().unwrap();
    assert_eq!(head.as_str(), repo.baseline);
    assert_eq!(dirty.binding_id(), original.binding_id());
    assert!(dirty.check_ready(&repo.assigned, &[], &[], false).is_err());
    git(&repo.assigned, &["commit", "-am", "candidate"]);
    let (moved, head) = recover().unwrap();
    assert_ne!(head.as_str(), repo.baseline);
    assert_eq!(moved.binding_id(), original.binding_id());
    assert!(repo.bind().is_err());
    git(&repo.assigned, &["switch", "-c", "attached"]);
    assert!(recover().is_err());
}

#[test]
fn candidate_checks_both_rename_paths_and_requires_exact_clean_detached_head() {
    let repo = Repo::new("sha256");
    let tree = repo.bind().unwrap();
    git(&repo.assigned, &["mv", "docs/original.md", "renamed.md"]);
    git(&repo.assigned, &["commit", "-m", "rename"]);
    let head = git(&repo.assigned, &["rev-parse", "HEAD"]);
    let blob = git(&repo.assigned, &["rev-parse", "HEAD:renamed.md"]);
    assert!(tree.check_ready(&repo.assigned, &[], &[], false).is_err());
    assert!(
        tree.inspect_candidate(
            &repo.assigned,
            &repo.baseline,
            &[],
            &["docs".into(), "renamed.md".into()],
            false
        )
        .is_err()
    );
    assert!(
        tree.inspect_candidate(&repo.assigned, &head, &[], &["renamed.md".into()], false)
            .is_err()
    );
    let changes = tree
        .inspect_candidate(
            &repo.assigned,
            &head,
            &[],
            &["docs".into(), "renamed.md".into()],
            false,
        )
        .unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].path(), "docs/original.md");
    assert_eq!(changes[0].before().unwrap().oid().as_str(), blob);
    assert_eq!(changes[0].before().unwrap().mode(), 0o100644);
    assert!(changes[0].after().is_none());
    assert_eq!(changes[1].path(), "renamed.md");
    assert!(changes[1].before().is_none());
    assert_eq!(changes[1].after().unwrap().oid().as_str(), blob);
    fs::write(repo.assigned.join("dirty.ignored"), "").unwrap();
    assert!(matches!(
        tree.inspect_candidate(
            &repo.assigned,
            &head,
            &[],
            &["docs".into(), "renamed.md".into()],
            false
        ),
        Err(Error::Dirty(_))
    ));
}

#[test]
fn unsupported_index_flags_and_unrepresentable_paths_do_not_report_clean() {
    let repo = Repo::new("sha1");
    let tree = repo.bind().unwrap();
    git(
        &repo.assigned,
        &["update-index", "--assume-unchanged", "docs/original.md"],
    );
    fs::write(repo.assigned.join("docs/original.md"), "hidden\n").unwrap();
    assert!(matches!(
        tree.check_ready(&repo.assigned, &[], &[], false),
        Err(Error::Unknown(_))
    ));

    let repo = Repo::new("sha1");
    let tree = repo.bind().unwrap();
    fs::write(repo.assigned.join("line\nbreak"), "").unwrap();
    assert!(matches!(
        tree.check_ready(&repo.assigned, &[], &[], false),
        Err(Error::Unknown(_))
    ));
}

#[test]
fn planning_scope_requires_safe_parent_and_exact_markdown_leaf() {
    let repo = Repo::new("sha1");
    let tree = repo.bind().unwrap();
    for path in [
        "docs",
        "docs/nested/missing.md",
        "docs/original.txt",
        "Docs/new.md",
    ] {
        assert!(
            tree.check_ready(&repo.assigned, &[], &[path.into()], true)
                .is_err(),
            "{path}"
        );
    }
    assert!(
        tree.check_ready(&repo.assigned, &[], &["docs/original.md".into()], true)
            .is_ok()
    );
}

#[test]
fn rejects_aliased_registration_backlink() {
    let repo = Repo::new("sha1");
    let tree = repo.bind().unwrap();
    let admin = git(&repo.assigned, &["rev-parse", "--absolute-git-dir"]);
    let backlink = Path::new(&admin).join("gitdir");
    let moved = Path::new(&admin).join("backlink-copy");
    fs::rename(&backlink, &moved).unwrap();
    std::os::unix::fs::symlink(moved, backlink).unwrap();
    assert!(matches!(
        tree.check_ready(&repo.assigned, &[], &[], false),
        Err(Error::Unknown(_))
    ));
}

#[test]
fn records_mode_only_delta_without_refreshing_the_index() {
    use std::os::unix::fs::PermissionsExt;

    let repo = Repo::new("sha1");
    let tree = repo.bind().unwrap();
    let path = repo.assigned.join("docs/original.md");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    git(&repo.assigned, &["add", "--", "docs/original.md"]);
    git(&repo.assigned, &["commit", "-m", "change executable bit"]);
    let head = git(&repo.assigned, &["rev-parse", "HEAD"]);
    let index = Path::new(&git(&repo.assigned, &["rev-parse", "--absolute-git-dir"])).join("index");
    // Force Git to re-stat the entry while preserving its committed contents.
    fs::write(path, "original\n").unwrap();
    let old_index = fs::read(&index).unwrap();
    let changes = tree
        .inspect_candidate(
            &repo.assigned,
            &head,
            &[],
            &["docs/original.md".into()],
            true,
        )
        .unwrap();
    assert_eq!(changes.len(), 1);
    let before = changes[0].before().unwrap();
    let after = changes[0].after().unwrap();
    assert_eq!(before.mode(), 0o100644);
    assert_eq!(after.mode(), 0o100755);
    assert_eq!(before.oid(), after.oid());
    assert_eq!(fs::read(&index).unwrap(), old_index);
}

#[test]
fn rejects_stdout_overflow_instead_of_returning_partial_dirty_evidence() {
    let repo = Repo::new("sha1");
    let tree = repo.bind().unwrap();
    for i in 0..5000 {
        fs::write(
            repo.assigned
                .join(format!("untracked-{i:04}-{}", "x".repeat(220))),
            "",
        )
        .unwrap();
    }
    assert!(matches!(
        tree.check_ready(&repo.assigned, &[], &[], false),
        Err(Error::Unknown(_))
    ));
}
