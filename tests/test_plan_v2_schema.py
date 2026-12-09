import json
from pathlib import Path
import shutil
import subprocess
import unittest


ROOT = Path(__file__).resolve().parents[1]
SCHEMA = ROOT / "metatron/schemas/plan-v2.schema.json"


class PlanV2SchemaTests(unittest.TestCase):
    def test_wire_shape_and_static_constraints(self):
        self.assertTrue(SCHEMA.is_file(), f"missing v2 schema: {SCHEMA}")
        node = shutil.which("node")
        if not node:
            self.skipTest("Node.js is not installed")
        ajv = subprocess.run(
            [node, "-p", 'require.resolve("ajv/dist/2020")'],
            capture_output=True, text=True, check=False,
        )
        if ajv.returncode != 0:
            self.skipTest(
                "Ajv 8.20.0 is not on Node's module path; "
                "run `npm --prefix tests install` from the repository root"
            )

        task = {
            "id": "T", "role": "FORGE", "archangel": "MICHAEL", "goal": "Implement",
            "depends_on": [], "reads": [".", ".gitignore", "Project Notes/Plan.md"],
            "writes": ["src"], "checks": ["Test"], "skills": [],
        }
        plan = {"plan_version": 2, "mode": "Standard", "max_parallel": 4,
                "max_dispatches": 12, "tasks": [task]}
        cases = [
            ("minimal v2", plan, True),
            ("optional metadata", dict(
                plan, objective=" ", run_id="run-1", risk="high", approvals=["owner"],
                notes=["", ""], tasks=[dict(task, approvals=["owner", "reviewer"],
                                           non_goals=["release"], stop_conditions=["blocked"])],
            ), True),
        ]
        for path in sorted((ROOT / "metatron/examples").glob("*.json")):
            legacy = json.loads(path.read_text(encoding="utf-8"))
            cases.extend([
                (f"{path.name} unversioned", legacy, False),
                (f"{path.name} v2", dict(legacy, plan_version=2), True),
            ])

        for field, value in [
            ("plan_version", 1), ("plan_version", "2"), ("plan_version", None),
            ("run_id", ""), ("objective", None), ("lightning", True),
            ("approvals", ["a", "a"]), ("tasks", []),
            ("max_parallel", 5), ("max_dispatches", 13),
        ]:
            cases.append((f"plan {field}={value!r}", dict(plan, **{field: value}), False))
        for changes in [
            {"id": "T\n"}, {"goal": "\u0085\u00a0"}, {"checks": []},
            {"checks": ["\u2003"]}, {"checks": ["Test", "Test"]}, {"skills": None},
            {"depends_on": ["not an ID"]}, {"extra": True}, {"archangel": "URIEL"},
            {"role": "SCOUT", "archangel": "URIEL"},
            {"role": "ARCHITECT", "archangel": "RAZIEL", "writes": ["docs/PLAN.MD"]},
        ]:
            cases.append((f"task {changes!r}", dict(plan, tasks=[dict(task, **changes)]), False))
        for approvals, expected in [
            (["publish docs"], True),
            ([""], False),
            (["\u2003"], False),
            (["publish docs", "publish docs"], False),
        ]:
            cases.append((f"plan approvals {approvals!r}", dict(plan, approvals=approvals), expected))
            scoped = dict(plan, tasks=[dict(task, approvals=approvals)])
            cases.append((f"task approvals {approvals!r}", scoped, expected))
        for scope in [".", "../src", "/src", "src//file", "src\\file", "src/*", "src/é",
                      "src/ file", "src/file.", "src/.GIT/config", "src/AUX .txt", "src/com9"]:
            cases.append((f"write scope {scope!r}", dict(plan, tasks=[dict(task, writes=[scope])]), False))
        for field in ("reads", "writes"):
            for count, expected in [(64, True), (65, False)]:
                scoped = dict(task, reads=[], writes=[])
                scoped[field] = [f"src/path{i}" for i in range(count)]
                cases.append((f"{field}: {count} scopes", dict(plan, tasks=[scoped]), expected))
            for length, expected in [(1024, True), (1025, False)]:
                scoped = dict(task, **{field: ["a" * length]})
                cases.append((f"{field}: {length}-byte ASCII scope", dict(plan, tasks=[scoped]), expected))
        tasks = [dict(task, id=f"T{i}") for i in range(41)]
        for mode, parallel, dispatches in [("Lite", 1, 1), ("Standard", 4, 12), ("Orchestra", 10, 40)]:
            full = dict(plan, mode=mode, max_parallel=parallel,
                        max_dispatches=dispatches, tasks=tasks[:dispatches])
            cases.extend([
                (f"{mode} at ceilings", full, True),
                (f"{mode} over parallel cap", dict(full, max_parallel=parallel + 1), False),
                (f"{mode} over dispatch cap", dict(full, max_dispatches=dispatches + 1), False),
            ])
        for budget in range(1, 41):
            limited = dict(plan, mode="Orchestra", max_dispatches=budget, tasks=tasks[:budget])
            cases.extend([
                (f"at task budget {budget}", limited, True),
                (f"over task budget {budget}", dict(limited, tasks=tasks[:budget + 1]), False),
            ])

        result = subprocess.run(
            [node, "-e", """
const fs = require("node:fs");
const Ajv = require(process.argv[1]);
const ajv = new Ajv({strictTypes: false});
const validate = ajv.compile(JSON.parse(fs.readFileSync(process.argv[2], "utf8")));
for (const [name, input, expected] of JSON.parse(fs.readFileSync(0, "utf8"))) {
    if (validate(input) !== expected) {
        console.error(name, "expected", expected, validate.errors);
        process.exitCode = 1;
    }
}
""", ajv.stdout.strip(), str(SCHEMA)],
            input=json.dumps(cases), capture_output=True, text=True, check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
