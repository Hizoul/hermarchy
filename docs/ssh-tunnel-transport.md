# SSH tunnel transport for dashboard connections

Card: t_b17d54ec. Status: **planning doc. No credential-storage or host-key
trust code is part of this document; phases 1-2 already on the branch are
config model and known-hosts storage only.**

Mobile reference: `../hermes_mobile` commit `01515c49` (feat: SSH tunnel transport
for dashboard connections, #1748), present in `origin/main`. Sources traced
(read-only): `app/src/main/java/com/m57/hermescontrol/data/tunnel/`
`SshTunnelConfig.kt`, `SshTunnelStore.kt`, `KnownHosts.kt`,
`SshTunnelManager.kt`, `SshTunnelRouting.kt`, plus `README.md` ("SSH tunnel").

## 0. Decisions in force

Owner answers, 2026-11-07 (card comment, "use the recommended defaults"):

| Q | Decision |
|---|---|
| Q1 host-key trust | TOFU with user-confirmed `SHA256:` fingerprint; a changed key is refused |
| Q2 credentials | OS keyring for passwords and key passphrases; key *path* (not key material) stored in the profile |
| Q3 SSH library | `russh` |
| Q4 auth in v1 | password, and private key with optional passphrase |

Sub-decisions made in this plan (not previously asked; they are the defaults
unless the owner objects): see section 4.

## 1. Mobile model (what we port)

**Session establishment (`SshTunnelManager.connect`).** JSch session to
`host:port` as `username`. `StrictHostKeyChecking=yes`. Connect timeout
`CONNECT_TIMEOUT_MS`. Then a local forward: `ServerSocket(0)` bound to
loopback to reserve a free port, followed by JSch
`setPortForwardingL(127.0.0.1, localPort, remoteHost, remotePort)`, where
`remoteHost:remotePort` defaults to `127.0.0.1:9119` as seen from the SSH
server. A bind race retries rather than failing.

**Authentication.** Two modes (`SshAuthMode`): `PASSWORD` (`setPassword`) and
`PRIVATE_KEY` (`addIdentity` with the PEM/OpenSSH key and optional
passphrase). `SshTunnelConfig.problem()` rejects an incomplete config before
any connect attempt, one field at a time.

**Host keys (`KnownHosts.kt`, `JschHostKeyRepository`).**
- Store: OpenSSH-style lines `host keytype base64`; non-default ports use
  `[host]:port`. Trust key is `entryKey(identity, keyType)`, i.e. identity
  *and* key type.
- `check(host, keyType, keyBase64)` returns `MATCH | UNKNOWN | CHANGED`.
- `UNKNOWN` does not connect. The manager emits
  `AwaitingHostKey(SHA256:<fp>)` and persists nothing until
  `acceptPendingHostKey(...)`. TOFU is therefore a UI confirmation.
- `CHANGED` maps to `HostKeyRepository.CHANGED` and fails the connection with
  `SshTunnelFailure.HOST_KEY_CHANGED`. Only an explicit `forgetHostKey`
  (identity-scoped) clears it.
- `parse()` skips malformed lines (see divergence, section 2).

**Reconnect (`supervise`, `backoffFor`).** Loop while the tunnel is enabled.
`MIN_BACKOFF_MS = 2_000`, `MAX_BACKOFF_MS = 60_000`, delay
`MIN * 2^(attempt-1)` with exponent capped at 5 (2, 4, 8, 16, 32, 60 s). A
session that reached `Connected` resets `attempt = 0` and waits 1 s before the
next attempt. Auth failures are classified separately from transport errors
(`isAuthenticationFailure`). Stops on logout, profile change, or disable.

**Routing (`SshTunnelRouting.kt`).** The dashboard URL is not rewritten, so
cookies, TLS bindings, custom headers and the WS URL keep their configured
origin. Instead, the OkHttp/WS socket factory dials a synthetic hostname
mapped to `127.0.0.2`, and the socket layer remaps the connection to
`127.0.0.1:<localPort>`. Other loopback origins are resolved normally. An
enabled tunnel never falls back to direct dialing: routing policy applies
during connecting and reconnecting (`requireReady`, `covers`).

**Storage (`SshTunnelStore.kt`).** Credentials sit in the same encrypted
preferences file as the dashboard token, never in `server_store.json`.
`SshTunnelConfig.toString()` redacts secrets.

## 2. Desktop mapping

| Concern | Mobile | Desktop (this plan) |
|---|---|---|
| SSH client | JSch | `russh` (Q3), tokio-native, pure Rust |
| Host-key verification | `HostKeyRepository` callback | `russh` `check_server_key` handler, backed by `hermes-store::known_hosts` (`check(host, port, key_type, fp)`) |
| Local forward | `ServerSocket(0)` + `setPortForwardingL` | `tokio::net::TcpListener` on `127.0.0.1:0`; per accepted socket `channel_open_direct_tcpip(remoteHost, remotePort)`, then bidirectional copy |
| Routing | synthetic hostname + socket factory | Preferred: keep the configured URL and pin the hostname to the forward with `reqwest::ClientBuilder::resolve(host, 127.0.0.1:<port>)` (preserves Host, SNI and cookies). WS: `tokio-tungstenite` over a pre-connected `TcpStream` to the same loopback port. To verify in phase 4 |
| Profile store | `ServerStore` JSON | `hermes-store` `ssh_tunnel` config per profile, no secret columns (landed in 57cfdbf) |
| Credentials | `EncryptedSharedPreferences` | OS keyring via Secret Service (Q2). Not in the profile file |
| Known hosts | app-private file | `known_hosts` in the config dir, mode 0600, `SHA256:` fingerprints (landed in 57cfdbf, da21e31) |
| UI | `SshTunnelButton`, sign-in and settings | QML is dumb. Rust owns state. Settings > Connection > SSH tunnel. Theme tokens only, no color literals |

Process model: the tunnel runs on the existing tokio sidecar. The UI never
touches the network. Typed engine state:
`Idle | Connecting | AwaitingHostKey(fp) | Connected(local_port) | Failed(kind) | Reconnecting(attempt)`.

### Platform constraints

- **Background execution.** Android restricts background work (Doze, foreground
  service requirements), which mobile handles with its own service. The
  desktop app has no equivalent OS kill policy, but suspend/resume breaks TCP
  sessions silently. The supervisor must rely on russh keepalive and on
  detecting a dead session, then reconnect with the same backoff.
- **Secure storage.** Mobile uses EncryptedSharedPreferences (AES256-GCM with a
  Keystore key). Desktop uses the Secret Service D-Bus API (GNOME Keyring or
  KWallet, both common on Omarchy/Arch setups). If no Secret Service is
  reachable, the app fails closed: it does not write secrets to disk, and
  the user must enter the password each session (see decision D2, section 4).
  The keyring crate is not available in the podman dev container; the
  verification path is a headless secret-service stub in the test env, not
  the real keyring.
- **Networking.** Mobile is LAN-trusted and cleartext is intentional. The SSH
  leg is encrypted by SSH. The forward listens on loopback only. Other local
  processes can reach the forward while it is up; this caveat (also in the
  mobile README) must appear in the UI copy.

## 3. Architecture

```
Settings UI (QML, dumb)
   │  typed signals / slots (cxx-qt)
hermes-app  TunnelSupervisor (tokio task per enabled profile)
   │ connect / auth      │ host-key decision     │ local port
hermes-store              hermes-proto
 - ssh_tunnel config       - reqwest resolve pin
 - known_hosts file        - tungstenite on loopback
 - keyring (secrets)
   │
russh client ── SSH server ── 127.0.0.1:9119 (dashboard, SSH-side loopback)
```

Dashboard requests from `hermes-proto` are made against the configured origin.
The pin sends them to the loopback forward. No direct fallback exists while
the profile's tunnel is enabled.

## 4. Component boundaries

- **`hermes-store`** (no I/O beyond files and keyring handle): `SshTunnelConfig`
  (non-secret), `SshAuth`, validation, `known_hosts` parse/serialize/check/
  accept/forget. Already implemented; no network code.
- **Keyring adapter** (in `hermes-store`, behind a trait): get/set/delete
  password and passphrase keyed by profile id. Only this module touches the
  Secret Service.
- **`hermes-app` tunnel supervisor**: owns russh session, forward listener,
  backoff and state. Calls the known-hosts store through its API. Emits
  `AwaitingHostKey` and waits for the UI.
- **`hermes-proto`**: accepts a resolved local endpoint per profile. Knows
  nothing about SSH.
- **QML**: renders state and sends accept/forget/reconnect intents. No
  decisions, no secrets held in QML properties beyond the text field's
  lifetime.

### Security decisions (Step 4)

| # | Question | Decision |
|---|---|---|
| S1 | Where are private keys or passwords stored? | Passwords and key passphrases: OS keyring only. Private key *material*: never copied into Hermes storage; only the key *path* lives in the profile. |
| S2 | Encrypted at rest, with what? | Yes, by the platform keyring (Secret Service, encrypted with the user's login keyring). No app-level crypto. The key file stays wherever the user keeps it, under its own permissions. |
| S3 | Host-key trust: TOFU or pinned? | TOFU with explicit user confirmation of the `SHA256:` fingerprint (Q1). Trust stored per (host, port, key type). Changed key: refuse. Forget only by user action. |
| S4 | How are mismatches surfaced? | `Failed(HostKeyChanged)` in the Settings tunnel row, showing the stored and presented fingerprints, with "Forget stored key" as the only recovery action. No inline "accept new key". |
| S5 | Do credentials leave the device? | Password, passphrase and key are sent only to the SSH server during SSH authentication, inside the SSH transport. Never to the Hermes dashboard, never to a third party, never logged. The Hermes dashboard token is separate and unchanged. |

**Sub-decisions proposed in this plan (not previously asked; defaults unless the owner objects):**

- **D1** Do not import `~/.ssh/known_hosts` (Q1 alternative a). Trust is only what the app records.
- **D2** Keyring unavailable: fail closed, prompt for the password each session, never fall back to a plaintext file.
- **D3** Routing uses `reqwest::resolve` pinning and a loopback socket for WS, not a base-URL rewrite, so Host, SNI and cookies keep the configured origin. Verified in phase 4; fall back to the base-URL rewrite only if pinning fails.
- **D4** Trust on mismatch never auto-clears, including across reconnects.

## 5. Reconnect strategy

- Supervisor loop per enabled profile. Backoff: 2 s, doubling, capped at 60 s
  (same constants as mobile). Attempt counter resets after a session reaches
  `Connected`, with a 1 s pause before the next attempt.
- Keepalive via russh. Missed keepalives count as session death and trigger
  reconnect.
- Terminal, no retry: `AwaitingHostKey` (waits for user), `HostKeyChanged`
  (waits for forget), config invalid (waits for edit), authentication failure
  (waits for credential change; mobile classifies this separately, and so do
  we, to avoid lockout by repeated attempts).
- Retry: TCP/DNS/timeouts, forward bind races (re-pick port), session drop.
- Stop: profile disabled, profile removed, logout, app exit. Stop closes the
  listener and the session, and the forwarded port is released.

## 6. Error handling

| Failure | State | User-facing | Behaviour |
|---|---|---|---|
| Config incomplete | `Failed(Config(field))` | Field name, no secret values | No connect |
| Unknown host key | `AwaitingHostKey(fp)` | Fingerprint + Trust / Cancel | Nothing persisted until Trust |
| Host key changed | `Failed(HostKeyChanged)` | Stored vs presented fingerprint, Forget | Refuse, no retry |
| Auth failed | `Failed(Auth)` | "Authentication failed" | No retry until credentials change |
| Keyring unavailable | `Failed(Keyring)` | Explain, prompt per session (D2) | No plaintext fallback |
| Network / timeout | `Reconnecting(n)` | Attempt count | Backoff |
| Forward bind race | internal retry | none | Pick a new port |
| Tunnel enabled but not connected | requests fail | "Tunnel not connected" | No direct fallback |
| Malformed `known_hosts` | load error | "Trust file is malformed" | Refuse the whole file (see divergence) |

Secrets never appear in errors, logs or `Debug`. Only host, port, key type and
fingerprints are logged.

## 7. Test strategy

**Unit (hermes-store, already partly done):**
- Known-hosts check/accept/forget keyed by (host, port, key type).
  Existing tests: two key types of one host both match; a changed key of one
  type does not touch the other; `forget` removes all types for that
  host:port only; malformed file refused; temp dir removed on drop.
- Config validation per field; no secret fields in serialized profile.

**Integration, in-process russh test server (no network):**
- **Host-key-mismatch refusal:** server presents key A on first connect, the
  user accepts, then the server presents key B. The client must refuse with
  `HostKeyChanged`, open no forward, and send zero bytes to the dashboard.
  Assert the stored key is unchanged.
- **Dashboard reachable only over SSH:** the dashboard stub listens only on
  the server-side loopback (not reachable from the client's network
  namespace). A client request via the configured origin must succeed through
  the tunnel. A request with the tunnel disabled must fail, and the direct
  port must receive zero requests while the tunnel is enabled.
- Auth: password and key-with-passphrase succeed; wrong credentials give
  `Failed(Auth)` with no retry storm (assert attempt count).
- Backoff: schedule is 2, 4, 8, 16, 32, 60, 60 s (time-controlled).
- Reconnect after server restart returns to `Connected` with a new local port.

**Routing (hermes-proto):** HTTP and WS requests carry the configured Host and
Origin headers; cookie domain matches the configured origin.

**UI:** Settings renders each state; host-key dialog shows the fingerprint.
Screenshot via `--screenshot` for layout; `computer_use` only for the
interactive confirm flow.

**Gate:** `container/run.sh smoke` green (fmt, clippy `-D warnings`, tests,
color-literal guard, smokes). Pre-existing red smokes are reported, not fixed
silently.

## 8. Implementation breakdown (follow-up tasks)

Phases 1-2 are on `wt/t_b17d54ec` (57cfdbf, da21e31, d67b686). Remaining work
splits into these follow-up cards. Each keeps the card-level acceptance:
an SSH-only dashboard connects through the tunnel, a host-key mismatch refuses
the connection, smoke tests are green.

1. **Profile linkage and migration.** `ssh_tunnel` row per profile in
   `hermes-store`, migration, origin isolation test. Touches
   `crates/hermes-app/src/connect.rs` and `ConnectionProfile` (12 struct
   literals; hotspot).
2. **Keyring adapter.** Trait plus Secret Service implementation, fail-closed
   behaviour (D2), test double. Needs a verification path in the container.
3. **russh supervisor.** Connect, auth (password, key+passphrase), host-key
   handler wired to `known_hosts`, keepalive, backoff, stop. In-process russh
   test server. Includes the host-key-mismatch refusal test.
4. **Local forward and routing.** Loopback listener, direct-tcpip copy,
   reqwest pin, WS over loopback. No-direct-fallback test.
5. **Settings UI.** Connection > SSH tunnel row, host-key confirm dialog with
   fingerprint, mismatch view with Forget, theme tokens only.
6. **Gate and docs.** Full smoke, `docs/protocol-notes.md` bullets with mobile
   paths, screenshot evidence.

Order: 1 and 2 may run in parallel; 3 needs 1 and 2; 4 needs 3; 5 needs 3;
6 is last.

## 9. Recorded divergences from mobile

- **Malformed trust file.** Mobile `KnownHosts.parse` skips malformed lines.
  Desktop refuses the whole file. Deliberate: a damaged trust file must not
  silently drop an entry and turn a changed key into an unknown key.
- **Storage format.** Mobile stores full key blobs; desktop stores the
  `SHA256:` fingerprint in the trust file.
- **Routing mechanism.** Mobile uses a socket factory; desktop uses reqwest
  resolve pinning (D3).

## 10. Open items

None for security. The owner decides whether phases 3-6 stay on card
`t_b17d54ec` or move to follow-up cards (raised in the card thread).
