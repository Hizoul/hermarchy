//! Golden-fixture contract drift tests: the typed descriptors (mobile
//! `RpcMethods` + params classes) must stay consistent with the vendored
//! gateway contract (`tests/fixtures/openrpc.json`, mobile `GatewayContractTest`).
//!
//! Fails on: method removed/renamed upstream, params key added/renamed
//! client-side that the backend rejects, schema-required key missing or marked
//! optional client-side (mobile #1118 class of regressions), and stale
//! allowlist entries.

use hermes_proto::contract::ContractIndex;
use hermes_proto::methods::{GATEWAY_PING, HANDLED_SERVER_REQUESTS, LEGACY_RESPOND_METHODS};

const FIXTURE: &str = include_str!("fixtures/openrpc.json");
const SOURCE: &str = include_str!("fixtures/SOURCE");

fn contract() -> ContractIndex {
    ContractIndex::parse(FIXTURE).expect("vendored openrpc.json parses as the gateway contract")
}

#[test]
fn fixture_provenance_is_complete() {
    for field in ["repo:", "ref:", "sha:", "date:", "path:"] {
        assert!(
            SOURCE.contains(field),
            "SOURCE is missing provenance field '{field}'"
        );
    }
    assert!(
        SOURCE.contains("gateway-contract.openrpc.json"),
        "SOURCE must point at the upstream contract path"
    );
}

#[test]
fn fixture_has_methods() {
    let idx = contract();
    assert!(
        idx.method_count() > 0,
        "fixture must contain methods (the sync script checks .methods | length > 0)"
    );
}

#[test]
fn every_typed_method_is_in_the_contract() {
    let idx = contract();
    let methods = hermes_proto::methods::typed_methods();
    assert!(
        !methods.is_empty(),
        "typed_methods() must not be empty (mobile RpcMethods.all parity)"
    );
    let mut names: Vec<&str> = Vec::new();
    for method in methods {
        names.push(method.name());
        assert!(
            idx.is_method(method.name()),
            "typed method '{}' missing from the contract (backend removed or renamed it?)",
            method.name()
        );
    }
    names.sort_unstable();
    let unique = names.clone();
    let mut deduped = unique;
    deduped.dedup();
    assert_eq!(deduped, names, "typed_methods() contains duplicate names");
}

#[test]
fn every_typed_method_has_a_params_schema() {
    let idx = contract();
    for method in hermes_proto::methods::typed_methods() {
        let schema = idx
            .params_schema(method.name())
            .unwrap_or_else(|| panic!("{}: contract has no params schema $ref", method.name()));
        assert!(
            schema.strict,
            "{}: params schema should forbid extra keys (gateway rejects unknown params); \
             if upstream relaxed this, revisit the drift rules",
            method.name()
        );
    }
}

#[test]
fn typed_param_metadata_matches_the_contract() {
    let idx = contract();
    for method in hermes_proto::methods::typed_methods() {
        let problems = idx.params_key_problems(method.name(), method.params_keys());
        assert!(
            problems.is_empty(),
            "{name}: descriptor drift against the contract:\n{problems:#?}",
            name = method.name()
        );
    }
}

#[test]
fn declared_keys_match_the_serialized_wire_keys() {
    // The (key, required) tables in params.rs must match what serde actually
    // emits: serializing an all-fields-populated sample must produce exactly
    // the declared key set, and required keys must never serialize as nulls.
    for method in hermes_proto::methods::typed_methods() {
        let sample = hermes_proto::methods::sample_params(method.name())
            .unwrap_or_else(|| panic!("{}: no params sample registered", method.name()));
        let value = serde_json::to_value(&sample).expect("params sample serializes");
        let obj = value.as_object().expect("params serialize to an object");
        let mut wire_keys: Vec<&str> = obj.keys().map(String::as_str).collect();
        wire_keys.sort_unstable();
        let mut declared: Vec<&str> = method.params_keys().iter().map(|(k, _)| *k).collect();
        declared.sort_unstable();
        assert_eq!(
            wire_keys,
            declared,
            "{name}: serialized keys differ from the declared key table",
            name = method.name()
        );
        for &(key, required) in method.params_keys() {
            if required {
                assert!(
                    obj.contains_key(key),
                    "{}: required param '{}' missing from the serialized sample",
                    method.name(),
                    key
                );
                assert!(
                    !matches!(obj.get(key), Some(serde_json::Value::Null)),
                    "{}: required param '{}' serialized as null",
                    method.name(),
                    key
                );
            }
        }
    }
}

#[test]
fn handled_server_requests_exist_in_the_contract() {
    let idx = contract();
    for method in HANDLED_SERVER_REQUESTS {
        assert!(
            idx.is_server_request(method),
            "handled server request '{method}' missing from the contract's x-server-requests"
        );
    }
}

#[test]
fn allowlisted_methods_are_not_contract_methods() {
    let idx = contract();
    // gateway.ping + the legacy *.respond fallbacks are handled by untyped
    // requests; if the backend ever adds them to the contract, switch them to
    // typed descriptors and drop them here (mobile GatewayContractAllowlist
    // staleness rule, inverted).
    for method in std::iter::once(GATEWAY_PING).chain(LEGACY_RESPOND_METHODS.iter().copied()) {
        assert!(
            !idx.is_method(method),
            "allowlisted method '{method}' is now in the contract; convert it to a typed descriptor"
        );
    }
}

#[test]
fn contract_still_exposes_the_chat_subset() {
    // Guard the MVP method set against upstream removal even if the typed
    // descriptors temporarily stop referencing one.
    let idx = contract();
    for name in [
        "session.create",
        "session.resume",
        "prompt.submit",
        "session.interrupt",
        "session.steer",
        "session.redirect",
        "session.events.since",
        "config.get",
        "config.set",
        "client.capabilities",
    ] {
        assert!(
            idx.is_method(name),
            "contract dropped chat-subset method '{name}'"
        );
    }
}
