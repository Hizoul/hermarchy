//! Card T8 Chat bridge — the QObject wiring the chat engine into QML.
//!
//! Split mirrors T6/T7 (shell.rs / qobjects.rs): ALL logic lives in the
//! Qt-free engine ([`crate::chat`] reducer + [`crate::chat_engine`] task);
//! this file only binds engine snapshots to Qt properties and forwards
//! GUI-side commands. The transcript model renders from the card-decided
//! PARALLEL QStringList properties (`rowIds`/`rowKinds`/`rowTexts`/
//! `rowStatuses`) — a Repeater/ListView reads `rowIds` as its model and
//! indexes the other three per row (cxx-qt 0.10 has no list-model surface;
//! protocol-notes decision).
//!
//! Secrets discipline: nothing here logs; composer text goes straight into
//! the engine (store writes on its side), never anywhere else.

use core::pin::Pin;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QString, QStringList};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::chat::ChatSnapshot;
use crate::chat_engine::ChatEngine;
use crate::chat_export::{self, ExportFile};
use crate::drafts::{DraftStore, default_drafts_path};

/// Chatsmoke verdict statics — consumed by main.rs after the event loop
/// exits (SELFTEST_* pattern from shell.rs). No secrets ever ride here.
pub static CHATSMOKE_DONE: AtomicBool = AtomicBool::new(false);
pub static CHATSMOKE_FAILED: AtomicBool = AtomicBool::new(false);
pub static CHATSMOKE_REPORT: Mutex<String> = Mutex::new(String::new());

/// The bridge definition for the chat QObject.
#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        /// A Qt Core UTF-16 string.
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qstringlist.h");
        /// A Qt Core list of strings (transcript rows + session registry).
        type QStringList = cxx_qt_lib::QStringList;
    }

    extern "RustQt" {
        /// Chat state + the engine handle (card T8).
        #[qobject]
        #[qml_element]
        // ── transcript: parallel append-only model (protocol-notes) ──
        #[qproperty(QStringList, row_ids, cxx_name = "rowIds", READ, NOTIFY = chat_changed)]
        #[qproperty(QStringList, row_kinds, cxx_name = "rowKinds", READ, NOTIFY = chat_changed)]
        #[qproperty(QStringList, row_texts, cxx_name = "rowTexts", READ, NOTIFY = chat_changed)]
        // Card Q4: one JSON array of code-block plain texts per row (parallel
        // to rowIds); the source for the next card's "copy code" buttons.
        #[qproperty(QStringList, row_code_blocks, cxx_name = "rowCodeBlocks", READ, NOTIFY = chat_changed)]
        // Card Q5: parallel per-row plain text (COPY source), epoch-ms
        // timestamps (QML formats HH:MM locally), and reasoning traces.
        #[qproperty(QStringList, row_raws, cxx_name = "rowRaws", READ, NOTIFY = chat_changed)]
        #[qproperty(QStringList, row_times, cxx_name = "rowTimes", READ, NOTIFY = chat_changed)]
        #[qproperty(QStringList, row_reasonings, cxx_name = "rowReasonings", READ, NOTIFY = chat_changed)]
        // mobile #459: per-row host image path of a tool result ("" = none).
        #[qproperty(QStringList, row_image_paths, cxx_name = "rowImagePaths", READ, NOTIFY = chat_changed)]
        // Tool rows: the command (or, while running, the live preview line);
        // "" for other rows. Computed in Rust so QML stays a dumb view.
        #[qproperty(QStringList, row_details, cxx_name = "rowDetails", READ, NOTIFY = chat_changed)]
        // Non-shell tool rows: the finished result text (chat_rows::tool_result_text);
        // "" while running or for other rows.
        #[qproperty(QStringList, row_results, cxx_name = "rowResults", READ, NOTIFY = chat_changed)]
        // Shell tool rows: the command block as JSON (`{cmds,out,exit,more}`,
        // see chat_terminal::TerminalView::to_json); "" for other rows.
        #[qproperty(QStringList, row_terminals, cxx_name = "rowTerminals", READ, NOTIFY = chat_changed)]
        // mobile #1696: per-row JSON array of resolved `MEDIA:` files
        // ([{url,name,image}]; "[]" = none), parallel to rowIds.
        #[qproperty(QStringList, row_media, cxx_name = "rowMedia", READ, NOTIFY = chat_changed)]
        #[qproperty(
            QStringList,
            row_statuses,
            cxx_name = "rowStatuses",
            READ,
            NOTIFY = chat_changed
        )]
        // ── session identity ──
        #[qproperty(bool, active, READ, NOTIFY = chat_changed)]
        #[qproperty(QString, stored_id, cxx_name = "storedId", READ, NOTIFY = chat_changed)]
        #[qproperty(QString, title, READ, NOTIFY = chat_changed)]
        #[qproperty(QStringList, session_ids, cxx_name = "sessionIds", READ, NOTIFY = chat_changed)]
        #[qproperty(
            QStringList,
            session_titles,
            cxx_name = "sessionTitles",
            READ,
            NOTIFY = chat_changed
        )]
        // ── gateway + turn state ──
        #[qproperty(QString, gateway_label, cxx_name = "gatewayLabel", READ, NOTIFY = chat_changed)]
        #[qproperty(bool, can_submit, cxx_name = "canSubmit", READ, NOTIFY = chat_changed)]
        #[qproperty(bool, turning, READ, NOTIFY = chat_changed)]
        #[qproperty(QString, status_label, cxx_name = "statusLabel", READ, NOTIFY = chat_changed)]
        #[qproperty(QString, thinking_label, cxx_name = "thinkingLabel", READ, NOTIFY = chat_changed)]
        // ── error surface (stale flag drives the connect affordance) ──
        #[qproperty(QString, error, READ, NOTIFY = chat_changed)]
        #[qproperty(
            bool,
            error_auth_stale,
            cxx_name = "errorAuthStale",
            READ,
            NOTIFY = chat_changed
        )]
        #[qproperty(
            bool,
            error_offers_new_chat,
            cxx_name = "errorOffersNewChat",
            READ,
            NOTIFY = chat_changed
        )]
        // ── processes panel (E1.3): the panel's OWN parallel set — separate
        // from the transcript row* vectors (locked architecture; the two
        // lists can never collide). All notify through the shared
        // chat_changed pump. proc_scoped is "1"/"0" per row (no bool list).
        #[qproperty(
            QStringList,
            proc_ids,
            cxx_name = "procIds",
            READ,
            NOTIFY = chat_changed
        )]
        #[qproperty(
            QStringList,
            proc_titles,
            cxx_name = "procTitles",
            READ,
            NOTIFY = chat_changed
        )]
        #[qproperty(
            QStringList,
            proc_statuses,
            cxx_name = "procStatuses",
            READ,
            NOTIFY = chat_changed
        )]
        #[qproperty(
            QStringList,
            proc_details,
            cxx_name = "procDetails",
            READ,
            NOTIFY = chat_changed
        )]
        #[qproperty(
            QStringList,
            proc_tails,
            cxx_name = "procTails",
            READ,
            NOTIFY = chat_changed
        )]
        #[qproperty(
            QStringList,
            proc_scoped,
            cxx_name = "procScoped",
            READ,
            NOTIFY = chat_changed
        )]
        #[qproperty(
            i32,
            proc_running_count,
            cxx_name = "procRunningCount",
            READ,
            NOTIFY = chat_changed
        )]
        // ── approvals + clarify (card Q9): parallel rows, one per pending
        // prompt. prompt_kinds is `approval` | `clarify`; prompt_choices is
        // the offered choices joined by U+001F; prompt_flags holds `p`
        // (always offered), `s` (smart-denied), `f` (free text) per row.
        #[qproperty(QStringList, prompt_ids, cxx_name = "promptIds", READ, NOTIFY = chat_changed)]
        #[qproperty(QStringList, prompt_kinds, cxx_name = "promptKinds", READ, NOTIFY = chat_changed)]
        #[qproperty(QStringList, prompt_titles, cxx_name = "promptTitles", READ, NOTIFY = chat_changed)]
        #[qproperty(QStringList, prompt_details, cxx_name = "promptDetails", READ, NOTIFY = chat_changed)]
        #[qproperty(QStringList, prompt_choices, cxx_name = "promptChoices", READ, NOTIFY = chat_changed)]
        #[qproperty(QStringList, prompt_flags, cxx_name = "promptFlags", READ, NOTIFY = chat_changed)]
        // Q10: display text per choice (same U+001F join as prompt_choices)
        // and the smart-denied hint (empty when none).
        #[qproperty(QStringList, prompt_labels, cxx_name = "promptLabels", READ, NOTIFY = chat_changed)]
        #[qproperty(QStringList, prompt_hints, cxx_name = "promptHints", READ, NOTIFY = chat_changed)]
        // Card Q10b: per batch-clarify row, the JSON the block lays out
        // (progress + one object per question; empty for other rows).
        #[qproperty(QStringList, prompt_questions, cxx_name = "promptQuestions", READ, NOTIFY = chat_changed)]
        // ── token meter (E4.6): pre-formatted label/value pairs + the
        // meter-local failure flag. Parallel lists, like the transcript rows.
        #[qproperty(
            QStringList,
            usage_labels,
            cxx_name = "usageLabels",
            READ,
            NOTIFY = chat_changed
        )]
        #[qproperty(
            QStringList,
            usage_values,
            cxx_name = "usageValues",
            READ,
            NOTIFY = chat_changed
        )]
        #[qproperty(bool, usage_unavailable, cxx_name = "usageUnavailable", READ, NOTIFY = chat_changed)]
        // The composer toolbar's model label (empty until a model is known).
        #[qproperty(QString, session_model, cxx_name = "sessionModel", READ, NOTIFY = chat_changed)]
        // QoL: the label the header shows (session, else a pending pick, else the
        // configured default) and whether it is only the configured default.
        #[qproperty(QString, model_label, cxx_name = "modelLabel", READ, NOTIFY = chat_changed)]
        #[qproperty(bool, model_is_default, cxx_name = "modelIsDefault", READ, NOTIFY = chat_changed)]
        // Q23: the reasoning side of the composer pill. `reasoningLevel` is the
        // wire level ("" when unknown); `reasoningLabel` is the pill text;
        // `reasoningSupported` false disables the side ("No reasoning").
        #[qproperty(QString, reasoning_level, cxx_name = "reasoningLevel", READ, NOTIFY = chat_changed)]
        #[qproperty(QString, reasoning_label, cxx_name = "reasoningLabel", READ, NOTIFY = chat_changed)]
        #[qproperty(bool, reasoning_supported, cxx_name = "reasoningSupported", READ, NOTIFY = chat_changed)]
        #[qproperty(bool, reasoning_pending, cxx_name = "reasoningPending", READ, NOTIFY = chat_changed)]
        #[qproperty(QString, reasoning_hint, cxx_name = "reasoningHint", READ, NOTIFY = chat_changed)]
        // Q23: "kind#n" per picker request (`/model`, `/reasoning` typed). The
        // screen opens the picker when the value changes; "" until a request.
        #[qproperty(QString, picker_request, cxx_name = "pickerRequest", READ, NOTIFY = chat_changed)]
        // A session switch is loading its history: the transcript is cleared
        // and the screen shows the loading state until the new rows arrive.
        #[qproperty(bool, loading, READ, NOTIFY = chat_changed)]
        // ── chatsmoke mode (the offscreen driver attaches on it) ──
        #[qproperty(bool, chatsmoke, READ, NOTIFY = chat_changed)]
        // ── chat export: the save dialog's starting file URL (folder +
        // the gateway's suggested name). Empty when no export is waiting.
        #[qproperty(QString, export_url, cxx_name = "exportUrl", READ, NOTIFY = chat_changed)]
        // ── Q6 session switcher + composer: the bridge's own parallel data.
        // session_updated: epoch-ms strings parallel to sessionIds (the
        // switcher's relative times). composer_recalled: the Up/Down history
        // walk is active (the composer forwards Up/Down while it is).
        #[qproperty(
            QStringList,
            session_updated,
            cxx_name = "sessionUpdated",
            READ,
            NOTIFY = chat_changed
        )]
        #[qproperty(bool, composer_recalled, cxx_name = "composerRecalled", READ, NOTIFY = chat_changed)]
        type Chat = super::ChatRust;

        /// Shared property-change notification for every property above.
        #[qsignal]
        #[cxx_name = "chatChanged"]
        fn chat_changed(self: Pin<&mut Self>);

        /// The chatsmoke driver wrote its verdict; QML forwards this to
        /// `Qt.quit()` so main.rs can consume the `CHATSMOKE_*` statics.
        #[qsignal]
        #[cxx_name = "chatsmokeFinish"]
        fn chatsmoke_finish(self: Pin<&mut Self>);

        /// A finished export is waiting: QML opens the save dialog at
        /// `exportUrl`, then calls `saveExport` with the chosen file.
        #[qsignal]
        #[cxx_name = "exportReady"]
        fn export_ready(self: Pin<&mut Self>);

        /// Chat menu "Export": request `session.export` for the active
        /// session. The result arrives as `exportReady`.
        #[qinvokable]
        #[cxx_name = "exportSession"]
        fn export_session(self: Pin<&mut Self>);

        /// Write the waiting export to `url` (a `file://` URL from the
        /// dialog). An empty url drops the export (dialog cancelled).
        /// Returns true when the file was written.
        #[qinvokable]
        #[cxx_name = "saveExport"]
        fn save_export(self: Pin<&mut Self>, url: &QString) -> bool;

        /// Snapshot pump: drains engine snapshots onto the properties (the
        /// main.qml Timer calls it; all Qt mutations stay on the GUI thread).
        #[qinvokable]
        #[cxx_name = "pumpChats"]
        fn pump_chats(self: Pin<&mut Self>);

        /// Composer submission. Shift+Enter was resolved in QML; the
        /// bridge decides steer-vs-submit from the live `turning` mirror
        /// (the engine re-checks the streaming state before steering).
        #[qinvokable]
        fn send(self: Pin<&mut Self>, text: &QString);

        /// Composer Queue key (card t_aaa23a8e): hold the text until the
        /// running turn ends; idle, it is sent at once.
        #[qinvokable]
        fn queue(self: Pin<&mut Self>, text: &QString);

        /// Seal the streamed partial immediately, let the gateway's
        /// turn-end sentinel close the turn (fixture: canned sentinel).
        #[qinvokable]
        fn interrupt(self: Pin<&mut Self>);

        /// Drop the current session bound state (the next send creates a
        /// fresh session; the old one stays in the registry).
        #[qinvokable]
        #[cxx_name = "newSession"]
        fn new_session(self: Pin<&mut Self>);

        /// Switch to a stored session id (resume + canonical merge).
        #[qinvokable]
        #[cxx_name = "openSession"]
        fn open_session(self: Pin<&mut Self>, session_id: &QString);

        /// Attach to a saved connection profile (empty id = the selected
        /// profile; secrets never cross this boundary).
        #[qinvokable]
        fn activate(self: Pin<&mut Self>, profile_id: &QString);

        /// (Re)load the session registry from the store.
        #[qinvokable]
        #[cxx_name = "reloadSessions"]
        fn reload_sessions(self: Pin<&mut Self>);

        /// --chatsmoke only: canned fixture gateway, in-memory (no sockets,
        /// no stores).
        #[qinvokable]
        #[cxx_name = "startFixture"]
        fn start_fixture(self: Pin<&mut Self>);

        /// Chatsmoke driver's verdict (ChatSmoke.qml; never called in
        /// normal runs). First call wins — a late watchdog cannot overwrite.
        #[qinvokable]
        #[cxx_name = "finishChatsmoke"]
        fn finish_chatsmoke(self: Pin<&mut Self>, failed: bool, report: &QString);

        // ── processes panel (E1.3) ─────────────────────────────────────────

        /// Panel open / storedId change: pull the active session's
        /// `process.list` snapshot (explicit + event-driven triggers only —
        /// no cadence; locked architecture).
        #[qinvokable]
        #[cxx_name = "refreshProcesses"]
        fn refresh_processes(self: Pin<&mut Self>);

        /// Kill one background process (the row's stable process id).
        #[qinvokable]
        #[cxx_name = "killProcess"]
        fn kill_process(self: Pin<&mut Self>, process_id: &QString);

        /// Stop-all — the full `/stop` parity: interrupt + global
        /// `process.stop` `{}`.
        #[qinvokable]
        #[cxx_name = "stopAllProcesses"]
        fn stop_all_processes(self: Pin<&mut Self>);

        /// Approvals + clarify (card Q9). `choice` must be one the approval
        /// offers; a failed send surfaces as a notice and the card stays.
        #[qinvokable]
        #[cxx_name = "answerApproval"]
        fn answer_approval(self: Pin<&mut Self>, prompt_id: &QString, choice: &QString);

        /// Answer a clarify question with free text or one of its choices.
        #[qinvokable]
        #[cxx_name = "answerClarify"]
        fn answer_clarify(self: Pin<&mut Self>, prompt_id: &QString, text: &QString);

        /// Card Q10b batch clarify: pick or unpick a choice of one question
        /// (single-select holds one, multi-select toggles).
        #[qinvokable]
        #[cxx_name = "toggleClarifyChoice"]
        fn toggle_clarify_choice(
            self: Pin<&mut Self>,
            prompt_id: &QString,
            qid: &QString,
            choice: &QString,
        );

        /// Card Q10b batch clarify: the typed draft of one question.
        #[qinvokable]
        #[cxx_name = "setClarifyText"]
        fn set_clarify_text(
            self: Pin<&mut Self>,
            prompt_id: &QString,
            qid: &QString,
            text: &QString,
        );

        /// Card Q10b: submit every answer as one reply (refused while any
        /// open question is unanswered).
        #[qinvokable]
        #[cxx_name = "submitClarify"]
        fn submit_clarify(self: Pin<&mut Self>, prompt_id: &QString);

        /// Card Q10b: dismiss the clarify (the empty answer, no reply text).
        #[qinvokable]
        #[cxx_name = "dismissClarify"]
        fn dismiss_clarify(self: Pin<&mut Self>, prompt_id: &QString);

        /// --chatsmoke: emit the canned approval + clarify pair.
        #[qinvokable]
        #[cxx_name = "startFixturePrompts"]
        fn start_fixture_prompts(self: Pin<&mut Self>);

        /// --screenshot chat --auth-stale: raise the auth-expired banner state.
        #[qinvokable]
        #[cxx_name = "startFixtureAuthStale"]
        fn start_fixture_auth_stale(self: Pin<&mut Self>);

        /// --chatsmoke/tests only: the fixture wire log — one
        /// `<method> <params json>` line per canned process op; the
        /// offscreen leg's proof of the exact wire shapes. Empty in
        /// production runs.
        #[qinvokable]
        #[cxx_name = "fixtureOps"]
        fn fixture_ops(self: Pin<&mut Self>) -> QString;

        // ── Q6 composer: Up/Down recall walk over this session's user rows ──

        /// Step back to an older user message; empty when there is none.
        #[qinvokable]
        #[cxx_name = "recallPrevious"]
        fn recall_previous(self: Pin<&mut Self>) -> QString;

        /// Step toward the newest message; past the newest the walk ends
        /// and the composer returns to empty (returns "").
        #[qinvokable]
        #[cxx_name = "recallNext"]
        fn recall_next(self: Pin<&mut Self>) -> QString;

        // ── Q6 per-session drafts (keyed by session id, "" = new chat) ──

        /// Store the composer text as the draft for `key` (empty clears it).
        #[qinvokable]
        #[cxx_name = "setDraft"]
        fn set_draft(self: Pin<&mut Self>, key: &QString, text: &QString);

        /// The saved draft for `key` ("" when none).
        #[qinvokable]
        fn draft(&self, key: &QString) -> QString;

        /// Q11 slash popup: the autocomplete rows for the composer text as a
        /// JSON array of {name, args, desc} ("[]" when the text is no command
        /// prefix). Ranking lives in the Rust `slash` module.
        #[qinvokable]
        #[cxx_name = "slashSuggest"]
        fn slash_suggest(&self, text: &QString) -> QString;

        /// Q23 model picker rows for the filter text: a JSON array of
        /// {provider, provider_name, model, cues} (`chat_model::model_rows`).
        #[qinvokable]
        #[cxx_name = "modelPickerRows"]
        fn model_picker_rows(&self, query: &QString) -> QString;

        /// Q23 reasoning picker rows: a JSON array of {level, label} for the
        /// levels the session model offers ("[]" when it takes no reasoning).
        #[qinvokable]
        #[cxx_name = "reasoningLevelsJson"]
        fn reasoning_levels_json(&self) -> QString;

        /// Q23: switch the session model to the picker's choice (`config.set`).
        #[qinvokable]
        #[cxx_name = "setSessionModel"]
        fn set_session_model(&self, provider: &QString, model: &QString);

        /// Q23: write the reasoning level the picker chose (session scope).
        #[qinvokable]
        #[cxx_name = "setReasoning"]
        fn set_reasoning(&self, level: &QString);

        /// Q23: refresh the model catalog (the picker calls it when it opens).
        #[qinvokable]
        #[cxx_name = "refreshModelCatalog"]
        fn refresh_model_catalog(&self);

        /// Q10: the chat command a key event maps to in the registry while
        /// a prompt is pending ("" when none). Used by the chatsmoke.
        #[qinvokable]
        #[cxx_name = "matchChatKey"]
        fn match_chat_key(&self, key: i32, mods: i32, text: &QString) -> QString;

        /// Card t_1f7cf180: the question section a Tab (step 1) or Shift+Tab
        /// (step -1) lands on, for prompt row `index`. `from` is the focused
        /// section (-1 outside them). -1 when no question can take focus.
        #[qinvokable]
        #[cxx_name = "promptSectionStep"]
        fn prompt_section_step(&self, index: i32, from: i32, step: i32) -> i32;

        /// Card t_1f7cf180: the choice text an Alt+digit answers for prompt
        /// row `index` and section `section` (-1 = first open question).
        /// Empty when the digit names no offered choice.
        #[qinvokable]
        #[cxx_name = "promptChoiceAt"]
        fn prompt_choice_at(&self, index: i32, section: i32, digit: i32) -> QString;

        /// Card t_9605dcfa: the Alt+digit range the choice row names for prompt
        /// row `index` ("Alt+1–4"), derived from the same bound that answers
        /// the digits. Empty when the prompt offers no choices.
        #[qinvokable]
        #[cxx_name = "promptChoiceKeys"]
        fn prompt_choice_keys(&self, index: i32) -> QString;

        /// Card t_1f7cf180: Space may toggle the choice of this section.
        #[qinvokable]
        #[cxx_name = "promptCanToggle"]
        fn prompt_can_toggle(&self, index: i32, section: i32) -> bool;

        /// Card t_1f7cf180: Ctrl+Enter may submit this prompt (complete batch).
        #[qinvokable]
        #[cxx_name = "promptCanSubmit"]
        fn prompt_can_submit(&self, index: i32) -> bool;

        /// Card t_1f7cf180: Esc may return focus from this section to the block.
        #[qinvokable]
        #[cxx_name = "promptCanLeave"]
        fn prompt_can_leave(&self, index: i32, section: i32) -> bool;
    }
}

/// Rust state behind the `Chat` QObject. Property fields ARE the storage.
pub struct ChatRust {
    row_ids: QStringList,
    row_kinds: QStringList,
    row_texts: QStringList,
    row_code_blocks: QStringList,
    row_raws: QStringList,
    row_times: QStringList,
    row_reasonings: QStringList,
    row_image_paths: QStringList,
    row_details: QStringList,
    row_media: QStringList,
    row_terminals: QStringList,
    row_results: QStringList,
    row_statuses: QStringList,
    active: bool,
    stored_id: QString,
    title: QString,
    session_ids: QStringList,
    session_titles: QStringList,
    gateway_label: QString,
    can_submit: bool,
    turning: bool,
    status_label: QString,
    thinking_label: QString,
    error: QString,
    error_auth_stale: bool,
    error_offers_new_chat: bool,
    proc_ids: QStringList,
    proc_titles: QStringList,
    proc_statuses: QStringList,
    proc_details: QStringList,
    proc_tails: QStringList,
    proc_scoped: QStringList,
    proc_running_count: i32,
    prompt_ids: QStringList,
    prompt_kinds: QStringList,
    prompt_titles: QStringList,
    prompt_details: QStringList,
    prompt_choices: QStringList,
    prompt_flags: QStringList,
    prompt_labels: QStringList,
    prompt_hints: QStringList,
    prompt_questions: QStringList,
    /// Card t_1f7cf180: the typed prompt kinds behind the rows above, for the
    /// keyboard queries (`promptChoiceAt` and friends). Not a Qt property.
    prompt_models: Vec<crate::chat_prompts::PromptKind>,
    usage_labels: QStringList,
    usage_values: QStringList,
    usage_unavailable: bool,
    export_url: QString,
    session_model: QString,
    model_label: QString,
    model_is_default: bool,
    reasoning_level: QString,
    reasoning_label: QString,
    reasoning_supported: bool,
    reasoning_pending: bool,
    reasoning_hint: QString,
    picker_request: QString,
    /// Q23: the offered levels for the reasoning picker (not a Qt property).
    reasoning_rule: crate::chat_model::ReasoningRule,
    loading: bool,
    chatsmoke: bool,
    /// Owned chat engine (tokio sidecar + mpsc snapshot endpoint).
    engine: ChatEngine,
    /// Snapshot channel drained by `pump_chats` on the GUI thread.
    engine_rx: Arc<Mutex<std::sync::mpsc::Receiver<ChatSnapshot>>>,
    /// Q6: the switcher's epoch-ms strings (parallel to session_ids).
    session_updated: QStringList,
    /// Q6: the Up/Down walk is active.
    composer_recalled: bool,
    /// Q6: this session's user messages, oldest first (plain text).
    recall_texts: Vec<String>,
    /// Q6: steps back from the newest user message (None = not recalling).
    recall_back: Option<usize>,
    /// Q6: per-session composer drafts (persisted unless smoke/screenshot).
    drafts: DraftStore,
    /// Chat export waiting for the save dialog (not a Qt property).
    pending_export: Option<ExportFile>,
}

impl Default for ChatRust {
    fn default() -> Self {
        let engine = ChatEngine::new();
        let engine_rx = engine.receiver();
        // --screenshot shares the fixture gating: the chat page must not
        // activate a real gateway while the canned fixture is armed.
        let chatsmoke = std::env::args().any(|arg| arg == "--chatsmoke" || arg == "--screenshot");
        // Smoke and screenshot runs never touch the user's drafts file.
        let drafts = if chatsmoke {
            DraftStore::in_memory()
        } else {
            default_drafts_path()
                .map(DraftStore::load)
                .unwrap_or_else(DraftStore::in_memory)
        };
        Self {
            row_ids: QStringList::default(),
            row_kinds: QStringList::default(),
            row_texts: QStringList::default(),
            row_code_blocks: QStringList::default(),
            row_raws: QStringList::default(),
            row_times: QStringList::default(),
            row_reasonings: QStringList::default(),
            row_image_paths: QStringList::default(),
            row_details: QStringList::default(),
            row_terminals: QStringList::default(),
            row_results: QStringList::default(),
            row_media: QStringList::default(),
            row_statuses: QStringList::default(),
            active: false,
            stored_id: QString::default(),
            title: QString::default(),
            session_ids: QStringList::default(),
            session_titles: QStringList::default(),
            // The initial gateway label matches the engine's own start
            // value (EngineTask::gateway_label init).
            gateway_label: QString::from("disconnected"),
            can_submit: false,
            turning: false,
            status_label: QString::default(),
            thinking_label: QString::default(),
            error: QString::default(),
            error_auth_stale: false,
            error_offers_new_chat: false,
            proc_ids: QStringList::default(),
            proc_titles: QStringList::default(),
            proc_statuses: QStringList::default(),
            proc_details: QStringList::default(),
            proc_tails: QStringList::default(),
            proc_scoped: QStringList::default(),
            proc_running_count: 0,
            prompt_ids: QStringList::default(),
            prompt_models: Vec::new(),
            prompt_kinds: QStringList::default(),
            prompt_titles: QStringList::default(),
            prompt_details: QStringList::default(),
            prompt_choices: QStringList::default(),
            prompt_flags: QStringList::default(),
            prompt_labels: QStringList::default(),
            prompt_hints: QStringList::default(),
            prompt_questions: QStringList::default(),
            usage_labels: QStringList::default(),
            usage_values: QStringList::default(),
            usage_unavailable: false,
            export_url: QString::default(),
            pending_export: None,
            session_model: QString::default(),
            model_label: QString::default(),
            model_is_default: false,
            reasoning_level: QString::default(),
            reasoning_label: QString::from("Default"),
            reasoning_supported: true,
            reasoning_pending: false,
            reasoning_hint: QString::default(),
            picker_request: QString::default(),
            reasoning_rule: crate::chat_model::reasoning_rule(None),
            loading: false,
            chatsmoke,
            engine,
            engine_rx,
            session_updated: QStringList::default(),
            composer_recalled: false,
            recall_texts: Vec::new(),
            recall_back: None,
            drafts,
        }
    }
}

impl qobject::Chat {
    // ── invokables ───────────────────────────────────────────────────────

    /// Drain queued engine snapshots onto the properties. Snapshots are
    /// cumulative full states, so only the newest one is applied — the
    /// intermediate ones collapse at the frame level (protocol-notes delta
    /// vs mobile's per-buffer throttle: one batch per pump).
    pub fn pump_chats(mut self: Pin<&mut Self>) {
        let newest = {
            let rx = self.as_ref().rust().engine_rx.clone();
            let guard = rx.lock().expect("chat engine receiver mutex poisoned");
            let mut last: Option<ChatSnapshot> = None;
            let mut exported: Option<ExportFile> = None;
            while let Ok(mut snapshot) = guard.try_recv() {
                // An export rides exactly one snapshot: keep it even when a
                // newer snapshot coalesces over it.
                if let Some(file) = snapshot.export.take() {
                    exported = Some(file);
                }
                last = Some(snapshot);
            }
            last.map(|snapshot| (snapshot, exported))
        };
        let Some((mut snapshot, exported)) = newest else {
            return;
        };
        // Switch gate: rows (and the identity they belong to) show only for
        // the newest switch once its load finished. A snapshot from an older
        // switch, or from a load still in flight, keeps the cleared transcript.
        let loaded =
            !snapshot.loading && snapshot.rows_gen == self.as_ref().rust().engine.switch_gen();
        if !loaded {
            snapshot.rows.clear();
            snapshot.stored_id.clear();
            snapshot.title.clear();
        }
        let gateway_label = snapshot.gateway_label;
        self.as_mut().rust_set(|rust| {
            rust.row_ids = qsl(snapshot.rows.iter().map(|r| r.id.clone()));
            rust.row_kinds = qsl(snapshot.rows.iter().map(|r| r.kind.to_owned()));
            rust.row_texts = qsl(snapshot.rows.iter().map(|r| r.text.clone()));
            rust.row_code_blocks = qsl(snapshot.rows.iter().map(|r| {
                serde_json::to_string(&r.code_blocks).unwrap_or_else(|_| "[]".to_owned())
            }));
            rust.row_statuses = qsl(snapshot.rows.iter().map(|r| r.status.to_owned()));
            rust.row_raws = qsl(snapshot.rows.iter().map(|r| r.raw.clone()));
            rust.row_times = qsl(snapshot.rows.iter().map(|r| r.timestamp.to_string()));
            rust.row_reasonings = qsl(snapshot.rows.iter().map(|r| r.reasoning.clone()));
            rust.row_image_paths = qsl(snapshot.rows.iter().map(|r| r.image_path.clone()));
            rust.row_details = qsl(snapshot.rows.iter().map(|r| {
                if r.status == crate::chat::STATUS_RUNNING && !r.preview.is_empty() {
                    r.preview.clone()
                } else {
                    r.detail.clone()
                }
            }));
            rust.row_results = qsl(snapshot.rows.iter().map(|r| {
                if r.kind == crate::chat::KIND_TOOL && r.terminal.is_none() {
                    crate::chat::tool_result_text(&r.raw)
                } else {
                    String::new()
                }
            }));
            rust.row_terminals = qsl(snapshot
                .rows
                .iter()
                .map(|r| r.terminal.as_ref().map(|t| t.to_json()).unwrap_or_default()));
            rust.row_media = qsl(snapshot
                .rows
                .iter()
                .map(|r| serde_json::to_string(&r.media).unwrap_or_else(|_| "[]".to_owned())));
            rust.active = snapshot.active;
            rust.stored_id = QString::from(snapshot.stored_id.as_str());
            rust.title = QString::from(snapshot.title.as_str());
            rust.session_ids = qsl(snapshot.sessions.iter().map(|s| s.session_id.clone()));
            rust.session_titles = qsl(snapshot.sessions.iter().map(|s| s.title.clone()));
            rust.session_updated = qsl(snapshot.sessions.iter().map(|s| s.updated_at.to_string()));
            // Q6 recall history: this session's user messages, oldest first.
            rust.recall_texts = snapshot
                .rows
                .iter()
                .filter(|r| r.kind == crate::chat::KIND_USER)
                .map(|r| {
                    if r.raw.is_empty() {
                        r.text.clone()
                    } else {
                        r.raw.clone()
                    }
                })
                .collect();
            rust.gateway_label = QString::from(gateway_label);
            rust.can_submit = snapshot.can_submit;
            rust.turning = snapshot.turning;
            rust.status_label = QString::from(snapshot.status_label.as_str());
            rust.thinking_label = QString::from(snapshot.thinking_label.as_str());
            rust.error = QString::from(snapshot.error.as_str());
            rust.error_auth_stale = snapshot.error_auth_stale;
            rust.error_offers_new_chat = snapshot.error_offers_new_chat;
            // Processes panel (E1.3): the panel's own parallel set.
            rust.proc_ids = qsl(snapshot.processes.iter().map(|p| p.process_id.clone()));
            rust.proc_titles = qsl(snapshot.processes.iter().map(|p| p.title.clone()));
            rust.proc_statuses = qsl(snapshot.processes.iter().map(|p| p.status.clone()));
            rust.proc_details = qsl(snapshot.processes.iter().map(|p| p.detail.clone()));
            rust.proc_tails = qsl(snapshot.processes.iter().map(|p| p.tail.clone()));
            rust.proc_scoped = qsl(snapshot.processes.iter().map(|p| {
                if p.scoped {
                    "1".to_owned()
                } else {
                    "0".to_owned()
                }
            }));
            rust.proc_running_count =
                i32::try_from(snapshot.proc_running_count).unwrap_or(i32::MAX);
            // Approvals + clarify (card Q9): one parallel row per prompt.
            let prompts = &snapshot.prompts;
            rust.prompt_ids = qsl(prompts.iter().map(|p| p.id.clone()));
            rust.prompt_models = prompts.iter().map(|p| p.kind.clone()).collect();
            rust.prompt_kinds = qsl(prompts
                .iter()
                .map(|p| prompt_kind_label(&p.kind).to_owned()));
            rust.prompt_titles = qsl(prompts.iter().map(|p| prompt_title(&p.kind)));
            rust.prompt_details = qsl(prompts.iter().map(|p| prompt_detail(&p.kind)));
            rust.prompt_choices = qsl(prompts.iter().map(|p| prompt_choices(&p.kind)));
            rust.prompt_flags = qsl(prompts.iter().map(|p| prompt_flags(&p.kind)));
            rust.prompt_labels = qsl(prompts.iter().map(|p| prompt_labels(&p.kind)));
            rust.prompt_hints = qsl(prompts.iter().map(|p| prompt_hint(&p.kind)));
            rust.prompt_questions = qsl(prompts
                .iter()
                .map(|p| crate::chat_prompts::batch_questions_json(&p.kind)));
            // Token meter (E4.6): rows are empty until the first successful
            // session.usage; the failure flag never touches the transcript.
            rust.usage_labels = qsl(snapshot.usage.rows.iter().map(|(label, _)| label.clone()));
            rust.usage_values = qsl(snapshot.usage.rows.iter().map(|(_, value)| value.clone()));
            rust.usage_unavailable = snapshot.usage.unavailable;
            rust.session_model =
                QString::from(snapshot.session_model.as_deref().unwrap_or_default());
            rust.model_label = QString::from(snapshot.model_label.as_str());
            rust.model_is_default = snapshot.model_is_default;
            rust.reasoning_level =
                QString::from(snapshot.reasoning.level.as_deref().unwrap_or_default());
            rust.reasoning_label = QString::from(snapshot.reasoning.pill_label().as_str());
            rust.reasoning_supported = snapshot.reasoning.rule.supported;
            rust.reasoning_pending = snapshot.reasoning.pending.is_some();
            rust.reasoning_hint =
                QString::from(crate::chat_model::reasoning_hint(&snapshot.reasoning.rule));
            rust.reasoning_rule = snapshot.reasoning.rule.clone();
            rust.picker_request = QString::from(snapshot.picker_request.as_str());
            rust.loading = !loaded;
        });
        if let Some(file) = exported {
            let url = chat_export::path_to_file_url(
                &chat_export::default_export_dir(home_dir().as_deref()).join(&file.filename),
            );
            self.as_mut().rust_mut().get_mut().pending_export = Some(file);
            self.as_mut()
                .rust_set(|rust| rust.export_url = QString::from(url.as_str()));
            self.as_mut().export_ready();
        }
        self.as_mut().chat_changed();
    }

    /// Chat menu "Export" (mobile `chat_menu_export_chat`).
    pub fn export_session(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.export_session();
        self.as_mut().chat_changed();
    }

    /// Save the waiting export to the dialog's file. Failures land on the
    /// chat error line, like the other chat failures.
    pub fn save_export(mut self: Pin<&mut Self>, url: &QString) -> bool {
        let Some(file) = self.as_mut().rust_mut().get_mut().pending_export.take() else {
            return false;
        };
        let url = url.to_string();
        if url.is_empty() {
            return false;
        }
        let path = chat_export::path_from_file_url(&url);
        let saved = match chat_export::write_export(&path, &file.content) {
            Ok(()) => true,
            Err(e) => {
                let message = format!("Could not save the chat export: {e}");
                self.as_mut()
                    .rust_set(|rust| rust.error = QString::from(message.as_str()));
                false
            }
        };
        self.as_mut().chat_changed();
        saved
    }

    /// Composer Queue key (card t_aaa23a8e): hold the text until the turn ends.
    pub fn queue(self: Pin<&mut Self>, text: &QString) {
        self.as_ref().rust().engine.queue(&text.to_string());
    }

    pub fn send(mut self: Pin<&mut Self>, text: &QString) {
        let steer = self.as_ref().rust().turning;
        self.as_mut().rust_mut().get_mut().end_recall();
        self.as_ref().rust().engine.send(&text.to_string(), steer);
        self.as_mut().chat_changed();
    }

    pub fn interrupt(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.interrupt();
        self.as_mut().chat_changed();
    }

    pub fn new_session(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().get_mut().end_recall();
        self.as_ref().rust().engine.new_session();
        self.as_mut().chat_changed();
    }

    /// Session switch. The old transcript leaves the screen right here, on
    /// click, before the engine has started loading the new history: the
    /// loading state shows until the pump applies the target's rows.
    pub fn open_session(mut self: Pin<&mut Self>, session_id: &QString) {
        self.as_mut().rust_mut().get_mut().end_recall();
        self.as_mut().rust_set(|rust| {
            rust.row_ids = QStringList::default();
            rust.row_kinds = QStringList::default();
            rust.row_texts = QStringList::default();
            rust.row_code_blocks = QStringList::default();
            rust.row_statuses = QStringList::default();
            rust.row_raws = QStringList::default();
            rust.row_times = QStringList::default();
            rust.row_reasonings = QStringList::default();
            rust.row_image_paths = QStringList::default();
            rust.row_details = QStringList::default();
            rust.row_media = QStringList::default();
            rust.row_terminals = QStringList::default();
            rust.row_results = QStringList::default();
            rust.stored_id = QString::default();
            rust.title = QString::default();
            rust.loading = true;
        });
        self.as_ref()
            .rust()
            .engine
            .resume_session(&session_id.to_string());
        self.as_mut().chat_changed();
    }

    pub fn recall_previous(mut self: Pin<&mut Self>) -> QString {
        let text = self.as_mut().rust_mut().get_mut().recall_older();
        self.as_mut().chat_changed();
        QString::from(text.as_str())
    }

    pub fn recall_next(mut self: Pin<&mut Self>) -> QString {
        let text = self.as_mut().rust_mut().get_mut().recall_newer();
        self.as_mut().chat_changed();
        QString::from(text.as_str())
    }

    pub fn set_draft(mut self: Pin<&mut Self>, key: &QString, text: &QString) {
        self.as_mut()
            .rust_mut()
            .get_mut()
            .drafts
            .set(&key.to_string(), &text.to_string());
    }

    pub fn draft(&self, key: &QString) -> QString {
        QString::from(self.rust().drafts.get(&key.to_string()).as_str())
    }

    /// Q23 model picker rows (see `model_picker_rows`).
    pub fn model_picker_rows(&self, query: &QString) -> QString {
        let current = self.rust().model_label.to_string();
        let rows = self.rust().engine.model_rows(&query.to_string(), &current);
        QString::from(serde_json::Value::Array(rows).to_string().as_str())
    }

    /// Q23 reasoning picker rows (see `reasoning_levels_json`).
    pub fn reasoning_levels_json(&self) -> QString {
        let rows = crate::chat_model::level_rows(&self.rust().reasoning_rule);
        QString::from(serde_json::Value::Array(rows).to_string().as_str())
    }

    /// Q23: the picker's model choice.
    pub fn set_session_model(&self, provider: &QString, model: &QString) {
        self.rust()
            .engine
            .set_session_model(&provider.to_string(), &model.to_string());
    }

    /// Q23: the picker's reasoning choice.
    pub fn set_reasoning(&self, level: &QString) {
        self.rust().engine.set_reasoning(&level.to_string());
    }

    /// Q23: refresh the model catalog.
    pub fn refresh_model_catalog(&self) {
        self.rust().engine.refresh_models();
    }

    /// Q11 slash popup rows for the composer text (see `slash_suggest`).
    pub fn slash_suggest(&self, text: &QString) -> QString {
        let rows: Vec<serde_json::Value> = self
            .rust()
            .engine
            .slash_suggest(&text.to_string())
            .into_iter()
            .map(|entry| {
                serde_json::json!({
                    "name": entry.name,
                    "args": entry.args,
                    "desc": entry.desc,
                })
            })
            .collect();
        QString::from(serde_json::Value::Array(rows).to_string().as_str())
    }

    /// Card t_1f7cf180: the typed prompt behind row `index`, or None.
    fn prompt_model(&self, index: i32) -> Option<&crate::chat_prompts::PromptKind> {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.rust().prompt_models.get(i))
    }

    /// Card t_1f7cf180: a section index from QML; negative means none.
    fn section_arg(section: i32) -> Option<usize> {
        usize::try_from(section).ok()
    }

    pub fn prompt_section_step(&self, index: i32, from: i32, step: i32) -> i32 {
        let Some(crate::chat_prompts::PromptKind::Clarify(clarify)) = self.prompt_model(index)
        else {
            return -1;
        };
        if !clarify.batch {
            return -1;
        }
        crate::chat_prompts::section_step(clarify, Self::section_arg(from), step)
            .and_then(|s| i32::try_from(s).ok())
            .unwrap_or(-1)
    }

    pub fn prompt_choice_at(&self, index: i32, section: i32, digit: i32) -> QString {
        let Some(kind) = self.prompt_model(index) else {
            return QString::default();
        };
        let Ok(digit) = u32::try_from(digit) else {
            return QString::default();
        };
        crate::chat_prompts::choice_for_digit(kind, Self::section_arg(section), digit)
            .map(|text| QString::from(text.as_str()))
            .unwrap_or_default()
    }

    pub fn prompt_choice_keys(&self, index: i32) -> QString {
        self.prompt_model(index)
            .map(|kind| QString::from(crate::chat_prompts::prompt_choice_keys(kind).as_str()))
            .unwrap_or_default()
    }

    pub fn prompt_can_toggle(&self, index: i32, section: i32) -> bool {
        let (Some(kind), Some(section)) = (self.prompt_model(index), Self::section_arg(section))
        else {
            return false;
        };
        crate::chat_prompts::can_toggle_section(kind, section)
    }

    pub fn prompt_can_submit(&self, index: i32) -> bool {
        self.prompt_model(index)
            .is_some_and(crate::chat_prompts::can_submit_all)
    }

    pub fn prompt_can_leave(&self, index: i32, section: i32) -> bool {
        self.prompt_model(index).is_some_and(|kind| {
            crate::chat_prompts::can_leave_section(kind, Self::section_arg(section))
        })
    }

    /// Q10: the registry's chat-scope match for one raw key event, as the
    /// chat command QML runs ("" when no chat action matches). The shell
    /// does the same match for real key presses; the chatsmoke uses this
    /// to prove the Alt+Y / Alt+N / Tab scope without a shell.
    pub fn match_chat_key(&self, key: i32, mods: i32, text: &QString) -> QString {
        let text = text.to_string();
        let ctx = crate::shortcuts::MatchCtx {
            palette_open: false,
            switcher_open: false,
            prompt_pending: !self.rust().prompt_ids.is_empty(),
            // The kanban confirm prompt is never open on the chat screen.
            confirm_open: false,
            log_open: false,
            board_filter_open: false,
            // The probe answers for the composer (no transcript focus).
            transcript_focus: false,
            slash_open: false,
            picker_open: false,
            current_screen: crate::shortcuts::SCREENS[0].id,
        };
        let event = crate::shortcuts::KeyEvent {
            key,
            mods,
            text: &text,
        };
        let command = crate::shortcuts::dispatch(&ctx, &event)
            .and_then(|action| crate::shortcuts::chat_command_name(action.action_id))
            .unwrap_or("");
        QString::from(command)
    }

    pub fn activate(mut self: Pin<&mut Self>, profile_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .activate(&profile_id.to_string());
        self.as_mut().chat_changed();
    }

    pub fn reload_sessions(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.reload_sessions();
        self.as_mut().chat_changed();
    }

    pub fn start_fixture(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture();
        self.as_mut().chat_changed();
    }

    pub fn finish_chatsmoke(mut self: Pin<&mut Self>, failed: bool, report: &QString) {
        // First verdict wins (selftest precedent) — a late watchdog cannot
        // overwrite an earlier result.
        if CHATSMOKE_DONE.swap(true, Ordering::SeqCst) {
            return;
        }
        *CHATSMOKE_REPORT.lock().expect("chatsmoke report poisoned") = report.to_string();
        CHATSMOKE_FAILED.store(failed, Ordering::SeqCst);
        self.as_mut().chatsmoke_finish();
    }

    // ── processes panel (E1.3) ─────────────────────────────────────────────

    pub fn refresh_processes(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.refresh_processes();
        self.as_mut().chat_changed();
    }

    pub fn kill_process(mut self: Pin<&mut Self>, process_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .kill_process(&process_id.to_string());
        self.as_mut().chat_changed();
    }

    pub fn stop_all_processes(mut self: Pin<&mut Self>) {
        self.as_ref().rust().engine.stop_all_processes();
        self.as_mut().chat_changed();
    }

    // ── approvals + clarify (card Q9) ──────────────────────────────────────

    pub fn answer_approval(self: Pin<&mut Self>, prompt_id: &QString, choice: &QString) {
        self.as_ref()
            .rust()
            .engine
            .answer_approval(&prompt_id.to_string(), &choice.to_string());
    }

    pub fn answer_clarify(self: Pin<&mut Self>, prompt_id: &QString, text: &QString) {
        self.as_ref()
            .rust()
            .engine
            .answer_clarify(&prompt_id.to_string(), &text.to_string());
    }

    pub fn toggle_clarify_choice(
        self: Pin<&mut Self>,
        prompt_id: &QString,
        qid: &QString,
        choice: &QString,
    ) {
        self.as_ref().rust().engine.toggle_clarify_choice(
            &prompt_id.to_string(),
            &qid.to_string(),
            &choice.to_string(),
        );
    }

    pub fn set_clarify_text(
        self: Pin<&mut Self>,
        prompt_id: &QString,
        qid: &QString,
        text: &QString,
    ) {
        self.as_ref().rust().engine.set_clarify_text(
            &prompt_id.to_string(),
            &qid.to_string(),
            &text.to_string(),
        );
    }

    pub fn submit_clarify(self: Pin<&mut Self>, prompt_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .submit_clarify(&prompt_id.to_string());
    }

    pub fn dismiss_clarify(self: Pin<&mut Self>, prompt_id: &QString) {
        self.as_ref()
            .rust()
            .engine
            .dismiss_clarify(&prompt_id.to_string());
    }

    pub fn start_fixture_prompts(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture_prompts();
    }

    pub fn start_fixture_auth_stale(self: Pin<&mut Self>) {
        self.as_ref().rust().engine.start_fixture_auth_stale();
    }

    pub fn fixture_ops(mut self: Pin<&mut Self>) -> QString {
        let ops = crate::chat_engine::FIXTURE_OPS
            .lock()
            .expect("fixture ops poisoned");
        let joined = ops.join("\n");
        drop(ops);
        self.as_mut().chat_changed();
        QString::from(joined.as_str())
    }

    // ── helper (GUI thread only) ─────────────────────────────────────────

    /// Mutate the Rust state through the pinned wrapper in one borrow.
    fn rust_set(mut self: Pin<&mut Self>, f: impl FnOnce(&mut ChatRust)) {
        // See qobjects.rs: ChatRust is a plain data struct (Unpin); the
        // pinned cxx-qt wrapper yields &mut for the closure.
        f(self.as_mut().rust_mut().get_mut());
    }
}

impl ChatRust {
    /// Q6 recall: the text `back` steps behind the newest user message.
    fn recall_text(&self, back: usize) -> String {
        let len = self.recall_texts.len();
        if back < len {
            self.recall_texts[len - 1 - back].clone()
        } else {
            String::new()
        }
    }

    /// Q6 recall: one step older (the first Up recalls the newest message).
    fn recall_older(&mut self) -> String {
        let len = self.recall_texts.len();
        if len == 0 {
            return String::new();
        }
        let back = match self.recall_back {
            None => 0,
            Some(b) => (b + 1).min(len - 1),
        };
        self.recall_back = Some(back);
        self.composer_recalled = true;
        self.recall_text(back)
    }

    /// Q6 recall: one step toward the newest; past it the walk ends (the
    /// empty string tells the composer to clear).
    fn recall_newer(&mut self) -> String {
        match self.recall_back {
            None => String::new(),
            Some(0) => {
                self.end_recall();
                String::new()
            }
            Some(b) => {
                self.recall_back = Some(b - 1);
                self.recall_text(b - 1)
            }
        }
    }

    /// Q6 recall: leave the walk (a send, a new session or a session switch).
    fn end_recall(&mut self) {
        self.recall_back = None;
        self.composer_recalled = false;
    }
}

/// Home folder from `$HOME` (the export dialog's starting folder).
fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(std::path::PathBuf::from)
}

fn prompt_kind_label(kind: &crate::chat_prompts::PromptKind) -> &'static str {
    match kind {
        crate::chat_prompts::PromptKind::Approval(_) => "approval",
        crate::chat_prompts::PromptKind::Clarify(_) => "clarify",
    }
}

/// Approval description, or the clarify question.
fn prompt_title(kind: &crate::chat_prompts::PromptKind) -> String {
    match kind {
        crate::chat_prompts::PromptKind::Approval(a) => a.description.clone(),
        crate::chat_prompts::PromptKind::Clarify(c) if c.batch => {
            format!("Hermes has {} questions", c.questions.len())
        }
        crate::chat_prompts::PromptKind::Clarify(c) => c.questions[0].question.clone(),
    }
}

/// Approval command (empty for clarify).
fn prompt_detail(kind: &crate::chat_prompts::PromptKind) -> String {
    match kind {
        crate::chat_prompts::PromptKind::Approval(a) => a.command.clone(),
        crate::chat_prompts::PromptKind::Clarify(_) => String::new(),
    }
}

/// Offered choices, joined by U+001F (choice text may hold spaces or commas).
fn prompt_choices(kind: &crate::chat_prompts::PromptKind) -> String {
    choices_of(kind).join("\u{1f}")
}

fn choices_of(kind: &crate::chat_prompts::PromptKind) -> &[String] {
    match kind {
        crate::chat_prompts::PromptKind::Approval(a) => &a.choices,
        // A batch's choices live in its question objects, not the row.
        crate::chat_prompts::PromptKind::Clarify(c) if c.batch => &[],
        crate::chat_prompts::PromptKind::Clarify(c) => &c.questions[0].choices,
    }
}

/// Button text per choice, joined by U+001F, parallel to [`prompt_choices`].
fn prompt_labels(kind: &crate::chat_prompts::PromptKind) -> String {
    let labels: Vec<String> = match kind {
        crate::chat_prompts::PromptKind::Approval(_) => choices_of(kind)
            .iter()
            .map(|c| crate::chat_prompts::choice_label(c))
            .collect(),
        // A clarify choice is the answer text itself.
        crate::chat_prompts::PromptKind::Clarify(_) => choices_of(kind).to_vec(),
    };
    labels.join("\u{1f}")
}

/// The smart-denied hint for an approval ("" otherwise).
fn prompt_hint(kind: &crate::chat_prompts::PromptKind) -> String {
    match kind {
        crate::chat_prompts::PromptKind::Approval(a) if a.smart_denied => {
            crate::chat_prompts::SMART_DENIED_HINT.to_owned()
        }
        _ => String::new(),
    }
}

/// `p` always offered, `s` smart-denied (approval); `f` free text (clarify).
fn prompt_flags(kind: &crate::chat_prompts::PromptKind) -> String {
    let mut flags = String::new();
    match kind {
        crate::chat_prompts::PromptKind::Approval(a) => {
            if a.allow_permanent {
                flags.push('p');
            }
            if a.smart_denied {
                flags.push('s');
            }
        }
        crate::chat_prompts::PromptKind::Clarify(c) => {
            if !c.batch && c.questions[0].allow_free_text {
                flags.push('f');
            }
        }
    }
    flags
}

fn qsl(items: impl IntoIterator<Item = String>) -> QStringList {
    items.into_iter().map(QString::from).collect()
}
