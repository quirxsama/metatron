# Local Metatron MCP

Build with `cargo build --offline --locked -p metatron-mcp`. Configure the
local MCP client to start:

```text
metatron-mcp <checkpoint-directory> <observer|conductor> <run-id> <backend> <worktree> <sha1|sha256>
```

Pass the existing private checkpoint directory, not `checkpoint.json`. The
trusted launcher must independently verify the backend, worktree and object
format and supply the expected run identity. Do not take these values from an
RPC message or from the checkpoint itself. Use separate processes/pipes for
different principals; anyone who can write to a conductor's stdin has its ledger
authority. There is no remote transport or worker channel.

The observer advertises `status` only. The conductor also advertises `reserve`,
`pause`, `resume`, `cancel`, and `retry`. Every mutation requires
`expectedRevision`; `reserve` and `retry` also require a `task` ID. `status`
optionally accepts `task`. Its task state is the core lifecycle state, whereas
`ready` is the next eligible reservation batch; an unbound reservation can have
task state `ready` without being eligible for another reservation.

A successful mutation returns the published revision, not a host result.
Reservation consumes ledger capacity but does not start a worker. Pause does
not stop attempts, and cancel does not stop workers or release scopes. A fresh
process sees the core recovery fence for outstanding work. On `stale_revision`,
reread status before submitting a new decision. On `durability_uncertain`, use
status to inspect the checkpoint and reconcile through the trusted driver
before starting a new conductor process. The current process rejects further
mutations on that outcome.

The server accepts one JSON-RPC message per newline-terminated frame, at most
16 KiB excluding the newline. JSON allows at most 64 nested objects or arrays
and rejects duplicate keys and invalid Unicode, including in opaque extensions.
Request IDs are strings of at most 128 UTF-8 bytes or integers in the
interoperable JSON range. An ID correlates a request with its response; it is
not a deduplication key. If a mutation response is lost, reread the checkpoint
status and reconcile the prior outcome before submitting any new command. Do
not replay the mutation blindly. Control tool errors use `isError` and a static
code in `structuredContent`; the server does not echo checkpoint events or
storage errors.

Legacy `2025-11-25` uses `initialize`, then `notifications/initialized`;
`ping` can precede or occur during initialization. Modern `2026-07-28` uses
stateless `server/discover` (also accepted without a version) and version
metadata at `params._meta["io.modelcontextprotocol/protocolVersion"]` on every
tool request. A process cannot switch families after accepting one.
