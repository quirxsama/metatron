# Site team: overlapping review pilot

13 December 2026. **Neither team delivered.** The plain team finished
the three files first. Its second review (CSS) returned an unparseable
JSON verdict, stopping the control before JavaScript review. For
Community at `921302d`, a valid CSS rejection is a failed gate, not a malformed answer
eligible for retry. There was no joint review. The following inspection
used byte copies of the first worker outputs alongside the original starter,
without edits. It does not override that gate.

## Paired results

[Recorded counts, timings and output hashes](opt-1200.json). Same machine,
Community first, then plain, fresh directories, 1,200 s timeout setting.
Project request bytes and lead prompt hashes matched. All 13 calls reported
`opencode-go/deepseek-v4.1-flash`. Worker instructions differed by role
contract and generated lead advice as in the [original pilot](REPORT.md).
Only Community used the new scheduling, context and verdict handling.
No retries occurred. Upstream identity and billed cost remain unknown.

| Through three files (lead + three workers) | Plain | Community |
|---|---:|---:|
| Elapsed seconds | 480.56 | 1,087.29 |
| Input tokens | 61,088 | 65,877 |
| Output tokens | 16,033 | 14,782 |
| Reasoning tokens | 81,750 | 184,178 |
| Cache read / write | 2,048 / 0 | 512 / 0 |

Community took 606.73 s longer (2.26×) to reach the common milestone.
The clock includes concurrent reviews, whereas the build token counts
exclude them. JavaScript alone reported 116,796 reasoning tokens in
Community, more than the entire control build. In the previous pair
Community reached three files first (341.64 vs 570.35 s). The reversal
does not isolate scheduling effects from generation variance, overlapping
provider load or cache state. This is not a demonstrated speedup.

| Through different stopping points | Plain | Community |
|---|---:|---:|
| Requests | 6 | 7 |
| Elapsed seconds | 769.46 | 1,758.88 |
| Input tokens | 103,279 | 125,058 |
| Output tokens | 16,135 | 14,917 |
| Reasoning tokens | 109,708 | 290,851 |
| Cache read / write | 2,560 / 0 | 1,280 / 0 |
| Post-run browser score | 98 | 98 |

Neither stop time measures time to accepted delivery. Both sites passed
56 checks, skipped three and missed the mobile tap-target heuristic.
The control flagged a 20 × 20 checkbox; Community also flagged a
343 × 22 link. Both had zero hard browser failures. This automated
score does not assess visual preference or replace independent review.

## What overlapped

Seconds from the start of the Community run, rounded:

| File | Worker request | Review request | Decision |
| --- | ---: | ---: | --- |
| HTML | 26–394 | 394–551 | Accept |
| CSS | 26–398 | 398–642 | Reject |
| JavaScript | 26–1,087 | 1,087–1,757 | Accept |

HTML and CSS review both finished while JavaScript was still being built.
This demonstrates overlap, not the time a sequential run would have taken.
The last review alone took 669.63 s and reported 62,493 reasoning tokens.
It started after the CSS rejection was available. A delivery-only run could
avoid starting that review once a definitive rejection has been received.
Doing so would sacrifice diagnostic coverage of the remaining file.

## Checking the rejection

`check` scored the assembled site 98/100 (56 passes, one soft failure,
three skips, no hard failures). Its mobile target heuristic flags controls
under **24 px**. The [brief](BRIEF.md) requires **44 × 44 px** navigation
links. A high score therefore does not establish compliance.

In a separate Chromium inspection, `getBoundingClientRect()` on `nav a`
at both 390 × 844 and 1366 × 900 returned `Trails` 40.8125 × 44,
`Plan a hike` 83.5 × 44 and `Safety` 47.96875 × 44 CSS pixels.
Only `Trails` supports the reviewer's navigation finding. The reviewer
also placed the hero link on a dark header. The actual link is inside
`main`, with a computed 3 px pine outline and transparent ancestors over
the light body (`#f7f2e7`). The claimed pine-on-pine focus failure did
not reproduce. Future runs should supply measured layout evidence to
reviewers rather than asking them to infer the rendered DOM from CSS.
