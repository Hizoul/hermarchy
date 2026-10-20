# rusty-hermes-desktop

A Rust + Qt (cxx-qt/QML) desktop control panel for
[Hermes Agent](https://hermes-agent.nousresearch.com) — a desktop port of
[Hermes Mobile](https://github.com/Hy4ri/hermes-mobile). Talks to the running
Hermes dashboard (REST + WebSocket JSON-RPC) over a trusted LAN.

- **Plan:** [docs/PLAN.md](docs/PLAN.md) — phases, cards, acceptance criteria.
- **Worker contract:** [AGENTS.md](AGENTS.md).
- **Reference checkout:** `../mobile/` (Hermes-Mobile Android app, read-only).
- **Work tracking:** Kanban board `rusty-desktop`
  (`hermes kanban --board rusty-desktop list`).

Status: planning — Phase 0 (foundations) not started.

## Dev loop

Everything builds and tests inside podman (`container/`), never on the host.
The dev image is `localhost/hermes-desktop-dev:latest` (`container/build.sh`
creates it when missing).

- `container/run.sh smoke` — the card gate: fmt, clippy, unit tests, the
  color-literal guard and every offscreen smoke.
- `container/run.sh cargo run -q -p hermes-app -- --screenshot <screen> <out.png>
  [--theme-fixture light|dark|none] [--size WxH]` — render one screen offscreen
  against the in-memory fixtures and write a PNG. Screens: `chat`, `sessions`,
  `connect`, `logs`, `cron`, `kanban`, `settings`, `analytics`. `--theme-fixture`
  picks the Omarchy light palette, the catppuccin dark fixture, or (default)
  no Omarchy state. HOME and the XDG dirs point at a temp root, so the real
  config is never read. Exit 0 = PNG written; non-zero prints the reason.
- `container/run.sh bash scripts/screenshots.sh` — all 8 screens x {light,
  dark} into `target/screens/<screen>-<theme>.png` (16 files).
