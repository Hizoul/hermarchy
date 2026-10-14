//! LIVE gateway integration test (card T5, feature-gated `--features live-gw`).
//!
//! Exercises the ws client core against a real Hermes dashboard on the LAN:
//! connect (token or ticket mode), the inline `gateway.ping` transport round
//! trip, and a clean disconnect.
//!
//! How to run (from the repo root, inside the container — `hostnet` shares
//! the host netns, so a loopback-bound dashboard is reachable):
//!
//! ```bash
//! # spa mode (RECOMMENDED — the production token path; loopback dashboards
//! # regenerate the session token on every server start, so no static token
//! # exists; LIVE_GW_AUTH=spa re-mints from the SPA per generation):
//! container/run.sh hostnet env LIVE_GW_URL=http://127.0.0.1:9219 \
//!   LIVE_GW_AUTH=spa cargo test -p hermes-proto --features live-gw -- --nocapture live_gateway
//!
//! # static token (dashboard session token in the URL):
//! container/run.sh env LIVE_GW_URL=http://10.0.0.7:8080 LIVE_GW_TOKEN=<token> \
//!   cargo test -p hermes-proto --features live-gw -- --nocapture live_gateway
//!
//! # gated mode (the client mints the ticket itself):
//! container/run.sh env LIVE_GW_URL=http://10.0.0.7:8080 LIVE_GW_AUTH=ticket \
//!   cargo test -p hermes-proto --features live-gw -- --nocapture live_gateway
//! ```
//!
//! (spa/ticket modes never need a hand-grabbed token.)
//!
//! LIVE_GW_URL is the dashboard BASE URL (http(s), optional reverse-proxy
//! path prefix). Without it the test prints a skip note and exits green, so
//! plain `cargo test --features live-gw` stays safe when no gateway is up.
//! Token: the dashboard session token (loopback mode regenerates it on every
//! server restart — grab a fresh one, or prefer spa/ticket mode which never
//! gets stuck on stale tokens).

#![cfg(feature = "live-gw")]

use std::time::Duration;

use hermes_proto::rest::RestError;
use hermes_proto::ws::{CallbackSource, Credential, CredentialError, WsAuthParam};
use hermes_proto::{
    ConnectionStatus, CredentialSource, RestClient, ServerEndpoint, StaticTokenSource, TicketSource,
    WsClient, WsConfig,
};

const HANDSHAKE_WAIT: Duration = Duration::from_secs(20);

async fn wait_status(client: &WsClient, want: ConnectionStatus, limit: Duration) {
    let mut rx = client.subscribe_status();
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        if *rx.borrow() == want {
            return;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        tokio::time::timeout(remaining, rx.changed())
            .await
            .expect("status transition arrived in time")
            .expect("status watch stays alive");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn live_gateway_connect_ping_disconnect() {
    let Some(base_url) = std::env::var_os("LIVE_GW_URL").map(std::ffi::OsString::into_string)
    else {
        eprintln!(
            "SKIPPED: set LIVE_GW_URL (+ LIVE_GW_TOKEN, or LIVE_GW_AUTH=ticket) to run the \
             live gateway integration test"
        );
        return;
    };
    let base_url = base_url.expect("LIVE_GW_URL must be valid UTF-8");

    let auth_mode = std::env::var("LIVE_GW_AUTH").unwrap_or_else(|_| "token".to_owned());
    let base = ServerEndpoint::parse(&base_url).expect("LIVE_GW_URL parses");
    let credentials: Box<dyn CredentialSource> = match auth_mode.as_str() {
        "ticket" => Box::new(TicketSource::new(base_url.clone())),
        // Gate-down loopback dashboards regenerate the session token on every
        // server start — the same per-generation SPA re-mint the engine uses
        // in production (mobile DashboardSessionTokenRefresher parity).
        "spa" => Box::new(CallbackSource::new(move |_generation| {
            let endpoint = base.clone();
            Box::pin(async move {
                let rest = RestClient::builder(endpoint)
                    .build()
                    .map_err(|e| CredentialError::Rejected(e.to_string()))?;
                rest.refresh_spa_token()
                    .await
                    .map(|token| Credential {
                        param: WsAuthParam::Token,
                        value: token,
                    })
                    .map_err(rest_to_credential_error)
            })
        })),
        _ => {
            let token = std::env::var("LIVE_GW_TOKEN")
                .expect("LIVE_GW_TOKEN required unless LIVE_GW_AUTH=spa|ticket");
            Box::new(StaticTokenSource::new(token))
        }
    };

    let client = WsClient::spawn_boxed(WsConfig::new(base_url), credentials);
    client.connect();
    wait_status(&client, ConnectionStatus::Connected, HANDSHAKE_WAIT).await;

    // gateway.ping is the inline transport liveness method (tui_gateway/ws.py),
    // not a contract method — exactly what mobile's ConnectionHealth probes.
    let started = std::time::Instant::now();
    let pong = client
        .ping(Duration::from_secs(10))
        .await
        .expect("gateway.ping replies");
    println!(
        "gateway.ping round trip in {:?} → {}",
        started.elapsed(),
        serde_json::to_string(&pong).unwrap_or_default()
    );

    client.disconnect(false);
    wait_status(
        &client,
        ConnectionStatus::Disconnected,
        Duration::from_secs(10),
    )
    .await;
}

/// Map a REST failure to the credential classification (the app engine's
/// helper parity; the mobile mapping: 401/403 terminal, 408/429/5xx +
/// transport transient, else rejected — no auto retry loop anywhere).
fn rest_to_credential_error(err: RestError) -> CredentialError {
    match &err {
        RestError::AuthExpired { .. } => CredentialError::AuthExpired(err.to_string()),
        RestError::Connection { .. } => CredentialError::Transient(err.to_string()),
        RestError::Http { code, .. } => {
            if *code == 401 || *code == 403 {
                CredentialError::AuthExpired(err.to_string())
            } else if *code == 408 || *code == 429 || *code >= 500 {
                CredentialError::Transient(err.to_string())
            } else {
                CredentialError::Rejected(err.to_string())
            }
        }
        _ => CredentialError::Rejected(err.to_string()),
    }
}
