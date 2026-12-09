use std::{fs, path::Path};

use metatron_core::{
    lifecycle::{ObjectFormat, RunContext},
    runtime::{ControlIntent, Runtime, RuntimeError},
    store::{CheckpointStore, StoreError},
};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub enum Principal {
    Observer,
    Conductor,
}

pub enum Command {
    Status(Option<String>),
    Reserve(u64, String),
    Control(u64, ControlIntent),
}

pub struct ControlError(pub &'static str, pub &'static str);

/// Authorizes commands against the launch-bound principal.
pub struct Control {
    runtime: Runtime,
    principal: Principal,
    uncertain: bool,
}

impl Control {
    pub fn open(
        directory: &Path,
        principal: Principal,
        context: RunContext,
        format: ObjectFormat,
    ) -> Result<Self, RuntimeError> {
        // A native run publishes both files. Without the native lock, the
        // directory holds a legacy or foreign checkpoint; reject it untouched
        // rather than letting the store create a lock beside it.
        for name in ["checkpoint.json", "checkpoint.lock"] {
            if !fs::symlink_metadata(directory.join(name)).is_ok_and(|meta| meta.is_file()) {
                return Err(RuntimeError::Store(StoreError::InvalidPath(
                    directory.into(),
                )));
            }
        }
        let runtime = Runtime::open(CheckpointStore::new(directory)?, context, format);
        runtime.snapshot()?;
        Ok(Self {
            runtime,
            principal,
            uncertain: false,
        })
    }

    pub fn can_mutate(&self) -> bool {
        matches!(self.principal, Principal::Conductor)
    }

    pub fn execute(&mut self, command: Command) -> Result<Value, ControlError> {
        let result = match command {
            Command::Status(task) => {
                return self
                    .runtime
                    .snapshot()
                    .and_then(|snapshot| {
                        let run = snapshot.run();
                        let mut status = json!({
                            "revision": snapshot.revision(),
                            "state": run.run_state(),
                            "dispatches": run.dispatches(),
                            "occupiedSlots": run.occupied_slots(),
                            "unreconciledAttempts": run.unreconciled().len(),
                            "ready": run.ready(),
                            "publicationUncertain": self.uncertain,
                        });
                        if let Some(task) = task {
                            status["task"] = json!({
                                "id": task,
                                "state": run.state(&task)?,
                                "worktreeHeld": run.worktree_hold(&task).is_some(),
                            });
                        }
                        Ok(status)
                    })
                    .map_err(control_error);
            }
            _ if !self.can_mutate() => {
                return Err(ControlError(
                    "forbidden",
                    "Principal cannot mutate the ledger.",
                ));
            }
            _ if self.uncertain => return Err(UNCERTAIN),
            Command::Reserve(revision, task) => {
                self.runtime.reserve(revision, &task).map(|commit| {
                    json!({
                        "revision": commit.revision,
                        "task": commit.value.attempt.task,
                        "attempt": commit.value.attempt.number,
                    })
                })
            }
            Command::Control(revision, intent) => self
                .runtime
                .control(revision, intent)
                .map(|commit| json!({"revision": commit.revision})),
        };
        if matches!(
            result,
            Err(RuntimeError::Store(StoreError::DurabilityUncertain(_)))
        ) {
            self.uncertain = true;
        }
        result.map_err(control_error)
    }
}

const UNCERTAIN: ControlError = ControlError(
    "durability_uncertain",
    "Publication may have occurred. Reread and reconcile; do not retry blindly.",
);

fn control_error(error: RuntimeError) -> ControlError {
    match error {
        RuntimeError::Store(StoreError::Conflict) => ControlError(
            "stale_revision",
            "Checkpoint revision changed. Reread status.",
        ),
        RuntimeError::Store(StoreError::DurabilityUncertain(_)) => UNCERTAIN,
        RuntimeError::Store(StoreError::TooLarge) => {
            ControlError("checkpoint_limit", "Checkpoint capacity limit reached.")
        }
        RuntimeError::Lifecycle(_) => ControlError(
            "lifecycle_rejected",
            "Ledger state does not permit this operation.",
        ),
        _ => ControlError("checkpoint_unavailable", "Checkpoint is unavailable."),
    }
}
