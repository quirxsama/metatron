# Sable Hollow: Community v4 vs plain OpenCode

[Follow-up with overlapping reviews](OPT-REPORT.md): the build order
reversed and neither team delivered in that pair.

13 December 2026, Linux, OpenCode 2.5.0, Community `11bfdad` plus the
timeout option in this change. **Community delivered; both generated
sites passed the required browser checks.** No end-to-end speed ratio is
available because the plain team's second reviewer returned invalid JSON.

## Matched work

This was a team comparison, not team versus solo. Both used
`opencode-go/deepseek-v4.1-flash` for the lead, three parallel file owners
and independent reviews. The same machine ran the arms sequentially, with
fresh private servers and directories. Project JSON SHA-256 in all runs:
`9f148e6e50bcbe1851b181cc8a395def974e0dbf89958ffda817363c7fcf762e`.
The lead prompt hashes also matched. The same brief, assets and task were
embedded in both runs. Worker prompts were not byte-identical: each team
received its own lead response and Community added its compiled role contract.
The control used no Metatron CLI, Git integration, routing or ledger.

At 420 s per parallel wait group, control timed out on HTML after 438.46 s
overall and Community on CSS after 439.76 s. Both completed only three of
four requests. Missing counters preclude total usage. We kept these
[original failures](pilot-420.json), then reversed the order and extended
both deadlines to 1,200 s per group for a [second pair](pilot-1200.json).
Community also shared the start of the second run with a 14 s local driver
unit test. No generated files were repaired or exchanged.

### Second pair: through the first three complete files

| Setup, lead and three workers | Plain | Community |
|---|---:|---:|
| Seconds to files, including Git work where applicable | 570.35 | 341.64 |
| Common overlap of three outstanding requests, seconds | 174.86 | 171.33 |
| Input | 60,652 | 64,791 |
| Output | 16,309 | 16,444 |
| Reasoning | 135,506 | 99,169 |
| Cache read / write | 2,048 / 0 | 1,024 / 0 |

Community reached this milestone 228.71 s earlier (40.1% less elapsed
time), with 6.8% more input and 26.8% fewer reported reasoning tokens.
Most of the difference was in JavaScript: 553.3 vs 288.1 s, and 77,189 vs
36,298 reasoning tokens. Community CSS was slower (314.9 vs 291.4 s).
The overlap was similar. One pair cannot attribute this to the scheduler:
model variation, cache state, lead output and provider load were uncontrolled.

### Through each arm's stopping point

| Metric | Plain | Community |
|---|---:|---:|
| Requests with matching assistant model | 6/6 | 8/8 |
| Elapsed seconds before cleanup | 822.67 | 1,886.61 |
| Input | 101,603 | 146,635 |
| Output | 16,385 | 16,605 |
| Reasoning | 170,681 | 329,912 |
| Cache read / write | 3,584 / 0 | 18,048 / 0 |
| Submitted prompt bytes | 304,075 | 485,151 |
| Verified delivery | No | `da1f6835f44fa70f8282f421df7d5452a84c6626` |

Plain passed HTML review, then received tool-call markup instead of a CSS
verdict. Neither driver accepts that as approval. Community passed all
three reviews, the merge check and joint review. The different amounts of
completed work rule out comparing the totals as delivery efficiency.
Token fields are host counters, not a bill. Upstream model and cost unknown.

## Browser verification

The control files were copied byte-for-byte over their starter in a separate
inspection directory after the run stopped; this did not grant approval.
The initial check incorrectly compared rendered uppercase text to the
literal count label. Ten control failures were caused by this assertion.
We changed the comparison to DOM text and reran **both** sites unchanged.

Chromium 159 at [390×844 and 1366×900](browser-results.json), then
[320×844 and 1440×900](additional-widths.json) with only viewport sizes
changed, gave the same counts per pair: Community 57 passed, plain 56
passed and one advisory (20×20 accessible-filter checkbox below the 24 px
heuristic). Three mobile-only checks skipped on desktop. No hard failures.
Coverage includes rendering, filtering, sorting, persistence, Escape and
focus return, dialog-to-planner handoff, invalid party size, saving,
restoring, clearing, overflow and network checks. This is not a complete
accessibility audit or a subjective design rating.

## Decision

Use Community for this bounded, fresh static-site workflow when verified
handoffs matter. Its four sequential reviews took 1,532.57 s (81.2% of
elapsed time). The next experiment should parallelize only the independent
file reviews, retain joint acceptance, and measure repeated counterbalanced
pairs with a predefined budget. Avoid extrapolating to arbitrary codebases.

## Reproduction

Build the [driver](../../docs/team.md) first. Each command below starts
paid sessions; use separate unused paths under an existing canonical parent.

```sh
d=benchmarks/site-team
m=opencode-go/deepseek-v4.1-flash
python3 scripts/team.py "$d/BRIEF.md" "$PWD/community-run" --starter "$d/starter" \
  --files index.html style.css app.js --check "$d/check" --turn-timeout 1200 --allow-paid "$m"
python3 "$d/control.py" "$PWD/control-run" --turn-timeout 1200 --allow-paid "$m"
python3 "$d/compare.py" control-run community-run
```
