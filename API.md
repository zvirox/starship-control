# API.md — Starship Control IPC & Protocol Contracts

**Version:** 1.1 · **Date:** 2026-11-25  
**Authority chain:** `PRD.md` (functional requirements) → `ARCHITECTURE.md` (process boundaries, transports) → **this file (contract law)**  
**Rule:** Defines typed request/response commands (`app/src-tauri/src/ipc/commands.rs` & `app/src/types/ipc.ts`), real-time push events, error codes, and the `starship-plugin` MCP wire protocol. No product code is written as part of this document.

---

## 1. Standard Error Format

Every error returned by a command or emitted over an error event strictly matches this JSON structure:

```json
{
  "kind": "infer",
  "code": "infer.model_out_of_memory",
  "retryable": false,
  "userMessage": "Local model weights exceed available VRAM. Try choosing a smaller quantization (e.g. Q4_K_M) or offloading fewer GPU layers.",
  "details": {
    "requiredBytes": 8589934592,
    "availableBytes": 6442450944,
    "backend": "vulkan"
  }
}
```

### 1.1 Error Envelope Schema
| Field | Type | Description |
|---|---|---|
| `kind` | `string` | Error family: `'infer'`, `'mcp'`, `'safety'`, `'db'`, `'app'`, `'settings'`, `'ipc'`, `'plan'`. |
| `code` | `string` | Stable, machine-readable identifier in dot notation (`<domain>.<cause>`). |
| `retryable` | `boolean` | Indicates whether the UI should provide an immediate Retry action. |
| `userMessage` | `string` | Plain-English message formatted strictly from DESIGN.md vocabulary. Raw errors are logged to disk only. |
| `details` | `object \| null` | Optional structured metadata (bytes missing, PID, socket path, HTTP status). |

### 1.2 Canonical Error Codes
- **Inference (`infer.*`):** `infer.model_not_found`, `infer.model_out_of_memory`, `infer.download_failed`, `infer.checksum_mismatch`, `infer.cloud_auth_failed`, `infer.cloud_rate_limited`, `infer.cloud_endpoint_unreachable`, `infer.context_length_exceeded`, `infer.runtime_missing`, `infer.model_load_failed`.
- **MCP & Bridge (`mcp.*`):** `mcp.socket_unreachable`, `mcp.so_peercred_failed`, `mcp.handshake_timeout`, `mcp.tool_not_found`, `mcp.execution_failed`, `mcp.app_spawn_failed`, `mcp.app_unavailable`, `mcp.lease_expired`, `mcp.manifest_untrusted`, `mcp.peer_exe_mismatch`, `mcp.checkpoint_unsupported`.
- **Safety & Permissions (`safety.*`):** `safety.approval_rejected`, `safety.permission_denied`, `safety.invalid_signature_token`, `safety.tier_violation`.
- **Database & Storage (`db.*`):** `db.read_failed`, `db.write_failed`, `db.constraint_violation`, `db.migration_failed`, `db.audit_tampered`.
- **IPC & Window (`ipc.*`):** `ipc.invalid_payload`, `ipc.bad_state`, `ipc.window_not_found`, `ipc.cycle_detected`.
- **Pipeline (`pipeline.*`):** `pipeline.telemetry_required` (no real CET data — record a session or load a sidecar first).
- **Planner & Schema (`plan.*`):** `plan.invalid_schema`, `plan.cycle_detected`, `plan.unknown_tool`, `plan.unknown_app`, `plan.args_invalid`, `plan.duplicate_step_index`, `plan.self_dependency`, `plan.missing_dependency`, `plan.max_steps_exceeded`, `plan.max_tier3_exceeded`, `plan.invalid_risk_tier`, `plan.empty_plan`, `plan.empty_goal`, `plan.not_found`, `plan.empty`, `plan.step_not_found`, `plan.step_mismatch`, `planner.unsupported_version`.
- **Executor & Recovery (`exec.*`):** `exec.step_timeout`, `exec.stalled`, `exec.replan_exhausted`, `exec.rollback_failed`.

---

## 2. Tauri IPC Commands

Commands invoked by the frontend via `invoke("<rust_command_name>", payload)`. Exact registered handlers live in `app/src-tauri/src/ipc/commands.rs` (`main.rs::invoke_handler!`).

### 2.1 Handshake, HUD & System Control

- **`ipc_hello`** — Returns application version, protocol string, SQLite readiness, and registered models (`HelloResponse`).
- **`cmd_toggle_hud`** — Shows or hides the `hud` window and returns `bool`.
- **`cmd_resize_hud`** (`{ expanded: bool }`) — Resizes `hud` vertically while keeping the `420px` width fixed.
- **`cmd_tray_set_state`** — Updates logical tray indicator state and emits `evt://tray/state_changed`.
- **`cmd_dispatch_notification`** — Dispatches system/desktop notification events.

### 2.2 Mission Management

#### `cmd_mission_create` (`cmd://mission_create`)
Creates a new mission session.
* **Payload:**
  ```json
  {
    "title": "Clean Podcast Episode 12",
    "userGoal": "Remove noise in ALP, trim dead time in EEP",
    "modelId": "qwen2.5-coder-7b-q4"
  }
  ```
* **Success Output:**
  ```json
  {
    "missionId": 42,
    "uuid": "f81d4fae-7dec-11d0-a765-00a0c91e6bf6",
    "createdAt": "2026-11-17T11:45:00Z"
  }
  ```
* **Errors:** `db.write_failed`, `infer.model_not_found`.

#### `cmd_mission_send_prompt` (`cmd://mission_send_prompt`)
Saves a user message and starts a turn. Chat keeps the newest history within
40 messages and about 24,000 characters. Providers receive the system prompt
and, for models that advertise tool support, the available actions. An action
must match a host-defined tool and the current app handshake, or an explicit
host launch action. Provider-safe aliases map back to app and tool names in
Rust. Results are untrusted data and retain their originating call IDs within
the turn. A turn emits one final completion or error, including after tool use.

Chat also handles explicit requests to list supported apps, open one by name,
or record the screen for 1–3,600 seconds without a provider call. Timed recording
requires Screen Studio Pro to offer both start and stop. The approved action
uses the new recording ID to stop that take. Starship must remain open. Easy
Edits Pro currently has no import action.

Read-only actions can run over an existing verified connection. Each change
requires its own review. A closed app also needs permission for its current
executable before launch. Chat never starts a process to look for tools.
The tool loop is capped at six turns.

* **Payload:**
  ```json
  {
    "missionId": 42,
    "prompt": "Proceed with trimming 14 dead air segments in EEP",
    "reasoningEffort": "medium"
  }
  ```
  (`reasoningEffort`: optional `"auto" | "off" | "low" | "medium" | "high"`).
* **Success Output:**
  ```json
  {
    "messageId": 105,
    "status": "thinking"
  }
  ```
* **Errors:** `ipc.bad_state`, `infer.cloud_auth_failed`, `infer.model_out_of_memory`.

#### Additional Mission Commands
- **`cmd_mission_list`** / **`cmd_mission_list_history`** — Returns active and historical missions with peak health telemetry summaries.
- **`cmd_mission_list_messages`** — Returns chronological conversation messages and reasoning traces for a mission.
- **`cmd_mission_get_timeline`** — Returns event-sourced `mission_events` trace entries for Timeline/replay views.
- **`cmd_mission_export_markdown{missionId,reasoningEffort?}`** — Scrubs secrets and exports the mission transcript, reasoning traces, active plan steps, timeline events, and audit logs as `~/Downloads/starship-chat-<id>-<slug>.md`, returning `{ filePath, fileName, markdown }`.
- **`cmd_mission_replay`** / **`cmd_mission_delete`** — Replays or deletes mission records.

#### Mission Execution Control (Phase 17E)

The runner is wired to the real `HybridExecutionRouter`; every transition is persisted to
`mission_events` in the replayable schema (`mission_transition` / `step_transition`).

- **`cmd_mission_run{missionId}`** — Validates the active plan's steps against the live curated
  tool catalog, then executes them in dependency order in the background. Errors:
  `plan.not_found`, `plan.empty`, `plan.unknown_tool`.
- **`cmd_mission_pause{missionId}`** — Sets the mission's control token; the runner stops at the
  next step boundary and persists `paused`.
- **`cmd_mission_resume{missionId}`** — Resumes from the plan: steps already recorded `success`
  are skipped, remaining steps are re-scheduled.
- **`cmd_mission_abort{missionId}`** — Sets the abort flag; the current step is allowed to settle
  and the mission ends `aborted`.
- **`cmd_mission_restart_step{missionId, stepId}`** — Resets one plan step to `pending` and
  resumes the mission, so the step is genuinely re-executed. Rejects a step that does not
  belong to the mission (`plan.step_mismatch`).

Identical plan/step fields are also exposed in `app/src/types/ipc.ts`.

---

### 2.3 Plan, Safety Approvals & Audit (`cmd_plan_*`, `cmd_pipeline_*`, `cmd_audit_*`)

#### `cmd_plan_get_active` (`cmd://plan_get_active`)
Fetches the current task sheet and steps for an active mission.
* **Payload:** `{"missionId": 42}`
* **Success Output:**
  ```json
  {
    "planId": 12,
    "version": 1,
    "status": "pending_approval",
    "steps": [
      {
        "stepId": 101,
        "stepIndex": 0,
        "appId": "alp",
        "toolName": "audio.cleanup",
        "riskTier": 2,
        "approvalStatus": "pending",
        "diffSummary": "Applies Voice Cleanup preset to track 'Vocal-Main'",
        "arguments": {"preset": "voice_clean", "trackId": 1}
      }
    ]
  }
  ```

#### `cmd_plan_approve_step` / `cmd_plan_reject_step` (`cmd_plan_create`, `cmd_plan_generate`, `cmd_plan_preview`, `cmd_plan_dry_run`)
Both decisions require `missionId` and `stepId`. Approval requires the
`signatureToken` issued by Rust for that plan, step and tool. Rejection takes
a `reason`. A decision can claim a pending step of the latest plan for the
specified mission only once. Chat appends the result, failure or cancellation
to the conversation. Reloading a pending plan supplies a valid token for the
current process. Plan generation, static preview and audit queries remain
separate commands.

#### `cmd://pipeline_screencast`
Generates and activates a multi-app screencast pipeline (SSP $\to$ ALP $\to$ EEP) with automatic silence ripple cuts from CET telemetry.
* **Payload:**
  ```json
  {
    "missionId": 42,
    "recordingPath": "/home/user/Videos/demo-01.mkv",
    "cetPath": "/home/user/Videos/demo-01.cet.jsonl",
    "cetContent": null,
    "cleanAudio": true,
    "audioPreset": "voice_isolate",
    "introScript": "Welcome to Starship Control.",
    "targetTimelineTrack": 1
  }
  ```
* **Success Output:** `PlanActiveResponse` (TaskSheet with 5 stages, pending approval gate, and diff summary).

#### `cmd://pipeline_diagnostics`
Generates and activates a cross-app system health inspection and disk cleanup pipeline (NWP $\to$ ATP) with Tier 3 destructive approval gate.
* **Payload:**
  ```json
  {
    "missionId": 42,
    "liveConnectionsCount": 14,
    "totalBandwidthKbps": 450.0,
    "diskUsedGb": 120.5,
    "diskFreeGb": 34.2,
    "cacheBloatMb": 4300.0,
    "reclaimableItems": ["~/.cache/cargo/registry", "~/.cache/npm"]
  }
  ```
* **Success Output:** `PlanActiveResponse` (TaskSheet with parallel inspections in Stage 0 and Tier 3 purge gate in Stage 1).

---

### 2.4 Model Control & Hugging Face

- **`cmd_list_models`** — Lists all local weights and configured cloud models (`ModelRecord[]`).
- **`cmd_model_hf_search`** — Searches Hugging Face Hub API for GGUF repos (`HfModelMetadata[]`).
- **`cmd_model_hf_download`** — Starts chunked resumable GGUF weight downloads with streaming SHA-256 verification.
- **`cmd_provider_config_set`** — Stores `SecretVault`-encrypted cloud provider credentials (`openai`, `anthropic`, `gemini`, `openrouter`) in `provider_configs`.
- **`cmd_provider_list`** / **`cmd_provider_test_connection{providerId}`** / **`cmd_provider_refresh_models{providerId}`** — Lists configured providers (masked `keyPreview`, `baseUrl`, `httpReferer`, `xTitle`; never the raw key), tests `/models`, and persists the live model catalog. Provider entries carry `lastTestOk` (`true`/`false`/`null` = never tested) and `lastTestAt`; test verdicts are persisted (migration `0013`) and cleared when a new key is saved. The header status (17.52) renders ✓/✗/— from this verdict.
- **`cmd_model_test_id{providerId,modelId}`** — Validates a manually entered model id with a one-token call and registers it on success.
- **`cmd_model_delete{modelId}`** — Deletes a model row (or marks local GGUF `remote_only` when referenced by historical missions) and removes any downloaded `.gguf` file under the models directory, returning `{ deleted, removedFile, keptForHistory, message }`.
- **`cmd_model_set_favorite{modelId,favorite}`** / **`cmd_mission_set_model{missionId,modelId}`** — Pins a model and switches a mission's active model.

---

### 2.5 App Topology, MCP & Health Commands

- **`cmd_topology_list_apps`** / **`cmd_topology_launch_app`** / **`cmd_topology_ping_app`** — Discovers, pings, and spawns connected desktop apps (`eep`, `ssp`, `alp`, `nwp`, `atp`).
- **`cmd_mcp_list_tools`** / **`cmd_mcp_call_tool`** — Lists supported actions and their effective risk levels. The tool inspector may test only read-only tools on an existing `SO_PEERCRED`-verified socket. Use Chat to request a change.
- **`cmd_health_get_snapshot`** / **`cmd_health_get_history`** / **`cmd_health_get_thresholds`** / **`cmd_health_set_thresholds`** — Reads 1 Hz telemetry snapshots, historical rollups (`1m`/`1h`/`15m`), and overload thresholds.
- **`cmd_infer_metrics_history{range}`** — Returns measured inference requests (`tokensPerSec`, first-token and total latency, provider/model, error code) for `15m` (default), `1h` or `24h`. Empty on a fresh profile.

#### `cmd_topology_list_apps` (`cmd://topology_list_apps`)
Lists the five supported integrations found in the current scan, without
starting them. Unknown Flatpaks, unrelated manifests or sockets, and stale
database rows are excluded. Both Connected Apps and Chat use this list. This also applies to
`cmd_topology_rescan`, refreshes after trust approval, and background scans.
An installed executable with no bridge is `binary_only` and `offline`, with
zero verified tools. A failed socket handshake is `bridge_incompatible` and
does not trigger a stdio fallback. Only a successful handshake with an existing
socket reports `mcp_ready` and `live_gui`.
* **Payload:** `{}`
* **Success Output:**
  ```json
  {
    "apps": [
      {
        "appId": "eep",
        "displayName": "Easy Edits Pro",
        "version": "0.1.2-alpha.7",
        "mode": "live_gui",
        "socketPath": "/run/user/1000/starship/bridges/eep.sock",
        "latencyMs": 0.4
      },
      {
        "appId": "atp",
        "displayName": "Agentic Tuneup Pro",
        "version": "0.1.0",
        "mode": "offline",
        "socketPath": null,
        "latencyMs": null
      }
    ]
  }
  ```

#### `cmd://topology_launch_app`
Wakes up an offline application into GUI mode.
* **Payload:** `{"appId": "eep"}`
* **Success Output:** `{"spawned": true, "pid": 48291, "bridgeStatus": "launched"}`
* `bridgeStatus` is `launched` when the bridge socket appeared within 5 s, or
  `launched_no_bridge` when the binary started but no bridge is available.
* **Error:** `mcp.app_spawn_failed` with `details: {appId, binaryPath}` when the
  registered binary is missing or cannot be spawned; no PID is invented.

---

### 2.5 Floating HUD Management

#### `cmd://hud_toggle`
Toggles HUD window visibility.
* **Payload:** `{}`
* **Success Output:** `{"visible": true}`

#### `cmd://hud_set_pinned`
Configures always-on-top behavior.
* **Payload:** `{"pinned": true}`
* **Success Output:** `{"pinned": true}`

---

### 2.6 System Health & Overload Governor

#### `cmd://health_get_snapshot`
Obtains instantaneous system metrics, health state, and governor directive.
* **Payload:** `{}`
* **Success Output:**
  ```json
  {
    "sample": {
      "timestampMs": 1700000000000,
      "cpu": {"globalUtilPct": 42.5, "coreUtilPct": [40.0, 45.0], "loadAvg1m": 1.2, "loadAvg5m": 1.0, "loadAvg15m": 0.8, "avgFreqMhz": 3200},
      "memory": {"totalBytes": 16000000000, "usedBytes": 8000000000, "availableBytes": 8000000000, "availablePct": 50.0, "swapTotalBytes": 0, "swapUsedBytes": 0, "swapInBytesPerSec": 0.0},
      "topProcesses": []
    },
    "state": "normal",
    "governorDirective": {
      "currentHealthState": "normal",
      "maxParallelism": 2,
      "allowHeavySteps": true,
      "allowLocalInference": true,
      "allowBackgroundPrefetch": true,
      "shouldPause": false,
      "shouldResume": false,
      "shouldUnloadIdleModel": false,
      "actionMessage": "Normal system health: standard execution"
    }
  }
  ```

#### `cmd://health_get_history`
Fetches historical system health samples (15m in-memory ring buffer) or rollups (SQLite).
* **Payload:**
  ```json
  {
    "range": "15m",
    "resolution": "1s"
  }
  ```
* **Success Output:**
  ```json
  {
    "range": "15m",
    "samples": [],
    "rollups": []
  }
  ```

#### `cmd://health_get_thresholds`
Fetches current overload detector thresholds.
* **Payload:** `{}`
* **Success Output:** `OverloadThresholds` JSON object.

#### `cmd://health_set_thresholds`
Updates overload detector thresholds.
* **Payload:** `OverloadThresholds` JSON object.
* **Success Output:** Updated `OverloadThresholds` JSON object.

### 2.7 Diagnostics & Engine Console (Phase 17F)

#### `cmd_diagnostics_run_all`
Runs every diagnostic check against real system state: SQLite integrity, discovered
apps/binaries, each configured provider (a live model-list probe, not just a stored
key), the `llama-server` runtime, each local GGUF file, and a fresh health sample.
* **Payload:** `{}`
* **Success Output:** `DiagnosticCheck[]`, each `{id, label, status: "pass"|"fail"|"skip", detail, fixHint}`.
  An app without a live bridge is skipped. A failed handshake on an existing bridge fails the check. Diagnostics never start a bridge app.

#### `cmd_diagnostics_export`
Same checks as `cmd_diagnostics_run_all`, wrapped for attachment to a bug report.
* **Payload:** `{}`
* **Success Output:** `{ "generatedAt": "<ISO-8601 UTC>", "checks": DiagnosticCheck[] }`.

---

## 3. Real-Time Push Events (`evt://...`)

Events emitted from the Rust backend to the Tauri webview via `app.emit("event_name", payload)`.

### 3.1 `evt://token/stream`
Pushed when an inference engine outputs completion tokens.
```json
{
  "missionId": 42,
  "chunk": " I will now inspect the timeline in Easy Edits Pro..."
}
```

### 3.2 `evt://thought/stream`
Pushed when reasoning/thought tokens are generated.
```json
{
  "missionId": 42,
  "thoughtChunk": "Evaluating audio cleanup presets: voice_clean vs dehum..."
}
```

### 3.3 `evt://plan/approval_needed`
Emitted when a Tier 2 or Tier 3 action requires human consent. Expands the Floating HUD.
```json
{
  "missionId": 42,
  "planId": 12,
  "stepId": 101,
  "appId": "eep",
  "riskTier": 2,
  "actionTitle": "Ripple Cut 18 Dead-Time Segments",
  "diffSummary": "Deletes 01:24 of silence based on CET telemetry",
  "checkpointName": "#bk-04"
}
```

### 3.4 `evt://download/progress`
Reports Hugging Face GGUF transfer telemetry at 4 Hz.
```json
{
  "downloadJobId": "dl_98f12",
  "downloadedBytes": 2147483648,
  "totalBytes": 4680000000,
  "speedBytesPerSec": 45200000,
  "etaSeconds": 56,
  "progressFraction": 0.458
}
```

### 3.5 `evt://topology/app_state`
Emitted when an application launches, exits, or registers a socket.
```json
{
  "appId": "ssp",
  "mode": "live_gui",
  "socketPath": "/run/user/1000/starship/bridges/ssp.sock"
}
```

### 3.6 `evt://health/sample`
Pushed at 1 Hz max with live system metrics snapshot for Cockpit gauges and HUD.
```json
{
  "timestampMs": 1700000000000,
  "cpu": {"globalUtilPct": 42.5},
  "memory": {"availablePct": 48.0},
  "topProcesses": []
}
```

### 3.7 `evt://health/state_changed`
Emitted when the system health state transitions between Normal, Elevated, Constrained, and Critical.
```json
{
  "previousState": "normal",
  "currentState": "elevated",
  "directive": {
    "currentHealthState": "elevated",
    "maxParallelism": 2,
    "allowHeavySteps": true,
    "allowBackgroundPrefetch": false,
    "shouldPause": false
  }
}
```

### 3.8 `evt://health/alert`
Emitted whenever an individual sensor trips an overload threshold or recovery rule.
```json
{
  "signal": "cpu",
  "level": "elevated",
  "value": 82.5,
  "action": "warn"
}
```

### 3.9 Additional Implemented Events
- **`evt://stream/finished`** & **`evt://stream/error`** — Completion/error lifecycle for active chat streams.
- **`evt://mission/progress`** — `MissionProgressSnapshot` (camelCase, numeric `missionId`, `missionProgress`, `stepProgress`, `elapsedMs`, `etaRange`, `isStalled`). Progress is throttled by the backend, never invented.
- **`evt://step/state`** — `StepStatePayload` (`missionId`, `stepId`, `stepIndex`, `state`, `failureClass`, `error`, `attempt`).
- **`evt://mission/state`** — Mission lifecycle transition `{missionId, state, event}` where `state` is one of `planning`, `ready`, `running`, `paused`, `succeeded`, `partially_succeeded`, `failed`, `aborted`.
- **`evt://mission/fallback`** — The `FallbackDecision` chosen when a step is degraded to a lower rung.
- **`evt://download/complete`** & **`evt://download/error`** — Terminal states for Hugging Face GGUF weight transfers.
- **`evt://tray/state_changed`** — Logical tray state transitions (`Idle`, `Running`, `Waiting`, `Overloaded`).
- **`evt://mission/task_created`** — Emitted when a task plan is created in a mission (`{ missionId, planId, title, summary, stepCount, requiresApproval }`).
- **`evt://infer/metrics`** — One measured inference request after the stream ends; carries the same record as `cmd_infer_metrics_history`.

---

## 4. `starship-plugin` MCP Wire Contract

The wire protocol between Starship Control and sub-applications (EEP, SSP, ALP, etc.) runs over **Unix Domain Sockets** using standard **JSON-RPC 2.0** framing.

### 4.1 Handshake (`starship/hello`)
Immediately upon socket connection, Starship Control initiates the handshake:

* **Request (Starship Control $\to$ Sub-App):**
  ```json
  {
    "jsonrpc": "2.0",
    "id": 1,
    "method": "starship/hello",
    "params": {
      "starshipVersion": "1.0.0",
      "supportedMcpVersion": "2024-11-05"
    }
  }
  ```

* **Response (Sub-App $\to$ Starship Control):**
  ```json
  {
    "jsonrpc": "2.0",
    "id": 1,
    "result": {
      "appId": "eep",
      "name": "Easy Edits Pro",
      "version": "0.1.2-alpha.7",
      "tools": [
        {
          "name": "timeline.cut_interval",
          "description": "Performs a ripple cut between two timestamps",
          "riskTier": 2,
          "parameters": {
            "type": "object",
            "properties": {
              "startMs": {"type": "integer"},
              "endMs": {"type": "integer"}
            },
            "required": ["startMs", "endMs"]
          }
        }
      ]
    }
  }
  ```

### 4.2 Tool Invocation (`tools/call`)

* **Request (Starship Control $\to$ Sub-App):**
  ```json
  {
    "jsonrpc": "2.0",
    "id": 2,
    "method": "tools/call",
    "params": {
      "name": "timeline.cut_interval",
      "arguments": {
        "startMs": 4200,
        "endMs": 8500
      },
      "leaseTimeoutMs": 10000
    }
  }
  ```

* **Response (Sub-App $\to$ Starship Control):**
  ```json
  {
    "jsonrpc": "2.0",
    "id": 2,
    "result": {
      "status": "success",
      "editsApplied": 1,
      "newDurationMs": 284000
    }
  }
  ```

### 4.3 Task Cancellation (`tools/cancel`)
If a user hits emergency stop or aborts a mission:
```json
{
  "jsonrpc": "2.0",
  "method": "tools/cancel",
  "params": {
    "callId": 2,
    "reason": "user_aborted"
  }
}
```
Sub-apps must immediately drop ongoing tasks and release any acquired timeline or media locks.
