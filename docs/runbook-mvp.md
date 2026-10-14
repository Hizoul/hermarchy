# MVP runbook — card T11 integration pass

Executes the MVP definition of done (docs/PLAN.md §"MVP definition of done")
against a real dashboard on this host. Each step gives the exact command, the
pass criteria, and how it is driven: headless-automated, GUI (app window on the
host's Wayland session), or operator-only.

Rules that apply always:

- Every cargo/Qt build and test runs **inside the podman dev image**
  (`container/run.sh …`; immutable host — no host builds, no host installs).
- Live-dashboard legs that talk to a **loopback-bound** dashboard use the
  `hostnet` runner variant (`container/run.sh hostnet CMD…`, `--network
  host`): the podman bridge cannot reach the host's 127.0.0.1 — inside the
  container that address is the container's own loopback. Host-network mode
  shares the host netns instead, so `localhost` inside the container is the
  host. Env vars for the command are set **inside** the container with
  `env VAR=… CMD…`; podman does not forward the caller's env.
- The operator's real machine-level server on :9119 is never stopped,
  restarted, or reconfigured by this runbook (never pass `--stop`).

## 0. Prereqs

```bash
container/build.sh                        # once; dev image
container/run.sh build                    # warm binary at /cache/target/debug/hermes-app
hermes dashboard --status                 # discover running dashboards
curl -s http://127.0.0.1:9119/api/status | python3 -m json.tool | head -40
```

Pass: dev image exists; `hermes-app` binary present; any pre-existing
dashboard discovered but left alone.

## 1. Dashboard running on this host

Integration-pass shape (this pass): a **dedicated loopback instance on :9219**
so the run controls its lifecycle without touching the operator's server:

```bash
hermes dashboard --isolated --port 9219 --host 127.0.0.1 --no-open --skip-build \
  > /tmp/hermes-dashboard-9219.log 2>&1 &
sleep 8
curl -s http://127.0.0.1:9219/api/status | python3 -m json.tool | head -40
```

Pass (exactly this shape):

- `auth_required: false` — a loopback bind keeps the gate down → the connect
  screen probes into **token mode** (the SPA `__HERMES_SESSION_TOKEN__` is
  auto-extracted; no password needed).
- `gateway_running: true`, `gateway_state: "running"`, `overall: "ok"`.

`auth_required: true` + loopback bind would mean the June-2026 hardening
changed loopback semantics → re-check `hermes dashboard --help` before
proceeding (this was the shape on 2026-10-14).

## 2. Launch the desktop app (host Wayland)

Build stays in the container; the **binary is copied out and run as a host
process** (the host ships the matching Qt runtimes — verified 6.11.2 on this
host):

```bash
OUT=/home/mmb/.hermes/profiles/desktop-dev/cache/scratch/t11-app   # scratch, pruned 24h idle
mkdir -p "$OUT"
podman run --rm --userns=keep-id -v hermes-desktop-cache:/cache:z \
  -v "$OUT":/out:z localhost/hermes-desktop-dev:latest \
  cp /cache/target/debug/hermes-app /out/
"$OUT/hermes-app" &      # inherits WAYLAND_DISPLAY=wayland-0 from the session
```

Pass:

- A window opens on the GNOME Wayland session (nav rail + connect screen
  rendered from theme tokens); stderr shows no QML load errors.
- No-display alternative (what a CI box uses): the offscreen selftest — §7/§8
  run it inside the container.

## 3. Token connect (GUI)

In the app's connect screen:

1. Server URL: `http://127.0.0.1:9219` → probe
   (`GET api/status` → gate down → SPA token extract → token mode).
2. Connect.

Pass: state flips to connected (gateway live, composer submit-able) with the
SPA-token credential. The same engine path over a real socket is covered
headless by:

```bash
container/run.sh hostnet env LIVE_GW_URL=http://127.0.0.1:9219 LIVE_GW_AUTH=spa \
  cargo test -p hermes-proto --features live-gw -- --nocapture live_gateway
```

(handshake → inline `gateway.ping` round trip → clean disconnect).

## 4. One streamed turn (GUI)

Type a deterministic prompt — e.g. `Reply with exactly: ok` — and press
**Enter** (no modifiers; Shift+Enter inserts a newline instead).

Pass: a user row appears immediately; an agent row opens and **grows live**
during the stream; the turn finalizes; rows persist to the local store
(`~/.config/rusty-hermes/chat.db`).

Headless full-pipeline proxy (drive the engine straight through a real
dashboard, assert stream + steer + interrupt + persistence):

```bash
container/run.sh hostnet env LIVE_GW_URL=http://127.0.0.1:9219 \
  cargo test -p hermes-app --features live-e2e -- --nocapture live_e2e_turn
```

(fixture-rendered transcript checks live in `--chatsmoke`, §11.)

## 5. Steer while streaming (GUI)

While the stream is still live, type a second line (e.g.
`also mention the dashboard`) and press **Enter** — streaming Enter steers
(`session.steer`), it does not interrupt.

Pass: the steered text lands as a normal user row; the stream continues
without an interrupt notice; the final reply reflects the steer.

## 6. Interrupt (GUI)

Press the interrupt action mid-stream.

Pass: the streaming row seals with its partial content; the turn ends; the
partial content is persisted.

Wire note (T11 ground truth, 2026-10-14): the real gateway closes a
user-interrupted turn with `message.complete {status: "interrupted",
text: <partial>}` — the desktop finalizes the partial through the standard
close. A SYSTEM "Operation interrupted…" notice row appears only when the
gateway aborts out of a retry/backoff wait (the runner's `interrupt_text`
sentinel), which the fixture tests pin.

## 7. `?` palette (GUI)

Press `?` (plain — no Ctrl/Alt/Meta), type a filter (e.g. `comp`), Up/Down to
move, Enter to execute, Esc to close.

Pass: palette opens on `?`, filters live while typing, Enter executes, Esc
closes. Exact headless replay against the real dispatch (34 checks) is part
of the offscreen selftest (`container/run.sh selftest`).

## 8. Theme engine / Omarchy adapter on–off

This host is **not Omarchy** (GNOME; no omarchy state dir exists), so the
adapter's real host path here IS the neutral fallback — documented by T10.
The apply/swap/fallback matrix runs offscreen through seeded
`XDG_STATE_HOME` fixtures (upstream-schema catppuccin file applied at load,
real `poll()` watcher swap to a latte light fixture mid-run, forced fallback
paths) inside the offscreen selftest:

```bash
container/run.sh selftest      # includes the T10 adapter on/off replay checks
```

Pass: selftest exit 0 (50/50 checks incl. adapter-at-load, watcher swap,
fallback); the running app visibly renders from theme tokens only.

## 9. Restart persistence (GUI)

1. `Ctrl+Q` (quit action) → app exits.
2. Relaunch (same binary).
3. Reopen the session from the picker.

Pass: transcript restored from the local store — the streamed turn's
user/agent and the interrupt/steer rows of §4–§6 are all present.

Headless: the engine's restart round-trip unit tests (full-turn and
interrupt) plus the live-e2e test's reopened-`Store` asserts cover the store
half.

## 10. Gated (basic-auth) dashboard leg

The operator's real server (`0.0.0.0:9119`) has the gate UP with the `basic`
password provider (config.yaml `dashboard.basic_auth`, password stored as a
scrypt hash). The connect screen's basic path needs the operator's actual
username/password — not automatable headlessly without them.

- Automated coverage: every basic/auth leg (probe → password login → cookie
  capture → save → restart → reconnect, incl. stale-token refresh and
  invalidation paths) is exercised in `crates/hermes-store/tests/` +
  `crates/hermes-app` engine tests inside the container suite (T7).
- Operator variant: fill the connect screen with username + password against
  `http://<host>:9119`; expect the identical connected state (cookie-jar
  profile, WS ticket mode).

## 11. Final gates (must be green at review)

```bash
container/run.sh smoke            # fmt + clippy + tests + color guard + selftest + chatsmoke
container/run.sh test             # full workspace suite
scripts/check-color-literals.sh   # zero literals outside src/theme/ (via smoke; run standalone to see)
```

Pass: smoke exit 0, workspace suite green, zero color-literal violations.

---

### Recording

Results of executing this runbook go into the T11 task comment (text only,
per PLAN.md "documented runbook … text is enough"), with `:bug:` commits for
every delta fixed along the way. Screenshots only when a step needs visual
proof the text can't carry.