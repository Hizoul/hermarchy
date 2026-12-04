# MVP runbook — card T11 integration pass

Executes the MVP definition of done (copied from docs/ARCHITECTURE.md; keep them
in sync):

1. `hermes dashboard` running on this host (loopback or LAN).
2. Desktop app starts under Wayland/Hyprland; connect flow completes with
   token (and basic-auth mode exercised in tests).
3. A chat turn streams live into the transcript; interrupt + steer work;
   restart survives with history restored from local store.
4. `?` palette opens, filters while typing, Enter executes, Esc closes.
5. No color literals outside theme code. `cargo test` + clippy green in the
   container.

The runbook steps below check these against a real dashboard on this host.
Each step gives the exact command, the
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
**Shift+Enter** (plain Enter inserts a newline instead).

Pass: a user row appears immediately; an agent row opens and **grows live**
during the stream; the turn finalizes; rows persist to the local store
(`~/.config/hermarchy/chat.db`).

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
per ARCHITECTURE.md "documented runbook … text is enough"), with `:bug:` commits for
every delta fixed along the way. Screenshots only when a step needs visual
proof the text can't carry.

---

## E4 analytics integration (card E4.7, 2026-10-15)

Scope: analytics screen (shell, day selector, tools/skills, per-model table) and
the chat token meter, against an isolated gate-down dashboard on
`127.0.0.1:9219` (`env -u HERMES_DELEGATED_CHILD_CONTEXT hermes dashboard
--isolated --port 9219 --host 127.0.0.1 --no-open --skip-build`). Host 9119 was
not touched. Build: `container/run.sh cargo build -p hermes-app` (fresh).

Headless legs (all run through `container/run.sh`, results in the E4.7 comment):

- Gates: `fmt`, `clippy` (workspace, `-D warnings`), `test` (workspace),
  `smoke` (fmt, clippy, unit, color guard, selftest, chat, sessions, logs,
  cron, kanban, settings, analytics smokes), `scripts/smoke-analytics.sh`,
  `scripts/check-color-literals.sh`. All exit 0.
- Live analytics: `container/run.sh hostnet env LIVE_ANALYTICS_URL=http://127.0.0.1:9219
  LIVE_ANALYTICS_TOKEN=<tok> cargo test -p hermes-app --features live-e2e live_
  -- --ignored --nocapture`. Runs `analytics::live_tests::live_totals_and_insights_match_the_dashboard`
  (7/30/90 totals vs `api/analytics/usage` and `insights.get` of the same run) and
  `analytics_models::tests::live_models_table` (rows vs `api/analytics/models`).
  The token is the SPA session token: `GET /` on the isolated dashboard carries
  `__HERMES_SESSION_TOKEN__`; extract it into an env var without echoing it.
- Live usage meter: `container/run.sh hostnet env LIVE_GW_URL=http://127.0.0.1:9219
  LIVE_GW_AUTH=spa cargo test -p hermes-app --features live-e2e
  live_e2e_turn_fills_the_usage_meter -- --nocapture`. One real chat turn; the
  meter rows after the push equal an independent `session.usage` read of the
  same session.

GUI legs (host Wayland, `hermes-app` copied out of the dev image): launched and
reached the window, then blocked by a GNOME "Authentication required — keyring
'Default keyring' is locked" prompt that covers the app. The app does not use
the keyring (profiles are file-backed, `hermes-store/src/profiles.rs`); the
prompt belongs to the host session and was not answered. Steps not executed
headlessly: 7/30/90 click re-fetch count, placeholder-before-usage visual, the
profile switch from the UI, and the stopped-endpoint banner. Their logic is
covered by the engine unit tests with a mock dashboard (see E4.7 comment).

Known pre-existing noise (not an E4 regression): `--cronsmoke` prints
`FAIL watchdog timeout — the cron smoke never finished (step 22)` after
`40 cron smoke checks, 0 failed`; the smoke verdict is still exit 0. Reported
in E4.4 and E4.7; not changed here.
### E4.7 round 2: GUI legs (2026-10-16)

Setup: isolated dashboard on 127.0.0.1:9219 (gate down, `auth_required: false`,
`overall: ok`); a logging pass-through proxy (scratch `e47-proxy.py`, port 9220,
REST only, WS refused, no credentials logged) so request counts can be read from
the wire; `hermes-app` launched on the host Wayland session. Operator 9119 untouched.

Per-step results:

- 1a 7/30/90 switch: PASS for re-fetch count. One `models?days=N` and one
  `usage?days=N` per selection. Cache-hit-on-return: NOT as worded. Returning to
  a window re-fetches once (revalidation is the designed behaviour, see
  protocol-notes). The cache is populated by the first-visit prefetch, so no empty
  placeholder shows. Placeholder-before-usage ordering: not seen on screen;
  covered by `analytics::tests::models_land_before_slow_usage_over_rest`.
- 1b totals/daily/normalised: PASS (headless live, round 1).
- 1c UI model table sort and tools/skills top entries: NOT RUN in the GUI.
  Headless row count matched (round 1).
- 1d profile switch invalidation: DEFECT FOUND AND FIXED (42938a4). Before the fix,
  after selecting the 9220 connection, analytics kept calling 9219
  (`GET /api/analytics/usage?days=90` on 9219 in the UI error). The post-fix
  switch leg was NOT RUN in the GUI: the Connect screen stayed on "Loading saved
  connections…" (see protocol-notes).
  Re-run after the Connect-screen fix (t_11103f0d): PASS. Fresh launch listed
  both profiles; a form connect to 9220 (via the logging proxy, which forwards to
  9219) made 9220 the selected connection; opening Analytics then sent
  `GET /api/analytics/models` ×3 and `GET /api/analytics/usage` ×3 to 9220 and
  the screen showed data. Caveat: the dashboard does not log requests, so
  "no traffic to 9219 after the switch" is inferred, not observed. The WS
  insights stream is refused by the proxy, so the banner "Failed to load
  insights: Connection lost" shows; that is a proxy artifact, not the switch.
- 1e chat meter: PASS (headless live, round 1).
- 1f unavailable endpoint: PASS. With the dashboard stopped, the screen shows
  "Failed to load analytics: connection failure: error sending request for url
  (http://127.0.0.1:9219/api/analytics/usage?days=90)" as a state message. No
  crash, no RPC banner. Not a 404 route; an unreachable host.

Cleanup: hermes-app, the proxy and the 9219 dashboard were stopped. The 9220
connection profile created for the proxy remains in the app's profile store;
remove it from the Connect screen (or leave it, it points at a dead port).

### E4.7 round 3: orchestrator verdict (2026-10-16)

Supersedes the open items of round 2 (the round 2 text above is kept as the record).

Acceptance criterion 1a is reworded to the revalidate design, as decided by the
orchestrator: selecting a window, or returning to it, triggers exactly one
`models?days=N` and one `usage?days=N` re-fetch, and the previous data stays on
screen while it refreshes (stale-while-revalidate, as in mobile
`AnalyticsViewModel.kt`). The "cache hit on return" wording is dropped. No
serve-from-cache feature card is created.

Step status, as recorded:

- 1a 7/30/90 switch, re-fetch count: PASS (GUI round 2, one re-fetch pair per
  selection). Placeholder-before-usage on screen: CAVEAT, not observed on screen;
  ordering covered by `analytics::tests::models_land_before_slow_usage_over_rest`.
- 1b totals, daily chart, normalised figures: PASS (headless live).
- 1c model table row count: PASS (headless live). 1c UI sort and tools/skills top
  entries: CAVEAT, not run in the GUI; covered by `analyticssmoke` and unit tests.
- 1d profile switch invalidates the old window: PASS in GUI after the fix
  (42938a4) and the Connect-screen fix (t_11103f0d). Caveat: the dashboard does
  not log requests, so "no traffic to the old profile" is inferred from the proxy.
- 1e chat meter matches an independent `session.usage` read: PASS (headless live).
- 1f unavailable endpoint: PASS in GUI (state message, no crash, no RPC banner).

Caveats accepted in place of GUI runs (orchestrator decision, 2026-10-16): the
placeholder-before-usage visual and the 1c UI sort / tools-skills top-entry
checks were not run on screen. Their logic is covered by the headless and unit
tests listed above. They are recorded as caveats here, not as passes.

Cleanup: the leftover `127.0.0.1:9220` connection profile was removed from the
app profile store (`~/.config/hermarchy/profiles.toml`, and its token entry in
`secrets.toml`, both mode 0600). The selection was cleared, which matches
`ProfileStore::delete`. The `127.0.0.1:9219` profile was left in place.
