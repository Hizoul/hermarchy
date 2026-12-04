# hermarchy — Architecture

> Rules and design decisions for the codebase. The current work plan is
> [QOL-PLAN.md](QOL-PLAN.md); the worker contract is [AGENTS.md](../AGENTS.md).
> This file was split out of the original October plan; that plan is in git
> history at `d24d102:docs/PLAN.md`.

**Goal:** A Rust + Qt (cxx-qt/QML) desktop control panel for Hermes Agent — a
desktop port of the Hermes-Mobile Android app, native on Linux (runs well under
Omarchy/Hyprland), speaking the same dashboard REST API + WebSocket JSON-RPC
gateway over a trusted LAN.

**Tech stack:** Rust (stable), cxx-qt + QML/QtQuick (Qt 6), tokio (async,
bridged into Qt via cxx-qt signals/slots), tungstenite (WS), reqwest (REST),
rusqlite (local store), cargo + clippy + rustfmt.

---

## Decisions (2026-10-13, user-confirmed)

| # | Decision | Choice |
|---|----------|--------|
| 1 | Rust ↔ Qt binding | **cxx-qt (KDE-backed) + QML** |
| 2 | Phase-1 MVP scope | **Connect + chat** (profiles, probe/auth, streaming chat, local history) |
| 3 | Omarchy stance | **Neutral modern Linux-first UI** + an **Omarchy theme adapter**: read the host's Omarchy theme info and adapt; never a hard clone |
| 4 | Keyboard-first | App fully keyboard-controllable; `?` opens a **searchable shortcut palette** (type-to-filter, arrows, Enter selects, Esc closes) |
| 5 | Long-horizon roadmap | Ops (sessions/logs/processes) → Scheduling (cron + kanban control UI) → Config screens → **Analytics / token usage** → Packaging |
| 6 | Execution model | Worker profile **`default`** + gateway dispatcher on kanban board **`hermarchy`**; humans answer `needs_input` blocks (current settings: AGENTS.md) |

## Hard constraints

- **Immutable host (ostree).** No host package installs, ever. Every
  cargo/Qt build and test runs inside podman containers under
  `container/` (Containerfile + build.sh/run.sh).
- **`../hermes_mobile` is a read-only reference checkout** (its own repo, `dev`
  branch). Read it, never modify or commit it.
- **Cleartext HTTP/WS on trusted LAN is intentional** (parity with mobile).
  Do not add transport encryption as a "fix"; HTTPS/mTLS parity is a later
  concern if ever requested.
- **Workers are one-shot.** They cannot ask the user mid-run.
  Ambiguity → `kanban_block(kind="needs_input", reason="<precise question>")`.
  Otherwise verify and complete with an honest summary comment.
- **Color literals live only in theme code** (mirrors mobile issue #622). UI
  code uses tokens only. Enforced by `scripts/check-color-literals.sh`.
- **Gateway drift:** the RPC contract snapshot syncs from mobile with
  `scripts/sync-contract.sh`; it is not hand-diverged.

## Reference material

- `../hermes_mobile/AGENTS.md` — architecture conventions of the Android app
  (read for feature parity thinking; its Compose/patterns don't port, its
  *semantics* do).
- `../hermes_mobile/DESIGN.md` — visual/interaction requirements + accessibility.
- `../hermes_mobile/app/src/test/resources/gateway-contract/openrpc.json` —
  gateway contract (typed methods). Copied into `crates/hermes-proto/tests/fixtures/`.
- `../hermes_mobile/app/src/main/java/com/m57/hermescontrol/data/remote/` —
  Retrofit REST surface + auth/cookie handling.
- `../hermes_mobile/app/src/main/java/com/m57/hermescontrol/ui/chat/ChatViewModel.kt`
  — chat turn + streaming flow.
- `docs/protocol-notes.md` — worker-maintained record of every traced RPC/REST
  fact.

## Crate layout

```
hermarchy/                  (git root)
├── docs/ARCHITECTURE.md    ← this file
├── docs/protocol-notes.md  ← traced RPC/REST facts
├── AGENTS.md               ← worker contract
├── README.md
├── container/              ← Containerfile + build.sh + run.sh (podman)
├── scripts/                ← sync-contract.sh, check-color-literals.sh, smoke checks
└── crates/
    ├── hermes-proto/       ← REST + WS client, JSON-RPC types, contract tests
    ├── hermes-store/       ← connection profiles + chat history (rusqlite)
    └── hermes-app/         ← cxx-qt app: qml/ UI, theme/, shortcut registry
```

Process model: single binary; tokio sidecar owns REST + WS + reconnects;
cxx-qt bridge exposes typed signals/slots into QML. UI never touches the
network directly. Store access stays on a dedicated thread.

## Verification strategy

- Per change: `cargo test` (unit + fixture) inside the container; UI changes add
  a scripted smoke run (`container/run.sh smoke`, or the matching `*smoke` target).
- Protocol changes: golden-fixture tests against the copied contract; the drift
  check runs in the container test step.
- Integration: the documented runbook against a real dashboard
  ([runbook-mvp.md](runbook-mvp.md)), with the result recorded in text.

## Risks / tradeoffs

| Risk | Mitigation |
|------|------------|
| cxx-qt maturity / QML↔Rust friction | Strict layering (QML dumb, Rust smart); the offscreen smoke proves the split |
| Contract drift breaking typed client | Snapshot + drift check, synced from mobile upstream |
| Gateway token invalidates on dashboard restart (same class as mobile B-class) | Probe → clear 401 state message; reconnect asks re-auth, never silently retries auth loops |
| Omarchy theme discovery is moving ground | Live config paths recorded in protocol-notes; adapter is best-effort with neutral fallback |
| rusqlite vs Room schema divergence | Schema subset documented in protocol-notes; migration policy written down before code |

## MVP definition of done

1. `hermes dashboard` running on this host (loopback or LAN).
2. Desktop app starts under Wayland/Hyprland; connect flow completes with
   token (and basic-auth mode exercised in tests).
3. A chat turn streams live into the transcript; interrupt + steer work;
   restart survives with history restored from local store.
4. `?` palette opens, filters while typing, Enter executes, Esc closes.
5. No color literals outside theme code. `cargo test` + clippy green in the
   container.
