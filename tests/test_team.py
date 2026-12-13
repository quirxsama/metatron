"""Run the actual CLI, bridge, linked worktrees and gate without a provider."""
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from team import Team, MODEL, artifact, verdict


class Host:
    def __init__(self):
        self.roots = {}
        self.requests = {}

    def create(self, session, root):
        self.roots[session] = root
        return self.state(session)

    def delete(self, session):
        del self.roots[session]

    def state(self, session):
        provider, model = MODEL.split("/")
        return dict(session=session, root=str(self.roots[session]), provider=provider, model=model,
                    busy=False, outcome="completed" if session in self.requests else None)

    def prompt(self, session, text):
        if session in self.requests:
            raise AssertionError("duplicate admission")
        self.requests[session] = text
        return "prm_" + session

    def result(self, session):
        prompt = self.requests[session]
        if prompt.startswith("Independently"):
            content = '{"accepted": true, "reason": "fixture"}'
        elif prompt.startswith("Coordinate"):
            content = "Keep files independent"
        else:
            content = "```txt\n" + self.roots[session].name + "\n```"
        return dict(model=MODEL, message_id="msg_" + session, tokens=None, text=content)


class TeamTest(unittest.TestCase):
    def test_negative_verdict_is_final_and_malformed_retry_is_bounded(self):
        self.assertFalse(verdict('{"accepted":false,"reason":"missing controls"}'))
        for bad in ['{"accepted":1,"reason":"yes"}', '{"accepted":true}', '[]',
                    '{"accepted":true,"reason":" "}', 'not JSON']:
            with self.assertRaises(ValueError):
                verdict(bad)
        with tempfile.TemporaryDirectory() as tmp:
            team = Team(Path(tmp)/"run", "Data", ["a.txt","b.txt"], {},
                        ROOT/"target/debug", "/usr/bin/true")
            team.results["review"] = "invalid"
            team.turns["review"] = {"retry":True}
            with self.assertRaises(ValueError):
                team.finish_review("review","head")

    def test_review_overlaps_workers_and_only_invalid_verdict_is_retried(self):
        class Delayed(Host):
            def __init__(self):
                super().__init__()
                self.polls = 0
                self.reviews = []

            def state(self, session):
                state = super().state(session)
                if session in self.requests and self.roots[session].name == "worker-1":
                    self.polls += 1
                    state["busy"] = self.polls < 3
                return state

            def prompt(self, session, text):
                if text.startswith("Independently"):
                    self.reviews.append((session, text, self.polls))
                return super().prompt(session, text)

            def result(self, session):
                r = super().result(session)
                if self.reviews and session == self.reviews[0][0]:
                    r["text"] = '{"accepted":true,"accepted":false}'
                return r

        with tempfile.TemporaryDirectory() as tmp:
            team = Team(Path(tmp)/"run", "Keep labels.", ["a.txt","b.txt","c.txt"],
                        {"icon.svg":"<svg>large fixture</svg>"}, ROOT/"target/debug", "/usr/bin/true")
            team.client = Delayed()
            team.run()
            reviews = team.client.reviews
            self.assertEqual(len(reviews), 5)
            self.assertLess(reviews[1][2], 3)
            self.assertNotIn("large fixture", reviews[0][1])
            self.assertIn("large fixture", reviews[-1][1])
            self.assertEqual(len(team.client.requests), 9)

    def test_invalid_json_artifact_stops_before_its_review(self):
        with tempfile.TemporaryDirectory() as tmp:
            team = Team(Path(tmp)/"run", "Data", ["a.json","b.json"], {},
                        ROOT/"target/debug", "/usr/bin/true")
            team.client = Host()
            with self.assertRaises(ValueError):
                team.run()
            self.assertEqual(len(team.client.requests), 3)

    def test_only_a_single_file_can_be_materialized(self):
        for bad in ["plain", "```js\nx\n```\nnotes", "```\nx\n```\n```\ny\n```",
                    "```\n\ufeffx\n```", "```\n" + "x" * 24576 + "\n```"]:
            with self.assertRaises(ValueError):
                artifact(bad)

    @unittest.skipUnless((ROOT / "target/debug/metatron-team-bridge").exists(), "Build CLI binaries first")
    def test_three_real_ledgers_and_independent_check(self):
        for passed in [True, False]:
            with self.subTest(passed=passed), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp) / "project"
                files = ["one.txt", "two.txt", "three.txt"]
                team = Team(root, "Write the three labels.", files, {},
                            ROOT / "target/debug", "/usr/bin/true" if passed else "/usr/bin/false")
                team.client = Host()
                if passed:
                    team.run()
                else:
                    with self.assertRaisesRegex(ValueError, "Joint check failed"):
                        team.run()
                self.assertEqual((root / "delivery.json").exists(), passed)
                self.assertEqual(len(team.client.requests), 7 + int(passed))
                for i, name in enumerate(files):
                    self.assertEqual((team.joined / name).read_text(), f"worker-{i}\n")
                    self.assertFalse((team.source / name).exists())
