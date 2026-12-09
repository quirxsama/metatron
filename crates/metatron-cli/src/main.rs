#![forbid(unsafe_code)]

use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    process::ExitCode,
};

use metatron_core::{
    lifecycle::{ObjectFormat, RunContext},
    plan::ValidatedPlan,
    runtime::{Runtime, RuntimeError},
    store::{CheckpointStore, StoreError},
};
use metatron_git::Worktree;
use rustix::fs::{Mode, OFlags};
use serde_json::{Value, json};

const MAX_PLAN_BYTES: u64 = 256 * 1024;

#[derive(Clone, Copy)]
struct Error(&'static str, &'static str);

const USAGE: Error = Error(
    "usage",
    "Use validate PLAN [--emit-v2], init PLAN, or status. \
     Init and status require --source SOURCE --baseline FULL_OID \
     --repo ASSIGNED --state PRIVATE_DIR --run-id ID.",
);
const INVALID_PLAN: Error = Error("invalid_plan", "Expected a bounded regular JSON plan file.");
const INVALID_STATE: Error = Error(
    "invalid_state",
    "Expected an existing owner-controlled 0700 directory outside the checkouts and Git metadata.",
);
const STATE_NOT_EMPTY: Error = Error(
    "state_not_empty",
    "Init requires an unused empty state directory.",
);
const GIT_BINDING: Error = Error(
    "git_binding_rejected",
    "Expected a supported detached linked worktree at the supplied full baseline.",
);
const CHECKPOINT: Error = Error("checkpoint_unavailable", "Checkpoint is unavailable.");
const INVALID_UMASK: Error = Error(
    "invalid_umask",
    "Expected a umask that keeps owner read and write on new state files, such as 0077.",
);
const OUTPUT: Error = Error("output_failed", "Could not write the response.");

fn main() -> ExitCode {
    match execute().and_then(|value| write_json(io::stdout().lock(), &value).map_err(|_| OUTPUT)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Error(code, message)) => {
            let _ = write_json(
                io::stderr().lock(),
                &json!({"error": {"code": code, "message": message}}),
            );
            ExitCode::from(if code == USAGE.0 { 2 } else { 1 })
        }
    }
}

fn write_json(mut out: impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut out, value)?;
    out.write_all(b"\n")?;
    out.flush()
}

fn execute() -> Result<Value, Error> {
    let mut args = env::args_os().skip(1);
    match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some("validate") => {
            let path = PathBuf::from(operand(args.next())?);
            let emit_v2 = match args.next() {
                None => false,
                Some(arg) if arg == "--emit-v2" && args.next().is_none() => true,
                _ => return Err(USAGE),
            };
            let plan = load_plan(&path)?;
            if emit_v2 {
                serde_json::to_value(plan.plan()).map_err(|_| INVALID_PLAN)
            } else {
                Ok(json!({"valid": true}))
            }
        }
        Some("init") => {
            let path = PathBuf::from(operand(args.next())?);
            let binding = Binding::parse(args)?;
            let plan = load_plan(&path)?;
            binding.run(Some(plan))
        }
        Some("status") => Binding::parse(args)?.run(None),
        _ => Err(USAGE),
    }
}

fn operand(arg: Option<OsString>) -> Result<OsString, Error> {
    arg.filter(|value| {
        let bytes = value.as_encoded_bytes();
        !bytes.is_empty() && !bytes.starts_with(b"-")
    })
    .ok_or(USAGE)
}

fn load_plan(path: &Path) -> Result<ValidatedPlan, Error> {
    let opened = || -> io::Result<String> {
        if !fs::symlink_metadata(path)?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // NONBLOCK also covers replacement with a FIFO between stat and open.
        let file = File::from(rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW,
            Mode::empty(),
        )?);
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() > MAX_PLAN_BYTES {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut text = String::new();
        file.take(MAX_PLAN_BYTES + 1).read_to_string(&mut text)?;
        Ok(text)
    };
    ValidatedPlan::parse(&opened().map_err(|_| INVALID_PLAN)?).map_err(|_| INVALID_PLAN)
}

struct Binding {
    source: PathBuf,
    repo: PathBuf,
    baseline: String,
    state: PathBuf,
    run_id: String,
}

impl Binding {
    fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Self, Error> {
        let (mut source, mut repo, mut baseline, mut state, mut run_id) =
            (None, None, None, None, None);
        while let Some(flag) = args.next() {
            let slot = match flag.to_str() {
                Some("--source") => &mut source,
                Some("--repo") => &mut repo,
                Some("--baseline") => &mut baseline,
                Some("--state") => &mut state,
                Some("--run-id") => &mut run_id,
                _ => return Err(USAGE),
            };
            if slot.is_some() {
                return Err(USAGE);
            }
            *slot = Some(operand(args.next())?);
        }
        Ok(Self {
            source: source.ok_or(USAGE)?.into(),
            repo: repo.ok_or(USAGE)?.into(),
            baseline: baseline.ok_or(USAGE)?.into_string().map_err(|_| USAGE)?,
            state: state.ok_or(USAGE)?.into(),
            run_id: run_id.ok_or(USAGE)?.into_string().map_err(|_| USAGE)?,
        })
    }

    fn run(self, plan: Option<ValidatedPlan>) -> Result<Value, Error> {
        let source = self.source.canonicalize().map_err(|_| GIT_BINDING)?;
        let repo = self.repo.canonicalize().map_err(|_| GIT_BINDING)?;
        let tree = Worktree::bind(&source, &repo, &self.baseline).map_err(|error| match error {
            metatron_git::Error::Dirty(_) => Error("worktree_dirty", "Assigned worktree is dirty."),
            _ => GIT_BINDING,
        })?;
        let (store, state) = private_store(&self.state, &tree)?;
        let context = RunContext {
            run_id: self.run_id,
            backend: format!("git-observer-v1:{}", tree.binding_id()),
            worktree: repo.to_str().ok_or(GIT_BINDING)?.to_owned(),
        };
        let format = tree.object_format();

        if let Some(plan) = plan {
            if let Some(entry) = fs::read_dir(&state).map_err(|_| INVALID_STATE)?.next() {
                entry.map_err(|_| INVALID_STATE)?;
                return Err(STATE_NOT_EMPTY);
            }
            check_umask()?;
            // The store serializes creation and publishes without clobbering.
            Runtime::create(store, plan, context, format).map_err(runtime_error)?;
            return Ok(json!({"revision": 0}));
        }

        // A native run publishes both files. Without the native lock, the
        // directory holds a legacy or foreign checkpoint; reject it untouched
        // rather than letting the store create a lock beside it.
        for name in ["checkpoint.json", "checkpoint.lock"] {
            if !fs::symlink_metadata(Path::new(&state).join(name)).is_ok_and(|meta| meta.is_file())
            {
                return Err(CHECKPOINT);
            }
        }
        let observer = json!([
            "metatron-mcp",
            state,
            "observer",
            context.run_id,
            context.backend,
            context.worktree,
            match format {
                ObjectFormat::Sha1 => "sha1",
                ObjectFormat::Sha256 => "sha256",
            },
        ]);
        let snapshot = Runtime::open(store, context, format)
            .snapshot()
            .map_err(|_| CHECKPOINT)?;
        let run = snapshot.run();
        Ok(json!({
            "revision": snapshot.revision(),
            "state": run.run_state(),
            "dispatches": run.dispatches(),
            "occupiedSlots": run.occupied_slots(),
            "unreconciledAttempts": run.unreconciled().len(),
            "ready": run.ready(),
            "observerCommand": observer,
        }))
    }
}

/// A umask that strips owner read or write would publish `0600` state files
/// without the access a later status needs, so init fails closed instead.
fn check_umask() -> Result<(), Error> {
    // Single-threaded and between file operations; restore before any write.
    let umask = rustix::process::umask(Mode::empty());
    rustix::process::umask(umask);
    if 0o600 & !umask.bits() != 0o600 {
        return Err(INVALID_UMASK);
    }
    Ok(())
}

fn private_store(path: &Path, tree: &Worktree) -> Result<(CheckpointStore, String), Error> {
    let leaf: PathBuf = path.components().collect();
    if leaf.components().any(|part| part == Component::ParentDir) {
        return Err(INVALID_STATE);
    }
    let meta = fs::symlink_metadata(&leaf).map_err(|_| INVALID_STATE)?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o7777 != 0o700
    {
        return Err(INVALID_STATE);
    }
    // Pass the uncanonicalized leaf to the store's own symlink check.
    let store = CheckpointStore::new(&leaf).map_err(|_| INVALID_STATE)?;
    let canonical = leaf.canonicalize().map_err(|_| INVALID_STATE)?;
    if tree.contains_managed_path(&canonical) {
        return Err(INVALID_STATE);
    }
    Ok((
        store,
        canonical
            .into_os_string()
            .into_string()
            .map_err(|_| INVALID_STATE)?,
    ))
}

fn runtime_error(error: RuntimeError) -> Error {
    match error {
        RuntimeError::Store(StoreError::AlreadyExists) => STATE_NOT_EMPTY,
        RuntimeError::Store(StoreError::DurabilityUncertain(_)) => Error(
            "durability_uncertain",
            "Publication may have occurred. Reread and reconcile; do not retry blindly.",
        ),
        RuntimeError::Store(StoreError::TooLarge) => {
            Error("checkpoint_limit", "Checkpoint capacity limit reached.")
        }
        RuntimeError::Lifecycle(_) | RuntimeError::FieldTooLarge => {
            Error("lifecycle_rejected", "Run or plan identity was rejected.")
        }
        _ => CHECKPOINT,
    }
}
