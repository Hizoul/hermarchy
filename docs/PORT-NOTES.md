# Port notes: Hermes Mobile to hermarchy-desktop

This file records where the desktop app comes from and every change made by
hand on top of the port. The README links here. Commit hashes are in this
repository (`git show <hash>`) unless marked as a mobile commit.

## Origin

- **Upstream:** [Hermes Mobile](https://github.com/Hy4ri/hermes-mobile), an
  Android app in Jetpack Compose. A read-only checkout lives at `../hermes_mobile/`.
- **Start point:** the desktop repo was planned on 2026-10-13 (`d1af10d`,
  "add plan, worker contract and readme") against the mobile `dev` branch at
  `accc0a80` (2026-10-13, "add Ko-fi support prompts and post-update what's
  new dialog (#1574)").
- **Gateway contract:** the protocol and REST shapes are traced from the mobile
  source. The traced facts, with the mobile file paths, are in
  [protocol-notes.md](protocol-notes.md). The contract snapshot was refreshed to
  mobile **v3.0.1** in `5d7e556` ("refresh gateway contract snapshot to mobile
  v3.0.1"). The v3.0.1 work was merged through the `integrate/mobile-v301`
  branch.
- **Mobile sources used most:** `app/src/test/resources/gateway-contract/openrpc.json`
  (contract), `app/src/main/java/com/m57/hermescontrol/data/remote/` (REST and
  WebSocket clients), `ui/chat/ChatViewModel.kt` (chat turn flow), `AGENTS.md`
  and `DESIGN.md` (conventions and visual requirements).

## Ported surfaces

Each desktop screen follows a mobile feature. The desktop app does not copy the
mobile layout; it reuses the same wire protocol and the same behavior rules.

| Desktop screen | Mobile feature | Main commits |
|----------------|----------------|--------------|
| Connect (probe, token, basic auth, profiles) | connection profiles and sign-in | `76204eb`, `ad60461`, `3dd5385`, `c3bc106` |
| Chat (streaming turns, history, sessions) | chat and session list | `78fe253`, `18ed4fc`, `2dddcd9`, `f486b58` |
| Chat processes panel | running processes | `1ad8126`, `c82f46e` |
| Chat approvals and clarify | approvals and clarify prompts | `8685105`, `b6aff54`, `548ac58`, `1b979af` |
| Chat slash commands | slash command catalog | `bf45567`, `64bf2f2`, `7276778` |
| Chat queued sends, MEDIA directives, tool image paths | queueing and media rendering | `c655c7a`, `a2d67a6`, `7f8fe8c` |
| Sessions | session list and search | `f486b58` |
| Logs | dashboard logs with filters | `6223584`, `83bd329` |
| Cron | scheduled jobs, editor, delivery targets | `a6870eb`, `654253b`, `abaa88b` |
| Kanban (board, task detail, answer and unblock, worker log) | kanban board and tasks | `846699e`, `3e12336`, `a6ea48e`, `86218eb` |
| Settings (config, model, toolsets, skills, plugins, providers, keys, MCP) | config and settings sections | `6cdcd06`, `667dfde`, `6e65c25`, `0803ea0`, `ab27a2d`, `7b0c758`, `90cafbd`, `820992a` |
| Analytics (tokens per model, tools, skills) | usage analytics | `48cc727`, `4caabb3`, `5d02b78`, `e89c233` |

The mobile commits that define these features are on the mobile `dev` branch
and are not repeated here. Trace them in `../hermes_mobile` when a desktop behavior is
in doubt.

## Manual changes made to the desktop app

These are changes with no mobile counterpart, or changes that differ from
the mobile app on purpose. Card ids come from the kanban board and from
[QOL-PLAN.md](QOL-PLAN.md).

### Rename to hermarchy (card t_afde6f6a)

- `c6df834`: app renamed to hermarchy in crates and QML module id.
- `c481337`: packaging, scripts and icon renamed to app id `click.mmb2.hermarchy`.
- `d17e32c`: binary `hermarchy`, package `hermarchy-desktop`.
- `266c7df`: scaffold commit that kept earlier cards' uncommitted kanban and
  shortcut work, made before the rename as AGENTS.md requires.
- Kept on purpose: the Cargo package name `hermes-app`.
- XDG state directory: was `rusty-hermes/` and was kept to avoid orphaning chat
  history, profiles and window state. Moved to `hermarchy/` on 2026-12-04 (single
  user; files copied by hand, keyring items re-keyed to `application=hermarchy`).

### QoL pass (owner decisions in [QOL-PLAN.md](QOL-PLAN.md))

| Card | Change | Commits |
|------|--------|---------|
| Q0 | `--screenshot` offscreen capture, all-screens script, bot-screen bundle | `704a16b`, `411d026`, `279329a` |
| Q1, Q2 | flat Omarchy look tokens, type scale, themed control wrappers, theme font as app default | `8318399`, `e286c99`, `a797e58`, `e8261a0` |
| Q3 | kanban card cut-off fix, cursor model, keyboard navigation | `98e9528`, `b70c450`, `8088e6a` |
| Q4 | markdown rendering with pulldown-cmark | `8ee0660`, `2d05dc6` |
| Q5 | transcript: selectable rows, bubbles, copy, links, stick-to-bottom | `c5f2365`, `20682cb`, `a6d6efb` |
| Q6 | composer auto-grow, session switcher, drafts and recall | `b5e1dbf`, `578182b`, `183b97e` |
| Q7 | window state, zoom, rail collapse, screen cycling, connection indicator | `eea3aa8`, `8d0f9b8`, `bb40fd6`, `89fc2fd` |
| Q8 | desktop notifications for background turns and blocked kanban tasks; urgency hint; click-to-raise | `58bbbfe`, `18e2ee7`, `feace12` |
| Q9, Q10 | inline approval and clarify UI with Alt-key answers | `b6aff54`, `a6b59c6`, `548ac58`, `fbfa263`, `abd9260` |
| Q10b | batch clarify (multi-question, multi-select) | `1b979af`, `472fd42`, `c78650b` |
| Q11 | slash command popup | `bf45567`, `64bf2f2`, `7276778` |
| Q12 | README keyboard table, key-collision test, palette scroll, code block borders | `0b3b84b`, `d6748c8`, `99f94ba` |
| Q15 | usage and last-used times in local time, no UTC suffix | `6d27984` |
| Q16 | release procedure doc and changelog | `03b7b4c` |
| Q18 | kanban Alt+1..4 board tabs, overflow tab, Alt+F board filter | `266c7df` (code), `1665f63` (notes) |
| Q19 | kanban Inbox tab across all boards, inline read-only detail | `cbf1ab6`, `3a5b5a8` |
| Q20 | tool rows: one emoji per tool type, expanded result text, raw JSON behind a toggle | `0cc7ce3`, `278c8ad` |
| Q21 | this document and README | see the commit that adds this file |

### Desktop-only behavior (no mobile counterpart)

- Keyboard-first: every binding is registered once in
  `crates/hermes-app/src/shortcuts.rs`, and the `?` palette lists the same rows.
  The README table is checked against the registry by
  `readme_keyboard_table_matches_registry`.
- Omarchy theme adapter: reads the live Omarchy theme from
  `$XDG_STATE_HOME/omarchy/current/theme/` and re-applies it on change. Other
  hosts keep the default palette with the same flat shape.
- Desktop notifications use the freedesktop notification service. They never
  change focus (no urgency hint: owner decision, t_199ca5b3). The click-to-raise
  action is desktop-only.
- Window state (size, zoom, rail, last screen) is saved between runs.

## Known gaps and leftovers

- Live checks not run in the sandbox (offscreen smokes only): window title,
  taskbar icon under Wayland (`StartupWMClass=hermarchy`; setDesktopFileName may
  be needed), notification click, emoji rendering (the sandbox
  font has no emoji coverage), and the raw-JSON toggle and result expand on a
  real desktop.
- `docs/PLAN.md` and `docs/QOL-PLAN.md` still name the old board slugs and
  profiles. They are history, not current instructions.
- Mobile source paths `com/m57/hermescontrol` and the LICENSE copyright line
  are unchanged, as is the Hermes Agent name and upstream URLs.
