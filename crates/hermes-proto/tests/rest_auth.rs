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

// ── E2.1: REST cron (`api/cron/*`) + kanban MVP subset ──────────────────────

use hermes_proto::rest::{
    CreateCronJobRequest, CronBlueprintListResponse, DispatchResult, InstantiateBlueprintRequest,
    UpdateCronJobRequest, UpdateTaskBody, WorkerLog,
};
use std::collections::HashMap;

fn cron_job_json(id: &str, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "schedule": {"display": "every 5m"},
        "schedule_display": "every 5 min",
        "next_run_at": "2026-10-14T09:00:00+02:00",
        "last_status": "exited",
        "enabled": true,
        "repeat": {"times": null},
        "skills": null,
        "no_agent": false
    })
}

#[tokio::test]
async fn get_cron_jobs_decodes_the_bare_array_with_tolerant_aliases() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/cron/jobs"))
        .and(header("authorization", "Bearer tok-1"))
        .and(absent_header("cookie"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            cron_job_json("j1", "Nowcast"),
            {"id": "j2", "name": "Legacy spellings",
             "schedule": "0 9 * * *", "next_run": "2026-10-15T09:00:00+02:00",
             "last_run_status": "ok",
             "last_fire_error": {"at": "2026-10-14T09:00:00+02:00", "detail": "gateway down"}}
        ])))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let jobs = client.get_cron_jobs().await.expect("list");
    assert_eq!(jobs.len(), 2);
    // Alias views pick object["display"], never "legacy".
    assert_eq!(jobs[0].schedule_text(), "every 5m");
    // Legacy-only spellings fall through the same views.
    assert_eq!(jobs[1].schedule_text(), "0 9 * * *");
    assert_eq!(jobs[1].last_run_status_view(), "ok");
    assert_eq!(jobs[1].next_run_time(), "2026-10-15T09:00:00+02:00");
    let fire = jobs[1].last_fire_error.clone().expect("missed-fire stamp");
    assert_eq!(fire.detail.as_deref(), Some("gateway down"));
    server.verify().await;
}

#[tokio::test]
async fn get_cron_jobs_cookie_mode_replays_the_session_cookie_without_authorization() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/cron/jobs"))
        .and(header("cookie", "hermes_session_at=sess-1"))
        .and(absent_header("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: "admin".into(),
            password: String::new(),
        },
    );
    client.set_session_cookie(Some("sess-1"));
    let jobs = client.get_cron_jobs().await.expect("list");
    assert!(jobs.is_empty());
    server.verify().await;
}

#[tokio::test]
async fn get_cron_job_by_id_and_blueprints_round_trip() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/cron/jobs/j1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(cron_job_json("j1", "One")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/cron/blueprints"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "blueprints": [{"key": "weather", "title": "Weather", "schedule_human": "Every 5 min",
                            "fields": [{"name": "station", "type": "text", "default": "KNMI"}]}]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/cron/blueprints/instantiate"))
        .and(body_json(
            json!({"blueprint": "weather", "values": {"station": "KNMI"}}),
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(cron_job_json("j9", "From blueprint")),
        )
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let one = client.get_cron_job("j1").await.expect("one");
    assert_eq!(one.name, "One");

    let blueprints: CronBlueprintListResponse =
        client.get_cron_blueprints().await.expect("blueprints");
    let bp = &blueprints.blueprints.unwrap()[0];
    assert_eq!(bp.key, "weather");
    assert_eq!(bp.schedule_human.as_deref(), Some("Every 5 min"));

    let mut values = HashMap::new();
    values.insert("station".to_owned(), "KNMI".to_owned());
    let created = client
        .instantiate_cron_blueprint(InstantiateBlueprintRequest {
            blueprint: "weather".into(),
            values,
        })
        .await
        .expect("instantiate");
    assert_eq!(created.id, "j9");
    server.verify().await;
}

#[tokio::test]
async fn create_cron_job_sends_only_set_members_and_omits_false_no_agent() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/cron/jobs"))
        .and(body_json(json!({
            "name": "nowcast", "schedule": "*/5 * * * *", "deliver": "telegram",
            "no_agent": true, "context_from": ["self"]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(cron_job_json("j2", "nowcast")))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let created = client
        .create_cron_job(CreateCronJobRequest {
            name: Some("nowcast".into()),
            schedule: "*/5 * * * *".into(),
            deliver: Some("telegram".into()),
            no_agent: Some(true),
            context_from: Some(vec!["self".into()]),
            ..Default::default()
        })
        .await
        .expect("created");
    assert_eq!(created.id, "j2");
    server.verify().await;
}

#[tokio::test]
async fn update_cron_job_puts_the_updates_map_with_explicit_nulls() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/api/cron/jobs/j1"))
        .and(body_json(json!({
            "updates": {"name": "renamed", "model": null, "context_from": ["self"]}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(cron_job_json("j1", "renamed")))
        .expect(1)
        .mount(&server)
        .await;

    let mut updates = serde_json::Map::new();
    updates.insert("name".into(), json!("renamed"));
    updates.insert("model".into(), Value::Null); // explicit clear
    updates.insert("context_from".into(), json!(["self"]));
    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let updated = client
        .update_cron_job("j1", UpdateCronJobRequest { updates })
        .await
        .expect("updated");
    assert_eq!(updated.name, "renamed");
    server.verify().await;
}

#[tokio::test]
async fn cron_unit_endpoints_accept_any_2xx_body_and_delete_types_http_errors() {
    let server = MockServer::start().await;
    // Unit semantics: pause answers an EMPTY 200, resume answers a JSON body
    // — both are a simple Ok(()) client-side (mobile Response<Unit>).
    Mock::given(method("POST"))
        .and(path("/api/cron/jobs/j1/pause"))
        .and(header("authorization", "Bearer tok-1"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/cron/jobs/j1/resume"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"whatever": true})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/cron/jobs/j1/trigger"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/cron/jobs/j2"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "detail": "job not found"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    client.pause_cron_job("j1").await.expect("empty-200 pause");
    client.resume_cron_job("j1").await.expect("json-200 resume");
    client.trigger_cron_job("j1").await.expect("trigger");
    let err = client.delete_cron_job("j2").await.expect_err("404");
    assert!(matches!(err, RestError::Http { ref code, .. } if *code == 404));
    server.verify().await;
}

#[tokio::test]
async fn cron_calls_401_is_typed_auth_expired_never_retried() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/cron/jobs"))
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
            token: "stale-tok".into(),
        },
    );
    let err = client.get_cron_jobs().await.expect_err("401 must fail");
    match err {
        RestError::AuthExpired { ref message } => {
            assert!(message.contains("session token expired"))
        }
        other => panic!("expected AuthExpired, got {other:?}"),
    }
    server.verify().await;
}

// ── E2.1: REST kanban MVP subset ───────────────────────────────────────────

#[tokio::test]
async fn get_kanban_boards_always_sends_include_archived_and_decodes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/plugins/kanban/boards"))
        .and(query_param("include_archived", "false"))
        .and(header("authorization", "Bearer tok-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "boards": [{"slug": "rusty-desktop", "name": "Desktop", "is_current": true,
                        "counts": {"todo": 4}}],
            "current": "rusty-desktop"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let boards = client.get_kanban_boards(false).await.expect("boards");
    let boards = boards.boards.unwrap();
    assert_eq!(boards[0].id, "rusty-desktop");
    assert_eq!(boards[0].display_name(), "Desktop");
    assert!(boards[0].is_current);
    server.verify().await;
}

#[tokio::test]
async fn get_kanban_board_sends_every_query_and_carries_the_events_cursor() {
    let server = MockServer::start().await;
    // Cookie mode here: gated boards are read through the session cookie.
    Mock::given(method("GET"))
        .and(path("/api/plugins/kanban/board"))
        .and(query_param("board", "rusty-desktop"))
        .and(query_param("include_archived", "false"))
        .and(query_param("tenant", "t1"))
        .and(query_param("workflow_template_id", "wf"))
        .and(query_param("current_step_key", "sk"))
        .and(header("cookie", "hermes_session_at=sess-1"))
        .and(absent_header("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "columns": [{"name": "todo", "tasks": [{
                "id": "t_101", "title": "card", "status": "todo",
                "comment_count": 2, "worker_pid": 123, "current_run_id": 7
            }]}],
            "assignees": ["researcher"],
            "latest_event_id": 42,
            "now": 1718000500
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: "admin".into(),
            password: String::new(),
        },
    );
    client.set_session_cookie(Some("sess-1"));
    let board = client
        .get_kanban_board(
            Some("rusty-desktop"),
            false,
            Some("t1"),
            Some("wf"),
            Some("sk"),
        )
        .await
        .expect("board");
    assert_eq!(board.latest_event_id, Some(42), "events-tail cursor");
    assert_eq!(board.columns[0].tasks[0].comment_count, 2);
    server.verify().await;
}

#[tokio::test]
async fn get_kanban_task_detail_full_decode() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/plugins/kanban/tasks/t_101"))
        .and(query_param("board", "rusty-desktop"))
        .and(query_param("run_state_type", "worker"))
        .and(query_param("run_state_name", "main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "task": {"id": "t_101", "title": "card", "status": "running",
                     "consecutive_failures": 2, "max_runtime_seconds": 600,
                     "diagnostics": [{"kind": "stale", "severity": "warning",
                                      "title": "T", "detail": "D"}]},
            "comments": [{"id": 1, "author": "desktop", "body": "b", "created_at": 3}],
            "events": [{"id": 4, "kind": "task.updated", "created_at": 5}],
            "links": {"parents": []},
            "runs": [{"id": 55, "task_id": "t_101", "status": "running"}]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let detail = client
        .get_kanban_task("t_101", Some("rusty-desktop"), Some("worker"), Some("main"))
        .await
        .expect("detail");
    let full = detail.task.as_ref().expect("task present");
    assert_eq!(full.consecutive_failures, 2);
    assert_eq!(full.diagnostics.len(), 1);
    assert_eq!(detail.comments[0].author, "desktop");
    assert_eq!(detail.runs[0].id, 55);
    assert_eq!(detail.attachments, None, "unhydrated roster stays absent");
    server.verify().await;
}

#[tokio::test]
async fn get_kanban_task_log_sends_the_default_tail() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/plugins/kanban/tasks/t_101/log"))
        .and(query_param("tail", "16384"))
        .and(query_param("board", "rusty-desktop"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "task_id": "t_101", "exists": true, "size_bytes": 9,
            "content": "hello", "truncated": false
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let log = client
        .get_kanban_task_log("t_101", 16384, Some("rusty-desktop"))
        .await
        .expect("log");
    let _ = log.size_bytes; // exercised via decode below
    let WorkerLog {
        content, exists, ..
    } = log;
    assert_eq!(content, "hello");
    assert!(exists);
    server.verify().await;
}

#[tokio::test]
async fn update_kanban_task_patch_unblock_shape_and_409_refusal() {
    let server = MockServer::start().await;
    // UNBLOCK = PATCH with {"status": "ready"} only (mobile UNBLOCK action).
    Mock::given(method("PATCH"))
        .and(path("/api/plugins/kanban/tasks/t_1"))
        .and(query_param("board", "rusty-desktop"))
        .and(body_json(json!({"status": "ready"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "task": {"id": "t_1", "title": "b", "status": "ready"}
        })))
        .expect(1)
        .mount(&server)
        .await;
    // Transition gate: backend refusal = 409 + blocking-parent detail.
    Mock::given(method("PATCH"))
        .and(path("/api/plugins/kanban/tasks/t_2"))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({
            "detail": "move blocked by parents"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let task = client
        .update_kanban_task(
            "t_1",
            Some("rusty-desktop"),
            &UpdateTaskBody {
                status: Some("ready".into()),
                ..Default::default()
            },
        )
        .await
        .expect("unblocked");
    assert_eq!(task.task.map(|t| t.status), Some("ready".into()));

    let refused = client
        .update_kanban_task(
            "t_2",
            Some("rusty-desktop"),
            &UpdateTaskBody {
                status: Some("done".into()),
                ..Default::default()
            },
        )
        .await
        .expect_err("409 must surface");
    match refused {
        RestError::Http {
            code: 409,
            ref message,
        } => {
            assert!(message.contains("move blocked by parents"))
        }
        other => panic!("expected Http(409), got {other:?}"),
    }
    server.verify().await;
}

#[tokio::test]
async fn add_kanban_comment_sends_body_and_desktop_author_and_nudge_decodes() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/plugins/kanban/tasks/t_1/comments"))
        .and(query_param("board", "rusty-desktop"))
        .and(body_json(json!({"body": "checked", "author": "desktop"})))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/plugins/kanban/dispatch"))
        .and(query_param("board", "rusty-desktop"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "spawned": [{"id": "t_x", "title": "spawned"}]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    client
        .add_kanban_comment("t_1", Some("rusty-desktop"), "checked")
        .await
        .expect("comment");
    let nudge = client
        .nudge_kanban_dispatcher(Some("rusty-desktop"))
        .await
        .expect("nudge");
    let DispatchResult { spawned } = nudge;
    assert_eq!(spawned.len(), 1);
    server.verify().await;
}

#[tokio::test]
async fn kanban_patch_401_is_typed_auth_expired_never_retried() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/api/plugins/kanban/tasks/t_1"))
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
            token: "stale-tok".into(),
        },
    );
    let err = client
        .update_kanban_task(
            "t_1",
            None,
            &UpdateTaskBody {
                status: Some("done".into()),
                ..Default::default()
            },
        )
        .await
        .expect_err("401 must fail");
    assert!(matches!(err, RestError::AuthExpired { ref message }
        if message.contains("session token expired")));
    server.verify().await;
}

// ── E3.1: REST config core (config / env / credentials / restart / status) ──

use hermes_proto::rest::{
    ActionResponse, ActionStatusResponse, ConfigSchemaResponse, ConfigUpdateRequest,
    CredentialPoolAddRequest, EnvVarConfig, EnvVarDeleteRequest, EnvVarRevealRequest,
    EnvVarRevealResponse, EnvVarUpdate, RawConfigResponse, UpdateRawConfigRequest,
};

/// Closure matcher for a query param's ABSENCE — the `absent_header` pattern
/// over the url query (`get_config` omits the `profile` pair when None).
fn absent_query_param(name: &'static str) -> impl Fn(&Request) -> bool + Send + Sync + Copy {
    move |request: &Request| !request.url.query_pairs().any(|(k, _)| k == name)
}

#[tokio::test]
async fn get_config_cookie_mode_sends_the_profile_pair_and_get_config_omits_it() {
    let server = MockServer::start().await;
    // profile pair present (getSavedConfig shape, HermesApiService.kt:558).
    Mock::given(method("GET"))
        .and(path("/api/config"))
        .and(query_param("profile", "work"))
        .and(header("cookie", "hermes_session_at=sess-1"))
        .and(absent_header("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "model": "gpt",
            "display_key": {"deep": [1, 2]}
        })))
        .expect(1)
        .mount(&server)
        .await;
    // No profile at all (plain getConfig shape) — profile must be absent.
    Mock::given(method("GET"))
        .and(path("/api/config"))
        .and(absent_query_param("profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"yolo": "off"})))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: "admin".into(),
            password: String::new(),
        },
    );
    client.set_session_cookie(Some("sess-1"));
    let scoped = client.get_config(Some("work")).await.expect("scoped map");
    // Arbitrary-JSON values decode as raw JsonElement values.
    assert_eq!(scoped.get("model").and_then(Value::as_str), Some("gpt"));
    assert_eq!(
        scoped["display_key"],
        json!({"deep": [1, 2]}),
        "Map<String, JsonElement> values stay raw JSON"
    );
    let plain = client.get_config(None).await.expect("plain map");
    assert_eq!(plain.get("yolo").and_then(Value::as_str), Some("off"));
    server.verify().await;
}

#[tokio::test]
async fn update_config_puts_the_config_map_and_accepts_any_2xx_body() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/api/config"))
        .and(body_json(json!({
            "config": {"model": "gpt", "reasoning": {"depth": "high"}},
            "profile": "work"
        })))
        .respond_with(ResponseTemplate::new(200)) // EMPTY 200 (Response<Unit>)
        .expect(1)
        .mount(&server)
        .await;
    // No profile → the profile key is simply absent from the body.
    Mock::given(method("PUT"))
        .and(path("/api/config"))
        .and(body_json(json!({"config": {"yolo": "on"}})))
        .respond_with(ResponseTemplate::new(200).set_body_string("junk ignored"))
        .expect(1)
        .mount(&server)
        .await;

    let mut config = serde_json::Map::new();
    config.insert("model".into(), json!("gpt"));
    config.insert("reasoning".into(), json!({"depth": "high"}));
    let mut plain = serde_json::Map::new();
    plain.insert("yolo".into(), json!("on"));
    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    client
        .update_config(ConfigUpdateRequest {
            config,
            profile: Some("work".into()),
        })
        .await
        .expect("scoped update");
    client
        .update_config(ConfigUpdateRequest {
            config: plain,
            profile: None,
        })
        .await
        .expect("plain update");
    server.verify().await;
}

#[tokio::test]
async fn get_raw_config_and_update_raw_config_yaml_round_trip() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/config/raw"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "path": "/home/me/.hermes/config.yaml",
            "yaml": "model: gpt\n"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/config/raw"))
        .and(body_json(json!({"yaml_text": "model: claude\n"})))
        .respond_with(ResponseTemplate::new(200)) // empty 200
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let raw: RawConfigResponse = client.get_raw_config().await.expect("raw");
    assert_eq!(raw.yaml.as_deref(), Some("model: gpt\n"));
    client
        .update_raw_config(UpdateRawConfigRequest {
            yaml_text: "model: claude\n".into(),
            profile: None,
        })
        .await
        .expect("raw update");
    server.verify().await;
}

#[tokio::test]
async fn get_config_schema_decodes_fields_and_category_order() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/config/schema"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "fields": {
                "model": {"type": "string", "category": "models",
                          "description": "default model", "clearable": true},
                "yolo": {"type": "boolean", "searchable": true}
            },
            "category_order": ["models", "misc"]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let schema: ConfigSchemaResponse = client.get_config_schema().await.expect("schema");
    assert_eq!(schema.category_order, vec!["models", "misc"]);
    let model = &schema.fields["model"];
    assert_eq!(model.field_type, "string", "wire key `type`");
    assert_eq!(model.description.as_deref(), Some("default model"));
    assert!(model.clearable && !model.searchable);
    server.verify().await;
}

#[tokio::test]
async fn get_config_defaults_decodes_the_map_of_json_elements() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/config/defaults"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "model": "gpt",
            "yolo": false,
            "toolsets": ["desktop", "terminal"],
            "nested": {"a": 1}
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let defaults = client.get_config_defaults().await.expect("defaults");
    assert_eq!(defaults.get("model").and_then(Value::as_str), Some("gpt"));
    assert_eq!(defaults.get("yolo").and_then(Value::as_bool), Some(false));
    assert_eq!(
        defaults
            .get("toolsets")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(2)
    );
    server.verify().await;
}

#[tokio::test]
async fn get_env_vars_cookie_mode_decodes_the_map() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/env"))
        .and(header("cookie", "hermes_session_at=sess-1"))
        .and(absent_header("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ANTHROPIC_API_KEY": {
                "is_set": true, "redacted_value": "…ab12", "is_password": true,
                "description": "Anthropic", "url": "https://console.anthropic.com"
            },
            "HERMES_TIMEZONE": {
                "is_set": false, "is_password": false, "category": "misc"
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: "admin".into(),
            password: String::new(),
        },
    );
    client.set_session_cookie(Some("sess-1"));
    let vars = client.get_env_vars().await.expect("env map");
    let anthropic: &EnvVarConfig = vars.get("ANTHROPIC_API_KEY").expect("anthropic row");
    assert!(anthropic.is_set && anthropic.is_password);
    assert_eq!(anthropic.redacted_value.as_deref(), Some("…ab12"));
    let tz: &EnvVarConfig = vars.get("HERMES_TIMEZONE").expect("tz row");
    assert!(!tz.is_set && !tz.is_password);
    assert!(tz.redacted_value.is_none() && tz.description.is_none());
    server.verify().await;
}

#[tokio::test]
async fn update_env_var_puts_the_body_and_accepts_any_2xx_body() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/api/env"))
        .and(body_json(json!({
            "key": "ANTHROPIC_API_KEY",
            "value": "sk-example-not-a-secret",
            "profile": "work"
        })))
        .respond_with(ResponseTemplate::new(200)) // EMPTY 200 (Response<Unit>)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/env"))
        .and(body_json(json!({"key": "TZ", "value": "Europe/Berlin"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ignored": true})))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    client
        .update_env_var(EnvVarUpdate {
            key: "ANTHROPIC_API_KEY".into(),
            value: "sk-example-not-a-secret".into(),
            profile: Some("work".into()),
        })
        .await
        .expect("set with profile");
    client
        .update_env_var(EnvVarUpdate {
            key: "TZ".into(),
            value: "Europe/Berlin".into(),
            profile: None,
        })
        .await
        .expect("set without profile");
    server.verify().await;
}

#[tokio::test]
async fn delete_env_var_sends_a_bodied_delete() {
    let server = MockServer::start().await;
    // ONLY a body_json mock is mounted: a bodyless DELETE would fail to
    // match (5xx + call error) — the success path with expect(1) PROVES the
    // DELETE carried the JSON body (mobile @HTTP hasBody = true).
    Mock::given(method("DELETE"))
        .and(path("/api/env"))
        .and(body_json(
            json!({"key": "ANTHROPIC_API_KEY", "profile": "work"}),
        ))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    client
        .delete_env_var(EnvVarDeleteRequest {
            key: "ANTHROPIC_API_KEY".into(),
            profile: Some("work".into()),
        })
        .await
        .expect("bodied delete");
    server.verify().await;
}

#[tokio::test]
async fn reveal_env_var_posts_and_decodes_the_value() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/env/reveal"))
        .and(body_json(json!({"key": "ANTHROPIC_API_KEY"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "key": "ANTHROPIC_API_KEY", "value": "sk-example-not-a-secret"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let revealed: EnvVarRevealResponse = client
        .reveal_env_var(EnvVarRevealRequest {
            key: "ANTHROPIC_API_KEY".into(),
            profile: None,
        })
        .await
        .expect("reveal");
    // Example value only (fixture rule) — the typed decode is the assertion.
    assert_eq!(revealed.key, "ANTHROPIC_API_KEY");
    assert_eq!(revealed.value, "sk-example-not-a-secret");
    server.verify().await;
}

#[tokio::test]
async fn credential_pool_round_trip_get_add_remove() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/credentials/pool"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "providers": [{
                "provider": "openrouter",
                "entries": [{"index": 0, "label": "work",
                             "token_preview": "…ab12", "auth_type": "api_key",
                             "last_status": "ok"}]
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    // Exact body: the credential rides the `api_key` wire name.
    Mock::given(method("POST"))
        .and(path("/api/credentials/pool"))
        .and(body_json(json!({
            "provider": "openrouter",
            "api_key": "sk-example-not-a-secret",
            "label": "work"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true, "name": "credentials-pool-add"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/credentials/pool/openrouter/0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let pool = client.get_credential_pool().await.expect("pool");
    let provider = &pool.providers.unwrap()[0];
    assert_eq!(provider.provider.as_deref(), Some("openrouter"));
    let entry = &provider.entries.clone().unwrap()[0];
    assert_eq!(entry.index, Some(0));
    assert_eq!(entry.token_preview.as_deref(), Some("…ab12"));

    let added: ActionResponse = client
        .add_credential_pool_entry(CredentialPoolAddRequest {
            provider: "openrouter".into(),
            api_key: "sk-example-not-a-secret".into(),
            label: Some("work".into()),
        })
        .await
        .expect("add");
    assert_eq!(added.ok, Some(true));

    let removed: ActionResponse = client
        .remove_credential_pool_entry("openrouter", 0)
        .await
        .expect("remove");
    assert_eq!(removed.ok, Some(true));
    server.verify().await;
}

#[tokio::test]
async fn restart_gateway_sends_the_explicit_empty_body_in_cookie_mode() {
    let server = MockServer::start().await;
    // Cookie mode (a gated restart): NO Authorization header ever. ONLY a
    // body_json({}) mock is mounted, so a BODYLESS POST fails to match —
    // this pins the explicit `{}` body the card mandates, the union-safe
    // shape both backend revisions accept (protocol-notes restart bullet).
    Mock::given(method("POST"))
        .and(path("/api/gateway/restart"))
        .and(header("cookie", "hermes_session_at=sess-1"))
        .and(absent_header("authorization"))
        .and(body_json(json!({})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true, "pid": 4242, "name": "gateway-restart"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: "admin".into(),
            password: String::new(),
        },
    );
    client.set_session_cookie(Some("sess-1"));
    let restarted: ActionResponse = client.restart_gateway().await.expect("restart");
    assert_eq!(restarted.ok, Some(true));
    assert_eq!(restarted.pid, Some(4242));
    assert_eq!(restarted.name.as_deref(), Some("gateway-restart"));
    server.verify().await;
}

#[tokio::test]
async fn get_action_status_sends_the_default_lines_query_and_decodes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/actions/gateway-restart/status"))
        .and(query_param("lines", "200")) // mobile's always-sent default
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "exit_code": 0, "lines": ["spawning gateway restart"],
            "name": "gateway-restart", "pid": 4242, "running": false
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/actions/setup/status"))
        .and(query_param("lines", "50")) // override arm (E3.7 post-setup)
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "running": true
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let status: ActionStatusResponse = client
        .get_action_status("gateway-restart", None)
        .await
        .expect("status");
    assert_eq!(status.exit_code, Some(0));
    assert_eq!(status.running, Some(false));
    assert_eq!(
        status.lines.as_deref(),
        Some(["spawning gateway restart".to_owned()].as_slice())
    );
    let overridden: ActionStatusResponse = client
        .get_action_status("setup", Some(50))
        .await
        .expect("override");
    assert_eq!(overridden.running, Some(true));
    assert!(overridden.exit_code.is_none(), "tolerant decode");
    server.verify().await;
}

#[tokio::test]
async fn config_and_env_delete_401_are_typed_auth_expired_never_retried() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/config"))
        .and(header("authorization", "Bearer stale-tok"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "detail": "session token expired"
        })))
        .expect(1)
        .mount(&server)
        .await;
    // The bodied DELETE classifies too (non-2xx → typed, detail-less body).
    Mock::given(method("DELETE"))
        .and(path("/api/env"))
        .respond_with(ResponseTemplate::new(401).set_body_string("expired"))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "stale-tok".into(),
        },
    );
    let err = client.get_config(None).await.expect_err("401 must fail");
    assert!(matches!(err, RestError::AuthExpired { ref message }
        if message.contains("session token expired")));
    let err = client
        .delete_env_var(EnvVarDeleteRequest {
            key: "K".into(),
            profile: None,
        })
        .await
        .expect_err("401 must fail");
    assert!(matches!(err, RestError::AuthExpired { .. }));
    server.verify().await;
}
// ── E3.3: REST skills (`api/skills*`) + plugins dashboard surface ───────────

// (No `ActionResponse` import: already bound above by the E3.1 block —
// parallel cards share this file; duplicate module-level `use` would be E0252.
// The query-absence helper is E3.3-named for the same collision reason.)
use hermes_proto::rest::{
    AgentPluginInstallBody, PluginProvidersPutRequest, SaveSkillContentRequest,
    SkillHubInstallRequest, SkillHubUninstallRequest, ToggleSkillRequest,
};

/// E3.3-named variant of the query-param-absence matcher (the E3.1 block
/// owns `absent_query_param`; one name per file, parallel-worker rule).
fn absent_query_e33(name: &'static str) -> impl Fn(&Request) -> bool + Send + Sync + Copy {
    move |request: &Request| !request.url.query_pairs().any(|(k, _)| k == name)
}

#[tokio::test]
async fn skills_rest_surface_decodes_and_sends_the_traced_bodies() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/skills"))
        .and(header("authorization", "Bearer tok-1"))
        .and(absent_header("cookie"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"name": "nowcast", "description": "KNMI nowcast", "enabled": true,
             "source": "hub", "pinned": true, "linked_files": ["ref/a.md"]},
            {"name": "builtin-helper", "enabled": false}
        ])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/skills/content"))
        .and(query_param("name", "nowcast"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "nowcast", "content": "# KNMI nowcast\n…"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/skills/content"))
        .and(body_json(
            json!({"name": "nowcast", "content": "# KNMI nowcast\n\nnew"}),
        ))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/skills/toggle"))
        .and(body_json(
            json!({"name": "builtin-helper", "enabled": true}),
        ))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let skills = client.get_skills().await.expect("list");
    assert_eq!(skills.len(), 2);
    assert_eq!(skills[0].pinned, Some(true));
    assert_eq!(
        skills[0].linked_files.as_deref(),
        Some(["ref/a.md".to_owned()].as_slice())
    );
    assert_eq!(skills[1].source, None);

    let content = client.get_skill_content("nowcast").await.expect("content");
    assert_eq!(content.content, "# KNMI nowcast\n…");
    client
        .save_skill_content(SaveSkillContentRequest {
            name: "nowcast".into(),
            content: "# KNMI nowcast\n\nnew".into(),
        })
        .await
        .expect("save");
    client
        .toggle_skill(ToggleSkillRequest {
            name: "builtin-helper".into(),
            enabled: true,
        })
        .await
        .expect("toggle");
    server.verify().await;
}

#[tokio::test]
async fn skills_rest_surface_cookie_mode_replays_the_session_cookie() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/skills"))
        .and(header("cookie", "hermes_session_at=sess-1"))
        .and(absent_header("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"name": "s", "enabled": true}
        ])))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: "admin".into(),
            password: String::new(),
        },
    );
    client.set_session_cookie(Some("sess-1"));
    let skills = client.get_skills().await.expect("list");
    assert_eq!(skills.len(), 1);
    server.verify().await;
}

#[tokio::test]
async fn skills_hub_rest_surface_runs_every_endpoint_with_traced_query_shapes() {
    let server = MockServer::start().await;
    // Mobile's search passes ONLY `q` (source/limit default null — omitted).
    Mock::given(method("GET"))
        .and(path("/api/skills/hub/search"))
        .and(query_param("q", "weather"))
        .and(absent_query_e33("source"))
        .and(absent_query_e33("limit"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{"name": "weather", "identifier": "org/hub/weather",
                         "trust_level": "official"}],
            "source_counts": {"hub": 1},
            "installed": {"weather": {"scan_verdict": "pass"}}
        })))
        .expect(1)
        .mount(&server)
        .await;
    // Source/limit filters ride when set.
    Mock::given(method("GET"))
        .and(path("/api/skills/hub/search"))
        .and(query_param("q", "weather"))
        .and(query_param("source", "hub"))
        .and(query_param("limit", "5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": []})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/skills/hub/preview"))
        .and(query_param("identifier", "org/hub/weather"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "weather", "skill_md": "# Weather", "files": ["SKILL.md"]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/skills/hub/scan"))
        .and(query_param("identifier", "org/hub/weather"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "identifier": "org/hub/weather", "verdict": "pass", "findings": [],
            "severity_counts": {}
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/skills/hub/install"))
        .and(body_json(json!({"identifier": "org/hub/weather"})))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"ok": true, "name": "weather"})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/skills/hub/uninstall"))
        .and(body_json(json!({"name": "weather"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/skills/hub/sources"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "sources": [{"id": "hub", "searchable": true}], "index_available": true,
            "featured": [{"name": "kanban"}]
        })))
        .expect(1)
        .mount(&server)
        .await;
    // Mobile call site: default EMPTY body map.
    Mock::given(method("POST"))
        .and(path("/api/skills/hub/update"))
        .and(body_json(json!({})))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"ok": true, "message": "updated"})),
        )
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let search = client
        .search_skills_hub("weather", None, None)
        .await
        .expect("search");
    assert_eq!(
        search.results[0].identifier.as_deref(),
        Some("org/hub/weather")
    );
    assert_eq!(search.source_counts.as_ref().unwrap()["hub"], 1);
    assert_eq!(
        search.installed.as_ref().unwrap()["weather"]
            .scan_verdict
            .as_deref(),
        Some("pass")
    );
    let filtered = client
        .search_skills_hub("weather", Some("hub"), Some(5))
        .await
        .expect("filtered search");
    assert!(filtered.results.is_empty());

    let preview = client
        .preview_hub_skill("org/hub/weather")
        .await
        .expect("preview");
    assert_eq!(preview.skill_md, "# Weather");
    let scan = client
        .scan_hub_skill("org/hub/weather")
        .await
        .expect("scan");
    assert_eq!(scan.verdict.as_deref(), Some("pass"));
    let installed = client
        .install_hub_skill(SkillHubInstallRequest {
            identifier: "org/hub/weather".into(),
            profile: None,
        })
        .await
        .expect("install");
    assert_eq!(installed.ok, Some(true));
    let removed = client
        .uninstall_hub_skill(SkillHubUninstallRequest {
            name: "weather".into(),
            profile: None,
        })
        .await
        .expect("uninstall");
    assert_eq!(removed.ok, Some(true));
    let sources = client.get_skill_hub_sources().await.expect("sources");
    assert_eq!(sources.sources[0].id, "hub");
    assert!(sources.index_available.unwrap_or(false));
    let updated = client.update_skills_from_hub().await.expect("hub update");
    assert_eq!(updated.message.as_deref(), Some("updated"));
    server.verify().await;
}

#[tokio::test]
async fn skills_calls_401_is_typed_auth_expired_never_retried() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/skills"))
        .and(header("authorization", "Bearer stale-tok"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "detail": "session token expired"
        })))
        // expect(EXACTLY 1): a 401 is never retried in-client (T4 policy).
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "stale-tok".into(),
        },
    );
    let err = client.get_skills().await.expect_err("401 must fail");
    match err {
        RestError::AuthExpired { ref message } => {
            assert!(message.contains("session token expired"))
        }
        other => panic!("expected AuthExpired, got {other:?}"),
    }
    server.verify().await;
}

#[tokio::test]
async fn plugins_rest_list_catalog_install_and_rescan_decode() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/dashboard/plugins/hub"))
        .and(header("authorization", "Bearer tok-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "plugins": [{
                "name": "kanban", "description": "Kanban control", "version": "1.0",
                "source": "user", "runtime_status": "enabled",
                "has_dashboard_manifest": true,
                "dashboard_manifest": {"label": "Kanban", "has_api": true},
                "can_remove": true, "can_update_git": false,
                "auth_required": false, "user_hidden": false
            }],
            "orphan_dashboard_plugins": [{"name": "ghost", "label": "Ghost"}],
            "providers": {"memory_provider": "", "memory_options": [{"name": "builtin"}],
                          "context_engine": "compressor"}
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/dashboard/plugins/catalog"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "entries": [{"name": "achievements", "repo": "https://github.com/o/a",
                         "tier": "official", "installed": true}],
            "removed": [],
            "generated_at": "2026-10-15T09:00:00"
        })))
        .expect(1)
        .mount(&server)
        .await;
    // URL install shape: identifier + toggles, no catalog_name.
    Mock::given(method("POST"))
        .and(path("/api/dashboard/agent-plugins/install"))
        .and(body_json(json!({
            "identifier": "https://github.com/org/plugin", "force": true
        })))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/dashboard/plugins/rescan"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let hub = client.get_plugins().await.expect("plugins list");
    assert_eq!(hub.plugins[0].name, "kanban");
    assert_eq!(hub.plugins[0].runtime_status.as_deref(), Some("enabled"));
    assert_eq!(
        hub.orphan_dashboard_plugins[0].label.as_deref(),
        Some("Ghost")
    );
    let providers = hub.providers.expect("providers");
    // The builtin sentinel rides as an EMPTY STRING on the wire (read back).
    assert_eq!(providers.memory_provider.as_deref(), Some(""));

    let catalog = client.get_plugin_catalog().await.expect("catalog");
    assert_eq!(catalog.entries[0].name, "achievements");
    assert!(catalog.entries[0].installed);
    assert_eq!(catalog.removed.len(), 0);

    client
        .install_plugin(AgentPluginInstallBody {
            identifier: Some("https://github.com/org/plugin".into()),
            force: Some(true),
            ..Default::default()
        })
        .await
        .expect("install");
    client.rescan_plugins().await.expect("rescan");
    server.verify().await;
}

#[tokio::test]
async fn plugin_path_actions_carry_the_traced_bodies_and_paths() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/dashboard/agent-plugins/kanban/update"))
        .and(body_json(json!({"accept_capabilities": false})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": false, "consent_required": true,
            "delta_lines": ["tools: +kanban.board"]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/dashboard/agent-plugins/kanban/update"))
        .and(body_json(json!({"accept_capabilities": true})))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"ok": true, "unchanged": false})),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/dashboard/agent-plugins/kanban/enable"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/dashboard/agent-plugins/kanban/disable"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/dashboard/plugins/kanban/visibility"))
        .and(body_json(json!({"hidden": true})))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: "tok-1".into(),
        },
    );
    let first = client.update_plugin("kanban", false).await.expect("update");
    assert_eq!(first.consent_required, Some(true));
    let confirmed = client.update_plugin("kanban", true).await.expect("retry");
    assert_eq!(confirmed.ok, Some(true));
    client.enable_plugin("kanban").await.expect("enable");
    client.disable_plugin("kanban").await.expect("disable");
    client
        .set_plugin_visibility("kanban", true)
        .await
        .expect("visibility");
    server.verify().await;
}

#[tokio::test]
async fn plugin_providers_save_in_cookie_mode_replays_the_session_cookie() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/api/dashboard/plugin-providers"))
        .and(body_json(
            json!({"memory_provider": "", "context_engine": "compressor"}),
        ))
        .and(header("cookie", "hermes_session_at=sess-1"))
        .and(absent_header("authorization"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: "admin".into(),
            password: String::new(),
        },
    );
    client.set_session_cookie(Some("sess-1"));
    client
        .save_plugin_providers(PluginProvidersPutRequest {
            memory_provider: Some(String::new()),
            context_engine: Some("compressor".into()),
        })
        .await
        .expect("providers save");
    server.verify().await;
}

#[tokio::test]
async fn plugins_calls_401_in_cookie_mode_is_typed_auth_expired_never_retried() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/dashboard/plugins/hub"))
        .and(header("cookie", "hermes_session_at=expired"))
        .respond_with(ResponseTemplate::new(401).set_body_string("expired"))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Basic {
            username: "admin".into(),
            password: String::new(),
        },
    );
    client.set_session_cookie(Some("expired"));
    let err = client.get_plugins().await.expect_err("401 must fail");
    assert!(matches!(err, RestError::AuthExpired { .. }));
    server.verify().await;
}

#[tokio::test]
async fn probe_proxy_gated_status_401_still_reads_providers() {
    // Mobile 34a588d7: a reverse proxy answers /api/status with 401 but the
    // dashboard publishes its sign-in options — the gate is engaged, not stale.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(401).set_body_string("proxy login"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/auth/providers"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "providers": [
                {"name": "basic", "display_name": "Password", "supports_password": true}
            ]
        })))
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: String::new(),
        },
    );
    let result = client
        .probe()
        .await
        .expect("probe succeeds behind proxy gate");
    match result.gate {
        Gate::Gated { providers } => {
            assert_eq!(providers.len(), 1);
            assert_eq!(providers[0].name, "basic");
            assert!(providers[0].supports_password);
        }
        other => panic!("expected gated, got {other:?}"),
    }
    assert!(result.status.auth_required);
    assert!(!result.browser_supported);
}

#[tokio::test]
async fn probe_status_401_without_providers_stays_auth_expired() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/status"))
        .respond_with(ResponseTemplate::new(401).set_body_string("nope"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/auth/providers"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"providers": []})))
        .mount(&server)
        .await;

    let client = client_at(
        &server.uri(),
        AuthMode::Token {
            token: String::new(),
        },
    );
    let err = client.probe().await.expect_err("no providers, no gate");
    assert!(matches!(err, RestError::AuthExpired { .. }), "{err:?}");
}
