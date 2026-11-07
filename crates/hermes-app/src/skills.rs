//! The skills section engine (E3.9) — one tokio task, one inbox channel,
//! PURE REST (card lock: no change-push events exist for skills; every
//! completed action re-lists).
//!
//! Port of the mobile Skills screen's engine side (`SkillsViewModel.kt` +
//! `SkillListFilter.kt` + `SkillScanPresentation.kt` + the source cue
//! mapping in `components/Source{Chip,Badge}.kt`). The trace, deltas and
//! wire facts live in docs/protocol-notes.md §"Skills section (E3.9)".
//!
//! Follows the `config.rs` split (E3.4 precedent): ALL logic lives here,
//! Qt-free. The QObject in `crate::skills_bridge` only binds snapshots to
//! Qt properties and forwards GUI-side commands.

use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use hermes_proto::rest::{
    AuthMode, HubSkill, LockSkillRequest, RestClient, RestError, SaveSkillContentRequest,
    ServerEndpoint, Skill, SkillHubInstallRequest, SkillHubInstalledEntry, SkillHubSource,
    SkillHubUninstallRequest, SkillScanResponse, ToggleSkillRequest,
};
use hermes_store::{ProfileAuthMode, ProfileStore};
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;

use crate::connect::AUTH_STALE_MESSAGE;

/// The category chip that means "no category filter" (mobile `CATEGORY_ALL`).
pub const CATEGORY_ALL: &str = "All";

// ── Pure core — no Qt, no tokio, unit-tested here ────────────────────────────

/// Status chip (mobile `SkillFilter`): all / enabled / disabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Enabled,
    Disabled,
}

impl StatusFilter {
    /// Stable id surfaced to QML.
    pub fn id(self) -> &'static str {
        match self {
            StatusFilter::All => "all",
            StatusFilter::Enabled => "enabled",
            StatusFilter::Disabled => "disabled",
        }
    }

    /// Unknown ids fall back to `All` (never an error surface).
    pub fn from_id(id: &str) -> Self {
        match id {
            "enabled" => StatusFilter::Enabled,
            "disabled" => StatusFilter::Disabled,
            _ => StatusFilter::All,
        }
    }
}

/// The installed-tab filter state (mobile `SkillListFilter.filterSkills`
/// arguments). `category`/`source` of `None` = no filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillFilter {
    pub text: String,
    pub status: StatusFilter,
    pub category: Option<String>,
    pub source: Option<String>,
}

/// Mobile `SkillListFilter.filterSkills` predicate, one skill: query matches
/// `name` OR `description` case-insensitively (blank query = match all);
/// status; category (`All`/None = any); source exact match.
pub fn skill_matches(skill: &Skill, filter: &SkillFilter) -> bool {
    let matches_query = filter.text.trim().is_empty() || {
        let q = filter.text.to_lowercase();
        skill.name.to_lowercase().contains(&q)
            || skill
                .description
                .as_deref()
                .is_some_and(|d| d.to_lowercase().contains(&q))
    };
    let matches_status = match filter.status {
        StatusFilter::All => true,
        StatusFilter::Enabled => skill.enabled,
        StatusFilter::Disabled => !skill.enabled,
    };
    let matches_category = match filter.category.as_deref() {
        None | Some(CATEGORY_ALL) => true,
        Some(cat) => skill.category.as_deref() == Some(cat),
    };
    let matches_source = match filter.source.as_deref() {
        None => true,
        Some(src) => skill.source.as_deref() == Some(src),
    };
    matches_query && matches_status && matches_category && matches_source
}

/// Filter the installed list, keeping the wire order (mobile `filterSkills`).
pub fn filter_skills(skills: &[Skill], filter: &SkillFilter) -> Vec<Skill> {
    skills
        .iter()
        .filter(|s| skill_matches(s, filter))
        .cloned()
        .collect()
}

/// Distinct, sorted categories with the `All` chip first (mobile
/// `extractCategories` + the chip row's `CATEGORY_ALL` prefix).
pub fn category_chips(skills: &[Skill]) -> Vec<String> {
    let mut out = vec![CATEGORY_ALL.to_owned()];
    out.extend(distinct_sorted(
        skills.iter().filter_map(|s| s.category.clone()),
    ));
    out
}

/// Distinct, sorted sources (mobile `extractSources`); the chip row adds its
/// own "All sources" entry in QML.
pub fn source_chips(skills: &[Skill]) -> Vec<String> {
    distinct_sorted(skills.iter().filter_map(|s| s.source.clone()))
}

fn distinct_sorted(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut v: Vec<String> = values.collect();
    v.sort();
    v.dedup();
    v
}

/// Semantic tone; QML maps each id onto a Theme token (never a literal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Accent,
    Success,
    Warning,
    Error,
    Neutral,
}

impl Tone {
    pub fn id(self) -> &'static str {
        match self {
            Tone::Accent => "accent",
            Tone::Success => "success",
            Tone::Warning => "warning",
            Tone::Error => "error",
            Tone::Neutral => "neutral",
        }
    }
}

/// SourceBadge mapping (mobile `SourceBadge.kt`): `hub`→"hub" (info),
/// `built-in`→"built-in", `optional`→"opt", anything else → its raw text.
/// No source = no cue (mobile only renders the badge when present).
pub fn source_cue(source: Option<&str>) -> Option<(String, Tone)> {
    source.map(|s| match s {
        "hub" => ("hub".to_owned(), Tone::Accent),
        "built-in" => ("built-in".to_owned(), Tone::Neutral),
        "optional" => ("opt".to_owned(), Tone::Neutral),
        other => (other.to_owned(), Tone::Neutral),
    })
}

/// SourceChip mapping (mobile `SourceChip.kt`): label = `label ?: id` + the
/// FIRST matching suffix (rate limited / offline / via index); colour:
/// rate-limited → warning, offline → error, else accent.
pub fn source_chip(src: &SkillHubSource) -> (String, Tone) {
    let mut label = src.label.clone().unwrap_or_else(|| src.id.clone());
    let tone = if src.rate_limited == Some(true) {
        label.push_str(" · rate limited");
        Tone::Warning
    } else if src.available == Some(false) {
        label.push_str(" · offline");
        Tone::Error
    } else {
        if src.searchable == Some(false) {
            label.push_str(" · via index");
        }
        Tone::Accent
    };
    (label, tone)
}

/// `SkillScanPresentation.resolveVerdictKind` + colour: safe → success,
/// dangerous → error, anything else → warning.
pub fn verdict_tone(verdict: Option<&str>) -> Tone {
    match verdict {
        Some("safe") => Tone::Success,
        Some("dangerous") => Tone::Error,
        _ => Tone::Warning,
    }
}

/// `resolvePolicyLabelRes`: allow / ask / block → the mobile strings.
pub fn policy_label(policy: Option<&str>) -> Option<&'static str> {
    match policy {
        Some("allow") => Some("Install allowed"),
        Some("ask") => Some("Needs confirmation"),
        Some("block") => Some("Install blocked"),
        _ => None,
    }
}

/// `resolvePolicyColor`: allow → success, ask → warning, block → error,
/// other → neutral.
pub fn policy_tone(policy: Option<&str>) -> Tone {
    match policy {
        Some("allow") => Tone::Success,
        Some("ask") => Tone::Warning,
        Some("block") => Tone::Error,
        _ => Tone::Neutral,
    }
}

/// `skills_hub_scan_findings_count` plural: "1 finding" / "N findings".
pub fn findings_label(count: usize) -> String {
    if count == 1 {
        "1 finding".to_owned()
    } else {
        format!("{count} findings")
    }
}

/// The scan-result card in presentation-ready form (SkillScanViews
/// `ScanResultCard`): the verdict + policy chips with their tones, and the
/// detail lines the QML lists verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanView {
    pub identifier: String,
    pub verdict: String,
    pub verdict_tone: Tone,
    pub policy_label: String,
    pub policy_tone: Tone,
    pub lines: Vec<String>,
}

/// Build the presentation for one scan response (SkillScanViews.kt:96-270).
pub fn scan_view(scan: &SkillScanResponse) -> ScanView {
    let mut lines = Vec::new();
    lines.push(format!(
        "Verdict: {}",
        scan.verdict.clone().unwrap_or_default()
    ));
    if let Some(trust) = scan.trust_level.as_deref().filter(|t| !t.trim().is_empty()) {
        lines.push(format!("Trust: {trust}"));
    }
    lines.push(findings_label(scan.findings.len()));
    let tally: Vec<String> = ["critical", "high", "medium", "low"]
        .iter()
        .filter_map(|sev| {
            let count = scan.severity_counts.get(*sev).copied().unwrap_or(0);
            (count > 0).then(|| format!("{count} {sev}"))
        })
        .collect();
    if !tally.is_empty() {
        lines.push(tally.join(" · "));
    } else if scan.findings.is_empty() {
        lines.push("No risky patterns detected".to_owned());
    }
    if let Some(reason) = scan
        .policy_reason
        .as_deref()
        .filter(|r| !r.trim().is_empty())
    {
        lines.push(reason.to_owned());
    }
    for finding in &scan.findings {
        let mut location = finding.file.clone().unwrap_or_default();
        if let Some(line) = finding.line {
            location.push_str(&format!(":{line}"));
        }
        let mut row = format!("[{}] {}", finding.severity, finding.category);
        if !location.is_empty() {
            row.push_str(&format!(" — {location}"));
        }
        lines.push(row);
    }
    ScanView {
        identifier: scan.identifier.clone(),
        verdict: scan.verdict.clone().unwrap_or_default(),
        verdict_tone: verdict_tone(scan.verdict.as_deref()),
        policy_label: policy_label(scan.policy.as_deref())
            .map(str::to_owned)
            .unwrap_or_else(|| scan.policy.clone().unwrap_or_default()),
        policy_tone: policy_tone(scan.policy.as_deref()),
        lines,
    }
}

/// One hub row (search result, featured, or preview header) in render form.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HubRow {
    pub identifier: String,
    pub name: String,
    pub description: String,
    pub source: String,
    pub category: String,
    pub trust_level: String,
    /// True when the search response's `installed` map carries this name.
    pub installed: bool,
    /// The installed entry's `scan_verdict` (empty when not installed).
    pub installed_verdict: String,
    /// `source_cue` label ("" when no source) and its tone id.
    pub source_label: String,
    pub source_tone: String,
}

/// Map a wire hub skill into a render row (installed cue from the map, keyed
/// by the skill name).
pub fn hub_row(
    hub: &HubSkill,
    installed: Option<&HashMap<String, SkillHubInstalledEntry>>,
) -> HubRow {
    let entry = installed.and_then(|m| m.get(&hub.name));
    let cue = source_cue(hub.source.as_deref());
    HubRow {
        source_label: cue.as_ref().map(|c| c.0.clone()).unwrap_or_default(),
        source_tone: cue
            .map(|c| c.1.id().to_owned())
            .unwrap_or_else(|| Tone::Neutral.id().to_owned()),
        identifier: hub.identifier.clone().unwrap_or_default(),
        name: hub.name.clone(),
        description: hub.description.clone().unwrap_or_default(),
        source: hub.source.clone().unwrap_or_default(),
        category: hub.category.clone().unwrap_or_default(),
        trust_level: hub.trust_level.clone().unwrap_or_default(),
        installed: entry.is_some(),
        installed_verdict: entry
            .and_then(|e| e.scan_verdict.clone())
            .unwrap_or_default(),
    }
}

/// "hub 3 · mcp 1" — the per-source count line (sorted by source id).
pub fn source_counts_line(counts: &HashMap<String, i64>) -> String {
    let sorted: BTreeMap<&String, &i64> = counts.iter().collect();
    sorted
        .iter()
        .map(|(src, n)| format!("{src} {n}"))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The uninstall confirm gate (card lock: no write without the explicit
/// confirm). Only hub-installed skills can be uninstalled (mobile's
/// `SkillCard` shows the action only for `source == "hub"`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UninstallGate {
    pending: Option<String>,
}

impl UninstallGate {
    /// Arm the confirm for `name`. Refused (Err) for a non-hub source.
    pub fn request(&mut self, name: &str, source: Option<&str>) -> Result<(), String> {
        if source != Some("hub") {
            return Err(format!(
                "{name} is not a hub skill — it cannot be uninstalled"
            ));
        }
        self.pending = Some(name.to_owned());
        Ok(())
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn pending(&self) -> Option<&str> {
        self.pending.as_deref()
    }

    /// Consume the armed name (the only way to get one to POST).
    pub fn confirm(&mut self) -> Option<String> {
        self.pending.take()
    }
}

/// The content editor's draft state (SkillEditorDialog port): `original`
/// is the loaded text, `text` the draft; dirty = they differ.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Editor {
    pub name: String,
    pub original: String,
    pub text: String,
    pub loading: bool,
    pub saving: bool,
    pub error: String,
}

impl Editor {
    pub fn dirty(&self) -> bool {
        !self.loading && self.text != self.original
    }
}

/// The installed + hub request bodies, exactly as they go on the wire. Pure
/// so the smoke check and the unit tests pin them without a socket.
pub fn toggle_body(name: &str, enabled: bool) -> String {
    serde_json::to_string(&ToggleSkillRequest {
        name: name.to_owned(),
        enabled,
    })
    .unwrap_or_default()
}

/// `PUT api/skills/lock` body, exactly as it goes on the wire.
pub fn lock_body(name: &str, locked: bool) -> String {
    serde_json::to_string(&LockSkillRequest {
        name: name.to_owned(),
        locked,
        profile: None,
    })
    .unwrap_or_default()
}

pub fn save_content_body(name: &str, content: &str) -> String {
    serde_json::to_string(&SaveSkillContentRequest {
        name: name.to_owned(),
        content: content.to_owned(),
    })
    .unwrap_or_default()
}

pub fn install_body(identifier: &str) -> String {
    serde_json::to_string(&SkillHubInstallRequest {
        identifier: identifier.to_owned(),
        profile: None,
    })
    .unwrap_or_default()
}

pub fn uninstall_body(name: &str) -> String {
    serde_json::to_string(&SkillHubUninstallRequest {
        name: name.to_owned(),
        profile: None,
    })
    .unwrap_or_default()
}

/// `POST api/skills/hub/update` sends the empty object (mobile
/// `updateSkillsFromHub`), never a populated map.
pub const UPDATE_BODY: &str = "{}";

// ── Rendered snapshot ───────────────────────────────────────────────────────

/// One installed-tab row (the bridge's parallel-array source).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SkillRow {
    pub name: String,
    pub description: String,
    pub category: String,
    pub enabled: bool,
    pub source: String,
    /// `source_cue` label ("" when no source).
    pub source_label: String,
    pub source_tone: String,
    /// True when the uninstall action is offered (hub source).
    pub uninstallable: bool,
    /// Lock against agent edits (mobile `SkillDetailDialog`, #385).
    pub locked: bool,
}

/// One source chip on the hub landing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SourceRow {
    pub label: String,
    pub tone: String,
}

/// The preview panel's state (hub detail `skill_md`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PreviewView {
    pub identifier: String,
    pub loading: bool,
    pub error: String,
    pub text: String,
}

/// Everything the Skills bridge renders, in one type.
#[derive(Debug, Clone, Default)]
pub struct SkillsSnapshot {
    /// "installed" | "hub".
    pub view: String,
    pub categories: Vec<String>,
    pub sources: Vec<String>,
    pub status: String,
    pub active_category: String,
    pub active_source: String,
    pub search_query: String,
    pub rows: Vec<SkillRow>,
    pub total_installed: usize,
    pub loading: bool,
    pub error: String,
    pub error_auth_stale: bool,
    /// Uninstall confirm target ("" when none).
    pub uninstall_pending: String,
    pub installing: String,
    pub uninstalling: String,
    pub updating: bool,
    pub toggling: String,
    /// The skill whose lock write is in flight (empty = none).
    pub locking: String,
    // ── content editor ──
    pub editor_open: bool,
    pub editor_name: String,
    pub editor_text: String,
    pub editor_dirty: bool,
    pub editor_loading: bool,
    pub editor_saving: bool,
    pub editor_error: String,
    // ── hub ──
    pub hub_query: String,
    pub hub_results: Vec<HubRow>,
    pub hub_searching: bool,
    pub hub_search_error: String,
    pub hub_source_counts: String,
    pub hub_timed_out: String,
    pub hub_sources: Vec<SourceRow>,
    pub hub_featured: Vec<HubRow>,
    pub hub_sources_loading: bool,
    pub hub_sources_error: String,
    /// True while the hub shows its landing (no search query).
    pub hub_landing: bool,
    // ── scan + preview (single slot each, latest request wins) ──
    pub scan: Option<ScanView>,
    pub scan_identifier: String,
    pub scan_loading: bool,
    pub scan_error: String,
    pub preview: PreviewView,
    // ── feedback ──
    pub toast: String,
    /// Completed GET `api/skills` fetches (the smoke's load proof).
    pub refresh_seq: u64,
    /// The most recent write call (`"PUT api/skills/toggle"` …) — fixture
    /// only, the smoke's exact method+path assertion (config discipline).
    pub last_write_call: String,
    /// The exact JSON body text of that write — fixture only.
    pub last_write_body: String,
}

// ── Engine ops (bridge → engine) ────────────────────────────────────────────

#[derive(Debug)]
pub enum SkillsOp {
    /// Attach to a saved connection profile (empty id = the SELECTED one).
    Activate {
        profile_id: String,
    },
    /// Fresh installed-list load (screen visit / explicit retry / re-list).
    Refresh,
    /// Switch the sub-view ("installed" | "hub").
    SetView {
        view: String,
    },
    SetSearchQuery {
        query: String,
    },
    SetStatusFilter {
        status: String,
    },
    SetCategoryFilter {
        category: String,
    },
    SetSourceFilter {
        source: String,
    },
    Toggle {
        name: String,
        enabled: bool,
    },
    /// Card #385: lock or unlock a skill against agent edits.
    SetLocked {
        name: String,
        locked: bool,
    },
    OpenEditor {
        name: String,
    },
    EditorSetText {
        text: String,
    },
    /// Save the draft (PUT), then re-list.
    SaveEditor,
    /// Discard the draft and close the editor (cancel).
    CloseEditor,
    RequestUninstall {
        name: String,
    },
    CancelUninstall,
    ConfirmUninstall,
    HubSearch {
        query: String,
    },
    LoadHubSources,
    Scan {
        identifier: String,
    },
    ClearScan,
    Preview {
        identifier: String,
    },
    ClearPreview,
    Install {
        identifier: String,
    },
    UpdateAll,
    /// --settingssmoke: canned fixture REST, in-memory only.
    StartFixture,
}

#[derive(Default)]
pub struct SkillsEngineConfig {
    pub profiles_dir: Option<std::path::PathBuf>,
}

/// GUI-thread handle: ops enqueue, snapshots pump.
pub struct SkillsEngine {
    rx: Arc<Mutex<mpsc::Receiver<SkillsSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<SkillsOp>,
    _rt: Runtime,
}

impl SkillsEngine {
    pub fn with_config(cfg: SkillsEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let rt = Runtime::new().expect("tokio runtime for the skills engine");
        // Hermetic --selftest: no engine task (config/logs parity).
        if !std::env::args().any(|arg| arg == "--selftest") {
            let task = EngineTask::new(cfg, ops_rx, snapshot_tx);
            rt.spawn(task.run());
        }
        SkillsEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            _rt: rt,
        }
    }

    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<SkillsSnapshot>>> {
        self.rx.clone()
    }

    fn send(&self, op: SkillsOp) {
        let _ = self.ops.send(op);
    }

    pub fn activate(&self, profile_id: &str) {
        self.send(SkillsOp::Activate {
            profile_id: profile_id.to_owned(),
        });
    }

    pub fn refresh(&self) {
        self.send(SkillsOp::Refresh);
    }

    pub fn set_view(&self, view: &str) {
        self.send(SkillsOp::SetView {
            view: view.to_owned(),
        });
    }

    pub fn set_search_query(&self, query: &str) {
        self.send(SkillsOp::SetSearchQuery {
            query: query.to_owned(),
        });
    }

    pub fn set_status_filter(&self, status: &str) {
        self.send(SkillsOp::SetStatusFilter {
            status: status.to_owned(),
        });
    }

    pub fn set_category_filter(&self, category: &str) {
        self.send(SkillsOp::SetCategoryFilter {
            category: category.to_owned(),
        });
    }

    pub fn set_source_filter(&self, source: &str) {
        self.send(SkillsOp::SetSourceFilter {
            source: source.to_owned(),
        });
    }

    pub fn toggle(&self, name: &str, enabled: bool) {
        self.send(SkillsOp::Toggle {
            name: name.to_owned(),
            enabled,
        });
    }

    pub fn set_locked(&self, name: &str, locked: bool) {
        self.send(SkillsOp::SetLocked {
            name: name.to_owned(),
            locked,
        });
    }

    pub fn open_editor(&self, name: &str) {
        self.send(SkillsOp::OpenEditor {
            name: name.to_owned(),
        });
    }

    pub fn editor_set_text(&self, text: &str) {
        self.send(SkillsOp::EditorSetText {
            text: text.to_owned(),
        });
    }

    pub fn save_editor(&self) {
        self.send(SkillsOp::SaveEditor);
    }

    pub fn close_editor(&self) {
        self.send(SkillsOp::CloseEditor);
    }

    pub fn request_uninstall(&self, name: &str) {
        self.send(SkillsOp::RequestUninstall {
            name: name.to_owned(),
        });
    }

    pub fn cancel_uninstall(&self) {
        self.send(SkillsOp::CancelUninstall);
    }

    pub fn confirm_uninstall(&self) {
        self.send(SkillsOp::ConfirmUninstall);
    }

    pub fn hub_search(&self, query: &str) {
        self.send(SkillsOp::HubSearch {
            query: query.to_owned(),
        });
    }

    pub fn load_hub_sources(&self) {
        self.send(SkillsOp::LoadHubSources);
    }

    pub fn scan(&self, identifier: &str) {
        self.send(SkillsOp::Scan {
            identifier: identifier.to_owned(),
        });
    }

    pub fn clear_scan(&self) {
        self.send(SkillsOp::ClearScan);
    }

    pub fn preview(&self, identifier: &str) {
        self.send(SkillsOp::Preview {
            identifier: identifier.to_owned(),
        });
    }

    pub fn clear_preview(&self) {
        self.send(SkillsOp::ClearPreview);
    }

    pub fn install(&self, identifier: &str) {
        self.send(SkillsOp::Install {
            identifier: identifier.to_owned(),
        });
    }

    pub fn update_all(&self) {
        self.send(SkillsOp::UpdateAll);
    }

    pub fn start_fixture(&self) {
        self.send(SkillsOp::StartFixture);
    }
}

// ── The engine task ─────────────────────────────────────────────────────────

/// Hub sub-view state (mobile `SkillsUiState` hub fields).
#[derive(Default)]
struct HubState {
    query: String,
    results: Vec<HubRow>,
    searching: bool,
    search_error: String,
    source_counts: String,
    timed_out: String,
    sources: Vec<SourceRow>,
    featured: Vec<HubRow>,
    sources_loaded: bool,
    sources_loading: bool,
    sources_error: String,
}

struct EngineTask {
    fixture: bool,
    cfg: SkillsEngineConfig,
    inbox: tio_mpsc::UnboundedReceiver<SkillsOp>,
    snapshot_tx: mpsc::Sender<SkillsSnapshot>,
    profiles: Option<ProfileStore>,
    rest: Option<RestClient>,
    wired_profile_id: Option<String>,
    /// The full installed list as last fetched (the filter runs on read).
    installed: Vec<Skill>,
    view: String,
    filter: SkillFilter,
    editor: Option<Editor>,
    uninstall: UninstallGate,
    hub: HubState,
    scan: Option<ScanView>,
    scan_identifier: String,
    scan_loading: bool,
    scan_error: String,
    preview: PreviewView,
    installing: String,
    uninstalling: String,
    updating: bool,
    toggling: String,
    locking: String,
    loading: bool,
    error: String,
    error_auth_stale: bool,
    toast: String,
    refresh_seq: u64,
    last_write_call: String,
    last_write_body: String,
    dirty: bool,
}

impl EngineTask {
    fn new(
        cfg: SkillsEngineConfig,
        inbox: tio_mpsc::UnboundedReceiver<SkillsOp>,
        snapshot_tx: mpsc::Sender<SkillsSnapshot>,
    ) -> Self {
        EngineTask {
            fixture: false,
            cfg,
            inbox,
            snapshot_tx,
            profiles: None,
            rest: None,
            wired_profile_id: None,
            installed: Vec::new(),
            view: "installed".to_owned(),
            filter: SkillFilter::default(),
            editor: None,
            uninstall: UninstallGate::default(),
            hub: HubState::default(),
            scan: None,
            scan_identifier: String::new(),
            scan_loading: false,
            scan_error: String::new(),
            preview: PreviewView::default(),
            installing: String::new(),
            uninstalling: String::new(),
            updating: false,
            toggling: String::new(),
            locking: String::new(),
            loading: false,
            error: String::new(),
            error_auth_stale: false,
            toast: String::new(),
            refresh_seq: 0,
            last_write_call: String::new(),
            last_write_body: String::new(),
            dirty: true,
        }
    }

    async fn run(mut self) {
        while let Some(op) = self.inbox.recv().await {
            self.handle_op(op).await;
            self.flush();
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let _ = self.snapshot_tx.send(self.snapshot());
    }

    fn snapshot(&self) -> SkillsSnapshot {
        let filtered = filter_skills(&self.installed, &self.filter);
        let rows = filtered
            .iter()
            .map(|s| {
                let cue = source_cue(s.source.as_deref());
                SkillRow {
                    name: s.name.clone(),
                    description: s.description.clone().unwrap_or_default(),
                    category: s.category.clone().unwrap_or_default(),
                    enabled: s.enabled,
                    source: s.source.clone().unwrap_or_default(),
                    source_label: cue.as_ref().map(|c| c.0.clone()).unwrap_or_default(),
                    source_tone: cue
                        .map(|c| c.1.id().to_owned())
                        .unwrap_or_else(|| Tone::Neutral.id().to_owned()),
                    uninstallable: s.source.as_deref() == Some("hub"),
                    locked: s.locked == Some(true),
                }
            })
            .collect();
        let editor = self.editor.clone().unwrap_or_default();
        SkillsSnapshot {
            view: self.view.clone(),
            categories: category_chips(&self.installed),
            sources: source_chips(&self.installed),
            status: self.filter.status.id().to_owned(),
            active_category: self
                .filter
                .category
                .clone()
                .unwrap_or_else(|| CATEGORY_ALL.to_owned()),
            active_source: self.filter.source.clone().unwrap_or_default(),
            search_query: self.filter.text.clone(),
            rows,
            total_installed: self.installed.len(),
            loading: self.loading,
            error: self.error.clone(),
            error_auth_stale: self.error_auth_stale,
            uninstall_pending: self.uninstall.pending().unwrap_or_default().to_owned(),
            installing: self.installing.clone(),
            uninstalling: self.uninstalling.clone(),
            updating: self.updating,
            toggling: self.toggling.clone(),
            locking: self.locking.clone(),
            editor_open: self.editor.is_some(),
            editor_name: editor.name.clone(),
            editor_text: editor.text.clone(),
            editor_dirty: editor.dirty(),
            editor_loading: editor.loading,
            editor_saving: editor.saving,
            editor_error: editor.error.clone(),
            hub_query: self.hub.query.clone(),
            hub_results: self.hub.results.clone(),
            hub_searching: self.hub.searching,
            hub_search_error: self.hub.search_error.clone(),
            hub_source_counts: self.hub.source_counts.clone(),
            hub_timed_out: self.hub.timed_out.clone(),
            hub_sources: self.hub.sources.clone(),
            hub_featured: self.hub.featured.clone(),
            hub_sources_loading: self.hub.sources_loading,
            hub_sources_error: self.hub.sources_error.clone(),
            hub_landing: self.hub.query.trim().is_empty(),
            scan: self.scan.clone(),
            scan_identifier: self.scan_identifier.clone(),
            scan_loading: self.scan_loading,
            scan_error: self.scan_error.clone(),
            preview: self.preview.clone(),
            toast: self.toast.clone(),
            refresh_seq: self.refresh_seq,
            last_write_call: self.last_write_call.clone(),
            last_write_body: self.last_write_body.clone(),
        }
    }

    async fn handle_op(&mut self, op: SkillsOp) {
        match op {
            SkillsOp::Activate { profile_id } => self.op_activate(profile_id).await,
            SkillsOp::Refresh => self.op_refresh().await,
            SkillsOp::SetView { view } => self.op_set_view(view).await,
            SkillsOp::SetSearchQuery { query } => {
                self.filter.text = query;
                self.mark_dirty();
            }
            SkillsOp::SetStatusFilter { status } => {
                self.filter.status = StatusFilter::from_id(&status);
                self.mark_dirty();
            }
            SkillsOp::SetCategoryFilter { category } => {
                self.filter.category = (category != CATEGORY_ALL).then_some(category);
                self.mark_dirty();
            }
            SkillsOp::SetSourceFilter { source } => {
                self.filter.source = (!source.is_empty()).then_some(source);
                self.mark_dirty();
            }
            SkillsOp::Toggle { name, enabled } => self.op_toggle(name, enabled).await,
            SkillsOp::SetLocked { name, locked } => self.op_set_locked(name, locked).await,
            SkillsOp::OpenEditor { name } => self.op_open_editor(name).await,
            SkillsOp::EditorSetText { text } => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.text = text;
                }
                self.mark_dirty();
            }
            SkillsOp::SaveEditor => self.op_save_editor().await,
            SkillsOp::CloseEditor => {
                // Cancel discards the draft (SkillEditorDialog parity).
                self.editor = None;
                self.mark_dirty();
            }
            SkillsOp::RequestUninstall { name } => {
                let source = self
                    .installed
                    .iter()
                    .find(|s| s.name == name)
                    .and_then(|s| s.source.clone());
                match self.uninstall.request(&name, source.as_deref()) {
                    Ok(()) => {}
                    Err(message) => self.toast = message,
                }
                self.mark_dirty();
            }
            SkillsOp::CancelUninstall => {
                self.uninstall.cancel();
                self.mark_dirty();
            }
            SkillsOp::ConfirmUninstall => self.op_confirm_uninstall().await,
            SkillsOp::HubSearch { query } => self.op_hub_search(query).await,
            SkillsOp::LoadHubSources => self.op_load_hub_sources().await,
            SkillsOp::Scan { identifier } => self.op_scan(identifier).await,
            SkillsOp::ClearScan => {
                self.scan = None;
                self.scan_identifier.clear();
                self.scan_loading = false;
                self.scan_error.clear();
                self.mark_dirty();
            }
            SkillsOp::Preview { identifier } => self.op_preview(identifier).await,
            SkillsOp::ClearPreview => {
                self.preview = PreviewView::default();
                self.mark_dirty();
            }
            SkillsOp::Install { identifier } => self.op_install(identifier).await,
            SkillsOp::UpdateAll => self.op_update_all().await,
            SkillsOp::StartFixture => self.start_fixture(),
        }
    }

    fn start_fixture(&mut self) {
        self.fixture = true;
        self.profiles = None;
        self.rest = None;
        self.wired_profile_id = None;
        self.installed = fixture_installed();
        self.error = String::new();
        self.error_auth_stale = false;
        self.toast = String::new();
        self.mark_dirty();
    }

    // ── activation (config.rs op_activate, verbatim shape) ───────────────

    async fn op_activate(&mut self, profile_id: String) {
        if self.fixture {
            self.mark_dirty();
            return;
        }
        if self.rest.is_some() && self.wired_profile_id.as_deref() == Some(profile_id.as_str()) {
            self.mark_dirty();
            return;
        }
        if self.profiles.is_none() {
            let opened = match &self.cfg.profiles_dir {
                Some(dir) => ProfileStore::open(dir),
                None => ProfileStore::open_default(),
            };
            match opened {
                Ok(profiles) => self.profiles = Some(profiles),
                Err(e) => {
                    self.fail_activate(format!("profile store unavailable: {e}"));
                    return;
                }
            }
        }
        let profiles = self.profiles.as_ref().expect("profiles opened");
        let snapshot = profiles.snapshot();
        let profile = if profile_id.is_empty() {
            snapshot.selected().cloned()
        } else {
            snapshot.by_id(&profile_id).cloned()
        };
        let Some(profile) = profile else {
            self.fail_activate(
                "No saved connection profile — connect on the Connect screen.".into(),
            );
            return;
        };
        let secrets = profiles.secrets_for(&profile.id);
        let endpoint = ServerEndpoint::parse(&profile.base_url).unwrap_or_else(|_| {
            ServerEndpoint::parse("http://127.0.0.1:1").expect("fallback endpoint")
        });
        let client = match profile.auth_mode {
            ProfileAuthMode::Ticket => {
                match secrets.session_cookie.filter(|c| !c.trim().is_empty()) {
                    Some(cookie) => {
                        let rest = RestClient::builder(endpoint)
                            .auth_mode(AuthMode::Basic {
                                username: String::new(),
                                password: String::new(),
                            })
                            .build();
                        match rest {
                            Ok(rest) => {
                                rest.set_session_cookie(Some(cookie.as_str()));
                                rest
                            }
                            Err(e) => {
                                self.fail_activate(format!("rest client unavailable: {e}"));
                                return;
                            }
                        }
                    }
                    None => {
                        self.error = "gated profile has no session cookie — sign in again".into();
                        self.error_auth_stale = true;
                        self.mark_dirty();
                        return;
                    }
                }
            }
            ProfileAuthMode::Token => {
                let token = match RestClient::builder(endpoint.clone()).build() {
                    Ok(minter) => match minter.refresh_spa_token().await {
                        Ok(token) => token,
                        Err(_) => secrets.token.unwrap_or_default(),
                    },
                    Err(_) => secrets.token.unwrap_or_default(),
                };
                if token.trim().is_empty() {
                    self.error = AUTH_STALE_MESSAGE.to_owned();
                    self.error_auth_stale = true;
                    self.mark_dirty();
                    return;
                }
                match RestClient::builder(endpoint)
                    .auth_mode(AuthMode::Token { token })
                    .build()
                {
                    Ok(rest) => rest,
                    Err(e) => {
                        self.fail_activate(format!("rest client unavailable: {e}"));
                        return;
                    }
                }
            }
        };
        self.rest = Some(client);
        self.wired_profile_id = Some(profile.id);
        self.error = String::new();
        self.error_auth_stale = false;
        self.mark_dirty();
    }

    fn fail_activate(&mut self, reason: String) {
        self.error = reason;
        self.error_auth_stale = false;
        self.mark_dirty();
    }

    /// Shared "not connected" guard for every REST op (fixture is connected).
    fn connected(&mut self) -> bool {
        if self.fixture || self.rest.is_some() {
            return true;
        }
        self.error = "Connect to a dashboard first (Connect screen).".to_owned();
        self.mark_dirty();
        false
    }

    /// Surface an auth-expired answer the same way every op does.
    fn note_auth_expired(&mut self) {
        self.error = AUTH_STALE_MESSAGE.to_owned();
        self.error_auth_stale = true;
    }

    // ── list / re-list ───────────────────────────────────────────────────

    /// `GET api/skills` — the re-list every completed action ends with.
    async fn op_refresh(&mut self) {
        if !self.connected() {
            return;
        }
        self.loading = true;
        self.mark_dirty();
        let result = if self.fixture {
            Ok(self.installed.clone())
        } else {
            self.rest
                .as_ref()
                .expect("checked by connected()")
                .get_skills()
                .await
        };
        match result {
            Ok(list) => {
                self.installed = list;
                self.error = String::new();
                self.error_auth_stale = false;
            }
            Err(RestError::AuthExpired { .. }) => self.note_auth_expired(),
            Err(err) => self.error = format!("Failed to load skills: {err}"),
        }
        self.loading = false;
        self.refresh_seq += 1;
        self.mark_dirty();
    }

    async fn op_set_view(&mut self, view: String) {
        self.view = if view == "hub" { "hub" } else { "installed" }.to_owned();
        if self.view == "hub" && !self.hub.sources_loaded && !self.hub.sources_loading {
            self.op_load_hub_sources().await;
        }
        self.mark_dirty();
    }

    // ── toggle / content editor ──────────────────────────────────────────

    async fn op_toggle(&mut self, name: String, enabled: bool) {
        if !self.connected() {
            return;
        }
        self.toggling = name.clone();
        self.mark_dirty();
        let request = ToggleSkillRequest {
            name: name.clone(),
            enabled,
        };
        self.last_write_call = "PUT api/skills/toggle".to_owned();
        self.last_write_body = toggle_body(&name, enabled);
        let result = if self.fixture {
            if let Some(skill) = self.installed.iter_mut().find(|s| s.name == name) {
                skill.enabled = enabled;
            }
            Ok(())
        } else {
            self.rest
                .as_ref()
                .expect("checked by connected()")
                .toggle_skill(request)
                .await
        };
        self.toggling.clear();
        match result {
            Ok(()) => self.op_refresh().await,
            Err(RestError::AuthExpired { .. }) => self.note_auth_expired(),
            Err(err) => self.toast = format!("Failed to toggle skill: {err}"),
        }
        self.mark_dirty();
    }

    /// `PUT api/skills/lock` (mobile `SkillsViewModel.lockSkill`): one write
    /// at a time; the reply must echo the name and carry `ok`, else the
    /// lock state is left as the server last reported it.
    async fn op_set_locked(&mut self, name: String, locked: bool) {
        if !self.connected() || !self.locking.is_empty() {
            return;
        }
        self.locking = name.clone();
        self.mark_dirty();
        self.last_write_call = "PUT api/skills/lock".to_owned();
        self.last_write_body = lock_body(&name, locked);
        let result = if self.fixture {
            if let Some(skill) = self.installed.iter_mut().find(|s| s.name == name) {
                skill.locked = Some(locked);
            }
            Ok(())
        } else {
            let request = LockSkillRequest {
                name: name.clone(),
                locked,
                profile: None,
            };
            match self
                .rest
                .as_ref()
                .expect("checked by connected()")
                .lock_skill(request)
                .await
            {
                Ok(resp) if resp.ok && resp.name == name => Ok(()),
                Ok(_) => Err(RestError::Decode {
                    message: "invalid server response".to_owned(),
                }),
                Err(err) => Err(err),
            }
        };
        self.locking.clear();
        match result {
            Ok(()) => self.op_refresh().await,
            Err(RestError::AuthExpired { .. }) => self.note_auth_expired(),
            Err(err) => self.toast = format!("Failed to change lock: {err}"),
        }
        self.mark_dirty();
    }

    /// `GET api/skills/content?name=` into the editor (SkillEditorDialog
    /// read step). A failed load closes the editor with a toast, mobile
    /// parity.
    async fn op_open_editor(&mut self, name: String) {
        if !self.connected() {
            return;
        }
        self.editor = Some(Editor {
            name: name.clone(),
            loading: true,
            ..Editor::default()
        });
        self.mark_dirty();
        let result = if self.fixture {
            Ok(fixture_content(&name))
        } else {
            self.rest
                .as_ref()
                .expect("checked by connected()")
                .get_skill_content(&name)
                .await
                .map(|r| r.content)
        };
        match result {
            Ok(content) => {
                self.editor = Some(Editor {
                    name,
                    original: content.clone(),
                    text: content,
                    ..Editor::default()
                });
            }
            Err(RestError::AuthExpired { .. }) => {
                self.editor = None;
                self.note_auth_expired();
            }
            Err(err) => {
                self.editor = None;
                self.toast = format!("Failed to load skill content: {err}");
            }
        }
        self.mark_dirty();
    }

    /// `PUT api/skills/content` then re-list. The editor stays open on
    /// success with the saved text as the new baseline (dirty clears).
    async fn op_save_editor(&mut self) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        if !self.connected() {
            return;
        }
        if let Some(e) = self.editor.as_mut() {
            e.saving = true;
            e.error.clear();
        }
        self.mark_dirty();
        self.last_write_call = "PUT api/skills/content".to_owned();
        self.last_write_body = save_content_body(&editor.name, &editor.text);
        let result = if self.fixture {
            if let Some(skill) = self.installed.iter_mut().find(|s| s.name == editor.name) {
                skill.content = Some(editor.text.clone());
            }
            Ok(())
        } else {
            self.rest
                .as_ref()
                .expect("checked by connected()")
                .save_skill_content(SaveSkillContentRequest {
                    name: editor.name.clone(),
                    content: editor.text.clone(),
                })
                .await
        };
        match result {
            Ok(()) => {
                if let Some(e) = self.editor.as_mut() {
                    e.saving = false;
                    e.original = editor.text.clone();
                }
                self.toast = "Skill saved successfully".to_owned();
                self.op_refresh().await;
            }
            Err(RestError::AuthExpired { .. }) => {
                if let Some(e) = self.editor.as_mut() {
                    e.saving = false;
                }
                self.note_auth_expired();
            }
            Err(err) => {
                if let Some(e) = self.editor.as_mut() {
                    e.saving = false;
                    e.error = format!("Failed to save skill content: {err}");
                }
            }
        }
        self.mark_dirty();
    }

    // ── hub ──────────────────────────────────────────────────────────────

    /// `GET api/skills/hub/search?q=` (q only — mobile `searchHub`). A
    /// blank query clears the results without a request.
    async fn op_hub_search(&mut self, query: String) {
        self.hub.query = query.clone();
        self.hub.search_error.clear();
        if query.trim().is_empty() {
            self.hub.results.clear();
            self.hub.searching = false;
            self.hub.source_counts.clear();
            self.hub.timed_out.clear();
            self.mark_dirty();
            return;
        }
        if !self.connected() {
            return;
        }
        self.hub.searching = true;
        self.mark_dirty();
        let result = if self.fixture {
            Ok(fixture_search())
        } else {
            self.rest
                .as_ref()
                .expect("checked by connected()")
                .search_skills_hub(&query, None, None)
                .await
        };
        self.hub.searching = false;
        match result {
            Ok(resp) => {
                let installed = resp.installed.clone();
                self.hub.results = resp
                    .results
                    .iter()
                    .map(|h| hub_row(h, installed.as_ref()))
                    .collect();
                self.hub.source_counts = resp
                    .source_counts
                    .as_ref()
                    .map(source_counts_line)
                    .unwrap_or_default();
                self.hub.timed_out = resp.timed_out.unwrap_or_default().join(", ");
            }
            Err(RestError::AuthExpired { .. }) => self.note_auth_expired(),
            Err(err) => self.hub.search_error = format!("Search failed: {err}"),
        }
        self.mark_dirty();
    }

    /// `GET api/skills/hub/sources` — landing sources + featured (mobile
    /// `loadHubSources`).
    async fn op_load_hub_sources(&mut self) {
        if !self.connected() {
            return;
        }
        self.hub.sources_loading = true;
        self.hub.sources_error.clear();
        self.mark_dirty();
        let result = if self.fixture {
            Ok(fixture_sources())
        } else {
            self.rest
                .as_ref()
                .expect("checked by connected()")
                .get_skill_hub_sources()
                .await
        };
        self.hub.sources_loading = false;
        match result {
            Ok(resp) => {
                self.hub.sources = resp
                    .sources
                    .iter()
                    .map(|s| {
                        let (label, tone) = source_chip(s);
                        SourceRow {
                            label,
                            tone: tone.id().to_owned(),
                        }
                    })
                    .collect();
                self.hub.featured = resp
                    .featured
                    .iter()
                    .map(|h| hub_row(h, resp.installed.as_ref()))
                    .collect();
                self.hub.sources_loaded = true;
            }
            Err(RestError::AuthExpired { .. }) => self.note_auth_expired(),
            Err(err) => self.hub.sources_error = format!("Failed to load hub sources: {err}"),
        }
        self.mark_dirty();
    }

    /// `GET api/skills/hub/scan?identifier=` — advisory only; never installs
    /// (mobile `scanHubSkill`). Single slot: the latest identifier wins.
    async fn op_scan(&mut self, identifier: String) {
        if identifier.trim().is_empty() {
            return;
        }
        if !self.connected() {
            return;
        }
        self.scan = None;
        self.scan_identifier = identifier.clone();
        self.scan_loading = true;
        self.scan_error.clear();
        self.mark_dirty();
        let result = if self.fixture {
            fixture_scan(&identifier)
        } else {
            self.rest
                .as_ref()
                .expect("checked by connected()")
                .scan_hub_skill(&identifier)
                .await
        };
        if self.scan_identifier != identifier {
            return; // a newer scan superseded this one
        }
        self.scan_loading = false;
        match result {
            Ok(resp) => self.scan = Some(scan_view(&resp)),
            Err(RestError::AuthExpired { .. }) => self.note_auth_expired(),
            Err(err) => self.scan_error = err.to_string(),
        }
        self.mark_dirty();
    }

    /// `GET api/skills/hub/preview?identifier=` (mobile `previewHubSkill`).
    async fn op_preview(&mut self, identifier: String) {
        if identifier.trim().is_empty() || !self.connected() {
            return;
        }
        self.preview = PreviewView {
            identifier: identifier.clone(),
            loading: true,
            ..PreviewView::default()
        };
        self.mark_dirty();
        let result = if self.fixture {
            Ok(fixture_preview(&identifier))
        } else {
            self.rest
                .as_ref()
                .expect("checked by connected()")
                .preview_hub_skill(&identifier)
                .await
                .map(|p| p.skill_md)
        };
        if self.preview.identifier != identifier {
            return;
        }
        match result {
            Ok(text) => {
                self.preview = PreviewView {
                    identifier,
                    loading: false,
                    error: String::new(),
                    text,
                }
            }
            Err(RestError::AuthExpired { .. }) => {
                self.preview = PreviewView::default();
                self.note_auth_expired();
            }
            Err(err) => {
                self.preview = PreviewView {
                    identifier,
                    loading: false,
                    error: err.to_string(),
                    text: String::new(),
                }
            }
        }
        self.mark_dirty();
    }

    /// `POST api/skills/hub/install` then re-list (mobile `installSkill`
    /// :347-383 — the post-install refresh is `loadSkills(forceRefresh)`).
    async fn op_install(&mut self, identifier: String) {
        if identifier.trim().is_empty() || !self.connected() {
            return;
        }
        self.installing = identifier.clone();
        self.last_write_call = "POST api/skills/hub/install".to_owned();
        self.last_write_body = install_body(&identifier);
        self.mark_dirty();
        let result = if self.fixture {
            self.fixture_install(&identifier);
            Ok(())
        } else {
            self.rest
                .as_ref()
                .expect("checked by connected()")
                .install_hub_skill(SkillHubInstallRequest {
                    identifier: identifier.clone(),
                    profile: None,
                })
                .await
                .map(|_| ())
        };
        self.installing.clear();
        match result {
            Ok(()) => {
                self.toast = format!("Installed: {identifier}");
                self.mark_hub_installed(&identifier);
                self.op_refresh().await;
            }
            Err(RestError::AuthExpired { .. }) => self.note_auth_expired(),
            Err(err) => self.toast = format!("Failed to install {identifier}: {err}"),
        }
        self.mark_dirty();
    }

    /// Flip the installed cue on the visible hub rows after an install.
    fn mark_hub_installed(&mut self, identifier: &str) {
        for row in self
            .hub
            .results
            .iter_mut()
            .filter(|r| r.identifier == identifier)
        {
            row.installed = true;
        }
    }

    /// Confirm gate: only a confirmed name ever reaches the POST.
    async fn op_confirm_uninstall(&mut self) {
        let Some(name) = self.uninstall.confirm() else {
            self.mark_dirty();
            return;
        };
        if !self.connected() {
            return;
        }
        self.uninstalling = name.clone();
        self.last_write_call = "POST api/skills/hub/uninstall".to_owned();
        self.last_write_body = uninstall_body(&name);
        self.mark_dirty();
        let result = if self.fixture {
            self.installed.retain(|s| s.name != name);
            Ok(())
        } else {
            self.rest
                .as_ref()
                .expect("checked by connected()")
                .uninstall_hub_skill(SkillHubUninstallRequest {
                    name: name.clone(),
                    profile: None,
                })
                .await
                .map(|_| ())
        };
        self.uninstalling.clear();
        match result {
            Ok(()) => {
                self.toast = format!("Uninstalled: {name}");
                self.op_refresh().await;
            }
            Err(RestError::AuthExpired { .. }) => self.note_auth_expired(),
            Err(err) => self.toast = format!("Failed to uninstall {name}: {err}"),
        }
        self.mark_dirty();
    }

    /// `POST api/skills/hub/update` with `{}`, then re-list. The response's
    /// `ok`/`message`/`error` are shown when present (advisory body).
    async fn op_update_all(&mut self) {
        if !self.connected() {
            return;
        }
        self.updating = true;
        self.toast = "Updating skills from hub…".to_owned();
        self.last_write_call = "POST api/skills/hub/update".to_owned();
        self.last_write_body = UPDATE_BODY.to_owned();
        self.mark_dirty();
        let result = if self.fixture {
            Ok(None)
        } else {
            self.rest
                .as_ref()
                .expect("checked by connected()")
                .update_skills_from_hub()
                .await
                .map(|r| r.message.or(r.error))
        };
        self.updating = false;
        match result {
            Ok(message) => {
                self.toast = message.unwrap_or_else(|| "Skills updated".to_owned());
                self.op_refresh().await;
            }
            Err(RestError::AuthExpired { .. }) => self.note_auth_expired(),
            Err(err) => self.toast = format!("Update failed: {err}"),
        }
        self.mark_dirty();
    }

    // ── fixture mutations (--settingssmoke only) ─────────────────────────

    fn fixture_install(&mut self, identifier: &str) {
        let name = identifier
            .rsplit('/')
            .next()
            .unwrap_or(identifier)
            .to_owned();
        if self.installed.iter().any(|s| s.name == name) {
            return;
        }
        self.installed.push(Skill {
            name,
            description: Some("Installed from the fixture hub".to_owned()),
            category: Some("weather".to_owned()),
            enabled: true,
            content: None,
            source: Some("hub".to_owned()),
            pinned: None,
            linked_files: None,
            locked: None,
        });
    }
}

// ── The canned fixture surface (deterministic, no sockets) ─────────────────

fn fixture_installed() -> Vec<Skill> {
    let skill = |name: &str, desc: &str, cat: &str, enabled: bool, source: &str| Skill {
        name: name.to_owned(),
        description: Some(desc.to_owned()),
        category: Some(cat.to_owned()),
        enabled,
        content: None,
        source: Some(source.to_owned()),
        pinned: None,
        linked_files: None,
        locked: None,
    };
    vec![
        skill(
            "nowcast",
            "Rain nowcast from KNMI/DWD",
            "weather",
            true,
            "built-in",
        ),
        skill(
            "kanban-triage",
            "Triage the kanban board",
            "productivity",
            false,
            "hub",
        ),
        skill(
            "weather-alerts",
            "Severe weather alerts",
            "weather",
            true,
            "optional",
        ),
    ]
}

fn fixture_content(name: &str) -> String {
    format!("# {name}\n\nFixture body for the {name} skill.\n")
}

fn fixture_search() -> hermes_proto::rest::SkillHubSearchResponse {
    serde_json::from_value(serde_json::json!({
        "results": [
            {"name": "weather-radar", "identifier": "org/hub/weather-radar",
             "description": "Radar tiles", "source": "hub", "category": "weather",
             "trust_level": "community", "repo": "org/hub", "tags": ["weather"]},
            {"name": "nowcast", "identifier": "org/hub/nowcast",
             "description": "Rain nowcast", "source": "hub", "category": "weather"}
        ],
        "source_counts": {"hub": 2, "mcp": 0},
        "timed_out": ["mcp"],
        "installed": {"nowcast": {"name": "nowcast", "trust_level": "builtin",
                                   "scan_verdict": "pass"}},
    }))
    .expect("fixture search decodes")
}

fn fixture_sources() -> hermes_proto::rest::SkillHubSourcesResponse {
    serde_json::from_value(serde_json::json!({
        "sources": [
            {"id": "hub", "label": "Hermes Hub", "available": true, "searchable": true},
            {"id": "mcp", "label": "MCP index", "rate_limited": true, "searchable": false}
        ],
        "index_available": true,
        "featured": [{"name": "kanban", "identifier": "org/hub/kanban",
                      "description": "Kanban helpers", "source": "hub"}]
    }))
    .expect("fixture sources decode")
}

fn fixture_scan(identifier: &str) -> Result<SkillScanResponse, RestError> {
    serde_json::from_value(serde_json::json!({
        "identifier": identifier,
        "trust_level": "community",
        "verdict": "warn",
        "policy": "ask",
        "policy_reason": "network tool present",
        "findings": [{"severity": "medium", "category": "network",
                      "file": "SKILL.md", "line": 12}],
        "severity_counts": {"medium": 1}
    }))
    .map_err(|e| RestError::Decode {
        message: e.to_string(),
    })
}

fn fixture_preview(identifier: &str) -> String {
    format!("# {identifier}\n\nFixture preview body.\n")
}

pub fn smoke_check() -> Result<(), String> {
    // Request bodies, exactly as the wire carries them (struct field order).
    let expect = |got: String, want: &str| -> Result<(), String> {
        if got == want {
            Ok(())
        } else {
            Err(format!("body mismatch: got {got}, want {want}"))
        }
    };
    expect(
        toggle_body("nowcast", false),
        r#"{"name":"nowcast","enabled":false}"#,
    )?;
    expect(
        save_content_body("nowcast", "# x"),
        r##"{"name":"nowcast","content":"# x"}"##,
    )?;
    expect(
        install_body("org/hub/weather"),
        r#"{"identifier":"org/hub/weather"}"#,
    )?;
    expect(uninstall_body("weather"), r#"{"name":"weather"}"#)?;
    expect(UPDATE_BODY.to_owned(), "{}")?;

    // Filter: name-or-description match, status, category, source.
    let skills = fixture_installed();
    let by = |f: SkillFilter| filter_skills(&skills, &f).len();
    if by(SkillFilter {
        text: "RAIN".into(),
        ..SkillFilter::default()
    }) != 1
    {
        return Err("query must match description case-insensitively".into());
    }
    if by(SkillFilter {
        status: StatusFilter::Disabled,
        ..SkillFilter::default()
    }) != 1
    {
        return Err("disabled status filter".into());
    }
    if by(SkillFilter {
        category: Some("weather".into()),
        source: Some("optional".into()),
        ..SkillFilter::default()
    }) != 1
    {
        return Err("category + source filters compose".into());
    }

    // Uninstall confirm gate: non-hub refused, hub armed then confirmed once.
    let mut gate = UninstallGate::default();
    if gate.request("nowcast", Some("built-in")).is_ok() {
        return Err("non-hub skill must not arm the uninstall gate".into());
    }
    gate.request("kanban-triage", Some("hub"))?;
    if gate.pending() != Some("kanban-triage") {
        return Err("hub skill arms the gate".into());
    }
    if gate.confirm().as_deref() != Some("kanban-triage") || gate.confirm().is_some() {
        return Err("confirm consumes the armed name exactly once".into());
    }

    // Scan presentation: the fixture scan's lines + chip tones.
    let scan = scan_view(&fixture_scan("org/hub/weather-radar").map_err(|e| e.to_string())?);
    if scan.verdict_tone != Tone::Warning || scan.policy_tone != Tone::Warning {
        return Err("warn verdict + ask policy are warning-toned".into());
    }
    if scan.policy_label != "Needs confirmation" {
        return Err(format!("policy label, got {}", scan.policy_label));
    }
    if !scan
        .lines
        .iter()
        .any(|l| l == "[medium] network — SKILL.md:12")
    {
        return Err(format!("finding line, got {:?}", scan.lines));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(
        name: &str,
        desc: Option<&str>,
        cat: Option<&str>,
        enabled: bool,
        src: Option<&str>,
    ) -> Skill {
        Skill {
            name: name.into(),
            description: desc.map(Into::into),
            category: cat.map(Into::into),
            enabled,
            content: None,
            source: src.map(Into::into),
            pinned: None,
            linked_files: None,
            locked: None,
        }
    }

    #[test]
    fn query_matches_name_or_description_case_insensitively() {
        let s = skill("Nowcast", Some("Rain radar"), None, true, None);
        let q = |t: &str| {
            skill_matches(
                &s,
                &SkillFilter {
                    text: t.into(),
                    ..SkillFilter::default()
                },
            )
        };
        assert!(q(""));
        assert!(q("   "), "blank query matches all (mobile isBlank)");
        assert!(q("nowc"));
        assert!(q("RADAR"));
        assert!(!q("snow"));
    }

    #[test]
    fn status_category_and_source_filters_compose() {
        let skills = vec![
            skill("a", None, Some("weather"), true, Some("hub")),
            skill("b", None, Some("weather"), false, Some("built-in")),
            skill("c", None, None, true, None),
        ];
        let f = |status, category: Option<&str>, source: Option<&str>| SkillFilter {
            text: String::new(),
            status,
            category: category.map(Into::into),
            source: source.map(Into::into),
        };
        assert_eq!(
            filter_skills(&skills, &f(StatusFilter::All, None, None)).len(),
            3
        );
        assert_eq!(
            filter_skills(&skills, &f(StatusFilter::Enabled, None, None)).len(),
            2
        );
        assert_eq!(
            filter_skills(&skills, &f(StatusFilter::Disabled, None, None))[0].name,
            "b"
        );
        assert_eq!(
            filter_skills(&skills, &f(StatusFilter::All, Some(CATEGORY_ALL), None)).len(),
            3,
            "the All chip is no filter"
        );
        assert_eq!(
            filter_skills(&skills, &f(StatusFilter::All, Some("weather"), Some("hub"))).len(),
            1
        );
        // A skill with no category never matches a concrete category.
        assert!(
            filter_skills(&skills, &f(StatusFilter::All, Some("weather"), None))
                .iter()
                .all(|s| s.category.is_some())
        );
    }

    #[test]
    fn chips_are_distinct_sorted_with_all_first() {
        let skills = vec![
            skill("a", None, Some("weather"), true, Some("hub")),
            skill("b", None, Some("ai"), true, Some("built-in")),
            skill("c", None, Some("weather"), true, Some("hub")),
        ];
        assert_eq!(category_chips(&skills), ["All", "ai", "weather"]);
        assert_eq!(source_chips(&skills), ["built-in", "hub"]);
    }

    #[test]
    fn source_cue_mapping_matches_mobile_badge() {
        assert_eq!(source_cue(Some("hub")), Some(("hub".into(), Tone::Accent)));
        assert_eq!(
            source_cue(Some("built-in")),
            Some(("built-in".into(), Tone::Neutral))
        );
        assert_eq!(
            source_cue(Some("optional")),
            Some(("opt".into(), Tone::Neutral))
        );
        assert_eq!(
            source_cue(Some("weird")),
            Some(("weird".into(), Tone::Neutral))
        );
        assert_eq!(source_cue(None), None);
    }

    #[test]
    fn source_chip_suffix_precedence_and_tone() {
        let rl = SkillHubSource {
            id: "mcp".into(),
            label: Some("MCP".into()),
            rate_limited: Some(true),
            available: Some(false),
            searchable: Some(false),
        };
        assert_eq!(
            source_chip(&rl),
            ("MCP · rate limited".into(), Tone::Warning)
        );
        let off = SkillHubSource {
            id: "hub".into(),
            label: None,
            rate_limited: Some(false),
            available: Some(false),
            searchable: Some(false),
        };
        assert_eq!(source_chip(&off), ("hub · offline".into(), Tone::Error));
        let idx = SkillHubSource {
            id: "hub".into(),
            label: Some("Hermes Hub".into()),
            searchable: Some(false),
            ..SkillHubSource::default()
        };
        assert_eq!(
            source_chip(&idx),
            ("Hermes Hub · via index".into(), Tone::Accent)
        );
    }

    #[test]
    fn scan_presentation_tones_labels_and_lines() {
        assert_eq!(verdict_tone(Some("safe")), Tone::Success);
        assert_eq!(verdict_tone(Some("dangerous")), Tone::Error);
        assert_eq!(verdict_tone(Some("warn")), Tone::Warning);
        assert_eq!(verdict_tone(None), Tone::Warning);
        assert_eq!(policy_label(Some("allow")), Some("Install allowed"));
        assert_eq!(policy_label(Some("block")), Some("Install blocked"));
        assert_eq!(policy_label(Some("other")), None);
        assert_eq!(policy_tone(Some("block")), Tone::Error);
        assert_eq!(policy_tone(None), Tone::Neutral);
        assert_eq!(findings_label(1), "1 finding");
        assert_eq!(findings_label(0), "0 findings");

        let clean: SkillScanResponse = serde_json::from_value(serde_json::json!({
            "identifier": "i", "verdict": "safe", "policy": "allow"
        }))
        .unwrap();
        let view = scan_view(&clean);
        assert_eq!(view.policy_label, "Install allowed");
        assert!(
            view.lines
                .contains(&"No risky patterns detected".to_owned())
        );
        assert_eq!(view.lines[0], "Verdict: safe");

        let risky = fixture_scan("i").unwrap();
        let view = scan_view(&risky);
        assert_eq!(view.lines[0], "Verdict: warn");
        assert!(view.lines.contains(&"Trust: community".to_owned()));
        assert!(view.lines.contains(&"1 finding".to_owned()));
        assert!(view.lines.contains(&"1 medium".to_owned()));
        assert!(view.lines.contains(&"network tool present".to_owned()));
        assert!(
            !view
                .lines
                .contains(&"No risky patterns detected".to_owned())
        );
    }

    #[test]
    fn hub_row_reads_installed_map_and_counts_render_sorted() {
        let hub: HubSkill = serde_json::from_value(serde_json::json!({
            "name": "nowcast", "identifier": "org/hub/nowcast", "source": "hub"
        }))
        .unwrap();
        let mut installed = HashMap::new();
        installed.insert(
            "nowcast".to_owned(),
            SkillHubInstalledEntry {
                name: None,
                trust_level: None,
                scan_verdict: Some("pass".into()),
            },
        );
        let row = hub_row(&hub, Some(&installed));
        assert!(row.installed);
        assert_eq!(row.installed_verdict, "pass");
        assert!(!hub_row(&hub, None).installed);

        let mut counts = HashMap::new();
        counts.insert("mcp".to_owned(), 1);
        counts.insert("hub".to_owned(), 3);
        assert_eq!(source_counts_line(&counts), "hub 3 · mcp 1");
    }

    #[test]
    fn editor_dirty_tracks_draft_against_loaded_text() {
        let mut e = Editor {
            name: "n".into(),
            original: "a".into(),
            text: "a".into(),
            ..Editor::default()
        };
        assert!(!e.dirty());
        e.text.push('b');
        assert!(e.dirty());
        e.loading = true;
        assert!(!e.dirty(), "a loading editor is never dirty");
    }

    #[test]
    fn smoke_check_is_green() {
        smoke_check().unwrap();
    }
}
