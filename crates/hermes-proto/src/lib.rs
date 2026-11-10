//! REST + WS protocol layer for the Hermes gateway: JSON-RPC 2.0 framing,
//! typed RPC method descriptors for the MVP chat subset, and vendored
//! contract-fixture drift checks.
//!
//! Source of truth: the gateway contract snapshot in
//! `tests/fixtures/openrpc.json` (provenance in `tests/fixtures/SOURCE`),
//! refreshed by `scripts/sync-contract.sh`. Traced protocol facts live in
//! `docs/protocol-notes.md`.

/// Self-check constant asserted by the workspace smoke test.
pub const CRATE_NAME: &str = "hermes-proto";

pub mod contract;
pub mod hosted_rooms;
pub mod jsonrpc2;
pub mod methods;
pub mod params;
pub mod rest;
pub mod ws;

pub use contract::{ContractError, ContractIndex, ParamsSchema};
pub use jsonrpc2::{Incoming, Request, RpcError, RpcId};
pub use methods::{
    CLARIFY_LOCK, CLIENT_CAPABILITIES, CONFIG_GET, CONFIG_SET, CRON_MANAGE, ContractMethodMeta,
    GATEWAY_PING, HANDLED_SERVER_REQUESTS, INSIGHTS_GET, LEGACY_RESPOND_METHODS,
    MCP_SERVERS_STATUS, MODEL_OPTIONS, PLUGINS_MANAGE, PROCESS_KILL, PROCESS_LIST, PROCESS_STOP,
    PROMPT_SUBMIT, RpcMethod, SESSION_CREATE, SESSION_EVENTS_SINCE, SESSION_HISTORY,
    SESSION_INTERRUPT, SESSION_LIST, SESSION_REDIRECT, SESSION_RESUME, SESSION_STATUS,
    SESSION_STEER, SESSION_USAGE,
};
pub use params::DESKTOP_SESSION_SOURCE;
pub use params::{
    ClarifyLockParams, ClarifyLockResult, CronAction, CronIntOrString, CronJobRow,
    CronManageParams, CronManageResult, CronToggleValue, InsightsGetParams, InsightsGetResult,
    ModelOptionsParams, PluginsAction, PluginsManageParams, PluginsManageResult,
    SessionUsageParams, SessionUsagePayload, SessionUsageResult,
};
pub use rest::{
    ActiveProfileResponse, AgentPluginInstallBody, AuthMode, AuthProvider, AuxiliaryModelsResponse,
    AuxiliaryTaskAssignment, ChildTaskResult, CreateCronJobRequest, CronBlueprint,
    CronBlueprintField, CronBlueprintListResponse, CronJob, CronJobFireError, CronJobRepeat,
    DashboardPluginMeta, DispatchResult, EndpointError, Gate, InstantiateBlueprintRequest,
    KanbanAttachment, KanbanBoard, KanbanBoardResponse, KanbanBoardsResponse, KanbanColumn,
    KanbanComment, KanbanDetailEvent, KanbanRun, KanbanTask, KanbanTaskDetailResponse,
    KanbanTaskFull, LogFilters, LogResponse, MainModelAssignment, MoaConfigPreset,
    MoaConfigResponse, MoaModelSlot, ModelAssignmentRequest, ModelAssignmentResponse,
    ModelCapabilities, ModelInfoResponse, ModelOptionsResponse, ModelProvider, OAuthCancelResponse,
    OAuthPollResponse, OAuthProvider, OAuthProviderStatus, OAuthProvidersResponse,
    OAuthStartResponse, OAuthSubmitRequest, OAuthSubmitResponse, PluginCatalogEntry,
    PluginCatalogResponse, PluginInfo, PluginProvidersPutRequest, PluginUpdateRequest,
    PluginUpdateResult, ProbeResult, ProfileInfo, ProfilesResponse, ProviderOption, RestClient,
    RestClientBuilder, RestError, SaveSkillContentRequest, ServerEndpoint, SetActiveProfileRequest,
    Skill, SkillContentResponse, SkillHubInstallRequest, SkillHubPreviewResponse,
    SkillHubSearchResponse, SkillHubSourcesResponse, SkillHubUninstallRequest, SkillScanResponse,
    StatusInfo, TaskDiagnostic, TaskDiagnosticAction, TaskLinkCounts, TaskLinks, TaskProgress,
    TaskWarnings, ToggleSkillRequest, Toolset, ToolsetConfigResponse, ToolsetEnvUpdateRequest,
    ToolsetEnvUpdateResponse, ToolsetEnvVar, ToolsetPostSetupRequest, ToolsetPostSetupResponse,
    ToolsetProvider, ToolsetProviderSelectRequest, ToolsetProviderSelectResponse,
    ToolsetToggleRequest, UpdateCronJobRequest, UpdateProfileModelRequest, UpdateTaskBody,
    UpdateTaskResponse, WorkerLog, with_model_info_capabilities,
};
pub use ws::{
    ConnectionStatus, CredentialSource, KanbanEvent, KanbanEventsEnvelope, RpcCallError,
    StaticTokenSource, TicketSource, WsClient, WsConfig, WsIncoming, parse_kanban_events_frame,
};

#[cfg(test)]
mod tests {
    #[test]
    fn crate_is_wired() {
        assert_eq!(super::CRATE_NAME, env!("CARGO_PKG_NAME"));
    }

    #[test]
    fn typed_surface_is_exportable() {
        let methods = super::methods::typed_methods();
        assert!(methods.len() >= 10);
        assert_eq!(super::CLIENT_CAPABILITIES.name, "client.capabilities");
    }
}
