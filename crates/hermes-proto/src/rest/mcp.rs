//! REST MCP servers client (mobile #419 surface: `data/remote/HermesApiService.kt`
//! `GET api/mcp/servers`, models in `data/model/McpServer.kt`). The desktop
//! MCP screen only READS the configured list; add/test/delete/OAuth are
//! follow-up cards. The runtime rows come from the WS `mcp.servers.status`
//! method (see `params::McpServersStatusResult`), merged by name in the app.
//!
//! Secret-bearing fields (`url`, `command`, `args`, `env`, `headers`) are
//! deliberately NOT decoded: the screen never renders them and the typed
//! model should not hold secret values it does not need.

use serde::{Deserialize, Serialize};

use crate::rest::{RestClient, RestError};

/// `GET api/mcp/servers` response (mobile `McpServersResponse`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct McpServersResponse {
    #[serde(default)]
    pub servers: Vec<McpServerRow>,
}

/// One configured server, secrets omitted (mobile `McpServer`, card fields
/// only). `name` is tolerated as empty so the app can skip malformed rows.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct McpServerRow {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub transport: Option<String>,
    /// Mobile `enabled: Boolean` is required on the wire; a missing key reads
    /// as enabled so a sparse row is not shown as switched off.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub auth: Option<String>,
    /// `null`, a name list, or a `{include, exclude}` filter object.
    #[serde(default)]
    pub tools: Option<serde_json::Value>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub plugin: Option<String>,
}

fn default_enabled() -> bool {
    true
}

impl McpServerRow {
    /// Mobile `McpServer.toolCount`: list length, or the `include` list length
    /// for a filter object; `None` when the backend gave no usable count.
    pub fn tool_count(&self) -> Option<usize> {
        match self.tools.as_ref()? {
            serde_json::Value::Array(items) => Some(items.len()),
            serde_json::Value::Object(filter) => match filter.get("include") {
                Some(serde_json::Value::Array(items)) => Some(items.len()),
                _ => None,
            },
            _ => None,
        }
    }
}

impl RestClient {
    /// `GET api/mcp/servers` — the configured-server list (mobile
    /// `getMcpServers`).
    pub async fn get_mcp_servers(&self) -> Result<McpServersResponse, RestError> {
        self.get_json("api/mcp/servers").await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_card_fields_and_ignores_secrets() {
        let resp: McpServersResponse = serde_json::from_value(json!({
            "servers": [{
                "name": "docs", "transport": "http", "enabled": false,
                "url": "https://x.invalid/?token=SECRET", "env": {"K": "SECRET"},
                "status": "failed", "error": "boom", "auth": "oauth",
                "tools": {"include": ["a", "b"], "exclude": ["c"]},
                "source": "plugin", "plugin": "ledger"
            }]
        }))
        .unwrap();
        let row = &resp.servers[0];
        assert_eq!(row.name, "docs");
        assert!(!row.enabled);
        assert_eq!(row.tool_count(), Some(2));
        assert_eq!(row.plugin.as_deref(), Some("ledger"));
        let rendered = serde_json::to_string(row).unwrap();
        assert!(
            !rendered.contains("SECRET"),
            "secrets must not survive decode"
        );
    }

    #[test]
    fn sparse_row_defaults_enabled_and_unknown_tool_count() {
        let resp: McpServersResponse =
            serde_json::from_value(json!({"servers": [{"name": "x"}]})).unwrap();
        assert!(resp.servers[0].enabled);
        assert_eq!(resp.servers[0].tool_count(), None);
    }

    #[test]
    fn tool_count_reads_plain_list() {
        let row = McpServerRow {
            tools: Some(json!(["a", "b", "c"])),
            ..McpServerRow::default()
        };
        assert_eq!(row.tool_count(), Some(3));
    }
}
