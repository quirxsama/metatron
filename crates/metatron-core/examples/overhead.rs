use std::hint::black_box;
use std::time::Instant;

use metatron_core::lifecycle::{ObjectFormat, Run, RunContext};
use metatron_core::plan::ValidatedPlan;
use metatron_core::runtime::Runtime;
use metatron_core::store::CheckpointStore;
use serde_json::json;

const TRIALS: usize = 10;
const READY_QUERIES: usize = 10_000;
const PARALLEL: usize = 10;

fn plan() -> ValidatedPlan {
    let tasks: Vec<_> = (0..40)
        .map(|index| {
            let (role, archangel) = if index % 2 == 0 {
                ("FORGE", "MICHAEL")
            } else {
                ("SCOUT", "URIEL")
            };
            json!({
                "id": format!("task-{index:02}"),
                "role": role, "archangel": archangel, "goal": "Inspect the assigned component",
                "reads": [format!("component-{index:02}")],
                "writes": if role == "FORGE" { vec![format!("component-{index:02}")] } else { vec![] },
                "depends_on": [], "checks": ["check"], "skills": [],
            })
        })
        .collect();
    ValidatedPlan::parse(
        &json!({
            "plan_version": 2, "mode": "Orchestra", "max_parallel": PARALLEL,
            "max_dispatches": 40, "tasks": tasks,
        })
        .to_string(),
    )
    .unwrap()
}

fn context() -> RunContext {
    RunContext {
        run_id: "overhead".into(),
        backend: "benchmark".into(),
        worktree: "benchmark".into(),
    }
}

fn trial() -> (u128, u128) {
    let run = Run::new(plan(), context(), ObjectFormat::Sha1).unwrap();
    let expected: Vec<_> = (0..PARALLEL).map(|id| format!("task-{id:02}")).collect();
    assert_eq!(run.ready(), expected);
    let started = Instant::now();
    for _ in 0..READY_QUERIES {
        black_box(black_box(&run).ready());
    }
    let ready_ns = started.elapsed().as_nanos() / READY_QUERIES as u128;

    let mut temp = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = temp.tempdir().unwrap();
    let store = CheckpointStore::new(dir.path()).unwrap();
    let mut runtime = Runtime::create(store, plan(), context(), ObjectFormat::Sha1).unwrap();
    let mut revision = runtime.snapshot().unwrap().revision();
    let started = Instant::now();
    for task in &expected {
        revision = runtime.reserve(revision, task).unwrap().revision;
    }
    let wave_ns = started.elapsed().as_nanos();
    let snapshot = runtime.snapshot().unwrap();
    assert_eq!(snapshot.run().dispatches(), PARALLEL);
    assert!(snapshot.run().ready().is_empty());
    (ready_ns, wave_ns)
}

fn median(samples: &[u128]) -> u128 {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    (sorted[TRIALS / 2 - 1] + sorted[TRIALS / 2]) / 2
}

fn main() {
    trial();
    let (ready, wave): (Vec<_>, Vec<_>) = (0..TRIALS).map(|_| trial()).unzip();
    println!(
        "{}",
        json!({
            "ready_ns_per_query": {"samples": ready, "median": median(&ready)},
            "durable_reservation_wave_ns": {"samples": wave, "median": median(&wave)},
            "wave_size": PARALLEL,
        })
    );
}
