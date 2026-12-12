# OpenCode SDK 1.19.3 — offline capability audit

Read-only, offline. Evidence paths are relative to `$SDK = /home/quirxkaan/.opencode/node_modules/@opencode-ai/sdk/dist`:
`v1/X` = `$SDK/gen/X`, `v2/X` = `$SDK/v2/gen/X`.
Artifacts: `@opencode-ai/sdk` 1.19.3, `@opencode-ai/plugin` 1.19.3 (`~/.opencode/package.json` pins plugin 1.19.3; plugin pins sdk 1.19.3), `opencode --version` = **v2.5.0**. No live call was made.

## 1. Capability matrix

| Capability | v1 (`@opencode-ai/sdk`) | v2 (`@opencode-ai/sdk/v2`) | Evidence |
|---|---|---|---|
| Create session | `session.create` body `{parentID?,title?}` | `v2.session.create` body `{id?,agent?,model?,location?}` | `v1/sdk.gen.d.ts:114` / `v1/types.gen.d.ts:1811`; `v2/sdk.gen.d.ts:1647` / `v2/types.gen.d.ts:9696` |
| Send prompt | blocking, returns full answer | admission only, answer via events | `v1/types.gen.d.ts:2281`; `v2/types.gen.d.ts:9903` |
| Streaming | SSE `/event` | SSE `/api/event` + `/api/session/{id}/event` (durable, resumable) | `v1/types.gen.d.ts:3366`; `v2/types.gen.d.ts:11099,10152` |
| Per-session model | no (session has no model field) | yes, `ModelRef` at create + `switchModel` | `v1/types.gen.d.ts:465`; `v2/sdk.gen.d.ts:1647,1681` |
| Per-prompt model | yes `{providerID,modelID}` | **no** (only via `switchModel`) | `v1/types.gen.d.ts:2247`; `v2/types.gen.d.ts:2237` |
| Per-prompt tool allowlist | yes `tools?: {[k]:boolean}` | **no field found** | `v1/types.gen.d.ts:2254` |
| Abort | `session.abort` → `boolean` | `v2.session.interrupt` → `204 void` | `v1/types.gen.d.ts:2059`; `v2/types.gen.d.ts:10211` |
| Session usage totals | **absent** from `Session` | `cost`, `tokens{}` on `SessionV2Info` | `v1/types.gen.d.ts:465`; `v2/types.gen.d.ts:3197` |
| Per-message usage | `AssistantMessage.cost/tokens` | `SessionMessageAssistant.cost?/tokens?` | `v1/types.gen.d.ts:213`; `v2/types.gen.d.ts:3381` |
| Permissions | `permission.asked` + `permission.reply` | `permission.v2.asked` + session-scoped reply + pre-evaluate | `v2/types.gen.d.ts:5780,2479`; `v2/sdk.gen.d.ts:1590` |
| Agent/subagent selection | per-prompt `agent?: string` | per-session `agent?` + `switchAgent` | `v1/types.gen.d.ts:2251`; `v2/sdk.gen.d.ts:1672` |
| Per-session cwd | `?directory=` query per call | `location: LocationRef` at create | `v1/types.gen.d.ts:1817`; `v2/types.gen.d.ts:2408` |
| Auth | none required by shape | none required by shape | `v2/core/types.gen.d.ts:26`; `opencode serve --help` lists only hostname/port/cors/service/stdio |

**Current surface.** Both routers are mounted and neither carries `@deprecated` (`grep -rn deprecated` finds only `permission.respond`, `mode`, `share`, layout flags). `opencode serve` self-describes as "Start the v2 API and web server" (`opencode serve --help`, DESCRIPTION). v2 is the surface with durable events, session-scoped agent/model and permission v2 → **target v2 for Metatron**; v1 is the only path with per-prompt model/tools and blocking completion.

## 2. Signatures (exact)

**Construction** — `v2/client.d.ts:7`
```ts
export declare function createOpencodeClient(config?: Config & { directory?: string; experimental_workspaceID?: string }): OpencodeClient;
// Config (v2/client/types.gen.d.ts:6) = RequestInit + CoreConfig (v2/core/types.gen.d.ts:21):
//   baseUrl?, fetch?, headers?: RequestInit["headers"] (:38), auth?: AuthToken | ((a: Auth) => Promise<AuthToken>|AuthToken) (:26),
//   responseStyle?: "data"|"fields", throwOnError?
```
v1 entry: `createOpencodeClient(config?: Config & { directory?: string })` — `client.d.ts:5`.

**Create / prompt / abort**
```ts
// v2/sdk.gen.d.ts:1647
create(parameters?: { id?: string; agent?: string; model?: ModelRef; location?: LocationRef }): RequestResult<V2SessionCreateResponses, V2SessionCreateErrors>
// v2/types.gen.d.ts:9738  -> 200: { data: SessionV2Info }

// v2/sdk.gen.d.ts:1690
prompt(parameters: { sessionID: string; id?: string; prompt?: PromptInput; delivery?: "steer" | "queue"; resume?: boolean }): RequestResult<V2SessionPromptResponses, V2SessionPromptErrors>
// v2/types.gen.d.ts:9903  -> 200: { data: SessionInputAdmitted }   // admittedSeq, id, sessionID, prompt, delivery, timeCreated, promotedSeq?

// v2/sdk.gen.d.ts:1745
interrupt(parameters: { sessionID: string }): RequestResult<V2SessionInterruptResponses, V2SessionInterruptErrors>  // 204: void; doc: "Idle interruption is a no-op"

// v1/sdk.gen.d.ts:174 (blocking)
prompt(options: Options<SessionPromptData>) : RequestResult<SessionPromptResponses, SessionPromptErrors>
// v1/types.gen.d.ts:2281 -> 200: { info: AssistantMessage; parts: Array<Part> }
// v1/sdk.gen.d.ts:150 -> abort -> 200: boolean (v1/types.gen.d.ts:2059)
```
Payload types: `PromptInput = { text: string; files?: Array<PromptInputFileAttachment>; agents?: Array<PromptAgentAttachment> }` (`v2/types.gen.d.ts:2237`); `ModelRef = { id: string; providerID: string; variant?: string }` (`:2403`); `LocationRef = { directory: string; workspaceID?: string }` (`:2408`).

**Model / agent switching**
```ts
switchModel(parameters: { sessionID: string; model?: ModelRef })      // v2/sdk.gen.d.ts:1681
switchAgent(parameters: { sessionID: string; agent?: string })        // v2/sdk.gen.d.ts:1672
model.list({ location?: {directory?,workspace?} })                    // v2/sdk.gen.d.ts:1785 -> Array<ModelV2Info>
agent.list(...)                                                       // v2/sdk.gen.d.ts:1519 -> { location: LocationInfo; data: Array<AgentV2Info> }
```

**Events**
```ts
// v2/sdk.gen.d.ts:1736
events(parameters: { sessionID: string; after?: string }): Promise<ServerSentEventsResult<V2SessionEventsResponses>>
// v2/types.gen.d.ts:10177 -> 200: { id: string; event: string; data: SessionDurableEventStream }
// v2/types.gen.d.ts:2341 -> SessionDurableEventStream = string   // JSON must be decoded client-side
// v2/sdk.gen.d.ts:2049 -> Event2.subscribe(): SSE GET /api/event -> 200: V2Event  (v2/types.gen.d.ts:2340)
// v1/sdk.gen.d.ts:375 -> Event.subscribe(): SSE GET /event -> Event  (v1/types.gen.d.ts:3366)
// SSE frame: StreamEvent<TData> = { data: TData; event?: string; id?: string; retry?: number }  (v2/core/serverSentEvents.gen.d.ts:62)
```

**Terminal / part / tool / error events** (`v2/types.gen.d.ts`)
| Kind | Type | Constructor fields |
|---|---|---|
| assistant message | `MessageUpdated` `:4341` | `{type:"message.updated", data:{sessionID, info: Message}}` |
| assistant part | `MessagePartUpdated` `:4375` | `{type:"message.part.updated", data:{sessionID, part: Part, time}}` |
| text delta | `SessionNextTextDelta` `:4411` | `data:{sessionID, assistantMessageID, textID, delta}` |
| tool called | `SessionNextToolCalled` `:3750` | `data:{callID, tool, input, provider:{executed, metadata?}}` |
| tool progress/ok/fail | `:3777`, `:3800`, `:3829` | `structured`, `content: LlmToolContent[]`, `error: SessionErrorUnknown` |
| step started | `SessionNextStepStarted` `:3600` | `data:{agent, model: ModelRef, snapshot?}` |
| step ended | `SessionNextStepEnded` `:3621` | `data:{finish, cost, tokens{...}, snapshot?, files?}` |
| step failed | `SessionNextStepFailed` `:3652` | `data:{error: SessionErrorUnknown}` |
| error | `SessionError` `:4527` | `data:{sessionID?, error?: ProviderAuthError|UnknownError|MessageOutputLengthError|MessageAbortedError|StructuredOutputError|ContextOverflowError|ContentFilterError|ApiError}` |
| completion | `SessionIdle` `:5044` | `data:{sessionID}` |

**Permission surface**
```ts
// event answered by the client:
EventPermissionV2Asked = { type:"permission.v2.asked"; properties:{ id, sessionID, action, resources: string[], save?: string[], metadata?, source?: PermissionV2Source } }   // :5780
EventPermissionAsked    = { type:"permission.asked";    properties:{ id, sessionID, permission, patterns, metadata, always, tool? } }                                              // :5900 (legacy)
PermissionV2Source = { type:"tool"; messageID: string; callID: string }   // :2474
PermissionV2Reply  = "once" | "always" | "reject"                          // :2479
// answer, session-scoped:
reply(parameters: { sessionID: string; requestID: string; reply?: PermissionV2Reply; message?: string })   // v2/sdk.gen.d.ts:1590
// answer, global/legacy:
reply(parameters: { requestID: string; reply?: "once"|"always"|"reject"; message?: string })               // v2/sdk.gen.d.ts:880
// pre-evaluate policy without a model turn:
create(parameters: { sessionID: string; id?: string; action?: string; resources?: string[]; save?: string[]; metadata?; source?: PermissionV2Source; agent?: string })  // v2/sdk.gen.d.ts:1564
//   -> { data: { id: string; effect: PermissionV2Effect } }  (v2/types.gen.d.ts:10859)
// rulesets: PermissionV2Ruleset = Array<{ action: string; resource: string; effect: PermissionV2Effect }>   // :3179 ; PermissionV2Effect = "allow"|"deny"|"ask"  // :3178
// v1: PermissionRuleset = Array<{ permission: string; pattern: string; action: "allow"|"deny"|"ask" }>       // :58
```
Also `question.asked` → `session.question.reply/reject` (`v2/sdk.gen.d.ts:1611`) is a second client-answered interrupt. Server-side approval is possible via config/rulesets and `opencode --auto` ("Auto-approve permissions that are not explicitly denied").

**Usage / telemetry**
```ts
SessionV2Info = { id, parentID?, projectID, agent?, model?: ModelRef, cost: number, tokens: { input, output, reasoning, cache: { read, write } }, time: { created, updated, archived? }, title, location: LocationRef, subpath?, revert? }  // :3197  (per session)
SessionMessageAssistant = { type:"assistant", agent: string, model: ModelRef, cost?: number, tokens?: {input,output,reasoning,cache{read,write}}, finish?: string, error?: SessionErrorUnknown, content: [...] }  // :3381 (per message)
AssistantMessage (v1) = { modelID, providerID, cost, tokens: { total?, input, output, reasoning, cache{read,write} }, time:{created, completed?}, finish?, mode, agent }  // v1/types.gen.d.ts:213 (per message)
```
No field distinguishes requested from actually served upstream model; `model`/`modelID` is the resolved model, `provider` routing identity is not exposed.

**Agent / subagent / skills**
```ts
AgentV2Info = { id: string; model?: ModelRef; request: ProviderRequest; system?: string; description?: string; mode: "subagent"|"primary"|"all"; hidden: boolean; color?: AgentColor; steps?: number; permissions: PermissionV2Ruleset }  // :3185
SkillV2Info = { name, description?, slash?, location, content }        // :4219  (list only; no session/prompt skill selector found)
v1 Agent  = { name, description?, mode, native?, hidden?, topP?, temperature?, permission: PermissionRuleset, model?: {modelID, providerID}, variant?, prompt?, options, steps? }  // v1/types.gen.d.ts:1949
Session.parentID / SessionV2Info.parentID → subagent session tree; ExperimentalCapabilities = { backgroundSubagents: boolean }  // :1759
```

**Errors**
```ts
RequestResult<TData, TError, ThrowOnError, "fields"> // default: {data, request, response} | {error, request, response}  (v2/client/types.gen.d.ts:68)
V2SessionPromptErrors  = { 400: InvalidRequestError; 401: UnauthorizedError; 404: SessionNotFoundError; 409: ConflictError }   // :9884
V2SessionCreateErrors  = { 400: InvalidRequestError; 401: UnauthorizedError }                                                  // :9727
v1 SessionPromptErrors = { 400: BadRequestError; 404: NotFoundError }                                                          // v1/types.gen.d.ts:2270
InvalidRequestError = { _tag:"InvalidRequestError"; message; kind?; field? }  // :38 ; SessionNotFoundError = { _tag, sessionID, message } // :2232
MessageAbortedError = { name:"MessageAbortedError"; data:{ message } }        // :172  (in-message abort signal, not an HTTP status)
```
Abort reliability: v1 returns a `boolean`, v2 returns `204` and documents idle-interrupt as a no-op — neither reports whether a turn was actually cancelled. The only reliable termination evidence in v2 is `session.idle` plus (`finish` on `step.ended` or `error: MessageAbortedError` on the message).

## 3. Rust adapter contract (v2 surface)

| Adapter op | SDK call | Request type | Response type |
|---|---|---|---|
| `create_worker_session` | `v2.session.create` (`v2/sdk.gen.d.ts:1647`) | `{ id?, agent?, model: ModelRef, location: LocationRef }` | `V2SessionCreateResponses["200"]["data"]` = `SessionV2Info` |
| `prompt` | `v2.session.prompt` (`:1690`) | `{ sessionID, prompt: PromptInput, delivery?: "steer"\|"queue", resume?: boolean }` | `V2SessionPromptResponses["200"]["data"]` = `SessionInputAdmitted` |
| `stream_events` | `v2.session.events` (`:1736`) or `v2.event.subscribe` (`:2049`) | `{ sessionID, after?: string }` | `ServerSentEventsResult<V2SessionEventsResponses>` → frames `{id, event, data: string}`; global → `V2Event` |
| `abort` | `v2.session.interrupt` (`:1745`) | `{ sessionID }` | `204 void` (assert via `session.idle`, not the return) |
| `usage` | `v2.session.get` (`:1664`) + `v2.session.messages` (`:1762`) | `{ sessionID }` / `{ sessionID, limit?, order?, cursor? }` | `SessionV2Info` (session totals) / `SessionMessageAssistant{model,cost?,tokens?}` per message |
| `capabilities` | `v2.agent.list` (`:1519`), `v2.skill.list` (`:2036`), `v2.model.list` (`:1785`), `v2.provider.list` (`:1798`), `experimental.capabilities.get` (`:100`) | `{ location?: {directory?,workspace?} }` | `AgentV2Info[]`, `SkillV2Info[]`, `ModelV2Info[]`, `ProviderV2Info[]`, `{ backgroundSubagents: boolean }` |
| (sync helper) | `v2.session.wait` (`:1710`) | `{ sessionID }` | `204 void` — blocks until agent loop idle |

Not exposed by the host (must be probed live): per-prompt model/tools override in v2, per-session skill enablement, served-upstream model identity, durable-frame JSON schema, abort acknowledgement.

## 4. Gaps / unknowns

Rows 1, 2, 4 and 6 are resolved by the live probe in §5; rows 3, 5 and 7–10 still need one model turn.

| # | Gap | Blocking | Smallest live probe |
|---|---|---|---|
| 1 | Are v1 (`/session*`) and v2 (`/api/session*`) the same store? Do v1 session IDs work on v2 and vice versa? | **blocking** (decides adapter surface) | Start local server, `POST /api/session`, then `GET /session/{thatId}` and compare; one create + two GETs. |
| 2 | Is `data` in `/api/session/{id}/event` a JSON-encoded `SessionDurableEvent`, and does `after=<seq>` resume without gaps? | **blocking** (event decoding) | `GET /api/session/{id}/event?after=0`, capture two frames, `JSON.parse` them, reconnect with `after=<last seq>`. |
| 3 | Does `POST /api/session/{id}/interrupt` on a running turn guarantee a terminal event (`session.idle` or `message.error=MessageAbortedError`)? | **blocking** for reliable cancel | One long prompt, interrupt after first `text.delta`, record which terminal events arrive within N s. |
| 4 | `location.directory` must be an existing directory? an existing project root? can it differ per session in one server? | **blocking** for worker isolation | Two `POST /api/session` calls with two different `location.directory` values; check `SessionV2Info.location` and whether the agent reads files from each. |
| 5 | Does `/api/event` (global) carry the same `session.next.*` deltas as the per-session stream, or only legacy `message.part.updated`? | non-blocking (per-session stream is enough) | Subscribe to both during one turn, diff `type` sets. |
| 6 | Auth: is any token/header required when the client targets `opencode serve` directly vs the background service (`opencode --standalone`)? | **blocking** for attach model | `curl -s localhost:<port>/api/health` with and without an `Authorization` header. |
| 7 | Per-prompt model/tool override in v2 — genuinely absent, or accepted-but-untyped? | non-blocking (use `switchModel`) | `POST /api/session/{id}/prompt` with an extra `model` field, observe whether it is rejected or ignored. |
| 8 | Does a session ruleset with `effect:"allow"` suppress `permission.v2.asked` entirely, or is a reply still required (unattended worker viability)? | non-blocking (answers itself on first run) | Create a session with an all-`allow` `PermissionV2Ruleset`, run one file-writing prompt, check whether any `permission.v2.asked` frame arrives. |
| 9 | Cost/token accounting granularity: does `SessionV2Info.cost` update mid-turn or only at `step.ended`? | non-blocking | Poll `GET /api/session/{id}` during a turn vs after `session.idle`. |
| 10 | Does the CLI v2.5.0 server emit exactly the 1.19.3 SDK schema (no drift)? | non-blocking, verify once | `GET /api/location`, `/api/agent`, `/api/model` and diff keys against `AgentV2Info` / `ModelV2Info`. |

## 5. Live probe results — `opencode serve` v2.5.0, no model turn

Server started locally on 127.0.0.1 with `--port 4777`, temporary project directories under `/tmp/opencode/p2a-probe/`. No prompt was sent, so no tokens were spent. Probe sessions were deleted afterwards; both servers were stopped. The user's pre-existing `opencode serve --service` instance was not touched.

| Question | Result | Evidence |
|---|---|---|
| Auth (row 6) | **Required.** `GET /api/info` without a header → 401 `{_tag:"UnauthorizedError"}`. HTTP Basic with user `opencode` and the server password → 200; `Bearer` → 401; wrong password → 401. `OPENCODE_SERVER_PASSWORD` sets the password at launch instead of reading it from the log. | 401/200/401 | 
| v1 ↔ v2 store (row 1) | **v1 is not mounted on `serve`.** `GET /session/{id}` returns the web UI HTML, not JSON, so the SDK's v1 client cannot drive this server even though 1.19.3 ships it. v2 `/api/session/{id}` returns `SessionV2Info`. Adapter must target v2 only. | 200 text/html vs 200 JSON |
| Durable events (row 2) | **Resolved, different endpoint.** `/api/session/{id}/event` (SDK type) is **404**; it is absent from the 170-path OpenAPI document. The durable stream is `/api/experimental/session/{sessionID}/log?after=<seq>&follow=true|false` — "durable session event log. Reads events after an exclusive aggregate sequence and continues with live events when follow=true". First frame is `{"type":"log.synced","aggregateID":...,"seq":0}`. Global `/api/event` exists but its contract says it is **volatile**: a slow consumer fails the stream and events during disconnection are missed. | 404 vs 200 SSE |
| Per-session directory (row 4) | **Free per session.** Two `POST /api/session` calls with `location.directory` in two different temp directories produced two different `projectID`s and each session reported its own `location`. `POST /api/session/{id}/move` can change the directory later. | two create calls |
| Idempotent create | `POST /api/session` with an existing `id` returns that session unchanged ("retries are safe"). Supports Metatron's deterministic attempt identity. | same id, original location |
| Cancellation ack | `POST /api/session/{id}/interrupt` on an idle session returns `200 {"interrupted": false}`, not the SDK-typed `204 void`. A boolean acknowledgement exists at runtime. | 200 JSON |
| Wait | `POST /api/experimental/session/{id}/wait` returns 204 immediately when idle. | 204 |
| Discovery scope | `/api/model`, `/api/provider`, `/api/agent` ignore a `directory` query parameter and report the server root location (`/api/location` returns the server's own directory and project). Model and agent discovery is per server, not per session. | echoed `location.directory` |

**Adapter consequences.** Target the v2 HTTP surface directly rather than the generated v1 client; treat `/api/session/{id}/event` as nonexistent; launch `opencode serve` with a Metatron-generated `OPENCODE_SERVER_PASSWORD`; do not assume the SDK's `204 void` interrupt shape or its model-discovery scoping. The experimental durable log was the intended resumable observer, but §6 shows it does not replay stored events, so it cannot carry recovery.

**Still unproven after the offline probe:** everything in §6's "still open" row.

## 6. Live probe results — one model turn, `opencode-go/deepseek-v4.1-flash`

Second run: `opencode serve` v2.5.0 on 127.0.0.1:4779 from `/tmp/opencode/p2a-probe2`, with the auto-generated `server password` read from the launch log. Four probe sessions in a temporary work directory, deleted afterwards (DELETE → 204), server stopped. Model `deepseek-v4.1-flash` on provider `opencode-go` was chosen from `/api/model` and used for every turn. Total spend for the run: three short turns plus two interrupted turns.

Server behaviour discovered while launching:

- `opencode serve` prints `server password <token>` on stdout when `OPENCODE_SERVER_PASSWORD` is unset. A supervisor can either read that line or set the variable; there is no unauthenticated mode.
- `Session.ID` is validated: an id that does not start with `ses` fails with `{"_tag":"InvalidRequestError","kind":"Payload","message":"Expected a string starting with \"ses\""}`. A deterministic attempt id must therefore be formatted as `ses_<derived>`.
- Bootstrap info: `GET /api/info` → `{"version":"2.5.0","pid":…,"capabilities":{"persistentPty":true}}`.

### Resolved questions

| Question | Result | Evidence |
|---|---|---|
| Interrupt terminal guarantee (row 3) | **Yes, but not as `session.idle`.** `POST /api/session/{id}/interrupt` during a turn returns `200 {"interrupted": true}`. The turn ends with `session.step.failed` followed by `session.execution.interrupted {"reason":"user"}`, the session's `outcome` becomes `"interrupted"`, `time.idle` is set, and `GET /api/session/{id}/message` contains an item `{"type":"idle","outcome":"interrupted"}`. `session.execution.succeeded` is not emitted. | interrupt at +6 s; events and message list |
| Interrupt on an idle session | `200 {"interrupted": false}`, no events. The boolean distinguishes "nothing to stop" from "stopped". | ack body |
| Permission suppression (row 8) | **Confirmed.** A session created with `permissions:[{"action":"*","resource":"*","effect":"allow"}]` ran a real `shell` tool call with **no** `permission.asked` / `permission.v2.asked` event: `session.tool.input.started → session.tool.called → shell.created → shell.exited → session.tool.success`. Unattended workers are viable with an explicit allow ruleset; the ruleset is session-scoped and inherited by children. | one bash tool turn |
| Per-prompt model override (row 7) | **Absent.** `POST /api/session/{id}/prompt` has `additionalProperties:false` and no `model` field. Model is fixed per session at create (`model: Model.Ref`) or changed with `POST /api/session/{id}/model {"model": Model.Ref}` ("Switch session model"). Routing therefore sets the model at session creation/switch time, not per prompt. | OpenAPI schema |
| Cost and token accounting (row 9) | Tokens are real and granular: `session.step.ended` carries `tokens{input,output,reasoning,cache{read,write}}` and `cost`; `session.usage.updated` carries the cumulative session totals. But `cost` was **0 for a paid model on `opencode-go`**, so `cost` is not a trustworthy actual-spend signal on this provider. | step/usage events, `cost: 0` |
| Global event stream (row 5) | `/api/event` is the stream that actually works: 30+ events per turn including `session.execution.{started,succeeded,interrupted}`, `session.step.{started,first-token,streamed,ended,failed}`, `session.text.*`, `session.reasoning.*`, `session.tool.*`, `shell.created/exited`, `session.usage.updated`, `session.inbox.*`. Events are not isolated per session and must be filtered by `data.sessionID`. | two captured turns |
| Durable log replay (row 2) | **The documented replay does not work.** Across all probe calls, `GET /api/experimental/session/{id}/log?after=<seq>&follow=false` returned only `{"type":"log.synced","aggregateID":…,"seq":N}` — never stored events — even with `after=0`, `after=5`, and with `follow=true` during an active turn. `seq` did advance (11 → 21 → 51), so records exist; the replay path does not serve them. The log cannot be the recovery source. | repeated calls |

### Additional observations

- `GET /api/session/{id}` returns `{"data": SessionV2Info}` with `model`, `cost`, `tokens`, `outcome`, `time.{created,updated,busy,idle}` and `projectID`.
- `GET /api/session/{id}/message?limit=N` returns `{"data":[…]}` and is the reliable post-hoc record: assistant items carry `agent`, `model`, per-part `content`, and timestamps `firstToken`/`streamed`/`completed`.
- Event duplication was observed once: two `session.inbox.enqueued`, `execution.started`, `step.started` and `first-token` pairs for one prompt. Cause not established; the adapter must treat `/api/event` as **at-least-once** and deduplicate by `event.id`.
- Every event carries `durable:{aggregateID, seq, version}` even when delivered over the volatile stream, so sequence numbers are available as ordering hints without trusting replay.
- `delivery:"steer"` is the default for a prompt sent to a busy session; `resume:false` queues without starting.

### Adapter contract consequences

1. **Terminal states:** map `session.execution.succeeded`, `session.execution.failed`, `session.execution.interrupted` to the three outcomes. Never wait for `session.idle`; it does not exist in this version's event set.
2. **Recovery:** do not promise resumable event replay. Reconcile from `GET /api/session/{id}` (`outcome`, `time.idle`) plus the message list, which is what the host itself treats as truth. The probe finding must be re-checked before any adapter claims durability.
3. **Cancellation:** interrupt ack is `{"interrupted": bool}`; a `false` result means the attempt was already idle and the adapter should reconcile rather than assume the stop succeeded.
4. **Model routing:** one model per session; MIR presets must be applied at session creation or by an explicit switch. A switch mid-run is a conductor-level decision that needs the approval rule from the routing design.
5. **Cost:** treat reported `cost` as advisory/unknown on providers that report 0. Token counts are usable; dollar figures are not, until a provider is probed individually.
6. **Permissions:** an explicit all-`allow` session ruleset suppresses prompts, but the adapter must still install a ruleset deliberately — the default agent ruleset contains `ask` entries for `*.env` and similar.

### Still open

- Whether `session.execution.failed` (the non-interrupt failure path) can be induced deterministically without a broken provider; no failure was produced naturally.
- Whether event duplication is per-subscriber, per-location or a genuine double emit; needs a second concurrent subscriber.
- Whether the SDK's generated `events()` helper reads `/api/event` or the broken log path, and whether the 1.19.3 typed surface matches the CLI beyond the fields exercised here.
- Worktree/`worktree.*` events and `filesystem.changed` were not exercised; they belong to P2B.

## 7. Adapter round trip — `crates/metatron-host-opencode`, one model turn

`examples/live_smoke.rs` drove the reviewed adapter against `opencode serve` v2.5.0 on `127.0.0.1:4779` with HTTP Basic auth, one approval-granted turn on `opencode-go/deepseek-v4.1-flash`, and a session located in a scratch directory rather than this repository. Raw stdout:

```
info: {"capabilities":["persistentPty"],"hostname":"Quirxy","pid":812649,"version":"2.5.0"}
{"advisory_cost":0.0,"confirmed_idle":true,"deleted":true,"duplicates":0,"events":15,"outcome":"succeeded","requires_sse_content_type":true,"session_id":"ses_cb788feb7dc702fa761816d34f7096a4","terminal_kind":"session.execution.succeeded","tokens":{"cache_read":640,"cache_write":0,"input":28509,"output":11,"reasoning":0}}
delete: ok
```

Confirmations this closes beyond the raw HTTP probe:

- The full path `connect → create → set_model → prompt → /api/event → terminal → delete` works through the client, not only through hand-written requests. `POST /api/session/{id}/model` accepted a same-value switch and answered with a shape the client could parse; that endpoint had no pinned response before this run.
- `Content-Type` enforcement did not reject a real host stream: the 15 events arrived over `text/event-stream`, so the M2 fix is compatible with the host rather than merely strict.
- Session-scoped idempotent creation returned the requested id and directory, so the post-create echo check (M6) passes against the real host.
- At-least-once delivery produced zero duplicates in one short turn; the dedupe path remains exercised only by synthetic frames.
- Tokens are real and granular; `cost` is `0.0` on a paid provider again, confirming spend must stay advisory.

Still unproven after this run: live interrupt through the client, recovery of an interrupted or lost session, host behaviour for `time.idle` during a busy turn, and duplicate distance under a concurrent second subscriber. None of these were frozen as verified by this turn.

## 8. Routed ledger probe, OpenCode 2.5.0 on Linux

`python3 scripts/check-live-ledger.py` starts a disposable loopback service
and checks readiness without submitting a prompt. Only with explicit spend
approval, append `--allow-paid-turn opencode-go/deepseek-v4.1-flash` to run
the ignored `live::routed_restart` test. The probe requests no tools and
uses a disposable linked checkout. It has no fallback route.

During startup the catalog reported the model enabled before the build
agent had a matching model. Early trials reached a failed terminal state
with no assistant message. The supervisor now waits for both observations.
The host also supplied variant `default` when the request omitted a variant.

In the successful run the CLI archived the compiled policy, activated v4
and previewed the primary after removing the staging copy. The probe checked
the requested provider and model against that preview and submitted one
prompt through the prepared checkout. After dropping the runtime, it
observed success, reopened the checkpoint and reconciled the existing
attempt. A further reopen showed one dispatch, no unresolved attempt and
a completed worker. The assistant message identified the requested provider
and model. The session was deleted; HEAD and the worktree were unchanged.

This tests the transport and ledger together, not `NormalHost` authorization,
an interrupted server, a code change or a benchmark. Neither the assistant
identity nor requested deny rules attest upstream service or effective
permissions. No billed amount is inferred.

## 9. Interrupt a busy worker and reopen the ledger

With the same explicit model approval as §8, add `--interrupt` to run
`live::interrupt_restart` instead of the completion probe. This submits
one prompt. The probe requires a busy session, so a turn that finishes
before interruption is not evidence of cancellation.

On OpenCode 2.5.0, Linux, the first runtime reopen reconciled the live
attempt as resumed. The client received a positive interrupt acknowledgment
and then independently observed terminal `interrupted` state. The second
reopen recorded the bound worker as stopped. A third read found revision 8,
one dispatch and no unreconciled attempt. Normal preview returned `operator`.
There was no resubmission. The probe deleted its session and checked that
HEAD and the worktree were unchanged.

There was no matching assistant message on this interrupted turn. The
reported zero token count does not establish zero cost. The host stayed
online; server loss, a missing session and simultaneous workers require
different tests.

## 10. Deleted session and unavailable service

`python3 scripts/check-live-ledger.py --session-loss` creates one v3
reservation and an idle session, deletes that session, then shuts down
only the disposable service. It sends no prompt and cannot be combined
with `--allow-paid-turn`.

On Linux with OpenCode 2.5.0, reconciliation after the first reopen saw
HTTP 404 (`session_not_found`); after shutdown it saw a transport failure
(`host_unavailable`). Neither observation establishes whether a worker ran.
Both reopens retained one unresolved reservation, admitted zero tasks and
left the checkpoint byte-identical. This does not simulate a server crash
while a worker is executing.

## 11. Overlapping activity across two routed worktrees

`python3 scripts/check-live-ledger.py --allow-paid-pair opencode-go/deepseek-v4.1-flash`
explicitly opts in to two prompts. The probe creates two linked checkouts
at a shared baseline, activates a separate v4 journal for each and checks
both session IDs and models against `normal wave`. It submits via the
transport probe, which requests denied tools, not a trusted `NormalHost`.

On Linux with OpenCode 2.5.0 the first session remained busy with the same
busy timestamp across a busy observation of the second session. A second
group preview refused reuse. Both sessions completed, each journal reopened
with one dispatch and settled at revision 6. Both assistant model references
matched the request. Session and assistant counters agreed within each
session (3,675 and 2,577 tokens respectively). Both sessions were deleted;
the checkouts were clean at the original HEAD.

This measures overlapping host activity, not simultaneous upstream computation,
write confinement, cost or a speedup.

## 12. Service loss during a busy turn

`python3 scripts/check-live-ledger.py --service-loss --allow-paid-turn opencode-go/deepseek-v4.1-flash`
starts a disposable loopback server. After the first observed busy state
and worker binding the supervisor kills only its own service process group.
The test reopens the journal offline, restarts the service on the same port,
then polls the original session. It submits no replacement prompt.

On Linux with OpenCode 2.5.0 the offline observation was `host_unavailable`.
After restart the session reported busy without a terminal outcome. The
checkout poll reported `observed_busy`; both polls preserved the exact
revision 6 checkpoint, one dispatch and the recovery fence. The session
had one user message and was deleted after inspection. HEAD and checkout
contents were unchanged. A persisted busy timestamp proves neither ongoing
execution nor eventual completion. The long-lived `reconcile` API still
allows a controller to take over supervision; the short-lived checkout
poll avoids spending checkpoint space on that same transition repeatedly.

## 13. Permission decisions and actual tools

Linux, OpenCode 2.5.0, `build` agent. `python3 scripts/check-live-ledger.py
--permissions` submits no prompt. `OpenCodeHost::evaluate_permission` posts
the agent, action and concrete resources to `/api/session/{id}/permission`.
It returns `allow`, `deny` or `ask`; an ask may create a pending request.
The client never answers that request. Ten decisions matched expectations:
read and edit of `tracked.txt` allowed; neighbor edit, mixed edit, outside
read and edit, external directory, shell, subagent and execute denied.
Session allows alone did not overcome a blanket host policy denial. The
fixture also permits the two exact resources in the host tool policy.

`python3 scripts/check-tool-boundary.py` runs the same matrix and then
drives the real tools using a scripted loopback provider, isolated home
and disposable Git checkout. Read and edit succeeded. Writing `other.txt`
failed with `permission.rejected` for `edit`; writing `../source/other.txt`
failed for `external_directory`. Shell and subagent calls returned tool
unavailable, not a runtime permission rejection. Only the intended file
changed, neither HEAD moved, and no child session appeared in the final
inventory. Cleanup left no sessions.

## 14. Two scoped writes through the normal controller

`python3 scripts/check-tool-boundary.py --pair` drives `normal dispatch-wave`
through a test-only embedding. The host policy permits editing `left.txt`
and `right.txt`; each session permits only its own name. The local provider
waits for both turns before issuing either write and for both tool responses
before attempting the opposite name in each checkout. Both writes completed,
both cross-scope writes were denied for `edit`, and each reopened v4 journal
reported one completed attempt. The controller committed the observed files
in two detached SHA-1 worktrees and merged them in a third. Scope and blob
checks ran on each tip. Structural `join` returned unverified; `verify-join`
returned the merge as `delivery_commit` after both blobs and the exact file
list were checked. The source remained clean at baseline. Sessions were deleted.

These observations apply to these specific policies, sessions and paths.
The provider is deterministic; it makes no upstream model call. The fixture
supplies synthetic review identities. It proves neither independent human
review nor general confinement or a production `NormalHost` boundary.
