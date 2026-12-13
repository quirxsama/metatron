# Sable Hollow paired pilot

Amendment after both arms timed out during parallel generation: retain
that pair, then run a separate pair in reverse order with `--turn-timeout
1200` for both. Do not pool pairs or fill missing counts from another run.

One pair, randomized order (control first), sequential on one machine, fresh
output and OpenCode server per arm. Same project JSON, model, tool restrictions,
lead request, three concurrent file assignments, per-file independent reviewers,
browser checks and joint reviewer. At most eight turns per arm, 420 s per
wait group. No retry, manual repair or selection among generated variants.
The control uses plain Python coordination and the shared transport. Community
adds compiled role instructions, routing, journal, Git and verification gates.
Each team has its own lead response. Record failures at the first failed gate;
the control collects all file verdicts, Community may stop earlier.

Measure monotonic setup through verdict before cleanup, time to validated files,
role timings, request bytes and each reported token counter separately. Compare
delivery speed only when both pass. Inspect rejected artifacts separately,
without editing them. Unknowns stay null. Provider caches, stochastic responses
and service load are uncontrolled. This is not a statistical speed estimate.

## Pipelined follow-up

Keep the original trials intact. Run the updated Community driver first,
then the plain control sequentially at 1,200 seconds. The new driver times
each request from submission, not the whole batch. Its file reviews can
overlap generation; a malformed verdict can incur a single new session
per target (12 turns maximum vs 8 control). The control is unchanged.
Use role labels rather than the first four responses to measure generation,
and never sum overlapping review durations as elapsed time. Report total
elapsed time, time to files, per-stage counters and acceptance independently.
This evaluates a bundle of changes; it cannot isolate scheduling effects.
