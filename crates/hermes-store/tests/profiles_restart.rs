//! Card T7 acceptance wire test: save → reload → restart → still connectable.
//!
//! A profile produced by the connect flow (token mode on a gate-down
//! dashboard, gated mode via password login on a gate-up dashboard) is
//! persisted, the store is dropped, and a FRESH store (the restart) rebuilds
//! a working `RestClient` from the saved profile + secrets. The stale-token
//! leg proves the typed 401 from card T4 drives the reconnect UX.

use hermes_proto::rest::{AuthMode, RestClient, RestError, ServerEndpoint};
use hermes_store::{ConnectionProfile, ProfileAuthMode, ProfileSecrets, ProfileStore};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

mod common;
use common::temp_dir;

fn save_profile(
    store: &ProfileStore,
    id: &str,
    base_url: &str,
    auth_mode: ProfileAuthMode,
    secrets: ProfileSecrets,
) {
    let endpoint = ServerEndpoint::parse(base_url).expect("base url");
    let port = endpoint
        .base_url()
        .port_or_known_default()
        .expect("explicit port in tests");
    let profile = ConnectionProfile {
        id: id.to_owned(),
        name: format!("{}:{port}", endpoint.host()),
        host: endpoint.host().to_owned(),
        port,
        base_url: endpoint.to_string(),
        auth_mode,
        username: None,
        reprompt_on_expiry: false,
    };
    store.upsert(profile, Some(secrets)).expect("upsert");
    store.set_selected(Some(id)).expect("select");
}

async fn mount_token_dashboard(server: &MockServer, good_token: &'static str) {
    // Gate down + REST surface that only answers the exact Bearer token.
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "auth_required": false,
            "auth_providers": [],
            "auth_flows": []
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("<script>__HERMES_SESSION_TOKEN__ = \"tok-2\";</script>"),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/sessions"))
        .and(header(
            "authorization",
            format!("Bearer {good_token}").as_str(),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(server)
        .await;
    // 401 when the token does not match (stale / wrong).
    Mock::given(method("GET"))
        .and(path("/api/sessions"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "detail": "invalid or expired session token"
        })))
        .mount(server)
        .await;
}

async fn mount_gated_dashboard(server: &MockServer, cookie_value: &'static str) {
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "auth_required": true,
            "auth_providers": ["basic"],
            "auth_flows": []
        })))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/auth/password-login"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"username": "admin"}))
                .append_header(
                    "Set-Cookie",
                    format!("hermes_session_at={cookie_value}; Path=/; HttpOnly").as_str(),
                ),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/sessions"))
        .and(header(
            "cookie",
            format!("hermes_session_at={cookie_value}").as_str(),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/sessions"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "detail": "session cookie expired"
        })))
        .mount(server)
        .await;
}

fn token_client(base_url: &str, token: &str) -> RestClient {
    let endpoint = ServerEndpoint::parse(base_url).expect("base url");
    RestClient::builder(endpoint)
        .auth_mode(AuthMode::Token {
            token: token.to_owned(),
        })
        .build()
        .expect("client")
}

fn cookie_client(base_url: &str, cookie: Option<&str>) -> RestClient {
    let endpoint = ServerEndpoint::parse(base_url).expect("base url");
    let client = RestClient::builder(endpoint)
        .auth_mode(AuthMode::Basic {
            username: String::new(),
            password: String::new(),
        })
        .build()
        .expect("client");
    client.set_session_cookie(cookie);
    client
}

/// Token mode: connect produces a profile + token secret; a restarted store
/// still connects.
#[tokio::test]
async fn token_profile_roundtrip_still_connects_after_restart() {
    let server = MockServer::start().await;
    mount_token_dashboard(&server, "tok-1").await;

    let tmp = temp_dir("restart-token");
    let store = ProfileStore::open(tmp.path()).expect("open");
    let id = ProfileStore::new_id();
    save_profile(
        &store,
        &id,
        &server.uri(),
        ProfileAuthMode::Token,
        ProfileSecrets {
            token: Some("tok-1".to_owned()),
            session_cookie: None,
        },
    );
    drop(store);

    // "Restart": state re-read from disk by a fresh store instance.
    let restarted = ProfileStore::open(tmp.path()).expect("reopen");
    let profile = restarted
        .snapshot()
        .selected()
        .expect("selection survives")
        .clone();
    let secrets = restarted.secrets_for(&profile.id);
    assert_eq!(secrets.token.as_deref(), Some("tok-1"));
    assert_eq!(profile.base_url, format!("{}/", server.uri()));
    assert_eq!(profile.auth_mode, ProfileAuthMode::Token);

    let client = token_client(
        &profile.base_url,
        secrets.token.as_deref().unwrap_or_default(),
    );
    let response: Value = client
        .get_json("api/sessions")
        .await
        .expect("still connectable");
    assert_eq!(response, json!([]));
}

/// Basic mode: gated login captures the session cookie; the cookie (not the
/// password) is what the restarted desktop needs to reconnect REST.
#[tokio::test]
async fn gated_profile_roundtrip_reconnects_via_restored_cookie() {
    let server = MockServer::start().await;
    mount_gated_dashboard(&server, "ck-1").await;

    let base = ServerEndpoint::parse(&server.uri()).expect("base url");
    // The connect flow: probe (mode detection) then gated login, whose
    // Set-Cookie is captured by the shared client (card T4).
    let client = RestClient::builder(base)
        .auth_mode(AuthMode::Basic {
            username: "admin".to_owned(),
            password: "meow".to_owned(),
        })
        .build()
        .expect("client");
    let probe = client.probe().await.expect("probe");
    let providers = match &probe.gate {
        hermes_proto::rest::Gate::Gated { providers } => providers.clone(),
        other => panic!("expected gated gate, got {other:?}"),
    };
    assert!(providers.iter().any(|p| p.supports_password));
    client
        .login_basic("admin", "meow", None)
        .await
        .expect("login");
    let cookie = client.session_cookie().expect("captured session cookie");

    let tmp = temp_dir("restart-gated");
    let store = ProfileStore::open(tmp.path()).expect("open");
    let id = ProfileStore::new_id();
    save_profile(
        &store,
        &id,
        &server.uri(),
        ProfileAuthMode::Ticket,
        ProfileSecrets {
            token: None,
            session_cookie: Some(cookie),
        },
    );
    drop(store);

    // Restart + rebuild the client purely from the persisted profile.
    let restarted = ProfileStore::open(tmp.path()).expect("reopen");
    let profile = restarted
        .snapshot()
        .selected()
        .expect("selection survives")
        .clone();
    assert_eq!(profile.auth_mode, ProfileAuthMode::Ticket);
    let secrets = restarted.secrets_for(&profile.id);
    let cookie = secrets
        .session_cookie
        .as_deref()
        .expect("cookie secret survives");

    let client = cookie_client(&profile.base_url, Some(cookie));
    let response: Value = client
        .get_json("api/sessions")
        .await
        .expect("still connectable");
    assert_eq!(response, json!([]));
}

/// Stale-token leg: the dashboard restarted and regenerated its token.
/// The saved token now 401s; the typed `AuthExpired` (card T4) is what the
/// connect screen surfaces, and the explicit single-shot re-extract
/// (mobile refreshIfStale parity — no in-client retry) re-connects.
#[tokio::test]
async fn stale_saved_token_surfaces_typed_401_and_refresh_reconnects() {
    let server = MockServer::start().await;
    // Dashboard now expects tok-2 (regenerated on restart).
    mount_token_dashboard(&server, "tok-2").await;

    let tmp = temp_dir("restart-stale");
    let store = ProfileStore::open(tmp.path()).expect("open");
    let id = ProfileStore::new_id();
    save_profile(
        &store,
        &id,
        &server.uri(),
        ProfileAuthMode::Token,
        ProfileSecrets {
            token: Some("tok-1".to_owned()),
            session_cookie: None,
        },
    );
    drop(store);

    let restarted = ProfileStore::open(tmp.path()).expect("reopen");
    let profile = restarted
        .snapshot()
        .selected()
        .expect("selection survives")
        .clone();
    let secrets = restarted.secrets_for(&profile.id);

    // Saved credentials are stale now.
    let client = token_client(
        &profile.base_url,
        secrets.token.as_deref().unwrap_or_default(),
    );
    let err = client
        .get_json::<Value>("api/sessions")
        .await
        .expect_err("stale token must fail");
    assert!(matches!(err, RestError::AuthExpired { .. }), "got {err:?}");

    // Explicit caller-driven re-extract from the dashboard SPA (the exact
    // affordance card T4 exposed for this): fresh token, re-validated.
    let extractor = RestClient::builder(ServerEndpoint::parse(&profile.base_url).unwrap())
        .build()
        .unwrap();
    let fresh = extractor
        .refresh_spa_token()
        .await
        .expect("refresh_spa_token");
    assert_eq!(fresh, "tok-2");
    refreshed_client_is_still_connected(&profile.base_url, &fresh).await;

    // ... and the fresh token is persisted back (restart-safe again).
    let mut secret = restarted.secrets_for(&profile.id);
    secret.token = Some(fresh);
    restarted
        .upsert(profile, Some(secret))
        .expect("update secrets");
    let reloaded = ProfileStore::open(tmp.path()).expect("reload");
    assert_eq!(
        reloaded
            .secrets_for(
                reloaded
                    .snapshot()
                    .selected()
                    .expect("selection survives")
                    .id
                    .as_str()
            )
            .token
            .as_deref(),
        Some("tok-2")
    );
}

async fn refreshed_client_is_still_connected(base_url: &str, token: &str) {
    let client = token_client(base_url, token);
    let _: Value = client
        .get_json("api/sessions")
        .await
        .expect("fresh token connects");
}
