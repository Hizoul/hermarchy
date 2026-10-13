//! LIVE gateway integration test (card T5, feature-gated `--features live-gw`).
//!
//! Exercises the ws client core against a real Hermes dashboard on the LAN:
//! connect (token or ticket mode), the inline `gateway.ping` transport round
//! trip, and a clean disconnect.
//!
//! How to run (from the repo root, inside the container):
//!
//! ```bash
//! # token mode (dashboard session token in the URL):
//! LIVE_GW_URL=http://10.0.0.7:8080 LIVE_GW_TOKEN=<token> \
//!   container/run.sh cargo test -p hermes-proto --features live-gw -- --nocapture live_gateway
//!
//! # gated mode (the client mints the ticket itself):
//! LIVE_GW_URL=http://10.0.0.7:8080 LIVE_GW_AUTH=ticket \
//!   container/run.sh cargo test -p hermes-proto --features live-gw -- --nocapture live_gateway
//! ```
//!
//! `LIVE_GW_URL` is the dashboard BASE URL (http(s), optional reverse-proxy
//! path prefix). Without it the test prints a skip note and exits green, so
//! plain `cargo test --features live-gw` stays safe when no gateway is up.
//! Token: the dashboard session token (loopback mode regenerates it on every
//! server restart — grab a fresh one, or prefer ticket mode which never gets
//! stuck on stale tokens).

#![cfg(feature = "live-gw")]

use std::time::Duration;

use hermes_proto::{
    ConnectionStatus, CredentialSource, StaticTokenSource, TicketSource, WsClient, WsConfig,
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
    let credentials: Box<dyn CredentialSource> = if auth_mode == "ticket" {
        Box::new(TicketSource::new(base_url.clone()))
    } else {
        let token = std::env::var("LIVE_GW_TOKEN")
            .expect("LIVE_GW_TOKEN required unless LIVE_GW_AUTH=ticket");
        Box::new(StaticTokenSource::new(token))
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
