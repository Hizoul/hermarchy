# AGENTS.md — rusty-hermes/desktop (worker contract)

> **QoL pass (current, 2026-10-20) — overrides the older lines below where they differ:**
> 1. If anything is ambiguous, call `kanban_block(kind="needs_input", reason=<one concrete question + the options you see>)`
>    instead of guessing. The owner answers in card comments.
> 2. Board is **`rusty-hermes`**, assignee profile **`default`** (not `desktop-dev` / `rusty-desktop`).
>    Every card you create must be pinned to `model="claude-haiku-5-5"`, `provider="anthropic"`, board `rusty-hermes`.
> 3. Plan + owner decisions: `docs/QOL-PLAN.md`. Read it before coding.
> 4. Host is NOT immutable here, but still build ONLY via podman: `container/run.sh ...`
>    (image `localhost/hermes-desktop-dev:latest`; run `container/build.sh` if `podman image exists` fails).
>    The `podman-dev-containers-immutable-host` skill may be missing; `container/` is the source of truth.
> 5. Git: stage your own files BY PATH (never `git add -A` / `git add .`); retry on `index.lock`.
>    Commit identity if unset: `git -c user.name="Matthias MB" -c user.email="git@mmb2.click" commit ...`.
> 6. UI changes: verify visually with `--screenshot` (card Q0) and LOOK at the PNG before completing;
>    do NOT kanban_attach them (localhost URLs are refused, base64 is impractical): list their absolute
>    paths in your summary and in `artifacts` of kanban_complete (that copies them to the card).
> 6b. `computer_use` (desktop driver) is available to workers. Use it for INTERACTIVE checks the offscreen
>    screenshots cannot prove: mouse text selection, scrolling, keyboard shortcuts, popups, focus rings.
>    Launch recipe: README "Dev loop" (release build -> `scripts/sandbox-bundle.sh` -> `run.sh --demo`).
>    Take DISPLAY/XAUTHORITY from `/tmp/hermes-bot-desktop/default/env` — never hard-code `:20`. That file only
>    exists while the bot screen runs; the screen auto-starts on the first `computer_use` call, so if the file
>    is missing, do one `computer_use` action='capture' first, then re-check. If it still is missing after that,
>    fall back to offscreen screenshots and say so in the summary (do not spend more than ~15 min on setup).
>    Close the app window when done. Never use computer_use to change anything outside the app under test.
> 7. Gate before completing: `container/run.sh smoke` green (fmt + clippy + tests + color-literal guard + smokes).
>    If a smoke you did not touch was already red before your change, say so in the summary — do not "fix" it silently.
> 8. **One git worktree per card (owner decision).** Multiple cards share this workspace path; the main checkout
>    is not yours alone. Before coding, `git worktree add .worktrees/<task-id> -b wt/<task-id> HEAD` and work there.
>    Never edit the main checkout directly; never `commit`/`reset`/`merge`/`stash`/`checkout --` in it.
>    If foreign uncommitted hunks are already mixed into your file, stage only your own hunks
>    (temp index / `git apply --cached` with your patch) — never sweep or discard another card's work.
> 9. **Owner decisions live in card comments.** Read the full comment thread before coding or blocking.
>    If the owner already answered your question — on this card, or on the card it was decomposed from —
>    act on that answer; block only with a genuinely NEW question.


Kanban workers assigned from profile `desktop-dev` work here. The board is
`rusty-desktop`; your task id arrives via `HERMES_KANBAN_TASK`. The detailed
spec for your card lives in `docs/PLAN.md` — read the section your card
references plus `docs/protocol-notes.md` before coding.

## Environment — immutable host, podman only

This machine runs an immutable OS (ostree). **Never install anything on the
host.** All builds, tests, and linting run inside podman containers:

- Load the `podman-dev-containers-immutable-host` skill for the established
  pattern, then follow `container/` (Containerfile + build.sh + run.sh).
- Keep container rebuild cheap; cache cargo target via a bind-mount or volume.
- If the container tooling is broken, that is a `needs_input` block — never
  bypass by installing on the host.

## What lives where

- `desktop/` (this repo, you) — the Qt app port. `crates/hermes-proto`,
  `crates/hermes-store`, `crates/hermes-app`, `container/`, `scripts/`,
  `docs/`.
- `../mobile/` — **read-only reference checkout** of Hermes-Mobile (Jetpack
  Compose). Consult freely (AGENTS.md, DESIGN.md, source), but never edit,
  commit, or build inside it.

## Commits (strict)

- Commit your work incrementally: gitmoji + short lowercase summary,
  no scopes, no trailers: `:sparkles: add contract drift test`,
  `:bug: reconnect after ticket expiry`.
- Atomic commits per logical chunk; commit before completing the card.
- **Never push.** **Never override authorship.** If the repo state has files
  you didn't create, commit them as their own scaffold commit first, don't
  sweep them into yours.

## Code conventions

- Rust 2021/2024 edition, `cargo fmt` + `cargo clippy --workspace -- -D warnings`
  clean before complete. Tests colocated or in `tests/`; TDD for protocol and
  store logic.
- UI = QML is dumb; Rust owns logic. All cross-boundary types go through the
  cxx-qt bridge with typed signals/slots.
- All colors/fonts/spacing come from theme tokens (`hermes-app/theme`). No
  literals in UI code (same rule as mobile issue #622).
- Shortcuts are registered in one Rust-side registry; nothing binds actions
  outside it, so the `?` palette always reflects reality.

## Kanban etiquette

- Work only your assigned task. Block ambiguity:
  `kanban_block(kind="needs_input", reason="...")` — write the question you
  need answered in the reason, precisely, in one sentence.
- Complete only after your acceptance criteria verify green inside the
  container. Leave an honest summary comment (what changed, what was verified,
  what was skipped and why).
- New facts about the protocol/UI belong in `docs/protocol-notes.md` (append,
  one bullet per fact, with the mobile source path you traced).
- Do not reorder or rewrite someone else's migrations/history; never touch
  `main`-beyond-your-commit, never push, never amend others' commits.

## Security posture

- Cleartext HTTP/WS on trusted LAN is intentional. Do not "fix" it.
- Never log Authorization headers, tokens, or cookie values at info level.
- Secrets live in the user's config dir (0600) or the OS keyring — never in
  the repo, never in fixtures with real values.