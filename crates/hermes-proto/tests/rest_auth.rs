//! Wiremock fixture tests for the REST auth module (card T4): probe paths,
//! typed 401 without retry, redirect-not-followed, cookie capture/rotation,
//! and the explicit stale-token recovery. Example tokens/usernames only —
//! no secrets in fixtures (AGENTS.md security posture).

use hermes_proto::rest::{
    AuthMode, Gate, LogFilters, LogResponse, RestClient, RestError, ServerEndpoint,
};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, Request, ResponseTemplate,
    matchers::{body_json, header, method, path, query_param},
};

fn client_at(uri: &str, mode: AuthMode) -> RestClient {
    let endpoint = ServerEndpoint::parse(uri).expect("endpoint");
    RestClient::builder(endpoint)
        .auth_mode(mode)
        .build()
        .expect("client")
}

/// Closure matcher for a header's ABSENCE — wiremock carries no built-in
/// missing-header matcher, and closures implement `Match`.
fn absent_header(name: &'static str) -> impl Fn(&Request) -> bool + Send + Sync + Copy {
    move |request: &Request| !request.headers.contains_key(name)
}

#[tokio::test]
async fn probe_open_gate_extracts_embedded_token() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "auth_required": false,
            "version": "1.3.2"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("<script>__HERMES_SESSION_TOKEN__ = \"spa-tok-1\";</script>"),
        )
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: String::new(),
        },
    );
    let result = client.probe().await.expect("probe succeeds");
    assert!(!result.status.auth_required);
    assert_eq!(
        result.gate,
        Gate::Open {
            spa_token: Some("spa-tok-1".to_owned())
        }
    );
    assert_eq!(
        result.suggested_auth_mode(),
        Some(AuthMode::Token {
            token: "spa-tok-1".to_owned()
        })
    );
    // Gate-down dashboards have nothing to sign in through a browser.
    assert!(!result.browser_supported);
}

#[tokio::test]
async fn probe_open_gate_survives_missing_spa_token() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"auth_required": false})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>no token here</html>"))
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: String::new(),
        },
    );
    let result = client.probe().await.expect("probe succeeds");
    assert_eq!(
        result.gate,
        Gate::Open { spa_token: None },
        "SPA fetch failure must only degrade the token, not the probe"
    );
}

#[tokio::test]
async fn probe_gated_parses_providers_and_flags_browser_flow() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "auth_required": true,
            "auth_providers": ["basic", "oidc"],
            "auth_flows": ["native_pkce"]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/auth/providers"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "providers": [
                {"name": "drain-secret"},
                {"name": "basic", "display_name": "Password", "supports_password": true},
                {"name": "oidc"}
            ]
        })))
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: String::new(),
            password: String::new(),
        },
    );
    let result = client.probe().await.expect("probe succeeds");
    let Gate::Gated { providers } = &result.gate else {
        panic!("expected Gated, got {:?}", result.gate);
    };
    // drain-secret filtered; defaults applied; advertisement order kept.
    assert_eq!(providers.len(), 2);
    assert_eq!(providers[0].name, "basic");
    assert_eq!(providers[0].display_name, "Password");
    assert!(providers[0].supports_password);
    assert_eq!(providers[1].name, "oidc");
    assert_eq!(providers[1].display_name, "oidc");
    assert!(!providers[1].supports_password);
    assert!(result.browser_supported);
    assert_eq!(result.suggested_auth_mode(), None);
}

#[tokio::test]
async fn probe_gated_falls_back_to_status_names_without_providers_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "auth_required": true,
            "auth_providers": ["basic", "oidc"]
        })))
        .mount(&server)
        .await;
    // 404 body: any error body suffices — fallback engages.
    Mock::given(method("GET"))
        .and(path("/api/auth/providers"))
        .respond_with(ResponseTemplate::new(404).set_body_string("not found"))
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: String::new(),
            password: String::new(),
        },
    );
    let result = client.probe().await.expect("probe succeeds");
    let Gate::Gated { providers } = &result.gate else {
        panic!("expected Gated, got {:?}", result.gate);
    };
    // Fallback: only `basic` is assumed to take a password.
    assert_eq!(providers.len(), 2);
    assert_eq!(providers[0].name, "basic");
    assert!(providers[0].supports_password);
    assert_eq!(providers[1].name, "oidc");
    assert!(!providers[1].supports_password);
}

#[tokio::test]
async fn probe_redirect_is_typed_and_not_followed() {
    let server = MockServer::start().await;
    // expect(1) + verify() proves the 302 is returned as-is and never followed.
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("Location", "https://example.invalid/login"),
        )
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: String::new(),
        },
    );
    let err = client.probe().await.expect_err("redirect must be an error");
    match err {
        RestError::Redirect { location } => assert!(location.is_some()),
        other => panic!("expected Redirect, got {other:?}"),
    }
    server.verify().await;
}

#[tokio::test]
async fn probe_unreachable_is_connection_error() {
    // Closed loopback port — the dashboard did not answer at all.
    let endpoint = ServerEndpoint::parse("http://127.0.0.1:9/").expect("endpoint");
    let client = RestClient::builder(endpoint).build().expect("client");
    let err = client.probe().await.expect_err("must fail");
    assert!(
        matches!(err, RestError::Connection { .. }),
        "expected Connection, got {err}"
    );
}

#[tokio::test]
async fn token_mode_401_is_typed_and_never_retried() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/sessions"))
        .and(header("authorization", "Bearer stale-tok"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "detail": "session token expired"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "stale-tok".to_owned(),
        },
    );
    let err = client
        .get_json::<Value>("api/sessions")
        .await
        .expect_err("401 must fail");
    match err {
        RestError::AuthExpired { ref message } => {
            assert!(message.contains("session token expired"))
        }
        other => panic!("expected AuthExpired, got {other:?}"),
    }
    // Exactly one request went out — a stale 401 never re-fires silently.
    server.verify().await;
}

#[tokio::test]
async fn blank_token_sends_no_authorization_header() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/sessions"))
        .and(absent_header("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"sessions": []})))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: String::new(),
        },
    );
    let value = client
        .get_json::<Value>("api/sessions")
        .await
        .expect("call succeeds");
    assert_eq!(value["sessions"], json!([]));
    server.verify().await;
}

#[tokio::test]
async fn basic_login_captures_cookie_and_replays_without_authorization() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/auth/password-login"))
        .and(body_json(json!({
            "provider": "basic",
            "username": "admin",
            "password": "pw-1",
            "next": ""
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .append_header("Set-Cookie", "hermes_session_at=sess-1; Path=/; HttpOnly"),
        )
        .expect(1)
        .mount(&server)
        .await;
    // Gated mode rule (mobile issue #470): cookie present, Authorization absent.
    Mock::given(method("GET"))
        .and(path("/api/sessions"))
        .and(header("cookie", "hermes_session_at=sess-1"))
        .and(absent_header("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"sessions": []})))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: "admin".to_owned(),
            password: "pw-1".to_owned(),
        },
    );
    client
        .login_basic("admin", "pw-1", None)
        .await
        .expect("login");
    assert_eq!(client.session_cookie().as_deref(), Some("sess-1"));

    client
        .get_json::<Value>("api/sessions")
        .await
        .expect("cookie-authenticated call");
    server.verify().await;
}

#[tokio::test]
async fn login_requires_username_and_password() {
    let server = MockServer::start().await;
    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: String::new(),
            password: String::new(),
        },
    );
    for (username, password) in [("", "pw"), ("  ", "pw"), ("admin", "")] {
        let err = client
            .login_basic(username, password, None)
            .await
            .expect_err("must be a local input error");
        assert!(matches!(err, RestError::Input { .. }), "got {err}");
    }
    // No request may have reached the dashboard from the failed inputs
    // (received_requests is None when the tracking feature isn't compiled in).
    if let Some(received) = server.received_requests().await {
        assert!(received.is_empty(), "unexpected requests: {received:#?}");
    }
}

#[tokio::test]
async fn basic_login_401_maps_to_typed_auth_expired() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/auth/password-login"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({"detail": "bad password"})))
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: "admin".to_owned(),
            password: "wrong".to_owned(),
        },
    );
    let err = client
        .login_basic("admin", "wrong", None)
        .await
        .expect_err("must fail");
    match err {
        RestError::AuthExpired { ref message } => assert!(message.contains("bad password")),
        other => panic!("expected AuthExpired, got {other:?}"),
    }
}

#[tokio::test]
async fn set_cookie_on_any_response_rotates_the_session_cookie() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/sessions"))
        .and(header("cookie", "hermes_session_at=sess-1"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"sessions": []}))
                // Dashboard rotates the access token by re-setting the cookie.
                .append_header("Set-Cookie", "hermes_session_at=sess-2; Path=/"),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/sessions"))
        .and(header("cookie", "hermes_session_at=sess-2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"sessions": []})))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: "admin".to_owned(),
            password: "pw".to_owned(),
        },
    );
    client.set_session_cookie(Some("sess-1"));
    client
        .get_json::<Value>("api/sessions")
        .await
        .expect("first call");
    assert_eq!(client.session_cookie().as_deref(), Some("sess-2"));
    client
        .get_json::<Value>("api/sessions")
        .await
        .expect("second call uses the rotated cookie");
    server.verify().await;
}

#[tokio::test]
async fn stale_token_recovers_via_explicit_spa_refresh_without_silent_retry() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/sessions"))
        .and(header("authorization", "Bearer old-tok"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({"detail": "expired"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/sessions"))
        .and(header("authorization", "Bearer fresh-tok"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"sessions": []})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"<script>__HERMES_SESSION_TOKEN__ = "fresh-tok";</script>"#),
        )
        .expect(1)
        .mount(&server)
        .await;

    let mut client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "old-tok".to_owned(),
        },
    );
    // 1) stale token → typed AuthExpired, exactly one request (no retry).
    let err = client
        .get_json::<Value>("api/sessions")
        .await
        .expect_err("stale token");
    assert!(matches!(err, RestError::AuthExpired { .. }), "got {err}");
    // 2) explicit single-shot refresh from the dashboard SPA.
    let fresh = client.refresh_spa_token().await.expect("refresh");
    assert_eq!(fresh, "fresh-tok");
    // 3) caller swaps in the new token; the next call succeeds.
    client.set_auth_mode(AuthMode::Token {
        token: "fresh-tok".to_owned(),
    });
    client
        .get_json::<Value>("api/sessions")
        .await
        .expect("fresh call");
    server.verify().await;
}

#[tokio::test]
async fn refresh_spa_token_fails_typed_when_token_absent() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>plain page</html>"))
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok".to_owned(),
        },
    );
    let err = client.refresh_spa_token().await.expect_err("no token");
    assert!(matches!(err, RestError::Decode { .. }), "got {err}");
}

// ── E1.4: GET api/logs (mobile HermesApiService.getLogs) ────────────────────

#[tokio::test]
async fn get_logs_token_mode_sends_all_four_defaults_and_decodes_lines() {
    let server = MockServer::start().await;
    // Default filters ride verbatim; cookie auth never coexists with the
    // Bearer stamp (mode rule — mobile issue #470).
    Mock::given(method("GET"))
        .and(path("/api/logs"))
        .and(query_param("file", "agent"))
        .and(query_param("lines", "100"))
        .and(query_param("level", "ALL"))
        .and(query_param("component", "all"))
        .and(header("authorization", "Bearer tok-1"))
        .and(absent_header("cookie"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "lines": ["INFO booted", "ERROR turn failed"]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".to_owned(),
        },
    );
    let response = client.get_logs(&LogFilters::default()).await.expect("logs");
    assert_eq!(
        response.lines_view(),
        vec!["INFO booted".to_owned(), "ERROR turn failed".to_owned()]
    );
    server.verify().await;
}

#[tokio::test]
async fn get_logs_changed_filters_change_the_query_and_cookie_mode_uses_logs_spelling() {
    let server = MockServer::start().await;
    // Token mode with non-default filters: every changed value must ride.
    Mock::given(method("GET"))
        .and(path("/api/logs"))
        .and(query_param("file", "gateway"))
        .and(query_param("lines", "200"))
        .and(query_param("level", "ERROR"))
        .and(query_param("component", "gateway"))
        .and(header("authorization", "Bearer tok-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            // the second documented spelling
            "logs": ["ERROR gateway transport"]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".to_owned(),
        },
    );
    let filters = LogFilters {
        file: "gateway".to_owned(),
        level: "ERROR".to_owned(),
        component: "gateway".to_owned(),
        lines: 200,
    };
    let response = client.get_logs(&filters).await.expect("logs");
    assert_eq!(
        response.lines_view(),
        vec!["ERROR gateway transport".to_owned()]
    );
    assert_eq!(
        response.lines, None,
        "the un-sent spelling stays absent on the model"
    );
    server.verify().await;
}

#[tokio::test]
async fn get_logs_basic_mode_replays_the_session_cookie_without_authorization() {
    let server = MockServer::start().await;
    // Gated (cookie) mode: the session cookie is the credential; an
    // Authorization header would 401 the request (mobile issue #470).
    Mock::given(method("GET"))
        .and(path("/api/logs"))
        .and(query_param("file", "agent"))
        .and(query_param("lines", "100"))
        .and(query_param("level", "ALL"))
        .and(query_param("component", "all"))
        .and(header("cookie", "hermes_session_at=sess-1"))
        .and(absent_header("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "logs": ["INFO agent tick"]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: "admin".to_owned(),
            password: String::new(),
        },
    );
    client.set_session_cookie(Some("sess-1"));
    let response = client.get_logs(&LogFilters::default()).await.expect("logs");
    assert_eq!(response.lines_view(), vec!["INFO agent tick".to_owned()]);
    server.verify().await;
}

#[tokio::test]
async fn get_logs_tolerates_absent_or_both_absent_spellings() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/logs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".to_owned(),
        },
    );
    let got = client.get_logs(&LogFilters::default()).await.expect("logs");
    assert!(got.lines_view().is_empty(), "neither spelling → empty view");
    assert_eq!(got, LogResponse::default(), "both spellings absent");
    server.verify().await;
}

#[tokio::test]
async fn get_logs_401_is_typed_auth_expired_and_never_retried() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/logs"))
        .and(header("authorization", "Bearer stale-tok"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "detail": "session token expired"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "stale-tok".to_owned(),
        },
    );
    let err = client
        .get_logs(&LogFilters::default())
        .await
        .expect_err("401 must fail");
    match err {
        RestError::AuthExpired { ref message } => {
            assert!(message.contains("session token expired"))
        }
        other => panic!("expected AuthExpired, got {other:?}"),
    }
    // Exactly one request went out — no in-client retry (T4/E1.4 policy).
    server.verify().await;
}

#[tokio::test]
async fn log_filters_defaults_match_the_mobile_view_model() {
    let filters = LogFilters::default();
    assert_eq!(filters.file, "agent");
    assert_eq!(filters.lines, 100);
    assert_eq!(filters.level, "ALL");
    assert_eq!(filters.component, "all");
    // A response with BOTH spellings prefers `lines` (mobile `?:` order).
    let both = LogResponse {
        lines: Some(vec!["from-lines".to_owned()]),
        logs: Some(vec!["from-logs".to_owned()]),
    };
    assert_eq!(both.lines_view(), vec!["from-lines".to_owned()]);
}
