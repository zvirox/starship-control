# Changelog

All notable changes to Starship Control are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- **Threat model (`docs/THREAT_MODEL.md`, Phase 16.7)**: assets A1–A7, trust boundaries B1–B5 (LLM, sub-apps, webview, same-user processes, core→OS), threat table T1–T16 mapped to implementing tasks and tests, accepted residual risks, and a High-gap coverage matrix proving every High gap in `GAP-CLOSURE-PLAN.md §1` has a mitigation + test (`docs/evidence/16.7.txt`).
- **Performance budgets (Phase 16.8)**: `cargo run -p xtask --bin perf_budget` runs the real app and enforces idle footprint (< 150 MB PSS), idle CPU (< 1 %), HUD toggle (< 150 ms), and event dispatch (< 50 ms); a warn-only `performance-budget` CI job runs under Xvfb. `cargo run -p starship-control -- --perf-probe [idle|latency]` exposes the raw measurements (`docs/evidence/16.8.txt`).
- **Adaptive health sampling wired (Phase 14.2)**: 1 Hz while a window is visible, 0.2 Hz when minimized to the tray; `/proc/net/tcp` connection counting no longer allocates a string per line, and the sampler overhead test measures thread CPU time instead of wall time (0.49–0.54 % of one core at 1 Hz).
- **Phase 17 plan** (`PHASE-17-FIX-PLAN.md`) added to the source-of-truth hierarchy, roadmap and acceptance checklist: 17A–17F plus Manual Test Checklist T1–T12.

### Changed

- **Release policy:** no release timeline or concrete release milestone; publishing a `v*` tag and pushing packages is optional and solely the maintainer's decision — when and which release to push.

### Fixed

- **Documentation drift:** reconciled `PLAN.md` / `GAP-CLOSURE-PLAN.md` status lines, phase DoD wording and Appendix D checkboxes with the verified codebase; refreshed `9.1`/`9.3` evidence, added the missing `9.2`/`9.4`/`9.5` evidence files, and updated version/branch references in `AUDIT.md` and `docs/release-audit.md`.

## [0.1.0-beta.10] - 2026-12-13

### Added

- **Ecosystem Bridge Tool Sync:** Added `eep.timeline.import_media`, `network.query_top_talkers`, and `network.audit_connections` to `ToolAggregator::get_curated_ecosystem_tools` so Chat and Mission Control intersect the real `starship-plugin` endpoints exposed by Easy Edits Pro and Net Watch Pro.
- **Chat UX & Diagnostics:** Added `.md` chat session export, live context meter, reasoning effort selector/trace, Risk Tier approval badges, Mission creation notifications, and model catalog Free/Paid/Local filtering, sorting, removal, and saved API key masked preview.

### Fixed

- **Honest Multi-Step Reporting & Smooth Charts:** Multi-step action chains stop/report partial failures truthfully instead of misreporting success, and dashboard telemetry ECharts update incrementally without 1 Hz flicker.

## [0.1.0-beta.9] - 2026-12-13

### Fixed

- Long replies stay visible while Chat keeps the message box in place. Scrolling up pauses automatic scrolling until you return to the latest reply.
- Chat sends available app actions to compatible models and matches results to the right request. Each change needs approval, and a previous approval cannot be reused.
- Chat and Connected Apps show only the five supported integrations found on your computer. Unrelated Flatpak apps and outdated entries no longer appear.

### Changed

- Search recent conversations in the sidebar, choose a model beside the message box, and open the Apps panel when needed.
- Ask Chat to open a supported app or record your screen for a set time with Screen Studio Pro. Allow Starship to open closed apps in Connected Apps first. Keep Starship open until recording stops. Easy Edits Pro still requires manual import.

## [0.1.0-beta.8] - 2026-12-13

### Fixed

- Fixed a beta.7 startup loop that repeatedly opened and closed Easy Edits Pro, Screen Studio Pro, Audio Labs Pro, Net Watch Pro, and Agentic Tuneup Pro. Startup, rescans, and diagnostics now check metadata and existing bridge sockets without launching apps. Reading a manifest no longer triggers another scan.
- Closed apps now appear offline until a live bridge responds. You can still launch a trusted app from the cockpit.

## [0.1.0-beta.7] - 2026-12-12

### Added

- **Mission runner wiring (17.40–17.43)**: `MissionRunner` composed over scheduler/admission/approval/retry/fallback with canonical `mission_transition`/`step_transition` persistence; `cmd_mission_run/pause/resume/abort/restart_step` IPC with argument-bound Tier 2/3 approval; timeline UI driven by real progress/state events with a failed-step recovery card. Router crash/hang/slow-progress/recovery scenarios run against the real mock process.
- **Real app discovery + trust (17.30–17.35)**: multi-source scan (manifests, PATH/desktop, bridge sockets), bounded `--version`/MCP probes classifying `mcp_ready`/`bridge_incompatible`/`binary_only`/`not_installed`, file-watcher rescan, and TOFU binary trust (`app_trust`, migration 0011) enforced at the tool-call boundary. Socket→stdio verification fallback.
- **Catalog-resolved templates (17.44)**: template steps declare `{app, capability}` and resolve against live probed `tools/list` at plan time (curated fallback); the live catalog also feeds the LLM planner validator and prompt. Plan provenance persisted (migration 0012).
- **Diagnostics & engine console (17.50–17.51)**: real per-row checks (database, apps, providers via live probe, local runtime/model, health) with honest skip/fail, report export, and a redacted live engine-event console (also `--engine-log`).
- **Status-bar truth + first-run checklist (17.52, 17.53)**: header shows selected model, persisted provider test verdict (migration 0013), `mcp_ready` count and health state; first-run checklist completes only from measured setup state.
- **Sibling `--mcp` contracts (17.36)**: `cargo xtask app-contract <app>`; ATP passes on the installed binary, SSP/ALP/NWP/EEP pass on their new builds (PRs merged Dec 2026).
- **X11 global shortcut (6.2)** and **rotating disk logging (0.5)**: `XGrabKey` fallback via x11rb for X11 sessions; daily-rotated logs under `$XDG_STATE_HOME/starship-control` with 14-day retention.

### Fixed

- Sidecar health wait no longer treats llama-server's 503 "Loading model" response as ready (real GGUF streams verified end to end).
- Chat rail/dashboard no longer show hard-coded VRAM/CPU/token values or mislabeled network-throughput-as-token-rate charts; composer no longer auto-selects the seeded `remote_only` model.
- Containment probes a real `systemd-run` scope (correct `--property=` syntax) and falls back honestly when unavailable.

## [0.1.0-beta.6] - 2026-11-27

### Added

- **Real local inference (Phase 17.10)**: managed `llama-server` sidecar with runtime discovery, optional SHA-256 pinning, health wait, streaming through the OpenAI-compatible client and process cleanup. No canned model replies remain.
- **Conversation memory and tool loop (17.12, 17.13)**: stored user/assistant/tool messages become model context; `tool_calls` from OpenAI/OpenRouter, Anthropic and Gemini streams are validated, Tier-1 calls execute through the MCP router and their real results are fed back, Tier 2/3 stop for signed approval.
- **Cloud model discovery (17.20–17.25)**: real provider `/models` calls, persisted catalog, provider test/refresh commands, manual model-id validation, searchable grouped model picker with favorites and badges.
- **OpenRouter correctness and guards (17.26, 17.27)**: SSE comment/error handling, optional `HTTP-Referer`/`X-Title`, tool capability gating, context-window estimate/trimming, `cargo xtask provider-smoke <provider>`.
- **Threat model and performance budgets (16.7, 16.8)**: `docs/THREAT_MODEL.md`, measured idle/PSS/CPU/HUD/event budgets and a warn-only CI job.

### Changed

- Removed production simulation: unavailable apps/tools now return typed errors, launches report real PIDs, screencast plans require real CET telemetry and all fake chart/dashboard data is gone. A `cargo xtask check-no-fakes` gate runs in CI and as a release preflight.
- GGUF downloads verify magic bytes and size before promotion; missing local models are marked not downloaded; `cmd_model_delete` confines file removal to the models directory.
- Streaming errors are mapped to plain-English copy with bounded retry; the artificial per-chunk delay is gone.
- Releases are optional and at the maintainer's discretion; no timeline or milestone is committed.

### Fixed

- Documentation drift across `PLAN.md`, `GAP-CLOSURE-PLAN.md`, `AUDIT.md`, `DATABASE.md`, `ARCHITECTURE.md`, `API.md` and Phase 9 evidence files.

## [0.1.0-beta.5] - 2026-11-26

### Changed

- **Colorful dashboard and charts**: Each chart series and component role now uses a distinct hue instead of collapsing to violet/sky. Throughput = blue + amber, latency bars = blue + pink, model-states donut = sky/amber/purple/red, and the global chart palette is `primary, blue, amber, pink, purple, orange, sky, red`.
- **Distinct component accents**: `--accent-blue` → blue, `--accent-teal` → purple, positive/healthy → sky, with amber/pink/purple/orange/red kept separate. Chips and badges gained per-hue solid tints (blue, amber, pink, purple, orange, sky, red) in `app-accent.css`.
- Primary buttons, links and focus rings remain **Violet**; no green is used anywhere (the `check:linear` gate still passes).

## [0.1.0-beta.4] - 2026-11-26

### Changed

- **Violet primary accent**: Starship Control's per-app accent is now **Violet**, isolated in `app/src/styles/app-accent.css` (`--primary #8B3DFF` dark / `#6D28D9` light, `--primary-text #B28CFF` / `#6D28D9`). Primary buttons, links, focus rings, active nav and selected tabs use the Violet accent; all other tokens stay identical to the shared six-app palette.
- **Green and teal removed**: Positive, healthy, online, done and up now use `--sky` (replacing green); teal is dropped from series lists. Chart series order is `--primary, --sky, --amber, --pink, --blue` (purple skipped as a near-duplicate of the Violet primary).
- **Design gate**: `check:linear` now also validates `app-accent.css` (sha256 sync), rejects foreign-app primary accents and any green hue (75–170°), and enforces the full Plan §8 contrast matrix alongside the retired-value list. `DESIGN.md` (v2.2) and `AGENTS.md` mirror the Violet palette.

## [0.1.0-beta.3] - 2026-11-26

### Changed

- **Shared Linear color palette migration**: Replaced the SSC palette with the byte-identical six-app `linear-theme.css` (dark `#1C1C1C`/`#292929` surfaces, `#346AFE` blue, `#1A9942` green, `#FC4232` red). Dark primary buttons now use white fill with dark text; light stays blue.
- **Runtime chart colors**: `echarts-linear-theme.ts` reads CSS variables via `getComputedStyle` and re-colors on live theme toggle; no hex literals remain in chart code.
- **Design gate**: `check:linear` now enforces token-only colors, retired-value rejection, ATP token sha256 sync, the single allowed `--shadow-card`, and WCAG contrast pairs; `DESIGN.md` and `AGENTS.md` mirror the new palette.

## [0.1.0-beta.2] - 2026-11-25

### Changed
- **Finalized & Locked Linear Design System (`DESIGN.md` v2.1)**: Standardized on opaque Linear surfaces (`#050505`/`#111213`/`#1A1B1E` dark and `#F3F4F6`/`#FFFFFF`/`#F4F5F7` light), `#3355FF` primary accent, self-hosted `Inter` + `JetBrains Mono` typography, `1280×800` Cockpit (`40px` TitleBar, collapsible `240px → 56px` Sidebar, `36px` Breadcrumb), and solid opaque `420×64` Floating HUD with live dark/light theme synchronization and zero blur regressions (`npm run check:linear`).
- **Documentation & Roadmap Sync**: Aligned `PRD.md`, `ARCHITECTURE.md`, `DATABASE.md`, `API.md`, `PLAN.md`, `GAP-CLOSURE-PLAN.md`, `AGENTS.md`, `README.md`, `docs/release-audit.md`, and `docs/evidence/AUDIT.md` with actual crate implementations (`starship-health`, `xtask`, migrations `0001`–`0006`, Phases 9–15 complete, Phase 16 & native `llama-cpp-2` bindings remaining open).
- **Packaging & Release Signing**: Locked `nfpm` `.deb`/`.rpm`/`.pkg.tar.zst` distribution policy, retired AUR/VM plans, and enabled GPG `SHA256SUMS.sig` release signing.

## [0.1.0-beta.1] - 2026-11-24

### Added
- **Unified Linear-Style Design System**: Adopted solid matte surfaces (`#050505`, `#111213`, `#1A1B1E`), `1px` precision hairline borders (`rgba(255,255,255,0.08)`), `#3355FF` accent, and zero blur across Cockpit and HUD.
- **ECharts 6 Telemetry & Command Center**: Integrated Linear-themed real-time charts for CPU, RAM, GPU, VRAM, disk, and inference headroom diagnostics.
- **Packaging & CI**: Configured `.github/workflows/ci.yml` and reusable `nfpm` release packaging (`packaging/nfpm.yaml`) generating `.deb`, `.rpm`, and `.pkg.tar.zst` packages.
- **Ecosystem Bridge**: Unified orchestration, discovery, safety arbiter, event-sourced run log, and admission control for Easy Edits Pro, Screen Studio Pro, Audio Labs Pro, Net Watch Pro, and Agentic Tuneup Pro.
