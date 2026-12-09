//! Planning-time lexical scope validation. These are negative admissions: a
//! rejected scope must never reach a plan, and the typed error must name why.

use metatron_core::plan::{MAX_SCOPE_BYTES, ScopeError, ValidatedPlan, validate_scope};
use serde_json::{Value, json};

fn task(id: &str, reads: &[&str], writes: &[&str]) -> Value {
    json!({
        "id": id, "role": "FORGE", "archangel": "MICHAEL", "goal": "Implement",
        "depends_on": [], "reads": reads, "writes": writes, "checks": ["Test"], "skills": []
    })
}

fn plan(tasks: Vec<Value>) -> Value {
    json!({"mode": "Standard", "max_parallel": 4, "max_dispatches": 12, "tasks": tasks})
}

fn admitted(scope: &str) -> bool {
    let reads = plan(vec![task("T", &[scope], &[])]);
    let writes = plan(vec![task("T", &[], &[scope])]);
    ValidatedPlan::parse(&reads.to_string()).is_ok()
        && ValidatedPlan::parse(&writes.to_string()).is_ok()
}

#[test]
fn pathspec_magic_and_long_magic_are_rejected() {
    for scope in [
        ":(top)src/a.rs",
        ":(exclude)src",
        ":/src/a.rs",
        ":!src",
        ":src",
    ] {
        assert_eq!(
            validate_scope(scope),
            Err(ScopeError::PathspecMagic),
            "{scope}"
        );
        assert!(!admitted(scope), "{scope}");
        // Even as a read scope: pathspec magic is never a literal path.
        let reads = plan(vec![task("T", &[scope], &[])]);
        assert!(ValidatedPlan::parse(&reads.to_string()).is_err(), "{scope}");
    }
}

#[test]
fn negation_exclusion_and_glob_are_rejected() {
    for (scope, error) in [
        ("!src/a.rs", ScopeError::Negation),
        ("^src/a.rs", ScopeError::Exclusion),
        ("src/*.rs", ScopeError::Glob),
        ("src/file?.rs", ScopeError::Glob),
        ("src/[ab].rs", ScopeError::Glob),
        ("src/a]", ScopeError::Glob),
    ] {
        assert_eq!(validate_scope(scope), Err(error), "{scope}");
        assert!(!admitted(scope), "{scope}");
    }
}

#[test]
fn absolute_drive_and_backslash_paths_are_rejected() {
    for (scope, error) in [
        ("/src/a.rs", ScopeError::Absolute),
        ("\\\\host\\share\\a.rs", ScopeError::Absolute),
        ("C:src/a.rs", ScopeError::DriveLetter),
        ("c:/src/a.rs", ScopeError::DriveLetter),
        ("src\\a.rs", ScopeError::ReservedCharacter),
    ] {
        assert_eq!(validate_scope(scope), Err(error), "{scope}");
        assert!(!admitted(scope), "{scope}");
    }
}

#[test]
fn nul_control_and_non_ascii_are_rejected() {
    for (scope, error) in [
        ("src/a\u{0}b", ScopeError::Nul),
        ("src/a\nb", ScopeError::Control),
        ("src/a\u{7f}b", ScopeError::Control),
        ("src/é", ScopeError::NonAscii),
    ] {
        assert_eq!(validate_scope(scope), Err(error), "{scope:?}");
        assert!(!admitted(scope), "{scope:?}");
        let reads = plan(vec![task("T", &[scope], &[])]);
        assert!(
            ValidatedPlan::parse(&reads.to_string()).is_err(),
            "{scope:?}"
        );
    }
}

#[test]
fn dot_only_traversal_and_empty_components_are_rejected() {
    for (scope, error) in [
        (".", ScopeError::DotOnly),
        ("./src", ScopeError::DotComponent),
        ("src/./a.rs", ScopeError::DotComponent),
        ("..", ScopeError::ParentTraversal),
        ("../src", ScopeError::ParentTraversal),
        ("src/../a.rs", ScopeError::ParentTraversal),
        ("src//a.rs", ScopeError::EmptyComponent),
        ("", ScopeError::Empty),
    ] {
        assert_eq!(validate_scope(scope), Err(error), "{scope:?}");
    }
    // "." remains the explicit whole-repository read scope only.
    assert!(!admitted("."), "write '.' must not be admitted");
    let reads = plan(vec![task("T", &["."], &[])]);
    assert!(ValidatedPlan::parse(&reads.to_string()).is_ok());
}

#[test]
fn trailing_separators_and_component_shape_are_rejected() {
    for (scope, error) in [
        ("src/", ScopeError::TrailingSeparator),
        ("src/a.rs/", ScopeError::TrailingSeparator),
        ("src/ a.rs", ScopeError::LeadingSpace),
        ("src/a.rs ", ScopeError::TrailingSpaceOrDot),
        ("src/a.rs.", ScopeError::TrailingSpaceOrDot),
        ("src/.git/config", ScopeError::GitMetadata),
        ("src/NUL.txt", ScopeError::ReservedName),
        ("src/AUX .txt", ScopeError::ReservedName),
        ("src/file~1", ScopeError::ReservedCharacter),
        ("file:stream", ScopeError::ReservedCharacter),
    ] {
        assert_eq!(validate_scope(scope), Err(error), "{scope:?}");
        assert!(!admitted(scope), "{scope:?}");
    }
    let long = "x".repeat(MAX_SCOPE_BYTES + 1);
    assert_eq!(validate_scope(&long), Err(ScopeError::TooLong));
    assert!(!admitted(&long));
}

#[test]
fn ordinary_repository_relative_paths_are_accepted() {
    for scope in [
        ".gitignore",
        "src",
        "src/lib.rs",
        "Project Notes/Plan.md",
        "docs/contract.md",
        "a/b/c/d.txt",
        "Cargo.lock",
        "x1",
    ] {
        assert_eq!(validate_scope(scope), Ok(()), "{scope}");
        assert!(admitted(scope), "{scope}");
    }
}

#[test]
fn shipped_fixture_scopes_still_validate() {
    for source in [
        include_str!("../../../metatron/examples/debug.json"),
        include_str!("../../../metatron/examples/feature.json"),
        include_str!("../../../metatron/examples/ui-redesign.json"),
    ] {
        let validated = ValidatedPlan::parse(source).unwrap();
        for task in &validated.plan().tasks {
            for scope in task.reads.iter().chain(&task.writes) {
                if scope == "." {
                    continue;
                }
                assert_eq!(validate_scope(scope), Ok(()), "{scope:?}");
            }
        }
    }
}
