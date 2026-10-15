//! Wiremock fixture tests for the E4.1 analytics REST surface
//! (`crates/hermes-proto/src/rest/analytics.rs`): the `days`/`profile` query
//! contract, token-mode bearer, and typed 401 without retry. Example values
//! only — no real tokens, costs, or model names from a live host.

use hermes_proto::rest::{AuthMode, RestClient, RestError, ServerEndpoint};
use serde_json::json;
use wiremock::{
    Mock, MockServer, Request, ResponseTemplate,
    matchers::{header, method, path, query_param},
};

fn client_at(uri: &str) -> RestClient {
    let endpoint = ServerEndpoint::parse(uri).expect("endpoint");
    RestClient::builder(endpoint)
        .auth_mode(AuthMode::Token {
            token: "e4-tok".to_owned(),
        })
        .build()
        .expect("client")
}

/// Closure matcher: the `profile` key must be ABSENT from the query.
fn no_profile_param() -> impl Fn(&Request) -> bool + Send + Sync + Copy {
    |request: &Request| request.url.query_pairs().all(|(k, _)| k != "profile")
}

#[tokio::test]
async fn analytics_usage_sends_days_and_pinned_profile_and_decodes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/analytics/usage"))
        .and(header("authorization", "Bearer e4-tok"))
        .and(query_param("days", "7"))
        .and(query_param("profile", "work"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "daily": [{"day": "2026-10-14", "input_tokens": 1200, "output_tokens": 300,
                       "sessions": 2, "api_calls": 4}],
            "by_model": [{"model": "example-model", "input_tokens": 1200,
                          "output_tokens": 300, "estimated_cost": 0.01,
                          "sessions": 2, "api_calls": 4}],
            "totals": {"total_input": 1200, "total_output": 300, "total_sessions": 2,
                       "total_api_calls": 4},
            "period_days": 7,
            "skills": {"summary": {"total_skill_loads": 3}, "top_skills": []},
            "tools": [{"tool": "example-tool", "count": 5, "percentage": 62.5}]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_at(&server.uri());
    let usage = client
        .get_analytics_usage(7, Some("work"))
        .await
        .expect("usage");
    assert_eq!(usage.period_days, 7);
    assert_eq!(usage.daily[0].input_tokens, 1200);
    assert_eq!(usage.by_model[0].model, "example-model");
    assert_eq!(usage.totals.total_api_calls, 4);
    assert_eq!(usage.skills.summary.total_skill_loads, 3);
    assert_eq!(usage.tools[0].tool, "example-tool");
}

#[tokio::test]
async fn analytics_models_omits_profile_when_unpinned() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/analytics/models"))
        .and(query_param("days", "30"))
        .and(no_profile_param())
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "models": [{"model": "example-model", "provider": "example-provider",
                        "input_tokens": 10, "output_tokens": 5, "sessions": 1,
                        "api_calls": 2, "tool_calls": 3, "last_used_at": null,
                        "avg_tokens_per_session": 15.0}],
            "totals": {"distinct_models": 1, "total_sessions": 1},
            "period_days": 30
        })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_at(&server.uri());
    let models = client.get_analytics_models(30, None).await.expect("models");
    assert_eq!(models.period_days, 30);
    assert_eq!(models.models[0].provider, "example-provider");
    assert_eq!(models.models[0].last_used_at, None);
    assert_eq!(models.models[0].avg_tokens_per_session, 15.0);
    assert_eq!(models.totals.distinct_models, 1);
}

#[tokio::test]
async fn analytics_401_surfaces_auth_expired_without_retry() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/analytics/usage"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({"detail": "expired"})))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_at(&server.uri());
    let err = client
        .get_analytics_usage(7, None)
        .await
        .expect_err("401 must fail");
    assert!(
        matches!(err, RestError::AuthExpired { .. }),
        "401 must be typed AuthExpired, got {err:?}"
    );
}
