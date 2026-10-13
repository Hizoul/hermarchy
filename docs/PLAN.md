# Rusty Hermes Desktop — Implementation Plan

> **For Hermes workers:** work card-by-card on the kanban board `rusty-desktop`
> (`hermes kanban --board rusty-desktop ...`), assigned profile `desktop-dev`.
> This file is the detailed spec behind every card; `../AGENTS.md` carries the
> working contract (env, commits, verification). Read both before starting any card.

**Goal:** A Rust + Qt (cxx-qt/QML) desktop control panel for Hermes Agent — a
desktop port of the Hermes-Mobile Android app, native on Linux (runs well under
Omarchy/Hyprland), speaking the same dashboard REST API + WebSocket JSON-RPC
gateway over a trusted LAN.

**Tech stack:** Rust (stable), cxx-qt + QML/QtQuick (Qt 6), tokio (async,
bridged into Qt via cxx-qt signals/slots), tungstenite (WS), reqwest (REST),
rusqlite (local store), cargo + clippy + rustfmt.

---

## Decisions locked (2026-10-13, user-confirmed)

| # | Decision | Choice |
|---|----------|--------|
| 1 | Rust ↔ Qt binding | **cxx-qt (KDE-backed) + QML** |
| 2 | Phase-1 MVP scope | **Connect + chat** (profiles, probe/auth, streaming chat, local history) |
| 3 | Omarchy stance | **Neutral modern Linux-first UI** + an **Omarchy theme adapter**: read the host's Omarchy theme info and adapt; never a hard clone |
| 4 | Keyboard-first | App fully keyboard-controllable; `?` opens a **searchable shortcut palette** (type-to-filter, arrows, Enter selects, Esc closes) |
| 5 | Long-horizon roadmap | Ops (sessions/logs/processes) → Scheduling (cron + kanban control UI) → Config screens → **Analytics / token usage** → Packaging (order revisable; packaging last) |
| 6 | Execution model | Dedicated worker profile **`desktop-dev`** + gateway dispatcher on kanban board **`rusty-desktop`**; humans answer `needs_input` blocks |

## Hard constraints

- **Immutable host (ostree).** No host package installs, ever. Every
  cargo/Qt build and test runs inside podman containers under
  `container/` (Containerfile + build.sh/run.sh) following the
  `podman-dev-containers-immutable-host` skill.
- **`../mobile` is a read-only reference checkout** (its own repo, `dev`
  branch). Read it, never modify or commit it.
- **Never push this repo.** Workers commit locally: gitmoji + short lowercase
  summary (`:sparkles: scaffold hermes-proto`), no scopes, no trailers, atomic
  commits. User rewrites/reviews history before any publish.
- **Cleartext HTTP/WS on trusted LAN is intentional** (parity with mobile).
  Do not add transport encryption as a "fix"; HTTPS/mTLS parity is a Phase-2
  concern if ever requested.
- **Workers are one-shot.** They cannot ask the user mid-run.
  Ambiguity → `kanban_block(kind="needs_input", reason="<precise question>")`.
  Otherwise verify and complete with an honest summary comment.
- **Color literals** live only in theme code (mirrors mobile issue #622).
  UI code uses tokens only.
- **Gateway drift:** the RPC contract snapshot must sync like mobile's
  (`scripts/sync-contract.sh`), not be hand-diverged.

## Assumptions (flag if wrong)

- Chat turn mechanics: turn starts via RPC (mobile traces: `session.start_chat`
  + steer/interrupt), streamed output arrives as gateway WS events or typed
  responses — exact method set is traced from mobile source in task T3 and
  recorded in `docs/protocol-notes.md` before any implementation locks in.
- Connection profiles + tokens: TOML config under `~/.config/rusty-hermes/`
  (0600), secrets in a 0600 file or OS keyring (task T7 picks the minimal safe
  one and documents it).
- Workers commit — per linerider-style convention for agent-driven repos.
  If you want user-only commits, say so and cards get a redline.

## Reference material

- `../mobile/AGENTS.md` — architecture conventions of the Android app (read for
  feature parity thinking; its Compose/patterns don't port, its *semantics* do).
- `../mobile/DESIGN.md` — visual/interaction requirements + accessibility.
- `../mobile/app/src/test/resources/gateway-contract/openrpc.json` — gateway
  contract (258 typed methods). Copy into `crates/hermes-proto/tests/fixtures/`.
- `../mobile/app/src/main/java/com/m57/hermescontrol/data/remote/` — Retrofit
  REST surface + auth/cookie handling.
- `../mobile/app/src/main/java/com/m57/hermescontrol/ui/chat/ChatViewModel.kt`
  — chat turn + streaming flow.
- `docs/protocol-notes.md` — worker-maintained record of every traced RPC/REST
  fact (created in T3, extended by each protocol-touching card).

## Crate layout (target)

```
desktop/
├── docs/PLAN.md            ← this file
├── docs/protocol-notes.md  ← traced RPC/REST facts (worker-maintained)
├── AGENTS.md               ← worker contract
├── README.md
├── container/              ← Containerfile + build.sh + run.sh (podman)
├── scripts/                ← sync-contract.sh, smoke checks
└── crates/
    ├── hermes-proto/       ← REST + WS client, JSON-RPC types, contract tests
    ├── hermes-store/       ← connection profiles + chat history (rusqlite)
    └── hermes-app/         ← cxx-qt app: qml/ UI, theme/, shortcut registry
```

Process model: single binary; tokio sidecar owns REST + WS + reconnects;
cxx-qt bridge exposes typed signals/slots into QML. UI never touches the
network directly. Store access stays on a dedicated thread.

## Phases and cards

All cards: workspace `dir:/var/home/mmb/git/rusty-hermes/desktop`,
assignee `desktop-dev`, ≤2 retries. Phase-0 roots (T1, T3, T9) and Phase-2
epics (E1–E5) start **blocked** as the user's review gate; parent-linked
children sit in `todo` and auto-promote as parents complete.

### Phase 0 — Foundations

| Card | Title | Depends | Acceptance (short) |
|------|-------|---------|--------------------|
| T1 | workspace scaffold + podman build env | — | `cargo build` + `cargo test` green inside container |
| T2 | cxx-qt smoke window | T1 | offscreen QML window binary, `--selftest` exits 0 |
| T3 | proto: types + contract tests + sync script | — | typed `RpcMethods` subset compiles; fixture tests pass; drift script exists |
| T4 | REST auth module (probe/token/basic + cookie) | T3 | fixture-tested auth paths incl. token-invalidation case |
| T5 | WS client core (JSON-RPC framing, events, reconnect) | T3 | framing/reconnect unit tests; live-ws integration test |
| T9 | chat history store (rusqlite schema from mobile Room) | — | store open/insert/query tests; migrations policy decided |

### Phase 1 — MVP "connect + chat"

| Card | Title | Depends | Acceptance (short) |
|------|-------|---------|--------------------|
| T6 | shell + keyboard nav + `?` palette | T2 | all listed shortcuts work end-to-end in smoke run |
| T7 | connect screen + profile CRUD (TOML + secret store) | T4 | probe→auth→save→restart roundtrip, all three state views |
| T8 | chat streaming UI | T5, T6, T9 | end-to-end turn: start→stream render→interrupt; message persistence |
| T10 | theme engine (tokens + light/dark) + Omarchy adapter | T6 | theme tokens only in theme code; Omarchy palette detected & applied with fallback |
| T11 | MVP integration pass + request-review | T7, T8, T10 | full runbook executed against live dashboard; card moved to `review` |

### Phase 2 — Roadmap epics (each starts with a decompose child)

| Card | Epic | First child |
|------|------|-------------|
| E1 | Ops: sessions, live logs, processes | D1: decompose → bite-sized cards |
| E2 | Scheduling: cron manage + kanban control UI (view boards, answer `needs_input`) | D2 |
| E3 | Config: skills/plugins/toolsets/models/providers + env keys | D3 |
| E4 | Analytics + token usage | D4 |
| E5 | Packaging: PKGBUILD / Omarchy install path, release builds | D5 |

### MVP definition of done

1. `hermes dashboard` running on this host (loopback or LAN).
2. Desktop app starts under Wayland/Hyprland; connect flow completes with
   token (and basic-auth mode exercised in tests).
3. A chat turn streams live into the transcript; interrupt + steer work;
   restart survives with history restored from local store.
4. `?` palette opens, filters while typing, Enter executes, Esc closes.
5. No color literals outside theme code. `cargo test` + clippy green in the
   container.

## Verification strategy

- Per card: `cargo test` (unit + fixture) inside the container; UI cards add a
  scripted smoke run (`QT_QPA_PLATFORM=offscreen ./scripts/smoke-*.sh`).
- Protocol cards: golden-fixture tests against the copied contract; drift check
  runs in the container test step.
- Integration (T11): documented runbook against a real dashboard + screenshot
  note into the task comment (text is enough for review).
- T11 ends with `request-review` (NOT complete): implementation done, verdict
  from the user/orchestrator.

## Risks / tradeoffs

| Risk | Mitigation |
|------|------------|
| cxx-qt maturity / QML↔Rust friction | Strict layering (QML dumb, Rust smart); T2 smoke proves the split early |
| Contract drift breaking typed client | Snapshot + drift check, synced from mobile upstream |
| Gateway token invalidates on dashboard restart (same class as mobile B-class) | Probe → clear 401 state message; reconnect asks re-auth, never silently retries auth loops |
| Parallel workers in one worktree | Dependencies serialize touching-cards; heavy parallel phases move to `worktree:` mode later |
| Omarchy theme discovery is moving ground | T10 researches live config paths, records in protocol-notes, adapter is best-effort with neutral fallback |
| rusqlite vs Room schema divergence | Schema subset documented in protocol-notes; migration policy written down before code (T9) |

## Open questions (none blocking)

- If basic-auth "default admin/hermes" wording should surface in the UI, T7's
  card answers via needs_input.
- Packaging (E5) decides tar.gz + PKGBUILD + optional Omarchy hook ordering
  during its decompose.