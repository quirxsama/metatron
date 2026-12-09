#!/usr/bin/env python3
"""Measure the pinned Metatron 3.0 helper on a deterministic orchestration trace."""

import argparse
import importlib.util
import json
import platform
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
REF = "c6295f6"
HELPER = "metatron/scripts/metatron.py"
FIXTURE = "metatron/examples/feature.json"
EXPECTED = ["R1", "A1", "D1", "F1", "F2", "S1", "O1"]


def git(*args):
    return subprocess.check_output(["git", "-C", str(ROOT), *args])


def measure(run, trials):
    if run() != EXPECTED:
        raise RuntimeError("baseline schedule differs from fixture contract")
    samples = []
    for _ in range(trials):
        started = time.perf_counter_ns()
        actual = run()
        elapsed = (time.perf_counter_ns() - started) / 1_000_000
        if actual != EXPECTED:
            raise RuntimeError(f"unexpected schedule: {actual}")
        samples.append(elapsed)
    return {
        "samples_ms": samples,
        "median_ms": statistics.median(samples),
        "population_variance_ms2": statistics.pvariance(samples),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trials", type=int, default=10)
    args = parser.parse_args()
    if args.trials < 1:
        parser.error("--trials must be positive")

    commit = git("rev-parse", "--verify", f"{REF}^{{commit}}").decode().strip()
    with tempfile.TemporaryDirectory(prefix="metatron-v3-") as temp:
        base = Path(temp)
        helper = base / "metatron.py"
        fixture = base / "feature.json"
        helper.write_bytes(git("show", f"{commit}:{HELPER}"))
        fixture.write_bytes(git("show", f"{commit}:{FIXTURE}"))
        spec = importlib.util.spec_from_file_location("baseline_metatron", helper)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        plan = json.loads(fixture.read_text(encoding="utf-8"))

        def in_process():
            state = module.new_state(plan)
            order = []
            while batch := module.ready(state):
                for task in batch:
                    module.transition(state, "start", task, f"fixture-{task}")
                    order.append(task)
                for task in batch:
                    module.transition(state, "report", task, "synthetic report")
                    module.transition(state, "verify", task, "synthetic verification")
            if not module.status(state)["all_verified"] or state["dispatches"] != len(EXPECTED):
                raise RuntimeError("in-process trace did not reach its expected terminal state")
            return order

        def cli():
            with tempfile.TemporaryDirectory(dir=base) as trial:
                state = str(Path(trial) / "state.json")

                def call(*command):
                    return json.loads(subprocess.check_output([sys.executable, str(helper), *command]))

                order = []
                status = call("init", str(fixture), state)
                while batch := status["ready"]:
                    for task in batch:
                        call("start", state, task, "--handle", f"fixture-{task}")
                        order.append(task)
                    for task in batch:
                        call("report", state, task, "--evidence", "synthetic report")
                        status = call("verify", state, task, "--evidence", "synthetic verification")
                if not status["all_verified"] or status["dispatches"] != len(EXPECTED):
                    raise RuntimeError("CLI trace did not reach its expected terminal state")
                return order

        print(json.dumps({
            "benchmark": "v3-deterministic-helper",
            "commit": commit,
            "fixture": FIXTURE,
            "platform": platform.platform(),
            "python": platform.python_version(),
            "trials_per_path": args.trials,
            "scheduled_order": EXPECTED,
            "synthetic_dispatches_per_trial": len(EXPECTED),
            "actual_model_calls": 0,
            "in_process": measure(in_process, args.trials),
            "cli_with_checkpoint_io": measure(cli, args.trials),
        }, indent=2))


if __name__ == "__main__":
    main()
