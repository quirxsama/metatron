# Community team driver (Linux)

Use this source-checkout driver to generate a **fresh** project with 2–10
independent static files and a shared contract. It uses the real Community
CLI, not the portable skill. Existing repositories and dependent edits use
the [operator workflow](../README.md#community-40-operator-led-linux-workflow).

Requirements: Python 3.11+, Git at `/usr/bin/git`, Cargo, OpenCode 2.5.0
with `opencode-go/deepseek-v4.1-flash` configured, and an owner-supplied
executable acceptance check. From the repository root:

```sh
cargo build --release --locked -p metatron-cli --bins
printf '%s\n' 'Write just NORTH in north.txt and SOUTH in south.txt, one line each. No punctuation or other text.' > labels.txt
python3 scripts/team.py labels.txt labels-preview --files north.txt south.txt \
  --check scripts/check-team-smoke.py
```

This creates a disposable project and prints each candidate session, compiled
prompt size and policy digest. The default is **zero model calls**. To start a
separate paid project use an unused output directory:

```sh
python3 scripts/team.py labels.txt labels-run --files north.txt south.txt \
  --check scripts/check-team-smoke.py \
  --allow-paid opencode-go/deepseek-v4.1-flash
```

The default deadline is 420 seconds per request. `--turn-timeout 1200`
allows longer generation and reviews, not a total run or spend limit.
See the [paired site trial](../benchmarks/site-team/REPORT.md).

For a real project replace the brief, names and check. `--starter DIR` copies
flat UTF-8 files as immutable input. Only simple names ending in `.html`,
`.css`, `.js`, `.json`, `.md`, `.txt` or `.svg` are supported. Keep the brief
and starter under 32 KiB each. Only share material intended for the provider.
Each worker returns one file of at most 24 KiB. Tools are denied. The parent
creates the files and detached commits, not the model. The 8 KiB versioned
worker contract is hash-checked independently of the shared brief and lead
design; the combined request is preflighted at 96 KiB. Metrics include the
hash and byte count of each complete request.

For N files, the normal path submits 2N+2 prompts: one design, N concurrent
workers, N independent file reviews, one final review. As each worker finishes,
its file passes the encoding and size gate, a format check (strict JSON or
Node.js module syntax for `.js`, requiring `node` on PATH), and a Git blob
comparison. Its reviewer can start while other workers are busy. The driver
preserves the original file order for the merge and joint review. Text,
Markdown, CSS and JSON reviewers receive hashes instead of the starter SVG
bodies. Active markup, JavaScript and the joint review retain full context.
All file reviews are still mandatory. A malformed verdict gets at most one
fresh review of that same commit, up to 3N+3 total prompts. A valid rejection
is final. `metrics.json` identifies the review target and any retry.

The coordinator and all
reviewers use the same model as the workers, with separate session identities.
This is separation of sessions, not independent humans or providers.
The owner controls the Python process, both binaries, the local server and
the check. The bridge's private stdin is an authority boundary; never expose
it to models or feed it untrusted RPC replies. The owner check receives one
argument (absolute path to the detached merge), runs for at most 90 seconds,
and must return zero without modifying the candidate. Treat generated files
as untrusted; use a browser sandbox when testing them.

Only `delivery.json` marks acceptance. `product/` alone can be a rejected
candidate. Compare `delivery_commit` with `git -C product rev-parse HEAD`
and verify the checkout is clean before using it. `acceptance.log` records
the joint check. `metrics.json` holds monotonic offsets and reported usage;
unavailable cost and upstream identity remain null. Raw responses, starter,
request, generated files and local journals remain in the private project.
On failure preserve that directory for inspection. No worker retries,
publication, or in-place resume; rerunning with a new output spends again.
