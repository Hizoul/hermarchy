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

/// E1.1 ops subset (six methods carried as typed descriptors).
const OPS_METHODS: &[&str] = &[
    "session.list",
    "session.history",
    "session.status",
    "process.list",
    "process.kill",
    "process.stop",
];

/// E2.1 scheduling subset (typed `cron.manage`; `cron.changed` rides the
/// notifications table).
const SCHEDULING_METHODS: &[&str] = &["cron.manage"];

/// E3.1 typed config methods, re-pinned with exact param tables (T3
/// descriptors; profile is wire-only — subtracted, see the config gate).
const CONFIG_METHODS: &[&str] = &["config.get", "config.set"];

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

#[test]
fn contract_still_exposes_the_ops_subset() {
    let idx = contract();
    for name in OPS_METHODS {
        assert!(
            idx.is_method(name),
            "contract dropped ops-subset method '{name}'"
        );
    }
}

#[test]
fn ops_param_tables_match_the_fixture_exactly() {
    // Strictest drift gate for the E1.1 methods: the declared
    // `(key, required)` table must EXACTLY equal the fixture's params
    // properties minus the wire-only `profile` key (injected by the WS layer
    // for allowlisted methods, never a struct field — T3 decision), with the
    // required flags taken from the schema's `required` array. The generic
    // `typed_param_metadata_matches_the_contract` checks the loose subset;
    // this pins addition/renaming of any ops param too.
    let idx = contract();
    for name in OPS_METHODS {
        let schema = idx
            .params_schema(name)
            .unwrap_or_else(|| panic!("{name}: no params schema"));
        let mut expected: Vec<(String, bool)> = schema
            .properties
            .iter()
            .filter(|key| key.as_str() != "profile")
            .map(|key| (key.clone(), schema.required.contains(key)))
            .collect();
        expected.sort();
        let mut declared: Vec<(String, bool)> = hermes_proto::methods::typed_methods()
            .into_iter()
            .find(|m| m.name() == *name)
            .unwrap_or_else(|| panic!("{}: not a typed method", name))
            .params_keys()
            .iter()
            .map(|(k, r)| (k.to_string(), *r))
            .collect();
        declared.sort();
        assert_eq!(
            declared, expected,
            "{name}: declared params table drifted from the fixture"
        );
    }
}

#[test]
fn scheduling_params_tables_match_the_fixture_exactly() {
    // E2.1 variant of the ops gate: the cron.manage key table must equal the
    // fixture's `CronManageParams` properties VERBATIM — including `profile`,
    // which here is a REAL contract member the desktop sends explicitly (the
    // WS layer must not inject it), so nothing is subtracted.
    let idx = contract();
    for name in SCHEDULING_METHODS {
        let schema = idx
            .params_schema(name)
            .unwrap_or_else(|| panic!("{name}: no params schema"));
        let mut fixture_keys: Vec<(String, bool)> = schema
            .properties
            .iter()
            .map(|key| (key.clone(), schema.required.contains(key)))
            .collect();
        fixture_keys.sort();
        let mut declared: Vec<(String, bool)> = hermes_proto::methods::typed_methods()
            .into_iter()
            .find(|m| m.name() == *name)
            .unwrap_or_else(|| panic!("{name}: not a typed method"))
            .params_keys()
            .iter()
            .map(|(k, r)| (k.to_string(), *r))
            .collect();
        declared.sort();
        assert_eq!(
            declared, fixture_keys,
            "{name}: declared params table drifted from the fixture"
        );
        assert!(
            !fixture_keys.iter().any(|(_, required)| *required),
            "{name}: the contract grew required params — CronManageParams assumed all-optional"
        );
    }
}

#[test]
fn cron_action_values_stay_listed_in_the_fixture() {
    // CronAction staleness: the typed enum must carry EXACTLY the fixture's
    // enum values (renames/removals upstream break the manage calls — the
    // mobile-style contract lock, inverted to compare the value list).
    let root: serde_json::Value =
        serde_json::from_str(FIXTURE).expect("fixture parses as raw JSON");
    let enum_values = root
        .pointer("/components/schemas/CronAction/enum")
        .and_then(|e| e.as_array())
        .unwrap_or_else(|| panic!("fixtures CronAction enum missing (renamed/moved upstream)"))
        .iter()
        .map(|v| {
            v.as_str()
                .expect("CronAction values are strings")
                .to_owned()
        })
        .collect::<Vec<_>>();
    let declared = hermes_proto::params::CronAction::WIRE_VALUES
        .iter()
        .map(|s| (*s).to_owned())
        .collect::<Vec<_>>();
    assert_eq!(declared, enum_values, "CronAction drifted from the fixture");
}

#[test]
fn cron_changed_is_a_contract_notification() {
    // `cron.changed` push: pinned name (fixture `x-notifications`, mobile
    // EventParser.kt:299-302 classifies it as a change event). The payload
    // stays intentionally untyped — ChangeSignalPayload is `{}` for every
    // watch.
    let idx = contract();
    assert!(
        idx.notifications().any(|n| n == "cron.changed"),
        "contract lost the cron.changed notification (x-notifications)"
    );
}

#[test]
fn scheduling_profile_scope_stays_explicit() {
    // cron.manage is ABSENT from mobile's profile allowlist
    // (data/ws/WsMethods.kt:181-228) → the WS layer must NOT inject the
    // active profile; the typed params carry `profile` for callers to send
    // explicitly (fixture-real member, unlike the wire-only session ones).
    // E1.1 precedent for the allowlist-pinning pattern.
    assert!(
        !hermes_proto::ws::PROFILE_SCOPED_METHODS.contains(&"cron.manage"),
        "cron.manage must NOT be profile-injected (absent from mobile's \
         allowlist; profile is sent explicitly when scoping)"
    );
}

#[test]
fn ops_profile_scope_matches_the_mobile_allowlist() {
    // Profile-scope drift, pinned per the E1.1 locked decisions:
    // * `session.list` + `session.status` ARE profile-scoped on mobile
    //   (WsMethods.kt:186, :197) — the WS layer injects the profile;
    // * `session.history` and the process.* methods are NOT (they carry
    //   session_id explicitly and are absent from the mobile allowlist).
    let scoped = hermes_proto::ws::PROFILE_SCOPED_METHODS;
    for name in ["session.list", "session.status"] {
        assert!(
            scoped.contains(&name),
            "{name} must stay profile-scoped (mobile WsMethods.kt allowlist)"
        );
    }
    let unscoped: &[&str] = &[
        "session.history",
        "process.list",
        "process.kill",
        "process.stop",
    ];
    for &name in unscoped {
        assert!(
            !scoped.contains(&name),
            "{name} must NOT be profile-scoped (absent from mobile's allowlist)"
        );
    }
}

// ── t_48ed3eb9: mcp.servers.status (mobile #419) ───────────────────────────

#[test]
fn mcp_servers_status_is_profile_injected_with_no_typed_profile_field() {
    // Mobile WsMethods.kt allowlist carries mcp.servers.status; the WS layer
    // injects the profile, so the typed (empty) params must not serialize one.
    assert!(
        hermes_proto::ws::PROFILE_SCOPED_METHODS.contains(&"mcp.servers.status"),
        "mcp.servers.status must stay profile-scoped (mobile WsMethods.kt allowlist)"
    );
    let raw = hermes_proto::methods::sample_params("mcp.servers.status")
        .expect("mcp.servers.status params sample");
    assert_eq!(raw, serde_json::json!({}), "no typed members on the wire");
}

#[test]
fn mcp_servers_status_result_decodes_the_fixture_row_shape() {
    use hermes_proto::params::McpServersStatusResult;
    let result: McpServersStatusResult = serde_json::from_value(serde_json::json!({
        "servers": [
            {"name": "docs", "transport": "http", "tools": 3, "connected": true,
             "disabled": false, "status": "connected", "source": "config"},
            {"name": "ledger", "transport": "stdio", "tools": 0, "connected": false,
             "disabled": false, "status": "failed", "source": "plugin",
             "plugin": "ledger", "needs_auth": true}
        ],
        "checked_at": 1794211200
    }))
    .expect("decode");
    assert_eq!(result.servers.len(), 2);
    assert!(
        !result.servers[0].needs_auth,
        "absent needs_auth reads false"
    );
    assert!(result.servers[1].needs_auth);
    assert_eq!(result.checked_at, Some(1794211200));
}

// ── E3.3: plugins.manage + skills/plugins pin-only set ──────────────────────

/// E3.3 plugins subset (typed `plugins.manage`).
const PLUGINS_METHODS: &[&str] = &["plugins.manage"];

/// E3.3 pin-only contract methods: contract-present, mobile consumes NONE
/// (grep-verified, protocol-notes §"Pin-only contract methods") — presence
/// tests only, never a typed surface until a card needs one.
const PIN_ONLY_METHODS: &[&str] = &[
    "skills.manage",
    "skills.reload",
    "tools.configure",
    "tools.list",
    "tools.show",
    "toolsets.list",
    "config.show",
    "reload.env",
];

#[test]
fn contract_still_exposes_the_plugins_manage_method() {
    let idx = contract();
    for name in PLUGINS_METHODS {
        assert!(
            idx.is_method(name),
            "contract dropped plugins-subset method '{name}'"
        );
    }
}

#[test]
fn contract_still_exposes_the_pin_only_methods() {
    // All EIGHT pin-only methods must stay in the contract; if one is
    // REMOVED upstream the surface needs re-evaluation before any typed
    // port exists (they carry no typed descriptors deliberately).
    let idx = contract();
    for name in PIN_ONLY_METHODS {
        assert!(
            idx.is_method(name),
            "contract dropped pin-only method '{name}' (E3.3 pin set needs re-evaluation)"
        );
    }
}

#[test]
fn plugins_manage_params_table_matches_the_fixture_exactly() {
    // The E1.1 rule for this method: the declared (key, required) table must
    // exactly equal the fixture's `PluginsManageParams` properties MINUS the
    // wire-only-injected `profile` key (plugins.manage IS allowlisted — the
    // WS layer injects it; typed structs carry no profile field, T3 rule).
    // The cron rule does NOT apply even though the fixture's `profile` is a
    // real schema member: on this method mobile's repository never authors
    // the profile itself (WsProfileParams.decorate does).
    let idx = contract();
    let schema = idx
        .params_schema("plugins.manage")
        .expect("plugins.manage has a params schema");
    assert!(
        schema.has_property("profile"),
        "the fixture lost the plugins.manage `profile` key — the WS-layer
         injection contract changed; re-evaluate the typed-param exclusion"
    );
    let mut expected: Vec<(String, bool)> = schema
        .properties
        .iter()
        .filter(|key| key.as_str() != "profile")
        .map(|key| (key.clone(), schema.required.contains(key)))
        .collect();
    expected.sort();
    let mut declared: Vec<(String, bool)> = hermes_proto::methods::typed_methods()
        .into_iter()
        .find(|m| m.name() == "plugins.manage")
        .expect("plugins.manage is a typed method")
        .params_keys()
        .iter()
        .map(|(k, r)| (k.to_string(), *r))
        .collect();
    declared.sort();
    assert_eq!(
        declared, expected,
        "plugins.manage: declared params table drifted from the fixture"
    );
    assert!(
        !expected.iter().any(|(_, required)| *required),
        "plugins.manage: the contract grew required params — \
         PluginsManageParams assumed all-optional"
    );
}

#[test]
fn plugins_action_typed_values_stay_in_the_fixture() {
    // PluginsAction carries exactly the actions mobile exercises over the WS
    // method (list + settings + remove, incl. PluginRemovalRepository) — a
    // STRICT SUBSET of the fixture enum (toggle/install/update/onboarding
    // are mobile-REST-only, deliberately untyped). Upstream REMOVAL of one
    // of the three typed values breaks mobile itself; a fixture ADD is safe
    // (subset, not equality — unlike CronAction).
    let root: serde_json::Value =
        serde_json::from_str(FIXTURE).expect("fixture parses as raw JSON");
    let enum_values: Vec<String> = root
        .pointer("/components/schemas/PluginsAction/enum")
        .and_then(|e| e.as_array())
        .unwrap_or_else(|| panic!("fixture PluginsAction enum missing (renamed/moved upstream)"))
        .iter()
        .map(|v| {
            v.as_str()
                .expect("PluginsAction values are strings")
                .to_owned()
        })
        .collect();
    for typed in hermes_proto::params::PluginsAction::WIRE_VALUES {
        assert!(
            enum_values
                .iter()
                .any(|fixture_value| fixture_value == typed),
            "PluginsAction '{typed}' is no longer fixture-legal (upstream removed/renamed it)"
        );
    }
    // And the untyped-by-decision values must still exist on the wire for
    // the REST-parity reasoning to hold (documented in protocol-notes).
    for fixture_only in ["toggle", "install", "update", "onboarding"] {
        assert!(
            enum_values
                .iter()
                .any(|fixture_value| fixture_value == fixture_only),
            "PluginsAction '{fixture_only}' vanished — the fixture enum's \
             mobile-REST-only action set changed; revisit the untyped decision"
        );
    }
}

#[test]
fn plugin_server_state_values_match_the_fixture_exactly() {
    // Contract lock with EXACT equality (superset of mobile's 7-value enum —
    // the two newer values are exactly why the desktop must not port
    // mobile's enum: rows decoding a newer state would fail wholesale).
    let root: serde_json::Value =
        serde_json::from_str(FIXTURE).expect("fixture parses as raw JSON");
    let enum_values = root
        .pointer("/components/schemas/PluginServerState/enum")
        .and_then(|e| e.as_array())
        .unwrap_or_else(|| panic!("fixture PluginServerState enum missing"))
        .iter()
        .map(|v| v.as_str().expect("PluginServerState values are strings"))
        .collect::<Vec<&str>>();
    assert_eq!(
        hermes_proto::params::PluginServerState::WIRE_VALUES,
        enum_values.as_slice(),
        "PluginServerState drifted from the fixture"
    );
}

#[test]
fn plugin_setting_field_type_values_match_the_fixture_exactly() {
    let root: serde_json::Value =
        serde_json::from_str(FIXTURE).expect("fixture parses as raw JSON");
    let enum_values = root
        .pointer("/components/schemas/PluginSettingFieldType/enum")
        .and_then(|e| e.as_array())
        .unwrap_or_else(|| panic!("fixture PluginSettingFieldType enum missing"))
        .iter()
        .map(|v| {
            v.as_str()
                .expect("PluginSettingFieldType values are strings")
        })
        .collect::<Vec<&str>>();
    assert_eq!(
        hermes_proto::params::PluginSettingFieldType::WIRE_VALUES,
        enum_values.as_slice(),
        "PluginSettingFieldType drifted from the fixture"
    );
}

#[test]
fn plugins_manage_is_profile_injected_with_no_typed_profile_field() {
    // plugins.manage IS in mobile's allowlist (WsMethods.kt:228) → the WS
    // layer injects; the typed params must NOT carry a profile field.
    assert!(
        hermes_proto::ws::PROFILE_SCOPED_METHODS.contains(&"plugins.manage"),
        "plugins.manage must stay profile-scoped (mobile WsMethods.kt allowlist)"
    );
    let raw = hermes_proto::methods::sample_params("plugins.manage")
        .expect("plugins.manage params sample");
    assert!(
        raw.get("profile").is_none(),
        "PluginsManageParams must not serialize a profile key (WS layer injects)"
    );
}

#[test]
fn no_skills_or_plugins_change_push_notifications_exist() {
    // NO change-push events exist for plugins (fixture `x-notifications`
    // traced; the screens refresh manually + re-list after each action). If
    // upstream ADDS one, the manual-refresh decision gets re-evaluated BEFORE
    // it is consumed — never silently. `skills.changed` is pinned separately
    // below (v0.22.7 added it; still unconsumed on mobile).
    let idx = contract();
    assert!(
        !idx.notifications().any(|n| n == "plugins.changed"),
        "the contract grew a 'plugins.changed' notification — protocol-notes recorded none; re-evaluate the manual-refresh re-list decision"
    );
}

#[test]
fn skills_changed_is_a_contract_notification_with_no_consumer() {
    // Contract v0.22.7 added `skills.changed` ("a skill root moved; refetch
    // commands.catalog"). Mobile origin/main never consumes it (grep:
    // app/src has no `skills.changed` literal), so the desktop keeps the
    // manual-refresh decision and must NOT wire a consumer here. Re-evaluate
    // before adding one (protocol-notes § Contract snapshot refresh).
    let idx = contract();
    assert!(
        idx.notifications().any(|n| n == "skills.changed"),
        "contract lost the skills.changed notification"
    );
}

// ── E3.1: config-surface pins ───────────────────────────────────────────────

#[test]
fn contract_still_exposes_the_config_surface() {
    // config.get/config.set stay TYPED (T3 descriptors, profile-scoped) and
    // are re-pinned here; config.show + reload.env are contract-PRESENT but
    // UNCONSUMED by mobile (no WsMethods constant, no caller) → PIN-ONLY per
    // the E3.1 card: presence gate only, deliberately NOT typed. Do not
    // convert them to descriptors without a consuming screen card.
    let idx = contract();
    for name in ["config.get", "config.set", "config.show", "reload.env"] {
        assert!(
            idx.is_method(name),
            "contract dropped config-surface method '{name}'"
        );
    }
}

#[test]
fn config_param_tables_match_the_fixture_exactly() {
    // E1.1-style exact gate for the two TYPED config methods (E3.1 drift
    // pin): the declared (key, required) table must EXACTLY equal the
    // fixture's params properties minus the wire-only `profile` — config.get
    // and config.set are both in mobile's PROFILE_SCOPED_METHODS
    // (WsMethods.kt:204-205), so the WS layer injects profile and the typed
    // params must never carry it as a field (T3 decision, re-pinned).
    //
    // ONE documented client-strict delta is allowed: the fixture marks
    // `config.set.value` OPTIONAL (default "") while the typed client
    // requires it — mobile `ConfigModel.kt:6-17` ALWAYS ENCODES
    // `key`/`value`, and `config_set_value_required_rust_side` pins the
    // over-strictness (a client that requires more can never send an
    // illegal frame). REQUIRED flags may never go the other way.
    let idx = contract();
    for name in CONFIG_METHODS {
        let schema = idx
            .params_schema(name)
            .unwrap_or_else(|| panic!("{name}: no params schema"));
        let mut expected: Vec<(String, bool)> = schema
            .properties
            .iter()
            .filter(|key| key.as_str() != "profile")
            .map(|key| (key.clone(), schema.required.contains(key)))
            .collect();
        expected.sort();
        // Apply the one allowed client-strict override, so a plain
        // comparison stays meaningful.
        if *name == "config.set" {
            let value = expected
                .iter_mut()
                .find(|(key, _)| key == "value")
                .unwrap_or_else(|| panic!("config.set: fixture lost the `value` param"));
            assert!(
                !value.1,
                "config.set: the fixture grew a REQUIRED `value` — drop config_set's \
                 client-strict override and the config_set_value_required_rust_side pin together"
            );
            value.1 = true;
        }
        let mut declared: Vec<(String, bool)> = hermes_proto::methods::typed_methods()
            .into_iter()
            .find(|m| m.name() == *name)
            .unwrap_or_else(|| panic!("{name}: not a typed method"))
            .params_keys()
            .iter()
            .map(|(k, r)| (k.to_string(), *r))
            .collect();
        declared.sort();
        assert_eq!(
            declared, expected,
            "{name}: declared params table drifted from the fixture"
        );
    }
}

#[test]
fn config_surface_has_no_change_notifications() {
    // Deliberate NEGATIVE pin (E3.1): the fixture's x-notifications carries
    // NO change-push event for any config/env/skills/plugins/toolsets
    // surface — every E3 REST family is manual-refresh with post-action
    // re-list, and desktop clients must not invent consumers for pushes
    // that do not exist. If upstream ADDS one of these this test trips:
    // re-evaluate the manual-refresh decision on the relevant screen cards
    // FIRST (mobile-conservative), then update this pin deliberately.
    let idx = contract();
    for name in [
        "config.changed",
        "env.changed",
        "plugins.changed",
        "toolsets.changed",
    ] {
        assert!(
            !idx.notifications().any(|n| n == name),
            "upstream added '{name}' — re-evaluate the E3 manual-refresh decision before consuming it"
        );
    }
}

// ── E3.2: model.options (typed) + the model/profile pin-only set ────────────

#[test]
fn contract_still_exposes_the_model_options_method() {
    // Typed descriptor (E3.2): mobile RpcMethod.kt:478-481 is
    // `RpcMethod<ModelOptionsParams, JsonElement>`; the desktop result type
    // reuses the REST `ModelOptionsResponse` struct (mobile's repository
    // decodes the JsonElement passthrough into that same REST class).
    let idx = contract();
    assert!(
        idx.is_method("model.options"),
        "contract dropped model-surface method 'model.options'"
    );
}

#[test]
fn model_options_params_table_matches_the_fixture_exactly() {
    // E1.1-style exact gate for the typed WS method: the declared (key,
    // required) table must EXACTLY equal the fixture's `ModelOptionsParams`
    // properties MINUS the wire-only-injected `profile` — model.options IS
    // profile-scoped on mobile (WsMethods.kt:187, "_@_profile_scoped"), so
    // the WS layer injects it and the typed params must never carry it as a
    // field (T3 rule). Mobile keeps every real member optional
    // (ConfigModel.kt:31-36 — `Boolean?`/`String?`, explicit false still
    // rides, unset omitted); the Rust `Option<T>` + skip-none encoding and
    // the params table pin hold that.
    assert!(
        hermes_proto::ws::PROFILE_SCOPED_METHODS.contains(&"model.options"),
        "model.options must stay profile-scoped (mobile WsMethods.kt:187 allowlist)"
    );
    let idx = contract();
    let schema = idx
        .params_schema("model.options")
        .unwrap_or_else(|| panic!("model.options: no params schema"));
    assert!(
        schema.has_property("profile"),
        "the fixture lost the model.options `profile` key — the WS-layer
         injection contract changed; re-evaluate the typed-param exclusion"
    );
    let mut expected: Vec<(String, bool)> = schema
        .properties
        .iter()
        .filter(|key| key.as_str() != "profile")
        .map(|key| (key.clone(), schema.required.contains(key)))
        .collect();
    expected.sort();
    assert!(
        !expected.iter().any(|(_, required)| *required),
        "model.options: the fixture grew required params — \
         ModelOptionsParams assumed all-optional (mobile members are nullable)"
    );
    let mut declared: Vec<(String, bool)> = hermes_proto::methods::typed_methods()
        .into_iter()
        .find(|m| m.name() == "model.options")
        .unwrap_or_else(|| panic!("model.options is not a typed method"))
        .params_keys()
        .iter()
        .map(|(k, r)| (k.to_string(), *r))
        .collect();
    declared.sort();
    assert_eq!(
        declared, expected,
        "model.options: declared params table drifted from the fixture"
    );
    // And the sample serialization must not author the wire-only key.
    let raw =
        hermes_proto::methods::sample_params("model.options").expect("model.options params sample");
    assert!(
        raw.get("profile").is_none(),
        "ModelOptionsParams must not serialize a profile key (WS layer injects)"
    );
}

#[test]
fn model_surface_pin_only_methods_stay_in_the_contract() {
    // E3.2 card-locked deltas: model.save_key + model.disconnect +
    // profiles.configure + profiles.list are contract-PRESENT but NO E3
    // screen consumes them → PIN-ONLY (typed only when a later card needs
    // one; protocol-notes §"E3.2 model/toolsets/providers typed surface"
    // records the decision). If one is REMOVED upstream the surface needs
    // re-evaluation before any typed port exists.
    let idx = contract();
    for name in [
        "model.save_key",
        "model.disconnect",
        "profiles.configure",
        "profiles.list",
    ] {
        assert!(
            idx.is_method(name),
            "contract dropped pin-only method '{name}' (E3.2 model-surface pin set needs re-evaluation)"
        );
    }
}

// ── E4.1: analytics + token usage (insights.get, session.usage) ─────────────

/// Raw fixture schema by component name (`components.schemas.<name>`).
fn fixture_schema(name: &str) -> serde_json::Value {
    let root: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture parses");
    root["components"]["schemas"][name].clone()
}

/// Sorted `(key, required)` table from a fixture params schema.
fn fixture_key_table(name: &str) -> Vec<(String, bool)> {
    let schema = fixture_schema(name);
    let required: Vec<String> = schema["required"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let mut table: Vec<(String, bool)> = schema["properties"]
        .as_object()
        .expect("fixture schema has properties")
        .keys()
        .map(|k| (k.clone(), required.contains(k)))
        .collect();
    table.sort();
    table
}

#[test]
fn contract_still_exposes_insights_and_session_usage() {
    let idx = contract();
    assert!(
        idx.is_method("insights.get"),
        "contract dropped insights.get"
    );
    assert!(
        idx.is_method("session.usage"),
        "contract dropped session.usage"
    );
    // session.usage is ALSO a push notification (mid-turn tick); the drift
    // test pins both faces of the same name.
    assert!(
        idx.notifications().any(|n| n == "session.usage"),
        "contract dropped the session.usage push notification"
    );
}

#[test]
fn insights_and_session_usage_typed_descriptors_exist() {
    let names: Vec<&str> = hermes_proto::methods::typed_methods()
        .into_iter()
        .map(|m| m.name())
        .collect();
    for name in ["insights.get", "session.usage"] {
        assert!(names.contains(&name), "{name} must be a typed descriptor");
    }
}

#[test]
fn insights_get_params_table_matches_the_fixture_exactly() {
    // Not profile-injected (no mobile consumer, not in PROFILE_SCOPED_METHODS),
    // so `profile` is a REAL typed member: the table equals the fixture's
    // properties with no subtraction.
    assert!(
        !hermes_proto::ws::PROFILE_SCOPED_METHODS.contains(&"insights.get"),
        "insights.get must not be WS-injected (mobile parity: not profile-scoped)"
    );
    let expected = fixture_key_table("InsightsGetParams");
    assert!(
        expected.iter().all(|(_, required)| !required),
        "InsightsGetParams grew required keys — re-evaluate the optional-only typed struct"
    );
    let mut declared: Vec<(String, bool)> = hermes_proto::methods::typed_methods()
        .into_iter()
        .find(|m| m.name() == "insights.get")
        .expect("insights.get is typed")
        .params_keys()
        .iter()
        .map(|(k, r)| (k.to_string(), *r))
        .collect();
    declared.sort();
    assert_eq!(declared, expected, "insights.get params table drifted");
}

#[test]
fn session_usage_params_table_matches_the_fixture_exactly() {
    assert!(
        !hermes_proto::ws::PROFILE_SCOPED_METHODS.contains(&"session.usage"),
        "session.usage must not be WS-injected (mobile parity: not profile-scoped)"
    );
    let expected = fixture_key_table("SessionUsageParams");
    assert_eq!(
        expected,
        vec![
            ("profile".to_owned(), false),
            ("session_id".to_owned(), true),
        ],
        "SessionUsageParams: fixture keys/requiredness changed"
    );
    let mut declared: Vec<(String, bool)> = hermes_proto::methods::typed_methods()
        .into_iter()
        .find(|m| m.name() == "session.usage")
        .expect("session.usage is typed")
        .params_keys()
        .iter()
        .map(|(k, r)| (k.to_string(), *r))
        .collect();
    declared.sort();
    assert_eq!(declared, expected, "session.usage params table drifted");
}

#[test]
fn insights_get_result_required_keys_are_non_optional() {
    // Fixture: days/sessions/messages are all required. The typed result must
    // refuse a payload missing any one of them (no fabricated zero).
    let schema = fixture_schema("InsightsGetResult");
    let mut required: Vec<String> = schema["required"]
        .as_array()
        .expect("InsightsGetResult.required")
        .iter()
        .map(|v| v.as_str().expect("key").to_owned())
        .collect();
    required.sort();
    assert_eq!(required, ["days", "messages", "sessions"]);
    let full = serde_json::json!({"days": 7, "sessions": 3, "messages": 42});
    let ok: hermes_proto::params::InsightsGetResult =
        serde_json::from_value(full.clone()).expect("full result decodes");
    assert_eq!((ok.days, ok.sessions, ok.messages), (7, 3, 42));
    for key in &required {
        let mut partial = full.clone();
        partial.as_object_mut().expect("object").remove(key);
        assert!(
            serde_json::from_value::<hermes_proto::params::InsightsGetResult>(partial).is_err(),
            "InsightsGetResult decoded without required '{key}'"
        );
    }
}

#[test]
fn session_usage_result_covers_every_fixture_property() {
    // Round-trip a fully populated example through the typed struct: every
    // fixture property must survive (no key silently dropped by the Rust side).
    let schema = fixture_schema("SessionUsageResult");
    let props = schema["properties"].as_object().expect("properties");
    let mut sample = serde_json::Map::new();
    for (key, spec) in props {
        // `$ref` members (e.g. PlanGauge) resolve to a minimal valid object
        // built from the component's required keys.
        if let Some(reference) = spec["anyOf"]
            .as_array()
            .and_then(|a| a.iter().find_map(|v| v["$ref"].as_str()))
            .or_else(|| spec["$ref"].as_str())
        {
            let component = reference.rsplit('/').next().expect("component name");
            let value = match component {
                "PlanGauge" => {
                    serde_json::json!({"id": "example", "label": "example", "used_bp": 1})
                }
                other => panic!("unhandled $ref in SessionUsageResult: {other}"),
            };
            sample.insert(key.clone(), value);
            continue;
        }
        let ty = spec["anyOf"]
            .as_array()
            .and_then(|a| a.iter().find(|v| v["type"] != "null"))
            .unwrap_or(spec);
        let value = match ty["type"].as_str().unwrap_or("") {
            "integer" => serde_json::json!(1),
            "number" => serde_json::json!(1.5),
            "boolean" => serde_json::json!(true),
            "array" => serde_json::json!(["example line"]),
            _ => serde_json::json!("example"),
        };
        sample.insert(key.clone(), value);
    }
    let typed: hermes_proto::params::SessionUsageResult =
        serde_json::from_value(serde_json::Value::Object(sample.clone())).expect("decodes");
    let back = serde_json::to_value(&typed).expect("serializes");
    let mut wire: Vec<&str> = back
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    wire.sort_unstable();
    let mut fixture: Vec<&str> = props.keys().map(String::as_str).collect();
    fixture.sort_unstable();
    assert_eq!(
        wire, fixture,
        "SessionUsageResult dropped or invented a fixture key"
    );
}

#[test]
fn session_usage_push_payload_usage_is_optional_and_mirrors_the_usage_shape() {
    // v0.22.7 relaxed the push payload: `usage` is no longer required (the
    // fixture carries no `required` array), so `{}` decodes with usage None.
    let payload = fixture_schema("SessionUsagePayload");
    let required: Vec<&str> = payload["required"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    assert!(
        required.is_empty(),
        "SessionUsagePayload grew required keys: {required:?} — update the typed Option<usage>"
    );
    let empty: hermes_proto::params::SessionUsagePayload =
        serde_json::from_value(serde_json::json!({})).expect("empty payload decodes");
    assert!(empty.usage.is_none());
    let ok: hermes_proto::params::SessionUsagePayload = serde_json::from_value(
        serde_json::json!({"usage": {"model": "example-model", "input": 10, "cost_usd": 0.5}}),
    )
    .expect("nested usage decodes");
    let usage = ok.usage.expect("usage present");
    assert_eq!(usage.input, Some(10));
    assert_eq!(usage.cost_usd, Some(0.5));
    assert_eq!(usage.output, None, "omitted key stays None, not zero");
    // The push `Usage` shape is the result shape minus the result-only
    // `credits_lines` and `credits_usage_window` members.
    let usage_keys: std::collections::BTreeSet<String> = fixture_schema("Usage")["properties"]
        .as_object()
        .expect("Usage properties")
        .keys()
        .cloned()
        .collect();
    let result_keys: std::collections::BTreeSet<String> =
        fixture_schema("SessionUsageResult")["properties"]
            .as_object()
            .expect("result properties")
            .keys()
            .filter(|k| !matches!(k.as_str(), "credits_lines" | "credits_usage_window"))
            .cloned()
            .collect();
    assert_eq!(
        usage_keys, result_keys,
        "Usage vs SessionUsageResult drifted"
    );
}
