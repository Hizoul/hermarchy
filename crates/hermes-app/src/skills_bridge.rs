//! E3.9 Skills bridge — the QObject wiring the skills engine into QML.
//!
//! Split mirrors config/logs/cron: ALL logic lives in the Qt-free engine
//! ([`crate::skills`]); this file only binds engine snapshots to Qt
//! properties and forwards GUI-side commands. Rows render from card-locked
//! PARALLEL QStringList properties (cxx-qt 0.10 has no list-model surface —
//! the cron/sessions/logs/config bridge decision); bool-valued cells ride as
//! `"true"`/`"false"` strings. Every cue colour is a semantic tone id
//! (`accent|success|warning|error|neutral`) that QML maps onto a Theme token.
//!
//! The installed and hub views each own their own parallel-list properties
//! (never shared across sections — card lock).

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::{Arc, Mutex};

use crate::skills::{HubRow, SkillsEngine, SkillsEngineConfig, SkillsSnapshot};

/// The bridge definition for the skills QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (rows into QML).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Skills section state + the engine handle (card E3.9).
        #[qobject]
        #[qml_element]
        // ── view + installed-tab filter state ──
        #[qproperty(QString, view, READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, categories, READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, sources, READ, NOTIFY = skills_changed)]
        #[qproperty(QString, status, READ, NOTIFY = skills_changed)]
        #[qproperty(QString, active_category, cxx_name = "activeCategory", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, active_source, cxx_name = "activeSource", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, search_query, cxx_name = "searchQuery", READ, NOTIFY = skills_changed)]
        #[qproperty(i32, total_installed, cxx_name = "totalInstalled", READ, NOTIFY = skills_changed)]
        // ── installed rows: parallel arrays ──
        #[qproperty(QStringList, skill_names, cxx_name = "skillNames", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, skill_descriptions, cxx_name = "skillDescriptions", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, skill_categories, cxx_name = "skillCategories", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, skill_enabled, cxx_name = "skillEnabled", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, skill_source_labels, cxx_name = "skillSourceLabels", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, skill_source_tones, cxx_name = "skillSourceTones", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, skill_uninstallable, cxx_name = "skillUninstallable", READ, NOTIFY = skills_changed)]
        // ── installed-tab feedback ──
        #[qproperty(bool, loading, READ, NOTIFY = skills_changed)]
        #[qproperty(QString, error, READ, NOTIFY = skills_changed)]
        #[qproperty(bool, error_auth_stale, cxx_name = "errorAuthStale", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, uninstall_pending, cxx_name = "uninstallPending", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, installing, READ, NOTIFY = skills_changed)]
        #[qproperty(QString, uninstalling, READ, NOTIFY = skills_changed)]
        #[qproperty(bool, updating, READ, NOTIFY = skills_changed)]
        #[qproperty(QString, toggling, READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, skill_locked, cxx_name = "skillLocked", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, locking, READ, NOTIFY = skills_changed)]
        // ── content editor ──
        #[qproperty(bool, editor_open, cxx_name = "editorOpen", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, editor_name, cxx_name = "editorName", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, editor_text, cxx_name = "editorText", READ, NOTIFY = skills_changed)]
        #[qproperty(bool, editor_dirty, cxx_name = "editorDirty", READ, NOTIFY = skills_changed)]
        #[qproperty(bool, editor_loading, cxx_name = "editorLoading", READ, NOTIFY = skills_changed)]
        #[qproperty(bool, editor_saving, cxx_name = "editorSaving", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, editor_error, cxx_name = "editorError", READ, NOTIFY = skills_changed)]
        // ── hub: query + results ──
        #[qproperty(QString, hub_query, cxx_name = "hubQuery", READ, NOTIFY = skills_changed)]
        #[qproperty(bool, hub_landing, cxx_name = "hubLanding", READ, NOTIFY = skills_changed)]
        #[qproperty(bool, hub_searching, cxx_name = "hubSearching", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, hub_search_error, cxx_name = "hubSearchError", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, hub_source_counts, cxx_name = "hubSourceCounts", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, hub_timed_out, cxx_name = "hubTimedOut", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_identifiers, cxx_name = "hubIdentifiers", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_names, cxx_name = "hubNames", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_descriptions, cxx_name = "hubDescriptions", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_sources, cxx_name = "hubSources", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_source_cues, cxx_name = "hubSourceCues", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_source_cue_tones, cxx_name = "hubSourceCueTones", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_categories, cxx_name = "hubCategories", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_trust_levels, cxx_name = "hubTrustLevels", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_installed, cxx_name = "hubInstalled", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_installed_verdicts, cxx_name = "hubInstalledVerdicts", READ, NOTIFY = skills_changed)]
        // ── hub: landing (sources + featured) ──
        #[qproperty(QStringList, hub_source_labels, cxx_name = "hubSourceLabels", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_source_tones, cxx_name = "hubSourceTones", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_featured_identifiers, cxx_name = "hubFeaturedIdentifiers", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_featured_names, cxx_name = "hubFeaturedNames", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, hub_featured_descriptions, cxx_name = "hubFeaturedDescriptions", READ, NOTIFY = skills_changed)]
        #[qproperty(bool, hub_sources_loading, cxx_name = "hubSourcesLoading", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, hub_sources_error, cxx_name = "hubSourcesError", READ, NOTIFY = skills_changed)]
        // ── scan (single slot, advisory) ──
        #[qproperty(bool, scan_present, cxx_name = "scanPresent", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, scan_identifier, cxx_name = "scanIdentifier", READ, NOTIFY = skills_changed)]
        #[qproperty(bool, scan_loading, cxx_name = "scanLoading", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, scan_error, cxx_name = "scanError", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, scan_verdict, cxx_name = "scanVerdict", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, scan_verdict_tone, cxx_name = "scanVerdictTone", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, scan_policy_label, cxx_name = "scanPolicyLabel", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, scan_policy_tone, cxx_name = "scanPolicyTone", READ, NOTIFY = skills_changed)]
        #[qproperty(QStringList, scan_lines, cxx_name = "scanLines", READ, NOTIFY = skills_changed)]
        // ── preview (single slot) ──
        #[qproperty(QString, preview_identifier, cxx_name = "previewIdentifier", READ, NOTIFY = skills_changed)]
        #[qproperty(bool, preview_loading, cxx_name = "previewLoading", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, preview_error, cxx_name = "previewError", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, preview_text, cxx_name = "previewText", READ, NOTIFY = skills_changed)]
        // ── feedback ──
        #[qproperty(QString, toast, READ, NOTIFY = skills_changed)]
        #[qproperty(i32, refresh_seq, cxx_name = "refreshSeq", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, last_write_call, cxx_name = "lastWriteCall", READ, NOTIFY = skills_changed)]
        #[qproperty(QString, last_write_body, cxx_name = "lastWriteBody", READ, NOTIFY = skills_changed)]
        type Skills = super::SkillsRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "skillsChanged"]
        fn skills_changed(self: Pin<&mut Self>);

        /// Snapshot pump: drains engine snapshots onto the properties (the
        /// shell's 33 ms Timer calls it; all Qt mutations stay on the GUI
        /// thread).
        #[qinvokable]
        #[cxx_name = "pumpSkills"]
        fn pump_skills(self: Pin<&mut Self>);

        /// Attach to a saved connection profile (empty id = the selected).
        #[qinvokable]
        #[cxx_name = "activate"]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        /// Fresh installed-list load (screen visit / explicit retry).
        #[qinvokable]
        #[cxx_name = "refresh"]
        fn refresh(self: Pin<&mut Self>);

        /// Switch the sub-view: "installed" | "hub".
        #[qinvokable]
        #[cxx_name = "setView"]
        fn set_view(self: Pin<&mut Self>, view: &QString);

        #[qinvokable]
        #[cxx_name = "setSearchQuery"]
        fn set_search_query(self: Pin<&mut Self>, query: &QString);

        #[qinvokable]
        #[cxx_name = "setStatusFilter"]
        fn set_status_filter(self: Pin<&mut Self>, status: &QString);

        #[qinvokable]
        #[cxx_name = "setCategoryFilter"]
        fn set_category_filter(self: Pin<&mut Self>, category: &QString);

        #[qinvokable]
        #[cxx_name = "setSourceFilter"]
        fn set_source_filter(self: Pin<&mut Self>, source: &QString);

        /// Enable/disable one skill (PUT, then re-list).
        #[qinvokable]
        #[cxx_name = "toggle"]
        fn toggle(self: Pin<&mut Self>, name: &QString, enabled: bool);

        /// Lock/unlock one skill against agent edits (PUT, then re-list).
        #[qinvokable]
        #[cxx_name = "setLocked"]
        fn set_locked(self: Pin<&mut Self>, name: &QString, locked: bool);

        /// Open the content editor on one skill (GET content).
        #[qinvokable]
        #[cxx_name = "openEditor"]
        fn open_editor(self: Pin<&mut Self>, name: &QString);

        #[qinvokable]
        #[cxx_name = "editorSetText"]
        fn editor_set_text(self: Pin<&mut Self>, text: &QString);

        /// PUT the draft, then re-list.
        #[qinvokable]
        #[cxx_name = "saveEditor"]
        fn save_editor(self: Pin<&mut Self>);

        /// Cancel: discard the draft and close the editor.
        #[qinvokable]
        #[cxx_name = "closeEditor"]
        fn close_editor(self: Pin<&mut Self>);

        /// Arm the uninstall confirm (hub skills only).
        #[qinvokable]
        #[cxx_name = "requestUninstall"]
        fn request_uninstall(self: Pin<&mut Self>, name: &QString);

        #[qinvokable]
        #[cxx_name = "cancelUninstall"]
        fn cancel_uninstall(self: Pin<&mut Self>);

        /// The confirm's YES: the only path to the uninstall POST.
        #[qinvokable]
        #[cxx_name = "confirmUninstall"]
        fn confirm_uninstall(self: Pin<&mut Self>);

        /// Hub search (`q` only).
        #[qinvokable]
        #[cxx_name = "hubSearch"]
        fn hub_search(self: Pin<&mut Self>, query: &QString);

        #[qinvokable]
        #[cxx_name = "loadHubSources"]
        fn load_hub_sources(self: Pin<&mut Self>);

        /// Advisory security scan (never installs).
        #[qinvokable]
        #[cxx_name = "scan"]
        fn scan(self: Pin<&mut Self>, identifier: &QString);

        #[qinvokable]
        #[cxx_name = "clearScan"]
        fn clear_scan(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "preview"]
        fn preview(self: Pin<&mut Self>, identifier: &QString);

        #[qinvokable]
        #[cxx_name = "clearPreview"]
        fn clear_preview(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "install"]
        fn install(self: Pin<&mut Self>, identifier: &QString);

        /// `POST api/skills/hub/update`, then re-list.
        #[qinvokable]
        #[cxx_name = "updateAll"]
        fn update_all(self: Pin<&mut Self>);

        /// --settingssmoke only: canned fixture REST, in-memory (no
        /// sockets, no stores).
        #[qinvokable]
        #[cxx_name = "startSkillsFixture"]
        fn start_skills_fixture(self: Pin<&mut Self>);
    }
}

/// Rust state behind the `Skills` QObject. Property fields ARE the storage.
pub struct SkillsRust {
    view: QString,
    categories: QStringList,
    sources: QStringList,
    status: QString,
    active_category: QString,
    active_source: QString,
    search_query: QString,
    total_installed: i32,
    skill_names: QStringList,
    skill_descriptions: QStringList,
    skill_categories: QStringList,
    skill_enabled: QStringList,
    skill_source_labels: QStringList,
    skill_source_tones: QStringList,
    skill_uninstallable: QStringList,
    loading: bool,
    error: QString,
    error_auth_stale: bool,
    uninstall_pending: QString,
    installing: QString,
    uninstalling: QString,
    updating: bool,
    toggling: QString,
    skill_locked: QStringList,
    locking: QString,
    editor_open: bool,
    editor_name: QString,
    editor_text: QString,
    editor_dirty: bool,
    editor_loading: bool,
    editor_saving: bool,
    editor_error: QString,
    hub_query: QString,
    hub_landing: bool,
    hub_searching: bool,
    hub_search_error: QString,
    hub_source_counts: QString,
    hub_timed_out: QString,
    hub_identifiers: QStringList,
    hub_names: QStringList,
    hub_descriptions: QStringList,
    hub_sources: QStringList,
    hub_source_cues: QStringList,
    hub_source_cue_tones: QStringList,
    hub_categories: QStringList,
    hub_trust_levels: QStringList,
    hub_installed: QStringList,
    hub_installed_verdicts: QStringList,
    hub_source_labels: QStringList,
    hub_source_tones: QStringList,
    hub_featured_identifiers: QStringList,
    hub_featured_names: QStringList,
    hub_featured_descriptions: QStringList,
    hub_sources_loading: bool,
    hub_sources_error: QString,
    scan_present: bool,
    scan_identifier: QString,
    scan_loading: bool,
    scan_error: QString,
    scan_verdict: QString,
    scan_verdict_tone: QString,
    scan_policy_label: QString,
    scan_policy_tone: QString,
    scan_lines: QStringList,
    preview_identifier: QString,
    preview_loading: bool,
    preview_error: QString,
    preview_text: QString,
    toast: QString,
    refresh_seq: i32,
    last_write_call: QString,
    last_write_body: QString,
    /// Owned skills engine (tokio sidecar + mpsc snapshot endpoint).
    engine: SkillsEngine,
    /// Snapshot channel drained by `pump_skills` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<SkillsSnapshot>>>,
}

impl Default for SkillsRust {
    fn default() -> Self {
        let engine = SkillsEngine::with_config(SkillsEngineConfig::default());
        let engine_rx = engine.receiver();
        Self {
            view: QString::from("installed"),
            categories: QStringList::default(),
            sources: QStringList::default(),
            status: QString::from("all"),
            active_category: QString::from("All"),
            active_source: QString::default(),
            search_query: QString::default(),
            total_installed: 0,
            skill_names: QStringList::default(),
            skill_descriptions: QStringList::default(),
            skill_categories: QStringList::default(),
            skill_enabled: QStringList::default(),
            skill_source_labels: QStringList::default(),
            skill_source_tones: QStringList::default(),
            skill_uninstallable: QStringList::default(),
            loading: false,
            error: QString::default(),
            error_auth_stale: false,
            uninstall_pending: QString::default(),
            installing: QString::default(),
            uninstalling: QString::default(),
            updating: false,
            toggling: QString::default(),
            skill_locked: QStringList::default(),
            locking: QString::default(),
            editor_open: false,
            editor_name: QString::default(),
            editor_text: QString::default(),
            editor_dirty: false,
            editor_loading: false,
            editor_saving: false,
            editor_error: QString::default(),
            hub_query: QString::default(),
            hub_landing: true,
            hub_searching: false,
            hub_search_error: QString::default(),
            hub_source_counts: QString::default(),
            hub_timed_out: QString::default(),
            hub_identifiers: QStringList::default(),
            hub_names: QStringList::default(),
            hub_descriptions: QStringList::default(),
            hub_sources: QStringList::default(),
            hub_source_cues: QStringList::default(),
            hub_source_cue_tones: QStringList::default(),
            hub_categories: QStringList::default(),
            hub_trust_levels: QStringList::default(),
            hub_installed: QStringList::default(),
            hub_installed_verdicts: QStringList::default(),
            hub_source_labels: QStringList::default(),
            hub_source_tones: QStringList::default(),
            hub_featured_identifiers: QStringList::default(),
            hub_featured_names: QStringList::default(),
            hub_featured_descriptions: QStringList::default(),
            hub_sources_loading: false,
            hub_sources_error: QString::default(),
            scan_present: false,
            scan_identifier: QString::default(),
            scan_loading: false,
            scan_error: QString::default(),
            scan_verdict: QString::default(),
            scan_verdict_tone: QString::default(),
            scan_policy_label: QString::default(),
            scan_policy_tone: QString::default(),
            scan_lines: QStringList::default(),
            preview_identifier: QString::default(),
            preview_loading: false,
            preview_error: QString::default(),
            preview_text: QString::default(),
            toast: QString::default(),
            refresh_seq: 0,
            last_write_call: QString::default(),
            last_write_body: QString::default(),
            engine,
            engine_rx,
        }
    }
}

fn qsl_snap(items: impl IntoIterator<Item = String>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}

fn bool_text(flag: bool) -> String {
    flag.to_string()
}

/// Parallel columns for one hub-row list (names/identifiers/… per field).
fn hub_column(rows: &[HubRow], pick: impl Fn(&HubRow) -> String) -> QStringList {
    qsl_snap(rows.iter().map(pick))
}

impl qobject::Skills {
    // ── invokables ───────────────────────────────────────────────────────

    pub fn pump_skills(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("skills engine receiver mutex poisoned");
            let mut last: Option<SkillsSnapshot> = None;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
            last
        };
        let Some(snap) = newest else {
            return;
        };
        self.as_mut().rust_set(|rust| {
            rust.view = QString::from(snap.view.as_str());
            rust.categories = qsl_snap(snap.categories.iter().cloned());
            rust.sources = qsl_snap(snap.sources.iter().cloned());
            rust.status = QString::from(snap.status.as_str());
            rust.active_category = QString::from(snap.active_category.as_str());
            rust.active_source = QString::from(snap.active_source.as_str());
            rust.search_query = QString::from(snap.search_query.as_str());
            rust.total_installed = i32::try_from(snap.total_installed).unwrap_or(i32::MAX);
            rust.skill_names = qsl_snap(snap.rows.iter().map(|r| r.name.clone()));
            rust.skill_descriptions = qsl_snap(snap.rows.iter().map(|r| r.description.clone()));
            rust.skill_categories = qsl_snap(snap.rows.iter().map(|r| r.category.clone()));
            rust.skill_enabled = qsl_snap(snap.rows.iter().map(|r| bool_text(r.enabled)));
            rust.skill_source_labels = qsl_snap(snap.rows.iter().map(|r| r.source_label.clone()));
            rust.skill_source_tones = qsl_snap(snap.rows.iter().map(|r| r.source_tone.clone()));
            rust.skill_uninstallable =
                qsl_snap(snap.rows.iter().map(|r| bool_text(r.uninstallable)));
            rust.loading = snap.loading;
            rust.error = QString::from(snap.error.as_str());
            rust.error_auth_stale = snap.error_auth_stale;
            rust.uninstall_pending = QString::from(snap.uninstall_pending.as_str());
            rust.installing = QString::from(snap.installing.as_str());
            rust.uninstalling = QString::from(snap.uninstalling.as_str());
            rust.updating = snap.updating;
            rust.toggling = QString::from(snap.toggling.as_str());
            rust.skill_locked = qsl_snap(snap.rows.iter().map(|r| bool_text(r.locked)));
            rust.locking = QString::from(snap.locking.as_str());
            rust.editor_open = snap.editor_open;
            rust.editor_name = QString::from(snap.editor_name.as_str());
            rust.editor_text = QString::from(snap.editor_text.as_str());
            rust.editor_dirty = snap.editor_dirty;
            rust.editor_loading = snap.editor_loading;
            rust.editor_saving = snap.editor_saving;
            rust.editor_error = QString::from(snap.editor_error.as_str());
            rust.hub_query = QString::from(snap.hub_query.as_str());
            rust.hub_landing = snap.hub_landing;
            rust.hub_searching = snap.hub_searching;
            rust.hub_search_error = QString::from(snap.hub_search_error.as_str());
            rust.hub_source_counts = QString::from(snap.hub_source_counts.as_str());
            rust.hub_timed_out = QString::from(snap.hub_timed_out.as_str());
            rust.hub_identifiers = hub_column(&snap.hub_results, |r| r.identifier.clone());
            rust.hub_names = hub_column(&snap.hub_results, |r| r.name.clone());
            rust.hub_descriptions = hub_column(&snap.hub_results, |r| r.description.clone());
            rust.hub_sources = hub_column(&snap.hub_results, |r| r.source.clone());
            rust.hub_source_cues = hub_column(&snap.hub_results, |r| r.source_label.clone());
            rust.hub_source_cue_tones = hub_column(&snap.hub_results, |r| r.source_tone.clone());
            rust.hub_categories = hub_column(&snap.hub_results, |r| r.category.clone());
            rust.hub_trust_levels = hub_column(&snap.hub_results, |r| r.trust_level.clone());
            rust.hub_installed = hub_column(&snap.hub_results, |r| bool_text(r.installed));
            rust.hub_installed_verdicts =
                hub_column(&snap.hub_results, |r| r.installed_verdict.clone());
            rust.hub_source_labels = qsl_snap(snap.hub_sources.iter().map(|s| s.label.clone()));
            rust.hub_source_tones = qsl_snap(snap.hub_sources.iter().map(|s| s.tone.clone()));
            rust.hub_featured_identifiers =
                hub_column(&snap.hub_featured, |r| r.identifier.clone());
            rust.hub_featured_names = hub_column(&snap.hub_featured, |r| r.name.clone());
            rust.hub_featured_descriptions =
                hub_column(&snap.hub_featured, |r| r.description.clone());
            rust.hub_sources_loading = snap.hub_sources_loading;
            rust.hub_sources_error = QString::from(snap.hub_sources_error.as_str());
            rust.scan_present = snap.scan.is_some();
            rust.scan_identifier = QString::from(snap.scan_identifier.as_str());
            rust.scan_loading = snap.scan_loading;
            rust.scan_error = QString::from(snap.scan_error.as_str());
            let (verdict, verdict_tone, policy, policy_tone, lines) = match &snap.scan {
                Some(scan) => (
                    scan.verdict.clone(),
                    scan.verdict_tone.id().to_owned(),
                    scan.policy_label.clone(),
                    scan.policy_tone.id().to_owned(),
                    scan.lines.clone(),
                ),
                None => (
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                    Vec::new(),
                ),
            };
            rust.scan_verdict = QString::from(verdict.as_str());
            rust.scan_verdict_tone = QString::from(verdict_tone.as_str());
            rust.scan_policy_label = QString::from(policy.as_str());
            rust.scan_policy_tone = QString::from(policy_tone.as_str());
            rust.scan_lines = qsl_snap(lines);
            rust.preview_identifier = QString::from(snap.preview.identifier.as_str());
            rust.preview_loading = snap.preview.loading;
            rust.preview_error = QString::from(snap.preview.error.as_str());
            rust.preview_text = QString::from(snap.preview.text.as_str());
            rust.toast = QString::from(snap.toast.as_str());
            rust.refresh_seq = i32::try_from(snap.refresh_seq).unwrap_or(i32::MAX);
            rust.last_write_call = QString::from(snap.last_write_call.as_str());
            rust.last_write_body = QString::from(snap.last_write_body.as_str());
        });
        self.as_mut().skills_changed();
    }

    pub fn activate(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .activate(&profile_id.to_string());
        self.as_mut().skills_changed();
    }

    pub fn refresh(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.refresh();
        self.as_mut().skills_changed();
    }

    pub fn set_view(mut self: Pin<&mut Self>, view: &QString) {
        self.as_ref().rust().engine.set_view(&view.to_string());
        self.as_mut().skills_changed();
    }

    pub fn set_search_query(mut self: Pin<&mut Self>, query: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_search_query(&query.to_string());
        self.as_mut().skills_changed();
    }

    pub fn set_status_filter(mut self: Pin<&mut Self>, status: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_status_filter(&status.to_string());
        self.as_mut().skills_changed();
    }

    pub fn set_category_filter(mut self: Pin<&mut Self>, category: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_category_filter(&category.to_string());
        self.as_mut().skills_changed();
    }

    pub fn set_source_filter(mut self: Pin<&mut Self>, source: &QString) {
        self.as_ref()
            .rust()
            .engine
            .set_source_filter(&source.to_string());
        self.as_mut().skills_changed();
    }

    pub fn toggle(mut self: Pin<&mut Self>, name: &QString, enabled: bool) {
        self.as_ref()
            .rust()
            .engine
            .toggle(&name.to_string(), enabled);
        self.as_mut().skills_changed();
    }

    pub fn set_locked(mut self: Pin<&mut Self>, name: &QString, locked: bool) {
        self.as_ref()
            .rust()
            .engine
            .set_locked(&name.to_string(), locked);
        self.as_mut().skills_changed();
    }

    pub fn open_editor(mut self: Pin<&mut Self>, name: &QString) {
        self.as_ref().rust().engine.open_editor(&name.to_string());
        self.as_mut().skills_changed();
    }

    pub fn editor_set_text(mut self: Pin<&mut Self>, text: &QString) {
        self.as_ref()
            .rust()
            .engine
            .editor_set_text(&text.to_string());
        self.as_mut().skills_changed();
    }

    pub fn save_editor(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.save_editor();
        self.as_mut().skills_changed();
    }

    pub fn close_editor(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.close_editor();
        self.as_mut().skills_changed();
    }

    pub fn request_uninstall(mut self: Pin<&mut Self>, name: &QString) {
        self.as_ref()
            .rust()
            .engine
            .request_uninstall(&name.to_string());
        self.as_mut().skills_changed();
    }

    pub fn cancel_uninstall(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.cancel_uninstall();
        self.as_mut().skills_changed();
    }

    pub fn confirm_uninstall(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.confirm_uninstall();
        self.as_mut().skills_changed();
    }

    pub fn hub_search(mut self: Pin<&mut Self>, query: &QString) {
        self.as_ref().rust().engine.hub_search(&query.to_string());
        self.as_mut().skills_changed();
    }

    pub fn load_hub_sources(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.load_hub_sources();
        self.as_mut().skills_changed();
    }

    pub fn scan(mut self: Pin<&mut Self>, identifier: &QString) {
        self.as_ref().rust().engine.scan(&identifier.to_string());
        self.as_mut().skills_changed();
    }

    pub fn clear_scan(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.clear_scan();
        self.as_mut().skills_changed();
    }

    pub fn preview(mut self: Pin<&mut Self>, identifier: &QString) {
        self.as_ref().rust().engine.preview(&identifier.to_string());
        self.as_mut().skills_changed();
    }

    pub fn clear_preview(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.clear_preview();
        self.as_mut().skills_changed();
    }

    pub fn install(mut self: Pin<&mut Self>, identifier: &QString) {
        self.as_ref().rust().engine.install(&identifier.to_string());
        self.as_mut().skills_changed();
    }

    pub fn update_all(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.update_all();
        self.as_mut().skills_changed();
    }

    pub fn start_skills_fixture(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture();
        self.as_mut().skills_changed();
    }

    // ── helper (GUI thread only) ─────────────────────────────────────────

    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut SkillsRust)) {
        f(self.as_mut().rust_mut().get_mut());
    }
}
