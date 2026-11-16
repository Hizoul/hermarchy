//! Wiremock fixture tests for the E3.2 model/toolsets/providers REST surface
//! (`crates/hermes-proto/src/rest/model.rs`): per-endpoint token-mode decodes
//! (mobile-shaped payloads), a cookie-mode sweep over EVERY endpoint proving
//! the session cookie rides while `Authorization` never does (T4 gated
//! policy), and a 401 sweep proving every endpoint surfaces typed
//! `AuthExpired` without retry. Example tokens/provider ids only — no secrets
//! in fixtures (AGENTS.md security posture).

use hermes_proto::rest::{
    ActiveProfileResponse, AuthMode, AuxiliaryModelsResponse, MoaConfigResponse,
    ModelAssignmentRequest, ModelAssignmentResponse, ModelInfoResponse, ModelOptionsResponse,
    OAuthCancelResponse, OAuthProvidersResponse, OAuthStartResponse, OAuthSubmitRequest,
    OAuthSubmitResponse, ProfilesResponse, RestClient, RestError, ServerEndpoint, Toolset,
    ToolsetConfigResponse, ToolsetEnvUpdateRequest, ToolsetEnvUpdateResponse,
    ToolsetPostSetupRequest, ToolsetPostSetupResponse, ToolsetProviderSelectRequest,
    ToolsetProviderSelectResponse, ToolsetToggleRequest, UpdateProfileModelRequest,
};
use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, Request, ResponseTemplate,
    matchers::{any, body_json, header, method, path, query_param},
};

fn client_at(uri: &str, mode: AuthMode) -> RestClient {
    let endpoint = ServerEndpoint::parse(uri).expect("endpoint");
    RestClient::builder(endpoint)
        .auth_mode(mode)
        .build()
        .expect("client")
}

fn token() -> AuthMode {
    AuthMode::Token {
        token: "e2-tok".to_owned(),
    }
}

/// Closure matcher: the given query key must be ABSENT (wiremock has no
/// built-in missing-param matcher).
fn absent_query_param(name: &'static str) -> impl Fn(&Request) -> bool + Send + Sync + Copy {
    move |request: &Request| request.url.query_pairs().all(|(k, _)| k != name)
}

/// Closure matcher: the request carries NO body (the /start + /poll calls
/// must not send one).
fn empty_body() -> impl Fn(&Request) -> bool + Send + Sync + Copy {
    |request: &Request| request.body.is_empty()
}

#[tokio::test]
async fn model_info_sends_bearer_and_the_profile_pair_only_when_pinned() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/model/info"))
        .and(header("authorization", "Bearer e2-tok"))
        .and(query_param("profile", "work"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "model": "glm-x", "provider": "nous",
            "auto_context_length": 128000, "config_context_length": 0,
            "effective_context_length": 131072,
            "capabilities": {
                "fast": true, "reasoning": true, "supports_tools": true,
                "supports_vision": false, "context_window": 131072,
                "max_output_tokens": 8192, "model_family": "glm"
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_at(&server.uri(), token());
    let info: ModelInfoResponse = client.get_model_info(Some("work")).await.expect("info");
    assert_eq!(info.model.as_deref(), Some("glm-x"));
    assert_eq!(info.effective_context_length, Some(131072));
    let caps = info.capabilities.as_ref().expect("capabilities");
    assert_eq!(
        caps.reasoning_support(),
        Some(true),
        "supports_reasoning absent → legacy"
    );
    assert_eq!(caps.supports_vision, Some(false));
    assert_eq!(caps.context_window, Some(131072));
    server.verify().await;

    // Without a pinned scope the pair is OMITTED (Retrofit null-query parity).
    let no_profile = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/model/info"))
        .and(absent_query_param("profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"model": "m"})))
        .expect(1)
        .mount(&no_profile)
        .await;
    let client = client_at(&no_profile.uri(), token());
    let bare: ModelInfoResponse = client.get_model_info(None).await.expect("info");
    assert_eq!(bare.model.as_deref(), Some("m"));
    no_profile.verify().await;
}

#[tokio::test]
async fn model_options_sends_both_bool_defaults_and_decodes_providers() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/model/options"))
        .and(query_param("refresh", "false"))
        .and(query_param("include_unconfigured", "false"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "providers": [{
                "slug": "nous", "name": "Nous", "is_current": true,
                "total_models": 3, "models": ["glm-x", "glm-y"],
                "source": "catalog", "authenticated": true, "auth_type": "api_key",
                "capabilities": {"glm-x": {"fast": true, "reasoning": true}}
            }, {
                "slug": "custom", "name": "Custom", "is_user_defined": true,
                "warning": "no api key"
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_at(&server.uri(), token());
    let options: ModelOptionsResponse = client
        .get_model_options(false, false)
        .await
        .expect("options");
    let nous = &options.providers[0];
    assert_eq!(nous.slug, "nous");
    assert_eq!(nous.is_current, Some(true));
    assert_eq!(nous.models.as_ref().map(|m| m.len()), Some(2));
    let caps = &nous.capabilities.as_ref().expect("caps map")["glm-x"];
    assert_eq!(caps.reasoning_support(), Some(true));
    // Missing-provider decode fails (required member on both transports).
    assert!(serde_json::from_value::<ModelOptionsResponse>(json!({})).is_err());
    server.verify().await;
}

/// The configured default rides top-level on `model.options` (contract
/// `ModelOptionsResult.provider` / `.model`); absent keys decode as None.
#[test]
fn model_options_decodes_the_configured_default() {
    let with = serde_json::from_value::<ModelOptionsResponse>(json!({
        "providers": [], "provider": "nous", "model": "glm-x"
    }))
    .unwrap();
    assert_eq!(with.provider.as_deref(), Some("nous"));
    assert_eq!(with.model.as_deref(), Some("glm-x"));
    let without = serde_json::from_value::<ModelOptionsResponse>(json!({"providers": []})).unwrap();
    assert_eq!(without.model, None);
}

#[tokio::test]
async fn auxiliary_and_moa_round_trip() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/model/auxiliary"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tasks": [
                {"task": "vision", "provider": "nous", "model": "glm-v", "base_url": "https://x"},
                {"task": "web_search", "provider": "", "model": ""}
            ],
            "main": {"provider": "nous", "model": "glm-x"}
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/model/moa"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "default_preset": "fast", "active_preset": "fast",
            "presets": {"fast": {"reference_models": [
                {"provider": "nous", "model": "glm-x", "enabled": false}
            ], "aggregator": {"provider": "nous", "model": "glm-y"}}},
            "reference_models": [{"provider": "nous", "model": "glm-x"}],
            "aggregator": {"provider": "nous", "model": "glm-y"},
            "degraded_reference_policy": "silent", "max_tokens": 8192
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/model/moa"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(&server.uri(), token());
    let aux: AuxiliaryModelsResponse = client.get_auxiliary_models().await.expect("aux");
    assert_eq!(aux.tasks[0].task, "vision");
    assert_eq!(aux.main.model, "glm-x");

    let moa: MoaConfigResponse = client.get_moa_models().await.expect("moa");
    assert_eq!(moa.active_preset, "fast");
    assert_eq!(moa.max_tokens, 8192);
    assert_eq!(moa.degraded_reference_policy, "silent");

    // PUT round-trips the WHOLE config; the response is a MoaConfigResponse
    // (defaults re-applied on missing members — enabled: true here). The
    // captured PUT body must equal the decoded config MINUS every Kotlin
    // default (kotlinx `encodeDefaults = false` parity: `enabled` omitted,
    // null temperatures omitted, the "fast" preset's defaulted members
    // omitted).
    let saved: MoaConfigResponse = client.save_moa_models(&moa).await.expect("save");
    assert!(saved.enabled, "Kotlin enabled = true default on decode");
    server.verify().await;
    let received = server.received_requests().await.unwrap();
    assert_eq!(received.len(), 3);
    let put_body: Value = serde_json::from_slice(&received[2].body).expect("PUT moa body json");
    assert_eq!(
        put_body,
        json!({
            "default_preset": "fast", "active_preset": "fast",
            "presets": {"fast": {
                "reference_models": [
                    {"provider": "nous", "model": "glm-x", "enabled": false}
                ],
                "aggregator": {"provider": "nous", "model": "glm-y"}
            }},
            "reference_models": [{"provider": "nous", "model": "glm-x"}],
            "aggregator": {"provider": "nous", "model": "glm-y"},
            "degraded_reference_policy": "silent",
            "max_tokens": 8192
        }),
        "PUT body = GET payload minus every Kotlin default (incl. enabled=true)"
    );
}

#[tokio::test]
async fn set_model_assignment_bodies_and_confirm_flow() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/model/set"))
        .and(body_json(
            json!({"scope": "main", "provider": "nous", "model": "glm-x"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true, "scope": "main", "provider": "nous", "model": "glm-x"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/model/set"))
        .and(body_json(json!( {
            "confirm_expensive_model": true, "scope": "main",
            "provider": "nous", "model": "glm-x"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "confirm_required": true, "confirm_message": "this model is expensive",
            "ok": false
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/model/set"))
        .and(body_json(json!({
            "scope": "auxiliary", "task": "__reset__", "provider": "", "model": ""
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true, "scope": "auxiliary", "reset": true,
            "tasks": ["vision", "summarizer"]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(&server.uri(), token());
    let main: ModelAssignmentResponse = client
        .set_model_assignment(&ModelAssignmentRequest {
            scope: "main".into(),
            provider: "nous".into(),
            model: "glm-x".into(),
            ..Default::default()
        })
        .await
        .expect("main set");
    assert!(main.ok);
    assert_eq!(main.confirm_required, None);

    let confirm = client
        .set_model_assignment(&ModelAssignmentRequest {
            confirm_expensive_model: Some(true),
            scope: "main".into(),
            provider: "nous".into(),
            model: "glm-x".into(),
            ..Default::default()
        })
        .await
        .expect("confirm");
    assert_eq!(confirm.confirm_required, Some(true));
    assert_eq!(
        confirm.confirm_message.as_deref(),
        Some("this model is expensive")
    );

    let reset = client
        .set_model_assignment(&ModelAssignmentRequest {
            scope: "auxiliary".into(),
            task: Some("__reset__".into()),
            provider: String::new(),
            model: String::new(),
            ..Default::default()
        })
        .await
        .expect("reset all");
    assert_eq!(reset.reset, Some(true));
    assert_eq!(reset.tasks.as_ref().map(|t| t.len()), Some(2));
    server.verify().await;
}

#[tokio::test]
async fn profiles_subset_endpoints() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/profiles"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "profiles": [
                {"name": "work", "provider": "nous", "model": "glm-x"},
                {"name": "home", "path": "/home/p", "skill_count": 3}
            ],
            "bot_mode_protocol": true
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/profiles/active"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"active": "work"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/profiles/active"))
        .and(body_json(json!({"name": "work"})))
        .respond_with(ResponseTemplate::new(200).set_body_string(""))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/profiles/work/model"))
        .and(body_json(json!({"provider": "nous", "model": "glm-x"})))
        .respond_with(ResponseTemplate::new(200).set_body_string(""))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(&server.uri(), token());
    let profiles: ProfilesResponse = client.get_profiles().await.expect("profiles");
    assert_eq!(profiles.profiles.len(), 2);
    let active: ActiveProfileResponse = client.get_active_profile().await.expect("active");
    assert_eq!(active.active, "work");
    let row = profiles
        .profiles
        .iter()
        .find(|p| p.name == active.active)
        .expect("picker finds the active row by name");
    assert_eq!(row.provider.as_deref(), Some("nous"));
    client.set_active_profile("work").await.expect("switch");
    client
        .update_profile_model(
            "work",
            &UpdateProfileModelRequest {
                provider: "nous".into(),
                model: "glm-x".into(),
            },
        )
        .await
        .expect("profile model write");
    server.verify().await;
}

#[tokio::test]
async fn toolsets_endpoints_from_list_to_post_setup() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/tools/toolsets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"name": "web", "enabled": true, "available": true, "configured": true,
             "label": "Web", "tools": ["web.search"]},
            {"name": "kanban", "enabled": false}
        ])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/tools/toolsets/kanban"))
        .and(body_json(json!({"enabled": true})))
        .respond_with(ResponseTemplate::new(200).set_body_string(""))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/tools/toolsets/web/config"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "web", "has_category": true, "active_provider": "serper",
            "providers": [{
                "name": "serper", "badge": "Recommended", "post_setup": "serper",
                "env_vars": [{"key": "SERPER_API_KEY", "prompt": "API key",
                              "url": "https://serper.dev", "is_set": false}],
                "requires_nous_auth": false, "is_active": true, "status": "ok"
            }, {
                "name": "nous", "requires_nous_auth": true, "is_active": false
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/tools/toolsets/web/provider"))
        .and(body_json(json!({"provider": "nous"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true, "name": "web", "provider": "nous", "needs_nous_auth": true
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/tools/toolsets/web/env"))
        .and(body_json(json!({"env": {"SERPER_API_KEY": "sv"}})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true, "name": "web", "saved": ["SERPER_API_KEY"], "skipped": [],
            "is_set": {"SERPER_API_KEY": true}
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/tools/toolsets/web/post-setup"))
        .and(body_json(json!({"key": "serper"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true, "pid": 4242, "name": "tools-post-setup", "key": "serper"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(&server.uri(), token());
    let toolsets: Vec<Toolset> = client.get_toolsets().await.expect("toolsets");
    assert_eq!(toolsets.len(), 2);
    assert_eq!(toolsets[0].label.as_deref(), Some("Web"));
    assert!(toolsets[1].available.is_none());

    client
        .toggle_toolset(
            "kanban",
            &ToolsetToggleRequest {
                enabled: true,
                profile: None,
            },
        )
        .await
        .expect("toggle");

    let config: ToolsetConfigResponse = client.get_toolset_config("web").await.expect("config");
    assert_eq!(
        config.default_expanded_provider().as_deref(),
        Some("serper")
    );
    assert!(config.has_category);
    let nous = &config.providers[1];
    assert!(nous.requires_nous_auth);

    let select: ToolsetProviderSelectResponse = client
        .select_toolset_provider(
            "web",
            &ToolsetProviderSelectRequest {
                provider: "nous".into(),
                profile: None,
            },
        )
        .await
        .expect("provider select");
    assert!(select.needs_nous_auth, "the toast trigger on mobile");

    let env: ToolsetEnvUpdateResponse = client
        .save_toolset_env(
            "web",
            &ToolsetEnvUpdateRequest {
                env: [("SERPER_API_KEY".to_owned(), "sv".to_owned())].into(),
                profile: None,
            },
        )
        .await
        .expect("env save");
    assert_eq!(env.saved, vec!["SERPER_API_KEY".to_owned()]);
    assert_eq!(env.is_set.get("SERPER_API_KEY"), Some(&true));

    let spawn: ToolsetPostSetupResponse = client
        .run_toolset_post_setup(
            "web",
            &ToolsetPostSetupRequest {
                key: "serper".into(),
                profile: None,
            },
        )
        .await
        .expect("post-setup spawn");
    assert_eq!(spawn.name.as_deref(), Some("tools-post-setup"));
    assert_eq!(spawn.pid, Some(4242));
    server.verify().await;
}

#[tokio::test]
async fn oauth_endpoints_list_start_submit_poll_cancel_disconnect() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/providers/oauth"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "providers": [{
                "id": "nous", "name": "Nous Portal", "flow": "device_code",
                "cli_command": "hermes provider login nous", "docs_url": "https://docs",
                "disconnect_command": "hermes provider logout nous", "disconnectable": true,
                "status": {"logged_in": true, "source": "keyring",
                           "source_label": "Keyring", "token_preview": "nk-…",
                           "expires_at": 1781234567890i64, "last_refresh": "2026-10-15T09:00:00Z"}
            }, {
                "id": "anthropic", "name": "Anthropic", "flow": "pkce",
                "status": {"logged_in": false, "expires_at": null}
            }]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/providers/oauth/nous"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/providers/oauth/anthropic/start"))
        .and(empty_body())
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "session_id": "s-1", "flow": "pkce",
            "auth_url": "https://claude.ai/oauth/authorize?x=1", "expires_in": 900
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/providers/oauth/anthropic/submit"))
        .and(body_json(
            json!({"session_id": "s-1", "code": "the-code#xxx"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true, "status": "approved"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/providers/oauth/nous/poll/s-2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "session_id": "s-2", "status": "approved", "expires_at": 1781234567.89
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/providers/oauth/sessions/s-2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ok": true, "session_id": "s-2"
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = client_at(&server.uri(), token());
    let providers: OAuthProvidersResponse = client.get_oauth_providers().await.expect("providers");
    let nous = &providers.providers[0];
    assert_eq!(
        nous.status.expires_at.as_ref().map(|v| v.0.clone()),
        Some("1781234567890".to_owned()),
        "numeric epoch → string content form"
    );
    assert_eq!(
        nous.status.last_refresh.as_ref().map(|v| v.0.clone()),
        Some("2026-10-15T09:00:00Z".to_owned()),
        "ISO string passthrough"
    );
    assert!(nous.status.logged_in);
    assert!(!nous.flow_is_external());

    client
        .disconnect_oauth_provider("nous")
        .await
        .expect("disconnect");
    let start: OAuthStartResponse = client.start_oauth_login("anthropic").await.expect("start");
    assert_eq!(start.flow, "pkce");
    assert!(start.auth_url.is_some());
    assert_eq!(start.user_code, None);
    let submit: OAuthSubmitResponse = client
        .submit_oauth_code(
            "anthropic",
            &OAuthSubmitRequest {
                session_id: "s-1".into(),
                code: "the-code#xxx".into(),
            },
        )
        .await
        .expect("submit");
    assert!(submit.ok);
    let poll = client
        .poll_oauth_session("nous", "s-2")
        .await
        .expect("poll");
    assert_eq!(poll.status, "approved");
    assert_eq!(poll.expires_at, Some(1781234567.89));
    let cancel: OAuthCancelResponse = client.cancel_oauth_session("s-2").await.expect("cancel");
    assert!(cancel.ok);
    server.verify().await;
}

/// Cookie-mode sweep over EVERY E3.2 endpoint: the session cookie rides and
/// `Authorization` NEVER does (T4 gated policy — the dashboard 401s
/// cookie-auth requests that also carry one). Bodies/decodes are NOT the
/// subject (the catch-all answers one empty `{}`); call errors are ignored.
#[tokio::test]
async fn cookie_mode_sweep_sends_cookies_and_never_authorization() {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(23)
        .mount(&server)
        .await;

    let endpoint = ServerEndpoint::parse(&server.uri()).expect("endpoint");
    let client = RestClient::builder(endpoint)
        .auth_mode(AuthMode::Basic {
            username: "u".into(),
            password: "p".into(),
        })
        .build()
        .expect("client");
    client.set_session_cookie(Some("gate-session"));

    // Fire exactly one call per typed method (23 — model/info twice for the
    // profile-pair pin/no-pin pair); failures ignored — the request-level
    // assertions below are the point.
    let _ = client.get_model_info(Some("work")).await;
    let _ = client.get_model_info(None).await;
    let _ = client.get_model_options(false, false).await;
    let _ = client.get_auxiliary_models().await;
    let _ = client.get_moa_models().await;
    let _ = client.save_moa_models(&MoaConfigResponse::default()).await;
    let _ = client
        .set_model_assignment(&ModelAssignmentRequest {
            scope: "main".into(),
            provider: "nous".into(),
            model: "m".into(),
            ..Default::default()
        })
        .await;
    let _ = client.get_profiles().await;
    let _ = client.get_active_profile().await;
    let _ = client.set_active_profile("work").await;
    let _ = client
        .update_profile_model(
            "work",
            &UpdateProfileModelRequest {
                provider: "nous".into(),
                model: "m".into(),
            },
        )
        .await;
    let _ = client.get_toolsets().await;
    let _ = client
        .toggle_toolset(
            "web",
            &ToolsetToggleRequest {
                enabled: true,
                profile: None,
            },
        )
        .await;
    let _ = client.get_toolset_config("web").await;
    let _ = client
        .select_toolset_provider(
            "web",
            &ToolsetProviderSelectRequest {
                provider: "nous".into(),
                profile: None,
            },
        )
        .await;
    let _ = client
        .save_toolset_env(
            "web",
            &ToolsetEnvUpdateRequest {
                env: [("K".to_owned(), "v".to_owned())].into(),
                profile: None,
            },
        )
        .await;
    let _ = client
        .run_toolset_post_setup(
            "web",
            &ToolsetPostSetupRequest {
                key: "serper".into(),
                profile: None,
            },
        )
        .await;
    let _ = client.get_oauth_providers().await;
    let _ = client.disconnect_oauth_provider("nous").await;
    let _ = client.start_oauth_login("nous").await;
    let _ = client
        .submit_oauth_code(
            "nous",
            &OAuthSubmitRequest {
                session_id: "s".into(),
                code: "c".into(),
            },
        )
        .await;
    let _ = client.poll_oauth_session("nous", "s-1").await;
    let _ = client.cancel_oauth_session("s-1").await;

    server.verify().await;
    let received = server.received_requests().await.expect("recorded requests");
    assert_eq!(received.len(), 23, "one HTTP call per invocation above");
    for request in &received {
        assert!(
            request.headers.get("cookie").is_some(),
            "cookie mode: every call replays the session cookie"
        );
        assert!(
            request.headers.get("authorization").is_none(),
            "cookie mode: NEVER an Authorization header (dashboard 401s the pair)"
        );
    }
}

/// 401 sweep: EVERY E3.2 endpoint surfaces typed `AuthExpired` and never
/// retries (T4 policy). The Bearer stamp is proven by the mock's header rule.
#[tokio::test]
async fn every_endpoint_maps_401_to_typed_auth_expired_without_retry() {
    let server = MockServer::start().await;
    Mock::given(header("authorization", "Bearer e2-tok"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "detail": "session token expired"
        })))
        .expect(22)
        .mount(&server)
        .await;
    // Cookie-mode requests would bypass the header rule → also an error (404
    // fallback would NOT be AuthExpired) — with token() everywhere both arms
    // stay Bearer-only.

    let client = client_at(&server.uri(), token());
    let mut auth_expired = 0;
    macro_rules! expect_401 {
        ($call:expr) => {
            match $call.await {
                Err(RestError::AuthExpired { message }) => {
                    assert!(message.contains("session token expired"));
                    auth_expired += 1;
                }
                other => panic!("expected AuthExpired, got {other:?}"),
            }
        };
    }
    expect_401!(client.get_model_info(Some("work")));
    expect_401!(client.get_model_options(false, false));
    expect_401!(client.get_auxiliary_models());
    expect_401!(client.get_moa_models());
    expect_401!(client.save_moa_models(&MoaConfigResponse::default()));
    expect_401!(client.set_model_assignment(&ModelAssignmentRequest {
        scope: "main".into(),
        provider: "nous".into(),
        model: "m".into(),
        ..Default::default()
    }));
    expect_401!(client.get_profiles());
    expect_401!(client.get_active_profile());
    expect_401!(client.set_active_profile("work"));
    expect_401!(client.update_profile_model(
        "work",
        &UpdateProfileModelRequest {
            provider: "nous".into(),
            model: "m".into(),
        }
    ));
    expect_401!(client.get_toolsets());
    expect_401!(client.toggle_toolset(
        "web",
        &ToolsetToggleRequest {
            enabled: true,
            profile: None
        }
    ));
    expect_401!(client.get_toolset_config("web"));
    expect_401!(client.select_toolset_provider(
        "web",
        &ToolsetProviderSelectRequest {
            provider: "nous".into(),
            profile: None,
        }
    ));
    expect_401!(client.save_toolset_env(
        "web",
        &ToolsetEnvUpdateRequest {
            env: [("K".to_owned(), "v".to_owned())].into(),
            profile: None,
        }
    ));
    expect_401!(client.run_toolset_post_setup(
        "web",
        &ToolsetPostSetupRequest {
            key: "serper".into(),
            profile: None,
        }
    ));
    expect_401!(client.get_oauth_providers());
    expect_401!(client.disconnect_oauth_provider("nous"));
    expect_401!(client.start_oauth_login("nous"));
    expect_401!(client.submit_oauth_code(
        "nous",
        &OAuthSubmitRequest {
            session_id: "s".into(),
            code: "c".into(),
        }
    ));
    expect_401!(client.poll_oauth_session("nous", "s-1"));
    expect_401!(client.cancel_oauth_session("s-1"));

    assert_eq!(
        auth_expired, 22,
        "every typed E3.2 call surfaces the typed 401"
    );
    server.verify().await;
}
