# hermarchy-desktop

A keyboard-first Qt desktop client for [Hermes Agent](https://hermes-agent.nousresearch.com),
written in Rust (cxx-qt + QML). It talks to the running Hermes dashboard
(REST + WebSocket JSON-RPC) over a trusted LAN and has an Omarchy-native look:
flat square surfaces, 1 px borders, one monospace font, and colors from the
live Omarchy theme.

It is a desktop port of [Hermes Mobile](https://github.com/Hy4ri/hermes-mobile).
What came from the mobile app and what was changed by hand is listed in
[docs/PORT-NOTES.md](docs/PORT-NOTES.md).

## Why

Hermes is driven from a terminal, a phone, or a web dashboard. A desktop
client should stay out of the way: every screen is reachable from the keyboard,
the `?` palette lists every shortcut, and the window looks like the rest of an
Omarchy desktop instead of a separate application.

> **TODO (owner):** add the criticism of Electron-based desktop clients that
> motivates this project, with its source. The source has not been verified,
> so no quote or author is written here yet.

## Documentation

- **Port notes:** [docs/PORT-NOTES.md](docs/PORT-NOTES.md) — the Hermes Mobile
  origin and every manual change, with commit references.
- **Release procedure:** [docs/RELEASE.md](docs/RELEASE.md), changes in
  [CHANGELOG.md](CHANGELOG.md).
- **Packaging:** [docs/packaging.md](docs/packaging.md).
- **Architecture:** [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — decisions, hard constraints, crate layout, MVP definition of done.
- **QoL pass:** [docs/QOL-PLAN.md](docs/QOL-PLAN.md) — the owner decisions and card chain.
- **Protocol facts:** [docs/protocol-notes.md](docs/protocol-notes.md) — gateway facts traced from the mobile source.
- **Worker contract:** [AGENTS.md](AGENTS.md).
- **Reference checkout:** `../hermes_mobile/` (Hermes-Mobile Android app, read-only).

Status: version 0.1.0, not yet released (see CHANGELOG.md).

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
- `hermarchy --demo [--theme-fixture light|dark|none]` — the interactive twin
  of `--screenshot` (card Q2): the same fixtures, but the window stays open and
  follows the nav rail and the shortcuts, so every screen shows its fixture
  data while you click through it (hover, focus rings, menus, popups). Nothing
  is captured and it never exits on its own; the temp state is removed on quit.
  Chat sends its canned turn as soon as the page is live.
- Interactive checks on the computer_use desktop (X display `:20` in the
  agent sandbox, which has no Qt): build a self-contained bundle (binary +
  all libs incl. glibc/loader + Qt plugins + QML modules) and start it there:

  ```bash
  container/run.sh release                          # target/release-dist/hermarchy
  container/run.sh bash scripts/sandbox-bundle.sh   # target/sandbox-bundle/ (~215 MB)
  # the bot screen publishes DISPLAY/XAUTHORITY here only while it runs
  envf=/tmp/hermes-bot-desktop/default/env
  [ -f "$envf" ] || echo "bot screen not running: call computer_use capture once (auto_start), then retry"
  eval "$(grep -E '^(DISPLAY|XAUTHORITY)=' "$envf" | sed 's/^/export /')"
  T=$(mktemp -d)
  HOME=$T XDG_CONFIG_HOME=$T/c XDG_STATE_HOME=$T/s \
    nohup target/sandbox-bundle/run.sh --demo --theme-fixture light > /tmp/hermarchy-ui.log 2>&1 &
  ```

  Then drive it with `computer_use` (capture app='screen' first). The temp
  HOME keeps the real config untouched; seed `$T/s/omarchy/current/theme/
  colors.toml` to test the Omarchy adapter. Close the window when done (the
  title-bar close button or Ctrl+Q); a bare `pkill -f sandbox-bundle` also
  matches your own shell command, so avoid it. Re-run release + bundle after
  every code change you want to test interactively.

## Packaging

All packaging also runs inside podman. See [docs/packaging.md](docs/packaging.md)
and [docs/RELEASE.md](docs/RELEASE.md) for the full procedure.

- `container/run.sh packaging-check` — validates the desktop entry, icon and
  package layout.
- `container/run.sh tarball` — relocatable release tarball.
- `container/run.sh pkgbuild` — Arch package (`dist/hermarchy-desktop-*.pkg.tar.zst`),
  built from source in the Arch image (`container/build-arch.sh` creates it).

## Omarchy look

On an Omarchy host the window reads the live theme from
`~/.local/state/omarchy/current/theme/` (`colors.toml`, `shell.toml`) and
re-applies it when the theme changes. Shapes are flat: square corners, 1 px
borders, one monospace font. Colors are the Omarchy palette; other hosts keep
the default palette with the same flat shape. Every color comes from a theme
token (the color-literal guard in `container/run.sh smoke` enforces it).

## Keyboard

Every binding is registered once in `crates/hermes-app/src/shortcuts.rs`, and
the `?` palette lists the same rows. The table below is checked against that
registry by the unit test `readme_keyboard_table_matches_registry`: add or
change a binding there and the table must change with it. Modal scopes (palette,
switcher, slash popup, chat prompt) take their keys first while open, so `Esc`
or `Up` may appear in several rows; each row is active only in its own scope.
Alt-combinations need a real keyboard (the computer_use driver drops Alt).
Mouse text selection is drag on the transcript; the wheel and scrollbar scroll.

### Shell

| Id | Action | Keys |
|----|--------|------|
| `nav.chat` | Go to Chat | `Ctrl+1` |
| `nav.sessions` | Go to Sessions | `Ctrl+2` |
| `nav.connect` | Go to Connect | `Ctrl+3` |
| `nav.logs` | Go to Logs | `Ctrl+4` |
| `nav.cron` | Go to Cron | `Ctrl+5` |
| `nav.kanban` | Go to Kanban | `Ctrl+6` |
| `nav.settings` | Go to Settings | `Ctrl+7` |
| `nav.analytics` | Go to Analytics | `Ctrl+8` |
| `shell.screen_next` | Next screen (Ctrl+PgDn also) | `Ctrl+Tab` |
| `shell.screen_prev` | Previous screen (Ctrl+PgUp also) | `Ctrl+Shift+Tab` |
| `app.zoom_in` | Zoom in | `Ctrl+=` |
| `app.zoom_out` | Zoom out | `Ctrl+-` |
| `app.zoom_reset` | Reset zoom to 100% | `Ctrl+0` |
| `app.toggle_rail` | Hide or show the nav rail | `Ctrl+B` |
| `app.settings` | Open settings | `Ctrl+,` |
| `app.refresh` | Refresh this screen | `F5 / Ctrl+R` |
| `app.new_chat` | New chat | `Ctrl+N` |
| `app.open_palette` | Open command palette | `? / F1` |
| `app.quit` | Quit | `Ctrl+Q` |

Desktop notifications have no key; toggle them from the palette.

### Chat

| Id | Action | Keys |
|----|--------|------|
| `chat.focus_composer` | Focus composer | `Ctrl+L` |
| `chat.open_switcher` | Switch session | `Ctrl+K` |
| `chat.model_picker` | Pick the session model | `Alt+M` |
| `chat.reasoning_picker` | Pick the session reasoning level | `Alt+R` |
| `chat.send` | Send message (steers a running turn) | `Shift+Enter` |
| `chat.recall_prev` | Recall previous message (empty composer) | `Up` |
| `chat.recall_next` | Recall next message, or clear back to empty | `Down` |
| `chat.escape` | Interrupt running turn, or leave the composer | `Esc` |
| `chat.interrupt` | Interrupt running turn | `Ctrl+.` |
| `chat.queue` | Queue message (sent when the turn ends) | `Alt+Enter` |
| `chat.page_up` | Transcript: page up | `PgUp` |
| `chat.page_down` | Transcript: page down | `PgDn` |
| `chat.scroll_top` | Transcript: first message | `Ctrl+Home` |
| `chat.scroll_bottom` | Transcript: latest message | `Ctrl+End` |
| `chat.copy_last_agent` | Copy last agent message | `Ctrl+Shift+C` |
| `chat.toggle_blocks` | Expand or collapse all thinking and tool blocks | `Ctrl+O` |
| `chat.transcript_up` | Transcript: focus previous message (transcript focused) | `K / Up` |
| `chat.transcript_down` | Transcript: focus next message (transcript focused) | `J / Down` |
| `chat.transcript_first` | Transcript: focus first message (transcript focused) | `Home` |
| `chat.transcript_last` | Transcript: focus last message (transcript focused) | `End` |
| `chat.transcript_toggle` | Transcript: expand or collapse the focused block | `Enter / Space` |
| `chat.transcript_leave` | Transcript: back to the composer (interrupts a running turn) | `Esc` |
| `chat.transcript_copy` | Transcript: copy the focused message (transcript focused) | `Y` |
| `chat.toggle_processes` | Toggle processes drawer | `Ctrl+Shift+P` |
| `chat.switch_prev` | Previous session in the list | `Alt+Up` |
| `chat.switch_next` | Next session in the list | `Alt+Down` |

### Chat prompt (inline approval or clarify, active while one is pending)

| Id | Action | Keys |
|----|--------|------|
| `chat.prompt_allow_once` | Prompt: allow this command once | `Alt+Y` |
| `chat.prompt_deny` | Prompt: deny | `Alt+N` |
| `chat.prompt_choice_1` | Prompt: choose the 1st option | `Alt+1` |
| `chat.prompt_choice_2` | Prompt: choose the 2nd option | `Alt+2` |
| `chat.prompt_choice_3` | Prompt: choose the 3rd option | `Alt+3` |
| `chat.prompt_choice_4` | Prompt: choose the 4th option | `Alt+4` |
| `chat.prompt_choice_5` | Prompt: choose the 5th option | `Alt+5` |
| `chat.prompt_choice_6` | Prompt: choose the 6th option | `Alt+6` |
| `chat.prompt_choice_7` | Prompt: choose the 7th option | `Alt+7` |
| `chat.prompt_choice_8` | Prompt: choose the 8th option | `Alt+8` |
| `chat.prompt_choice_9` | Prompt: choose the 9th option | `Alt+9` |
| `chat.prompt_focus` | Prompt: move focus into the prompt | `Tab` |
| `chat.prompt_focus_prev` | Prompt: previous question | `Shift+Tab` |
| `chat.prompt_toggle` | Prompt: toggle the focused choice | `Space` |
| `chat.prompt_submit` | Prompt: submit all answers | `Ctrl+Enter` |
| `chat.prompt_escape` | Prompt: leave the answer box | `Esc` |

### Slash popup (type `/` at the start of the composer)

| Id | Action | Keys |
|----|--------|------|
| `chat.slash_next` | Next slash suggestion | `Down` |
| `chat.slash_prev` | Previous slash suggestion | `Up` |
| `chat.slash_accept` | Complete slash suggestion | `Tab` |
| `chat.slash_close` | Dismiss slash suggestions | `Esc` |

### Model and reasoning pickers (while open)

| Id | Action | Keys |
|----|--------|------|
| `chat.picker_up` | Picker: move up | `Up` |
| `chat.picker_down` | Picker: move down | `Down` |
| `chat.picker_commit` | Picker: choose the selected row | `Enter` |
| `chat.picker_cancel` | Picker: close without choosing | `Esc` |

### Kanban

| Id | Action | Keys |
|----|--------|------|
| `kanban.move_left` | Select card to the left | `H / Left` |
| `kanban.move_right` | Select card to the right | `L / Right` |
| `kanban.move_up` | Select card above | `K / Up` |
| `kanban.move_down` | Select card below | `J / Down` |
| `kanban.first` | Select first card in column | `Home` |
| `kanban.last` | Select last card in column | `End` |
| `kanban.open` | Open selected card | `Enter` |
| `kanban.close` | Close task detail (Esc closes the worker view first) | `Esc` |
| `kanban.worker_open` | Open the card's worker session, read-only live view | `W` |
| `kanban.log_open` | Maximize the open task's live worker log (polls while following) | `O` |
| `kanban.log_close` | Leave the maximized worker log; polling stops | `Esc` |
| `kanban.confirm` | Confirm the open task action | `Enter` |
| `kanban.confirm_cancel` | Cancel the open task action | `Esc / Backspace` |
| `kanban.refresh` | Refresh board | `R / F5` |
| `kanban.tab_prev` | Previous board tab | `[` |
| `kanban.tab_next` | Next board tab | `]` |
| `kanban.toggle_column` | Collapse or expand the selected column | `C` |
| `kanban.board_tab_1` | Select board tab 1 | `Alt+1` |
| `kanban.board_tab_2` | Select board tab 2 | `Alt+2` |
| `kanban.board_tab_3` | Select board tab 3 | `Alt+3` |
| `kanban.board_tab_4` | Select board tab 4 (with five or more boards, tabs 1-4 are shown and the "…" tab lists the rest) | `Alt+4` |
| `kanban.board_filter` | Filter the boards (also the "…" tab) | `Alt+F` |
| `kanban.board_filter_commit` | Open the top board match in the filter | `Enter` |
| `kanban.board_filter_cancel` | Close the board filter | `Esc` |
| `kanban.focus_answer` | Answer a blocked task (detail) | `A` |
| `kanban.submit` | Post comment or answer (detail) | `Ctrl+Enter` |
| `kanban.triage` | Move task to triage (detail) | `T` |
| `kanban.ready` | Mark task ready (detail) | `P` |
| `kanban.unblock` | Unblock task (detail) | `U` |
| `kanban.block` | Block task (detail, confirms) | `B` |
| `kanban.complete` | Complete task (detail, asks for a summary) | `D` |
| `kanban.archive` | Archive task (detail, confirms) | `X` |

### Sessions and analytics

| Id | Action | Keys |
|----|--------|------|
| `sessions.focus_search` | Focus session search | `Ctrl+F` |
| `analytics.range_7` | Show last 7 days | `Alt+1` |
| `analytics.range_30` | Show last 30 days | `Alt+2` |
| `analytics.range_90` | Show last 90 days | `Alt+3` |
| `analytics.sort_next` | Sort models by next column | `Alt+S` |
| `analytics.sort_direction` | Reverse model sort direction | `Alt+D` |

### Palette and session switcher (while open)

| Id | Action | Keys |
|----|--------|------|
| `palette.move_up` | Move selection up | `Up` |
| `palette.move_down` | Move selection down | `Down` |
| `palette.commit` | Run selected command | `Enter` |
| `palette.cancel` | Close palette | `Esc` |
| `switcher.move_up` | Switcher: move selection up | `Up` |
| `switcher.move_down` | Switcher: move selection down | `Down` |
| `switcher.commit` | Switcher: open selected session | `Enter` |
| `switcher.cancel` | Switcher: close | `Esc` |
