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
| Q8 | notifications when a turn finishes in the background | partial | notifications fire, no focus change (Q8b hint withdrawn, t_199ca5b3); click-to-raise open, see below |
| Q9 | approvals + clarify: trace + engine | done | |
| Q10 | approvals + clarify: inline UI | partial | inline UI done; urgency hint withdrawn (t_199ca5b3); interactive Alt-key checks open |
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

### Q8b notes (urgency hint WITHDRAWN, t_199ca5b3)

- Owner decision (chat 2026-11-15): the urgency hint is withdrawn. Notifications still appear, but they must never change focus or the active workspace. The window carries no urgency flag.
- Cause (verified in an external harness on Omarchy/Hyprland): the hint called `QWindow::alert(0)`. With Hyprland `misc:focus_on_activate=true`, the compositor then focused the window and switched to its workspace. A notify without the alert did not steal focus; raise() + requestActivate() works with `focus_on_activate=true`.
- Removed: the `window_alert` mpsc channel, `window_alert::request()/pump()`, the `hermes_window_alert` C++ shim, and the `notify()` call that queued the alert. `Shell::pumpAlerts` now only drains notification clicks.
- Kept: `hermes_request_activate()` on the click path (Q8c). `misc:focus_on_activate` is NOT changed: `false` would block click-to-raise.
- Gate: `container/run.sh smoke` EXIT=0 (685 unit tests; fmt and clippy `-D warnings` clean). `container/run.sh release` EXIT=0; `target/release-dist/hermarchy` and the sandbox bundle binary have the same sha256 (ed84594a...).
- Not verified here (needs Omarchy/Hyprland and a notification daemon, not in the sandbox): the 20 s no-focus-change check on another workspace, and the live click that raises the window. The sandbox bot screen is Xfce (xfwm4, one desktop), has no notification daemon, and its session bus is closed to root. The Hyprland cause came from an external harness.

### Q8/Q10 leftovers (status after Q8b)

- Window urgency hint: withdrawn by owner decision (t_199ca5b3); see the Q8b notes above.
- Click-to-raise from the notification: shipped in Q8c (see the Q8c notes).

### Q8c notes (click-to-raise, code shipped, live click open)

- Notice target: every `Notice` maps to a `notify::Target` (`Chat { session_key }`, `Kanban { board, task_id }`, or `Window` when the id is empty). `KanbanBlocked` now carries `task_id`, taken from the blocked event.
- Action path: `notify()` still hands the message to a detached thread. That thread calls `show()`, which adds the freedesktop `default` action, then `NotificationHandle::wait_for_action`. A click on the body (`action == "default"`, pure `action_target`) queues the target on an mpsc channel (`notify::Activations`). The GUI thread never waits.
- Pump: `Shell::pumpAlerts` drains the channel, calls `window_alert::raise()` (C++ `hermes_request_activate`: un-minimize, raise, `requestActivate` on the first visible top-level window), then routes. Chat goes to `nav_to(chat)` and `openSessionRequested`. Kanban goes to `nav_to(kanban)` and `kanbanTaskRequested(board, task_id)`, which main.qml turns into `kanban.selectBoard` and `kanban.openTask`.
- Gate: `container/run.sh smoke` EXIT=0 (497 unit tests, 5 new: routing per notice kind, missing-id fallback, default-action-only, activation queue drain order, cross-thread request). `container/run.sh clippy` EXIT=0.
- Not verified (needs a session bus and an owner-approved click, gated card): the click on the live notification, whether the compositor honours `requestActivate` (focus-stealing prevention may refuse it; the window is still raised when the compositor refuses focus), and the kanban open path on the live window. Each notice's `wait_for_action` thread lasts until the notification closes, so a notice nobody dismisses keeps one parked thread; the rate limit caps this.
- Not done: the kanban open path selects the board from the notice, so it relies on the board still being present on the server. If the board was removed, `selectBoard` shows its existing "no longer available" error.

### Chat load measurement (t_c86771c2, owner option C1, 2026-11-15)

Measure first; the render path was not changed. Bench: `crates/hermes-app/src/chat_engine/load_bench.rs` (ignored test `session_switch_load_bench`). Run with `container/run.sh cargo test -p hermes-app load_bench -- --ignored --nocapture`.

Fixtures: deterministic (xorshift), 40% user, 45% assistant markdown (headings, lists, fenced code, tables, lines of 400 to 2000 words with no newline), 15% tool rows (JSON content), and three assistant messages of at least 120 KB at 1/4, 1/2 and 3/4 of the history. The bench is a debug (`cargo test`) build, so absolute numbers are inflated; the ratios between phases are the signal.

| Phase (ms unless noted) | 500 msgs | 5,000 msgs | 20,000 msgs |
|---|---|---|---|
| Wire payload (`session.resume`, MB) | 1.98 | 17.75 | 66.37 |
| Decode of the resume result (transfer proxy, `serde_json`) | 19.7 | 185.0 | 661.6 |
| Canonical projection (`build_canonical_rows`) | 1.9 | 20.8 | 148.8 |
| Store upsert (`upsert_messages`, fresh store) | 121.6 | 1,037.0 | 3,414.1 |
| Store reconcile DELETE pass (merge minus upsert) | 209 | 17,095 | 235,338 |
| Canonical merge, cold (total) | 330.7 | 18,132.4 | 238,751.8 |
| Store read + `RowView` projection (markdown render), cold | 275.1 | 2,309.7 | 7,672.9 |
| Flush field projection (per-field vectors, `chat_bridge` shape) | 11.3 | 96.1 | 324.0 |
| Canonical merge, warm revisit (total) | 413.6 | 14,129.2 | 238,444.9 |
| Store read + projection, warm revisit | 309.6 | 1,919.7 | 7,642.2 |
| ChatTranscript Repeater row build (QML) | not measured | not measured | not measured |

Reps: 500 and 5,000 are the median of 3; 20,000 is a single run (the merge takes about four minutes). A second full run (556 s total) agreed with the table within about 10%: merge cold 227 / 15,215 / 231,661 ms, load projection 230 / 2,011 / 7,506 ms.

What the table says:
- The store reconcile DELETE dominates. It runs one `DELETE ... WHERE session_id = ? AND id != ? AND (rest_id = ? OR (role = ? AND tool_call_id = ?) OR (role = ? AND rest_id IS NULL AND content = ?))` per row. The schema index covers `(session_id, sort_group, sort_order, id)` only, so each DELETE scans the session. Cost grows about quadratically: 10x rows gives about 80x time, and 20k takes about 4 minutes.
- Markdown projection (store read plus `RowView`) is the second cost, linear: about 7.7 s at 20k.
- Decode and flush are small (under 1 s at 20k).
- The Repeater row build is the one phase this card did not measure. It needs an offscreen Qt timing harness. The `session.resume` network round-trip is also not measured (no live gateway); the decode is the proxy.

Recommendation (for the owner, not implemented here):
1. Fix the reconcile query first (a `rest_id` / `tool_call_id` index, or one set-based DELETE). This is a store change, not a render change, and it removes almost all of the 20k cost. Track it as a follow-up card.
2. Windowed history next: load the newest N rows (for example 200) on switch and page older rows on scroll-up. This bounds projection, flush and the Repeater row count together. It is the only option that also cuts the 7.7 s projection.
3. ListView only if the QML row build is still slow at the windowed size. It helps instantiation cost, not the Rust phases. The Repeater row build must be measured before deciding this.

## Needs owner / orchestrator run

Interactive checks that need a real keyboard and mouse. The computer_use driver drops Alt, and key/click actions need owner approval, so workers did not run them.

- [ ] Chat: drag-select transcript text without scrolling; Ctrl+C copies; right-click menu; wheel unsticks auto-follow and "jump to latest" appears.
- [ ] Chat: composer grows; Up recalls the last message; Ctrl+K switcher filter + Enter; Esc while turning interrupts.
- [ ] Kanban: arrows and hjkl move the card cursor with a visible focus ring; Enter opens detail, Esc closes; detail text is selectable; no clipped cards.
- [ ] Shell: Ctrl+Tab cycles screens; Ctrl+= / Ctrl+0 zoom; Ctrl+B collapses the rail; tooltips appear; resize, close and restart with the same temp HOME restores size and last screen.
- [ ] Palette `?` at 800 px: scroll with wheel, Up/Down keep the selection in view (offscreen capture verified; live keys not run).
- [ ] Alt+Y / Alt+N / Alt+1..9 in an inline approval or batch clarify; Space in the composer while a prompt is pending.
- [ ] Slash popup on the live window (Q11) and the composer's Tab/Enter completion.
- [x] No focus change from notifications (Q8b hint withdrawn in t_199ca5b3; live check: see that card). Click-to-raise from the notification (Q8c; code shipped, live click not run).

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
- [ ] Q8 leftovers still open: click-to-raise from the notification. The urgency hint was withdrawn (t_199ca5b3).
- [ ] Interactive check of the inline prompt keys (Alt+Y, Alt+N, Alt+1..4, Tab) in the real window with a live approval (computer_use, AGENTS.md 6b): not run in Q10; the offscreen smoke covers the registry match and the QML command path only.
- [ ] verify a multi-question clarify against the live gateway: a 3-question clarify answered by keyboard replies with one `{answers: {qid: text}}` body, the locked answer included and multi-select picks joined in pick order (docs/protocol-notes.md, Approvals + clarify). The offscreen smoke asserts the same wire body from the fixture.
- [ ] Alt+1..9 in a batch clarify (the bot-screen driver cannot send Alt); the registry tests cover the mapping only.
- [ ] Space typed in the composer while a prompt is pending still inserts a space (t_517f88be bug 7). The shell sink now reports a declined Space as unhandled, which ChatSmoke asserts; the composer side needs a real key event, so it is open for the owner or an orchestrator run. Composer side fixed in t_3db2cca7 (ChatComposer forwards a Space while a prompt waits; offscreen ChatSmoke sends real key events and checks both paths). The live key check stays open.

### Kanban tab and Inbox settings (t_beb2a1fe)

Two independent settings, both in `window.json` (the app's existing desktop
settings file, `chrome.rs`; no new file format):

- `kanbanInboxBoards`: the Inbox pick. `null` (the default) reads every board.
  Before this card the pick was in memory only; it is persisted now.
- `kanbanHiddenTabs`: the slugs hidden from the board tab row. A hidden board
  stays in the Inbox pick and in the chooser.

Rules (pure, unit-tested in `kanban_tabs.rs` and `kanban_inbox.rs`):

- At least one tab board stays visible. The chooser locks the last one.
- A hidden board that is selected falls back to the first visible tab. The
  Inbox view is not changed by this.
- Unknown slugs (boards removed from the engine) are ignored on read and
  dropped on the next save.
- Alt+1..4 map to the visible tabs.
- The "…" tab shows whenever a board exists. It opens the jump filter, which
  lists visible boards only. "Choose tab boards…" in the same popup swaps the
  list for checkboxes over every board.
- The Inbox "Inbox boards…" panel uses real checkboxes with a hover state.

The shell keeps the Kanban fields when it rewrites `window.json` (`carry_over`).
Kanbansmoke writes to a scratch file in the temp dir, never the owner's file.
Smoke steps 75-85 cover hide/show, Alt+1, fallback, both settings across a
simulated restart (`reloadKanbanPrefs`), and the empty Inbox pick.

### Kanban launch view (t_dbe4f8c9)

Stored in `window.json` next to the Kanban settings of t_beb2a1fe (`kanban_prefs`):

- `kanbanLastBoard`: the board the owner last switched to. Written when the owner
  selects a board (tab, Alt+1..4, the jump filter). Startup selection and the
  fallback after a vanished board are not switches and do not write it.
- `kanbanOpenInboxOnLaunch`: the Settings > Kanban switch "Open Inbox instead of
  the last board". Off by default.

Launch rule (pure, `kanban_prefs::launch_view`): switch ON → Inbox. Switch OFF →
the remembered board, when it is still listed and not hidden. Otherwise (none
remembered, archived, removed, hidden) → Inbox. The alphabetical first board is
never used. The first load that lists boards decides, once per app run
(`KanbanRust::apply_launch`). The Inbox is shown by the page on the one-shot
`startupInbox` flag (`ackStartupInbox`). Kanbansmoke skips the rule.

Both fields are serde-default in `window.json` (`chrome::parse`), so older files load
unchanged. The shell's `carry_over` keeps them on its own saves.
Screenshot: `--screenshot settings <out.png> --settings-section kanban`.

## Clarify prompt drops: trace (card t_2abad333, 2026-11-17)

Status: code trace only. Not reproduced live. The sandbox has no live gateway, and the offscreen `--chatsmoke` fixtures (`fx-clarify-1`, `fixture_event`) bypass the websocket path, so reconnect and multi-session flows cannot be exercised there. No code changed.

Where a clarify request can be lost, delayed or left pending (paths under `crates/hermes-app/src/` unless noted):

1. **Reconnect does not re-deliver open clarify requests (most likely cause).** On `Connected`, `handle_status` calls `trigger_replay` (`chat_engine/events.rs:278-294`). That only calls `session.events.since` from the stream watermark (`events.rs:302-311`) and returns at once when the session has no watermark. It never calls `session.resume` and never reads `open_requests`. `open_requests` arrive only on a `session.resume` reply (`hermes-proto/src/ws/client.rs:1061-1085`), which runs on a session switch, `restore_last`, or a resync (`chat_engine/session.rs:283-355`, `events.rs` `schedule_resync`). Effect: a clarify the gateway opened while the socket was down is not shown until the user switches session away and back, or a resync fires. The gateway keeps the turn waiting. A `clarify.request` event in the replayed ring would recover the card (`chat.rs:298-322`), but then the answer uses the legacy path. Unverified whether the gateway puts it in the ring.

2. **Answers during a reconnect leave a dead card.** `spawn_server_reply` (`chat_engine/prompts.rs:267-300`) fails with "not connected to the gateway" or a write error. `on_prompt_settled` (`chat_engine/answers.rs:243-257`) then keeps the card with a "Could not send the answer" notice. Nothing re-sends the request on reconnect (point 1), so retries go to an id the new socket may not know.

3. **A session switch clears the open prompt list.** `EngineState::reset_for_session` (`chat.rs:1013-1020`) replaces the whole state, so `prompts` and `closed_prompts` are wiped. Recovery depends on the switch-back `session.resume` (`session.rs:355` replays approvals only; clarify comes through the ws dispatch in point 1). Side effect: closed ids are forgotten on every switch, so a request the gateway still lists as open can reappear.

4. **Session filter asymmetry.** Envelope events go through `accepts` (`chat.rs:796`, `events.rs:92-94`). A `clarify.request`, `clarify.expire` or `clarify.settled` event for a session other than the bound runtime is dropped silently. Live `clarify` server requests are not filtered (`events.rs:80`, `on_server_request` `events.rs:21`), so a request for session A can show in session B's chat. Its reply goes by server request id, so it still lands. Mobile filters replayed clarify `open_requests` by session id (`docs/protocol-notes.md` ~L5329, `ChatViewModel.kt` `restoreResumeClarifyRequest`); the desktop does not. Depending on which delivery path the gateway uses, the card appears in the wrong chat or is missing from the right one.

5. **Turn end clears every prompt.** `MessageDone` (`chat.rs:1159-1161`) and `reduce_complete` (`chat.rs:1411-1420`) clear `state.prompts` without closing the ids. This is intended and tested (`chat_prompts.rs:908` `turn_end_clears_open_prompts`), and mobile does the same (`ChatWsEventReducer.kt` ~L1186, `clarifyRequest = null`). The risk: a `message.complete`/`message.done` for the session that arrives while a clarify is still open on the gateway (replay ordering, a background turn in the same session, an interrupt sentinel) hides the card while the gateway still waits. It returns only via the switch-back in point 3. Gateway ordering not verified.

6. **Delegate reuse in QML.** `ChatPromptList.qml:24` uses `model: list.chat.promptIds.length` (a count model). `ChatPromptBlock.qml:29` binds `promptId` to `chat.promptIds[index]`. When an earlier prompt is removed, delegates are reused by index, so block-local state (`armedChoice`, focus, typed text in the free-text field) can carry over to the next prompt. This is a wrong-prompt display risk, not a drop. Not reproduced; needs the interactive check from the Q10 checklist.

Not a cause: events that arrive during a `session.resume` are queued behind the engine loop (`task_loop.rs:40-70`, `handle_op` awaited inline) and processed after the resume binds the runtime. They are delayed by up to `SUBMIT_TIMEOUT` (30 s), not dropped.

Recovery when the request is re-sent: a new request id shows (`chat_prompts.rs:436-460` `upsert_prompt`). A replay of an id closed in this session is suppressed (`closed_prompts`), but the closed list is reset on every switch (point 3).

Steps to reproduce point 1 on a live gateway (not run):
1. Open a chat and send a prompt that makes the agent call `clarify`.
2. While the card is open, drop the socket (stop the dashboard, or block the network) for more than the reconnect window.
3. Restore the gateway and wait for `Connected`.
4. Expected: the card is shown again. Predicted by the code trace: it is not, until the user switches session away and back.
Capture with `HERMES_CLARIFY_TRACE=1` and the gateway log around step 2.

Proposed follow-up card (not implemented here):
- Re-attach on reconnect: on `Connected`, when the stored session is bound, call `session.resume` (or a targeted open-request read) so `open_requests` re-deliver. Keep prompts across the reconnect. Filter replayed and live clarify requests by `session_id == runtime_id`, as mobile does. Add a chat_engine test that feeds a reconnect with an open `clarify` through the fixture seam.
- Turn-end clear: keep prompts whose gateway state is still open after `MessageDone` until `clarify.settled`/`clarify.expire`, once the gateway ordering is confirmed live.
- QML: key `ChatPromptList` delegates by prompt id (ListModel or keyed Repeater) so block-local state cannot carry across prompts.

### Follow-up: re-delivery on reconnect (card t_bb9164d9, 2026-12-03)

Status: live repro NOT run. No gateway is reachable from the card sandbox (127.0.0.1:9119, :9219, :9220 refuse connections; `~/.hermes` is absent). Code-only answers below.

- **(a) Does an open clarify card re-appear after reconnect with no session switch? NOT ESTABLISHED (needs owner live check).** Code trace predicts no (point 1 above). Not verified live. Owner action: run the 4-step repro in point 1 against a live gateway and record the result here.
- **(b) Does the gateway include `clarify.request` in the events ring that `session.events.since` serves? NOT ESTABLISHED from this repo.** The gateway source is not in this workspace (no Python gateway under `/home/mmb`, `desktop/`, or `mobile/`). The repo evidence points the other way: `docs/protocol-notes.md` ~L5346 says parked clarify requests "come back through `open_requests` as same-id server requests" on `session.resume`, and mobile's replay path (`ReplayTracker` -> `SessionEventsSinceResult`, `mobile/.../data/ws/contract/SessionEventsSince.kt`) only feeds events through the reducer; nothing there shows `clarify.request` being guaranteed in the ring.
- **Recommended re-attach approach (pending the (a) result):** `session.resume` on `Connected` when a runtime id is bound. This is the path mobile uses for parked clarifies (`open_requests`), and `upsert_prompt` already dedupes same-id requests (`protocol-notes.md` ~L5344), so a replay after resume should not double the card. A targeted open-request read is the fallback if `session.resume` is too heavy on reconnect; "already covered by replay" is unsupported until (b) is shown on a live gateway. The re-attach child task should stay blocked with `needs_input` until the owner confirms (a) live.
