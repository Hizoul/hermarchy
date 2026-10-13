//! Vendored gateway contract (OpenRPC) access, mirroring mobile's
//! test-only `GatewayContract.kt`. Parse-only helpers that never touch the
//! network: the fixture JSON lives under `tests/fixtures/openrpc.json`
//! (refreshed by `scripts/sync-contract.sh`; provenance in `SOURCE`).
//!
//! Contract shape (traced):
//! * `methods: [{name, params: [{schema: {$ref}}], result: ...}]` — params is
//!   a single-element array whose schema is a `$ref` into
//!   `components/schemas`.
//! * `x-server-requests: [{name, ...}]` — server→client request methods
//!   answered with same-id response frames.
//! * `x-notifications: [{name, ...}]` — push-event types delivered as
//!   `method: "event"` notifications.
//! * Param schemas may set `additionalProperties: false` — the backend
//!   rejects unknown param keys (mobile #1118: an extra `since_seq` broke
//!   replay with error 4000).

/// A params schema reduced to what the drift checks need.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParamsSchema {
    /// Property names declared on the schema.
    pub properties: Vec<String>,
    /// Keys the backend demands (`schema.required`).
    pub required: Vec<String>,
    /// `additionalProperties == false` → unknown keys are rejected.
    pub strict: bool,
}

impl ParamsSchema {
    pub fn has_property(&self, key: &str) -> bool {
        self.properties.iter().any(|p| p == key)
    }
}

/// Parsed fixture index.
#[derive(Debug, Clone, Default)]
pub struct ContractIndex {
    methods: Vec<String>,
    params_schemas: Vec<ParamsSchema>, // parallel to `methods`
    method_index: std::collections::HashMap<String, usize>,
    server_requests: Vec<String>,
    notifications: Vec<String>,
}

#[derive(Debug)]
pub enum ContractError {
    Json(serde_json::Error),
    /// Structural problem (missing member, wrong shape, unresolvable $ref).
    Shape(String),
}

impl core::fmt::Display for ContractError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ContractError::Json(e) => write!(f, "invalid contract JSON: {e}"),
            ContractError::Shape(msg) => write!(f, "unexpected contract shape: {msg}"),
        }
    }
}

impl std::error::Error for ContractError {}

impl From<serde_json::Error> for ContractError {
    fn from(e: serde_json::Error) -> Self {
        ContractError::Json(e)
    }
}

impl ContractIndex {
    pub fn parse(json: &str) -> Result<Self, ContractError> {
        let root: serde_json::Value = serde_json::from_str(json)?;
        Self::from_value(root)
    }

    pub fn from_value(root: serde_json::Value) -> Result<Self, ContractError> {
        let err = |msg: &str| ContractError::Shape(msg.to_owned());

        let schemas = root
            .pointer("/components/schemas")
            .and_then(|v| v.as_object())
            .ok_or_else(|| err("components/schemas missing"))?;

        let methods_arr = root
            .get("methods")
            .and_then(|v| v.as_array())
            .ok_or_else(|| err("methods missing"))?;
        if methods_arr.is_empty() {
            return Err(err("methods empty"));
        }

        let mut methods = Vec::with_capacity(methods_arr.len());
        let mut params_schemas = Vec::with_capacity(methods_arr.len());
        let mut method_index = std::collections::HashMap::with_capacity(methods_arr.len());

        for method in methods_arr {
            let name = method
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or_else(|| err("method without name"))?
                .to_owned();
            // `params` is a list; the gateway contract uses a single params
            // entry whose schema is a $ref into components/schemas.
            let entry_params = method
                .get("params")
                .and_then(|v| v.as_array())
                .ok_or_else(|| err(&format!("{name}: params missing")))?;
            let single = entry_params.first().ok_or_else(|| {
                err(&format!(
                    "{name}: params is empty (gateway methods take one params object)"
                ))
            })?;
            let schema = single
                .get("schema")
                .ok_or_else(|| err(&format!("{name}: params schema missing")))?;

            let resolved: ParamsSchema = if let Some(pointer) =
                schema.get("$ref").and_then(|r| r.as_str())
            {
                let target = pointer
                    .strip_prefix("#/components/schemas/")
                    .ok_or_else(|| {
                        err(&format!(
                            "{name}: params $ref not in components/schemas: {pointer}"
                        ))
                    })?;
                let body = schemas
                    .get(target)
                    .and_then(|v| v.as_object())
                    .ok_or_else(|| err(&format!("{name}: unresolvable params $ref {target}")))?;
                object_to_schema(body)
            } else {
                let body = schema.as_object().ok_or_else(|| {
                    err(&format!("{name}: inline params schema must be an object"))
                })?;
                object_to_schema(body)
            };

            method_index.insert(name.clone(), params_schemas.len());
            methods.push(name);
            params_schemas.push(resolved);
        }

        let names_of = |key: &str| -> Vec<String> {
            root.get(key)
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m.get("name").and_then(|n| n.as_str()))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };

        Ok(Self {
            methods,
            params_schemas,
            method_index,
            server_requests: names_of("x-server-requests"),
            notifications: names_of("x-notifications"),
        })
    }

    pub fn method_names(&self) -> impl Iterator<Item = &str> {
        self.methods.iter().map(String::as_str)
    }

    pub fn is_method(&self, name: &str) -> bool {
        self.method_index.contains_key(name)
    }

    pub fn method_count(&self) -> usize {
        self.methods.len()
    }

    pub fn params_schema(&self, method: &str) -> Option<&ParamsSchema> {
        self.method_index
            .get(method)
            .map(|&i| &self.params_schemas[i])
    }

    pub fn server_requests(&self) -> impl Iterator<Item = &str> {
        self.server_requests.iter().map(String::as_str)
    }

    pub fn is_server_request(&self, name: &str) -> bool {
        self.server_requests.iter().any(|s| s == name)
    }

    pub fn notifications(&self) -> impl Iterator<Item = &str> {
        self.notifications.iter().map(String::as_str)
    }

    /// Mobile `GatewayContract.paramKeyProblems`: keys-only — unknown keys
    /// when the schema forbids extras, plus required keys that are absent.
    /// Unlike [`Self::params_key_problems`] this does NOT judge requiredness
    /// flags (mobile checks key presence only here).
    pub fn param_key_problems(&self, method: &str, keys: &[&str]) -> Vec<String> {
        let mut problems = Vec::new();
        if !self.is_method(method) {
            problems.push(format!("{method} is not a contract method"));
            return problems;
        }
        let schema = self.params_schema(method).expect("is_method checked");
        if schema.strict {
            for key in keys {
                if !schema.has_property(key) {
                    problems.push(format!(
                        "{method}: unknown param '{key}' (backend forbids extra keys; allowed: {:?})",
                        sorted(&schema.properties)
                    ));
                }
            }
        }
        for required_key in &schema.required {
            if !keys.contains(&required_key.as_str()) {
                problems.push(format!("{method}: missing required param '{required_key}'"));
            }
        }
        problems
    }

    /// Mobile `GatewayContract.paramsDescriptorProblems` (keys + requiredness):
    /// * a declared key that is not a schema property fails (backend forbids
    ///   unknown keys on strict schemas);
    /// * a schema-required key missing from the declared set fails;
    /// * a schema-required key declared as optional (required == false) fails.
    pub fn params_key_problems(&self, method: &str, keys: &[(&str, bool)]) -> Vec<String> {
        let mut problems = Vec::new();
        if !self.is_method(method) {
            problems.push(format!("{method} is not a contract method"));
            return problems;
        }
        let schema = self.params_schema(method).expect("is_method checked");
        for (key, _) in keys {
            if !schema.has_property(key) {
                problems.push(format!(
                    "{method}: unknown param '{key}' (backend forbids extra keys; allowed: {:?})",
                    sorted(&schema.properties)
                ));
            }
        }
        for required_key in &schema.required {
            let declared = keys.iter().find(|(k, _)| k == required_key);
            match declared {
                None => problems.push(format!("{method}: missing required param '{required_key}'")),
                Some((_, false)) => problems.push(format!(
                    "{method}: required param '{required_key}' must not be optional"
                )),
                Some((_, true)) => {}
            }
        }
        problems
    }
}

fn sorted(v: &[String]) -> Vec<&str> {
    let mut v: Vec<&str> = v.iter().map(String::as_str).collect();
    v.sort_unstable();
    v
}

fn object_to_schema(body: &serde_json::Map<String, serde_json::Value>) -> ParamsSchema {
    let properties = body
        .get("properties")
        .and_then(|v| v.as_object())
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    let required = body
        .get("required")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|k| k.as_str())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let strict = body
        .get("additionalProperties")
        .and_then(|v| v.as_bool())
        .map(|forbid| !forbid)
        .unwrap_or(false);
    ParamsSchema {
        properties,
        required,
        strict,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_contract() -> serde_json::Value {
        json!({
            "openrpc": "1.2.6",
            "info": {"title": "test"},
            "methods": [
                {
                    "name": "session.interrupt",
                    "params": [{"name": "params", "schema": {"$ref": "#/components/schemas/SessionInterruptParams"}}],
                    "result": {"name": "result", "schema": {}}
                },
                {
                    "name": "session.steer",
                    "params": [{"name": "params", "schema": {"$ref": "#/components/schemas/SessionCorrectionParams"}}],
                    "result": {"name": "result", "schema": {}}
                }
            ],
            "x-server-requests": [{"name": "clarify"}],
            "x-notifications": [{"name": "message.token"}],
            "components": {"schemas": {
                "SessionInterruptParams": {
                    "type": "object",
                    "properties": {"session_id": {"type": "string"}},
                    "required": ["session_id"],
                    "additionalProperties": false
                },
                "SessionCorrectionParams": {
                    "type": "object",
                    "properties": {"session_id": {"type": "string"}, "text": {"type": "string"}},
                    "required": ["session_id", "text"],
                    "additionalProperties": false
                }
            }}
        })
    }

    #[test]
    fn parses_methods_and_schemas() {
        let idx = ContractIndex::from_value(sample_contract()).unwrap();
        assert_eq!(idx.method_count(), 2);
        assert!(idx.is_method("session.interrupt"));
        assert!(!idx.is_method("session.delete"));
        assert!(idx.is_server_request("clarify"));
        assert!(!idx.is_server_request("sudo"));
        assert_eq!(idx.notifications().collect::<Vec<_>>(), ["message.token"]);
        let schema = idx.params_schema("session.interrupt").expect("schema");
        assert!(schema.strict);
        assert!(schema.has_property("session_id"));
        assert_eq!(schema.required, ["session_id"]);
    }

    #[test]
    fn key_problems_match_mobile_semantics() {
        let idx = ContractIndex::from_value(sample_contract()).unwrap();
        // Extra key on a strict schema.
        let problems = idx.param_key_problems("session.interrupt", &["session_id", "since_seq"]);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("unknown param 'since_seq'"));
        // Clean set passes.
        assert!(
            idx.param_key_problems("session.interrupt", &["session_id"])
                .is_empty()
        );
        // Missing required key.
        let problems = idx.params_key_problems("session.steer", &[("session_id", true)]);
        assert_eq!(problems, ["session.steer: missing required param 'text'"]);
        // Unknown method.
        assert!(
            idx.param_key_problems("session.nope", &[])
                .iter()
                .any(|p| p.contains("not a contract method"))
        );
    }

    #[test]
    fn required_must_not_be_optional() {
        let idx = ContractIndex::from_value(sample_contract()).unwrap();
        let problems =
            idx.params_key_problems("session.steer", &[("session_id", false), ("text", true)]);
        assert_eq!(
            problems,
            ["session.steer: required param 'session_id' must not be optional"]
        );
    }

    #[test]
    fn empty_methods_rejected() {
        let mut broken = sample_contract();
        broken["methods"] = json!([]);
        match ContractIndex::from_value(broken) {
            Err(ContractError::Shape(msg)) => assert!(msg.contains("methods empty")),
            other => panic!("expected shape error, got {:?}", other.map(|_| ())),
        }
    }
}
