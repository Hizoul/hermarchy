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
- `hermes-app --demo [--theme-fixture light|dark|none]` — the interactive twin
  of `--screenshot` (card Q2): the same fixtures, but the window stays open and
  follows the nav rail and the shortcuts, so every screen shows its fixture
  data while you click through it (hover, focus rings, menus, popups). Nothing
  is captured and it never exits on its own; the temp state is removed on quit.
  Chat sends its canned turn as soon as the page is live.
- Interactive checks on the computer_use desktop (X display `:20` in the
  agent sandbox, which has no Qt): build a self-contained bundle (binary +
  all libs incl. glibc/loader + Qt plugins + QML modules) and start it there:

  ```bash
  container/run.sh release                          # target/release-dist/hermes-app
  container/run.sh bash scripts/sandbox-bundle.sh   # target/sandbox-bundle/ (~215 MB)
  # the bot screen publishes DISPLAY/XAUTHORITY here only while it runs
  envf=/tmp/hermes-bot-desktop/default/env
  [ -f "$envf" ] || echo "bot screen not running: call computer_use capture once (auto_start), then retry"
  eval "$(grep -E '^(DISPLAY|XAUTHORITY)=' "$envf" | sed 's/^/export /')"
  T=$(mktemp -d)
  HOME=$T XDG_CONFIG_HOME=$T/c XDG_STATE_HOME=$T/s \
    nohup target/sandbox-bundle/run.sh --demo --theme-fixture light > /tmp/hermes-app-ui.log 2>&1 &
  ```

  Then drive it with `computer_use` (capture app='screen' first). The temp
  HOME keeps the real config untouched; seed `$T/s/omarchy/current/theme/
  colors.toml` to test the Omarchy adapter. Close the window when done (the
  title-bar close button or Ctrl+Q); a bare `pkill -f sandbox-bundle` also
  matches your own shell command, so avoid it. Re-run release + bundle after
  every code change you want to test interactively.
