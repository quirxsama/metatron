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
