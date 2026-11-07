# SSH tunnel transport for dashboard connections — plan

Card: t_b17d54ec. Reference: `../mobile` upstream commit `01515c49`
(feat: SSH tunnel transport, #1748). Mobile sources traced (read-only):
`data/tunnel/SshTunnelConfig.kt`, `SshTunnelStore.kt`, `KnownHosts.kt`,
`SshTunnelManager.kt`, `SshTunnelRouting.kt`, `README.md` ("SSH tunnel" section).

Status: **plan only. No code, no stored credentials until the open decisions
below are answered.**

## 1. Behaviour (from the mobile reference — the model we port)

- Per connection profile (origin), an optional SSH tunnel config:
  SSH host, port, username; remote host/port (usually `127.0.0.1:9119` as seen
  from the SSH server); auth = password OR private key (OpenSSH/PEM) with
  optional passphrase.
- The dashboard URL does not change. A local forward is opened on
  `127.0.0.1:<ephemeral>`, and sockets for that origin are routed through it.
  Cookies, TLS/mTLS bindings, custom headers and WS URLs keep the configured
  identity (the origin is still the configured one for header/cookie purposes).
- Host keys: trust-on-first-use only. First connect stops with
  `AwaitingHostKey(SHA256:<fp>)`; nothing is persisted until the user confirms.
  A **changed** key for a known `host:port` fails the connection (hard refuse).
  "Forget stored host key" is an explicit user action. Trust is per SSH host+port.
- Reconnect: supervise loop with backoff while enabled; stops on logout or
  profile change. Mobile: `MIN_BACKOFF_MS`, `backoffFor(attempt)`, 1 s pause on
  healthy session.
- No fallback to a direct connection while a tunnel is enabled (startup and
  reconnect included). Fail closed.
- Credentials live in encrypted storage, never in the plaintext server store.
  Known hosts are a separate file from profiles.

## 2. Desktop mapping

| Concern | Mobile | Desktop proposal |
|---|---|---|
| SSH client | JSch (Java) | `russh` (pure Rust, tokio-native, no C deps) — **see Q3** |
| Local forward | `ServerSocket(0)` + JSch `setPortForwardingL` | `tokio::net::TcpListener` bound to `127.0.0.1:0`; per accepted socket `channel_open_direct_tcpip` to remote host/port; bidirectional copy |
| Routing | `SshTunnelRouting` (origin → local port rewrite) | `hermes-proto` base-URL rewrite for origins with a tunnel; reqwest + tokio-tungstenite both use the rewritten `127.0.0.1:<port>` while Host/Origin headers keep the configured origin |
| Profile store | `ServerStore` JSON | `hermes-store` (rusqlite) gains a `ssh_tunnel` row per profile **without** secret columns |
| Credentials | `EncryptedSharedPreferences` | **Q2** |
| Known hosts | `known_hosts`-like file in app storage | `known_hosts` file in the config dir, 0600, OpenSSH-style `SHA256:` fingerprints |
| UI | `SshTunnelButton`, sign-in + settings | QML dumb; Rust owns state; new Settings → Connection section; theme tokens only |

Process model: the tunnel runs on the existing tokio sidecar (PLAN.md: UI never
touches the network). The engine exposes typed state: `Idle | Connecting |
AwaitingHostKey(fp) | Connected(local_port) | Failed(kind) | Reconnecting(attempt)`.

## 3. Phased implementation (after decisions)

1. **Store + config model** (TDD): `SshTunnelConfig` (no secrets), profile
   linkage in hermes-store, migration. Tests: round-trip, origin isolation.
2. **Known hosts** (TDD): parse/serialize, `check -> {Match, Unknown(fp), Changed}`,
   accept/forget. Tests: unknown → prompt, changed → refuse, forget → unknown.
3. **Tunnel supervisor**: russh connect, host-key callback wired to known-hosts
   check, local forward, backoff reconnect, stop. Tests against an in-process
   russh test server (no network): host key mismatch refuses; forwarded request
   reaches an HTTP stub that is only listening on the server side loopback.
4. **Routing**: origin → local port in the HTTP and WS paths; assert no direct
   fallback when enabled (wiremock: direct port must receive zero requests).
5. **UI**: Settings → Connection → SSH tunnel; host-key confirm dialog showing
   the `SHA256:` fingerprint; screenshot via `--screenshot`; `computer_use` for
   the interactive confirm flow if the bot screen is available.
6. **Gate**: `container/run.sh smoke` green; `docs/protocol-notes.md` append
   (one bullet per fact, with the mobile path).

## 4. Security notes

- Password and key passphrase are never logged; `Debug` impls redact them.
- Forward listens on loopback only. Other local apps can reach the forward while
  it is up (same caveat as mobile README) — document in the UI copy.
- The tunnel is transport, not authentication: Hermes sign-in still applies.
- Cleartext HTTP to the local forward is intentional (LAN/loopback posture).

## 5. Open decisions (blocking implementation)

- **Q1 — Host-key trust.** Proposed: TOFU with explicit user confirmation of the
  `SHA256:` fingerprint, changed key = hard refuse, forget only by user action
  (matches mobile). Alternatives: (a) same, but also import `~/.ssh/known_hosts`
  read-only, (b) require pre-pinned fingerprint in config (no TOFU). Confirm (proposed) or pick.
- **Q2 — Credential storage.** Password / key passphrase / private key path or
  pasted key material. Options: (a) OS keyring (Secret Service via `keyring`
  crate; not available in the podman dev container — needs a verification path),
  (b) file in the config dir, 0600, outside the repo, (c) session-only memory,
  re-prompt on each launch. Also: store key *path* only (recommended) vs. key
  *material*.
- **Q3 — SSH library.** Options: (a) `russh` (pure Rust, async; adds a new
  dependency tree; recommended), (b) `ssh2` (libssh2 C binding; needs the
  container image to carry libssh2-dev), (c) shell out to `ssh -L` (no new
  crate, but a runtime dependency on the OpenSSH binary, weaker host-key
  control).
- **Q4 — Auth methods in v1.** (a) password + key (+ passphrase), mobile parity
  (recommended), (b) key-only, password deferred.

Once Q1–Q4 are answered I will start with phase 1 and phase 2 (no credential
storage needed for those phases).
