# QoL pass — plan and decisions (board `rusty-hermes`)

Owner: Matthias. Orchestrated from the main Hermes session; cards run on the
kanban board **`rusty-hermes`**, assignee profile **`default`**, every card
pinned to model `claude-haiku-5-5` (provider `anthropic`). Cards form ONE
linear chain (shared `dir` workspace, so no two cards edit the tree at once).

Workspace: `/home/mmb/container/agent_projects/rusty-hermes/desktop`
(`../mobile` is the read-only reference app).

## Decisions (owner-confirmed 2026-10-20)

| # | Topic | Decision |
|---|-------|----------|
| Q1 | Scope | Chat polish + app shell polish + Kanban polish + Omarchy look, plus two parity features: inline approvals/clarify answers and slash commands. No attachments. |
| Q2 | Look | Like `../../rusty-bui` (Omarchy shell widget): **square corners, thin 1px borders, flat surfaces, Omarchy monospace font everywhere**, colors from the live Omarchy theme. Non-Omarchy hosts keep the DEFAULT palette but get the same flat shape. |
| Q3 | Omarchy | Owner runs Omarchy **4.0.6** with a **light** theme. State dir is `~/.local/state/omarchy/current/` (`theme/` dir + `theme.name`); `~/.config/omarchy/current/` does NOT exist. `theme/` contains `colors.toml` (keys: mode, accent, selection, muted, background, dark_background, darker_background, lighter_background, foreground, dark_foreground, light_foreground, bright_foreground, red, yellow, orange, green, …) and `shell.toml` (Omarchy shell style; schema unknown — trace upstream omacom/omarchy or ask). The adapter already finds colors.toml; the UI looks "gray on white with bare input fields" because stock Qt Quick Controls ignore the Theme tokens. |
| Q4 | Text selection | Mouse drag on transcript text must SELECT text, never scroll/swipe. Scrolling = mouse wheel, scrollbar, keyboard. |
| Q5 | Keyboard | Shortcuts beyond tab switching, focused on **Chat and Kanban**. All bindings go through the Rust registry (`shortcuts.rs`) so the `?` palette stays truthful. |
| Q6 | Kanban bug | Cards are cut off on the right: `KanbanScreen.qml` sets the per-column card list width to `columnsFlickable.width - 2*spaceSm` (the WHOLE board viewport) instead of the column width. Owner screenshot: `../cutoff_card.png`. |

## Card chain

| # | Card | Status | Notes |
|---|------|--------|-------|
| Q0 | tooling: container green on this host + `--screenshot` capture mode | done | prerequisite for visual verification |
| Q1 | theme: Omarchy look tokens (flat shape, mono font, full palette tiers, light theme) | done | |
| Q2 | theme: themed control set applied app-wide | done | fixes bare inputs |
| Q3 | kanban: card cut-off fix + keyboard navigation | done (code + smoke); live focus-ring check open | see "Needs owner / orchestrator run" |
| Q4 | chat: full markdown renderer (Rust) | done | |
| Q5 | chat: transcript view (selectable text, bubbles, copy, links, scrolling, collapsible tools) | done (code + smoke); live drag-select and wheel check open | Q12: code blocks get a surface-alt fill and 1 px border |
| Q6 | chat: composer + chat shortcuts + session switcher | done (code + smoke); live key check open | |
| Q7 | shell: desktop feel (window state, zoom, rail, connection indicator, more global shortcuts) | done (code + smoke); live check open | the bot-screen re-check was skipped in an earlier run |
| Q8 | notifications when a turn finishes in the background | partial | notifications fire; urgency hint shipped in Q8b; click-to-raise open, see below |
| Q9 | approvals + clarify: trace + engine | done | |
| Q10 | approvals + clarify: inline UI | partial | inline UI done; urgency hint shipped in Q8b; interactive Alt-key checks open |
| Q10b | clarify: multi-question + multi-select (owner: "one of my most used features") | done | live gateway verification open (checklist) |
| Q11 | slash commands | done | popup verified offscreen; live gateway shapes not verified |
| Q12 | integration pass: full smoke + screenshots + docs | done (this pass) | smoke, clippy, pkgbuild, screenshots green; see Q12 notes |
| Q18 | kanban: Alt+1..4 board tabs, "…" overflow at 5+ boards, Alt+F filter | done (code in 266c7df, verified by t_ae48f0f4); live key check open | 1280x800 capture with 6 boards (`HERMES_KANBAN_FIXTURE_BOARDS=6 --board-filter`) shows the "…" tab and the open filter; smoke EXIT=0 (650 unit tests). Smoke does not drive the QML tab row or filter with 6 boards |
| Q19 | kanban: Inbox board across all boards | done (code in this card); live check open | Leftmost tab; open work (every status but done) across all boards, running first; settings list limits the boards (default all); card opens inline, read-only, Enter/Esc. Unit tests in `kanban_inbox.rs`; 1280x800 capture `--screenshot kanban --inbox` shows 6 cards from Desktop and Ops; smoke EXIT=0. Not driven by smoke: settings list clicks, inline open/close keys. No key binds the Inbox yet (tab click only) |
| Q22 | chat: copy code blocks and focused message | done (code + smoke + offscreen shot); live Omarchy paste check open | Y copies the focused message's plain text (transcript focus). Code-block "Copy code" buttons already existed (Q4). Qt clipboard only; no wl-copy fallback added (live test not run) |
| Q23 | chat: model and reasoning pickers (composer pill, /model, /reasoning, Alt+M / Alt+R) | done (code + unit tests + smoke + offscreen shots); live gateway check open | Pill and Alt+M / Alt+R open a keyboard picker over the composer. `/model` and `/reasoning` are routed (no longer deferred). Reasoning levels and the no-reasoning / always-on rule come from mobile. Live check: not run (no gateway in the sandbox); the mobile contract is in docs/protocol-notes.md "Chat model and reasoning pickers" |
| Q24 | login: keyring-backed silent re-login, newline guard, ticket-mode sign-in | done (code + 11 unit tests + smoke); live keyring round-trip open | Owner decision 2026-11-15 (option A). See "Login decision" below. Real Secret Service round-trip NOT run: no Secret Service in the container. |

### Login decision (Q24, owner 2026-11-15)

Owner: "log in once and almost never again". Decided, not open:

- **Storage.** A gated (ticket-mode) password is saved on a successful sign-in in the desktop Secret Service (`hermes-store/src/vault.rs`, crate `secret-service` 5, pure-Rust crypto, tokio). Items carry `application=rusty-hermes` and `profile=<profile id>`. The keyring file is cleartext on the owner's machine (`Default_keyring.keyring`); accepted risk. Tokens and session cookies stay in `secrets.toml` (0600). The 0600 password file is rejected. The SSH-tunnel "Q2" keyring reference was ported from mobile by mistake and is not a precedent.
- **Profile fields.** `profiles.toml` gains `username` (prefills sign-in) and `reprompt_on_expiry`. Neither is a secret.
- **Newline guard.** `guard_secret` rejects any value with `\n` or `\r`. A rejected password is never stored and any older one is deleted. The profile gets `reprompt_on_expiry` and the connect shows a notice saying why. A token with a line break is never stored either. Escaping is not used, because the gnome-keyring writer/reader bug (gnome-keyring MR !111) corrupts such values.
- **Silent re-login.** On connect to a saved gated profile: a live cookie is used first. On 401 the engine reads the password from the keyring and calls `auth/password-login`, then re-verifies `api/sessions` and persists the new cookie. The password is used for that call only and is not logged.
- **Prompt fallback.** The password is asked for (username prefilled and locked) when: `reprompt_on_expiry` is set, no username is stored, the keyring is missing, locked or empty, or the stored password is rejected (401). The engine probes the URL first so the form is in password mode.
- **Ticket mode never offers "Refresh session token".** Token refresh is a token-mode-only operation. A ticket-mode failure never sets the stale flag, so the button stays hidden (engine-enforced).
- **Scope gap.** Silent renewal covers connect and reconnect from the connect screen. A mid-session 401 from the WS ticket mint is NOT handled here; it still ends in the existing auth-expired state. Follow-up needed if the owner wants the renewal while connected.

Unit tests (fake vault and wiremock gateway, `connect::credential_tests`): newline rejects `\n` and `\r`; ordinary password is stored; keyring missing on connect marks reprompt; expired cookie renews silently; locked/missing/empty keyring falls back to prompt; rejected stored password falls back to prompt; reprompt flag skips the keyring; live cookie skips login; newline token never persisted.

Unverified host checks (run on the Omarchy host, NOT passed in the container):

- [ ] Sign in to a gated dashboard (no checkbox: every successful sign-in saves): the item `application=rusty-hermes, profile=p-…` appears in Seahorse / `secret-tool search application rusty-hermes`.
- [ ] Restart the app with the session cookie removed or expired: the app re-signs in without a prompt when the keyring is unlocked.
- [ ] Lock the keyring (`gnome-keyring-daemon` lock or log out and in) and reconnect: the app shows the password prompt with the username prefilled; it does not hang.
- [ ] Change the dashboard password, reconnect: the rejected-password prompt appears.
- [ ] Sign in with a password containing a line break (paste): the notice says it was not saved, and reconnect asks for the password.

### Q12 notes (integration pass)

- Gate: `container/run.sh smoke` green (fmt, clippy, unit tests, color-literal guard, selftest, chat, sessions, logs, cron, kanban, settings, analytics smokes).
- Keyboard audit: the registry has 88 key-bound actions. A new unit test `no_key_combo_collides_within_a_scope` asserts that no two actions that can be active together share a key combo. The one deliberate shadow is `kanban.refresh` (F5) over `app.refresh` (F5), where the screen row wins by table order; it is listed in the test. Modal scopes (palette, switcher, slash popup, chat prompt) reuse Up/Down/Enter/Esc by design.
- README: new "Omarchy look" and "Keyboard" sections. The keyboard tables are hand-written and checked by `readme_keyboard_table_matches_registry` (every row's id must exist with the same keys, and every key-bound action must have a row).
- Palette: the list is now a scrollable ListView that keeps the selected row in view. It fits 1280x800 with rows and labels intact. It has no visible scrollbar (wheel and keyboard scroll it). Shortcut group headers were not added.
- Chat code blocks: each `<pre>` is wrapped in a one-cell table with `Theme.colorSurfaceAlt` fill and a `Theme.colorBorder` border.

### Q8b notes (urgency hint shipped, click-to-raise open)

- Urgency hint: when a notice passes the gate (window inactive, setting on, rate limit allows), `notify::notify` also queues a request on an mpsc channel (`window_alert.rs`). The shell pump Timer in main.qml calls `shell.pumpAlerts()`, which drains the channel on the GUI thread and calls `hermes_window_alert()`. That C++ shim (`window_alert.cpp`, compiled through `cxx-qt-build`'s `cc_builder`) calls `QWindow::alert(0)` on every visible, inactive top-level window. The alert lasts until the window gets focus.
- Covers every notice that fires: TurnDone, TurnError, KanbanBlocked, ApprovalNeeded, ClarifyNeeded. The card listed four kinds and did not mention TurnError; the shared gate path was used so TurnError is included too.
- Gate: `container/run.sh smoke` green (492 unit tests, including the two new `window_alert` tests), `container/run.sh clippy` green.
- Not verified: the live flag on the bot screen. The sandbox display is X `:20`, and checking the flag there means running the app and triggering a background event. The bot screen's `xprop _NET_WM_STATE` would show `_NET_WM_STATE_DEMANDS_ATTENTION` if it works. Still open for an interactive run.
- Click-to-raise: shipped in Q8c (see the Q8c notes below). The live click is still open.

### Q8/Q10 leftovers (status after Q8b)

- Window urgency hint: done in Q8b (see the Q8b notes above).
- Click-to-raise from the notification: shipped in Q8c (see the Q8c notes).

### Q8c notes (click-to-raise, code shipped, live click open)

- Notice target: every `Notice` maps to a `notify::Target` (`Chat { session_key }`, `Kanban { board, task_id }`, or `Window` when the id is empty). `KanbanBlocked` now carries `task_id`, taken from the blocked event.
- Action path: `notify()` still hands the message to a detached thread. That thread calls `show()`, which adds the freedesktop `default` action, then `NotificationHandle::wait_for_action`. A click on the body (`action == "default"`, pure `action_target`) queues the target on an mpsc channel (`notify::Activations`). The GUI thread never waits.
- Pump: `Shell::pumpAlerts` drains the channel, calls `window_alert::raise()` (C++ `hermes_request_activate`: un-minimize, raise, `requestActivate` on the first visible top-level window), then routes. Chat goes to `nav_to(chat)` and `openSessionRequested`. Kanban goes to `nav_to(kanban)` and `kanbanTaskRequested(board, task_id)`, which main.qml turns into `kanban.selectBoard` and `kanban.openTask`.
- Gate: `container/run.sh smoke` EXIT=0 (497 unit tests, 5 new: routing per notice kind, missing-id fallback, default-action-only, activation queue drain order, cross-thread request). `container/run.sh clippy` EXIT=0.
- Not verified (needs a session bus and an owner-approved click, gated card): the click on the live notification, whether the compositor honours `requestActivate` (focus-stealing prevention may refuse it; the urgency hint is still set), and the kanban open path on the live window. Each notice's `wait_for_action` thread lasts until the notification closes, so a notice nobody dismisses keeps one parked thread; the rate limit caps this.
- Not done: the kanban open path selects the board from the notice, so it relies on the board still being present on the server. If the board was removed, `selectBoard` shows its existing "no longer available" error.

## Needs owner / orchestrator run

Interactive checks that need a real keyboard and mouse. The computer_use driver drops Alt, and key/click actions need owner approval, so workers did not run them.

- [ ] Chat: drag-select transcript text without scrolling; Ctrl+C copies; right-click menu; wheel unsticks auto-follow and "jump to latest" appears.
- [ ] Chat: composer grows; Up recalls the last message; Ctrl+K switcher filter + Enter; Esc while turning interrupts.
- [ ] Kanban: arrows and hjkl move the card cursor with a visible focus ring; Enter opens detail, Esc closes; detail text is selectable; no clipped cards.
- [ ] Shell: Ctrl+Tab cycles screens; Ctrl+= / Ctrl+0 zoom; Ctrl+B collapses the rail; tooltips appear; resize, close and restart with the same temp HOME restores size and last screen.
- [ ] Palette `?` at 800 px: scroll with wheel, Up/Down keep the selection in view (offscreen capture verified; live keys not run).
- [ ] Alt+Y / Alt+N / Alt+1..9 in an inline approval or batch clarify; Space in the composer while a prompt is pending.
- [ ] Slash popup on the live window (Q11) and the composer's Tab/Enter completion.
- [ ] Window urgency hint on the live window (Q8b; smoke-tested only) and click-to-raise from the notification (Q8c; code shipped, live click not run).

## Owner manual test checklist (Omarchy)

Run these on the Omarchy host with the real dashboard.

1. Theme switch hot-reload: change the Omarchy theme while the app runs; the palette and fonts update without a restart.
2. Text selection: drag across chat text and across a code block; copy with Ctrl+C.
3. Notifications: start a long chat turn, switch focus away, and confirm a notification appears when the reply completes (and when a kanban task becomes blocked).
4. Approvals and clarify against the live dashboard: trigger a dangerous command and a 3-question clarify; answer by keyboard and mouse; check the gateway accepts the replies.
5. Window state: resize, zoom, collapse the rail, close, reopen; the size, zoom and screen come back.
6. Palette: open with `?` at a short window height; scroll the list and check the selection stays visible.

## Manual test checklist (open points)

- [ ] verify clarify reply against a live gateway: desktop sends a single-question server-request clarify as `{"answer": "<text>"}` (mobile shape); the contract's `ClarifyResult` documents `{"answers": {...}}`. Confirm the gateway accepts `{answer}` before relying on it (docs/protocol-notes.md, Approvals + clarify, and Q10 section).
- [ ] Q8 leftovers still open: click-to-raise from the notification. The urgency hint shipped in Q8b and is still unchecked on the live window.
- [ ] Interactive check of the inline prompt keys (Alt+Y, Alt+N, Alt+1..4, Tab) in the real window with a live approval (computer_use, AGENTS.md 6b): not run in Q10; the offscreen smoke covers the registry match and the QML command path only.
- [ ] verify a multi-question clarify against the live gateway: a 3-question clarify answered by keyboard replies with one `{answers: {qid: text}}` body, the locked answer included and multi-select picks joined in pick order (docs/protocol-notes.md, Approvals + clarify). The offscreen smoke asserts the same wire body from the fixture.
- [ ] Alt+1..9 in a batch clarify (the bot-screen driver cannot send Alt); the registry tests cover the mapping only.
- [ ] Space typed in the composer while a prompt is pending still inserts a space (t_517f88be bug 7). The shell sink now reports a declined Space as unhandled, which ChatSmoke asserts; the composer side needs a real key event, so it is open for the owner or an orchestrator run. Composer side fixed in t_3db2cca7 (ChatComposer forwards a Space while a prompt waits; offscreen ChatSmoke sends real key events and checks both paths). The live key check stays open.
