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

| # | Card | Notes |
|---|------|-------|
| Q0 | tooling: container green on this host + `--screenshot` capture mode | prerequisite for visual verification |
| Q1 | theme: Omarchy look tokens (flat shape, mono font, full palette tiers, light theme) | |
| Q2 | theme: themed control set applied app-wide | fixes bare inputs |
| Q3 | kanban: card cut-off fix + keyboard navigation | |
| Q4 | chat: full markdown renderer (Rust) | |
| Q5 | chat: transcript view (selectable text, bubbles, copy, links, scrolling, collapsible tools) | |
| Q6 | chat: composer + chat shortcuts + session switcher | |
| Q7 | shell: desktop feel (window state, zoom, rail, connection indicator, more global shortcuts) | |
| Q8 | notifications when a turn finishes in the background | |
| Q9 | approvals + clarify: trace + engine | |
| Q10 | approvals + clarify: inline UI | |
| Q10b | clarify: multi-question + multi-select (owner: "one of my most used features") | added 2026-10-21 |
| Q11 | slash commands | |
| Q12 | integration pass: full smoke + screenshots + docs | |

## Manual test checklist (open points)

- [ ] verify clarify reply against a live gateway: desktop sends a single-question server-request clarify as `{"answer": "<text>"}` (mobile shape); the contract's `ClarifyResult` documents `{"answers": {...}}`. Confirm the gateway accepts `{answer}` before relying on it (docs/protocol-notes.md, Approvals + clarify, and Q10 section).
- [ ] Q8 leftovers still open after Q10: window urgency hint on a background approval, click-to-raise from the notification.
- [ ] Interactive check of the inline prompt keys (Alt+Y, Alt+N, Alt+1..4, Tab) in the real window with a live approval (computer_use, AGENTS.md 6b): not run in Q10; the offscreen smoke covers the registry match and the QML command path only.
- [ ] verify a multi-question clarify against the live gateway: a 3-question clarify answered by keyboard replies with one `{answers: {qid: text}}` body, the locked answer included and multi-select picks joined in pick order (docs/protocol-notes.md, Approvals + clarify). The offscreen smoke asserts the same wire body from the fixture.
- [ ] Alt+1..9 in a batch clarify (the bot-screen driver cannot send Alt); the registry tests cover the mapping only.
- [ ] Space typed in the composer while a prompt is pending still inserts a space (t_517f88be bug 7). The shell sink now reports a declined Space as unhandled, which ChatSmoke asserts; the composer side needs a real key event, so it is open for the owner or an orchestrator run.
