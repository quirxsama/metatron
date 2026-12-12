# Benchmark plan

## Recorded 3.0 deterministic baseline

From a Git checkout containing `c6295f6`: `python3 benchmarks/baseline_v3.py --trials 10`.
The harness extracts the helper and example at the pinned commit, checks the exact seven-task dispatch order and terminal state, runs one untimed warmup per path, and emits raw timings, median and population variance. Linux 7.3.7-2-cachyos x86-64, Python 3.14.10.

| Path | Trials | Median | Population variance |
|---|---:|---:|---:|
| Python helper in-process | 10 | 6.987 ms | 0.062 ms² |
| Python CLI, subprocess startup and checkpoint I/O | 10 | 1070.358 ms | 352.707 ms² |

Synthetic handle/evidence fixtures only. Zero model calls. These samples establish scheduler/helper overhead, not software delivery time, correctness of real worker output, or a Pro speed claim. Do not compare CLI process-per-transition timing directly to a single-process Rust timed path.

## Community 4.1.0 local baseline

Run `cargo run --release --locked --offline -p metatron-core --example overhead`.
The fixture uses 40 independent tasks across two roles and a 10-slot wave. It
checks the initial task order and that all 10 durable reservations fill the
wave. One untimed warmup is discarded; the example reports 10 raw samples and
the median in nanoseconds. Plan validation and checkpoint creation are outside
the timed intervals.

| Path | Local median (Linux x86-64) |
|---|---:|
| In-memory `ready()` query | 4.18 µs |
| 10 durable reservations, including checkpoint I/O | 2.87 ms |

These measurements cover scheduler and journal overhead only. They exclude
host dispatch, model turns, review, integration and acceptance time. Use the
same fixture and filesystem when comparing runtime changes.

For the first end-to-end comparison, use the [normal join fixture](benchmarks/normal-join/PROTOCOL.md) with independent write
scopes, a join, and one required independent review. Compare serial execution
with normal parallel execution before measuring a Hermes profile. Record host
launch, execution, integration and verification separately. Count reviewer
dispatches and repeated checks alongside wall time; a run that finishes
without the required final checks or review is not an accepted run.

## Normal-mode decision

After the ledger-bound smoke, compare a single agent, v3 and normal v4 on
the same pinned inputs with the same model access, checks and budget. The
smoke is an integration check and does not count as a timed trial.

| Case | What would justify orchestration? |
| --- | --- |
| Localized, low-risk fix | Complete the change directly with the required checks. Count redundant planning, delegation and repeat reviews as overhead. |
| Two disjoint changes and a shared integration check | Run independent work in parallel, integrate once and verify the joined result. Include coordination, retries and review in elapsed time. |
| Interrupted worker | Reopen and reconcile without duplicate work or losing a dirty worktree. Count operator intervention and time to verified recovery. |

Compare verified completions first. A failed or skipped required check cannot
win on speed. With equivalent coverage and success, compare time to acceptance
and total observed spend, including the conductor. Report missing costs as
unknown. Keep the simpler path when the extra workers provide no repeatable
benefit. Independent review required by risk applies to every path.

## Real-world workload regression

The 3.0 Kanban dashboard demonstration exceeded 77 minutes without completing. Reconstruct that workload as a pinned end-to-end fixture and treat wall time to acceptance as the primary metric, decomposed into planning overhead, dispatch latency, worker execution, dependency wait, integration, verification and retries. Compare a conventional single agent, Metatron 3.0, optimized Community 4.0 and Hermes profiles using comparable models, requirements and acceptance criteria. A faster run that skips verification does not count; report coverage and NOT-RUN checks explicitly. The microbenchmark above measures helper overhead only and cannot substitute for this suite.

## Comparative suite release gate

- Test conventional single-agent, v3, Community Lite/Standard/Orchestra and Hermes Fast/Turbo/Extreme. Use clean snapshots of pinned representative repositories; separate runtime-only, mocked adapter and real host trials.
- Include localized fixes, backend features, responsive UI, refactors, migrations, defensive audits, parallel implementation and interrupted recovery. Record task fixtures and executable acceptance protocols.
- Pin/report lead and worker model versions, provider, starting commits, tool permissions, requested and actual verification, budgets, cache/network conditions and host. Randomize case/mode order across repeated trials; exclude setup consistently and publish hardware/OS.
- Collect task/test success, wall time, calls/dispatches, tokens, actual and estimated costs separately, peak workers, CPU/RAM, regressions, scope violations, human interventions and review coverage. Publish raw distributions, median, population variance, failed trials and limits.
- Compare task outcomes only with equivalent verification, or annotate coverage differences. Require measurable improvement on suitable parallel tasks before any commercial performance claim. Real model/provider calls require an approved benchmark budget.
