//! ShortcutRegistry — the single source of keys→actions (card T6).
//!
//! Every key binding in the app is an entry in [`registry`]; nothing outside
//! this module maps a key to an action (AGENTS.md). QML forwards raw key
//! events to the bridge, which matches them with [`dispatch`] and executes
//! the matched action. Mouse paths (rail clicks) resolve their target through
//! [`action_by_id`] the same way.
//!
//! Pure module: no Qt types, deterministic, unit-tested. Matching and scope
//! semantics are recorded in docs/protocol-notes.md (card T6).

/// Stable action ids executed by the bridge (qobjects.rs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionId {
    NavChat,
    NavSessions,
    NavConnect,
    NavLogs,
    NavCron,
    NavKanban,
    FocusComposer,
    FocusSearch,
    NavSettings,
    NavAnalytics,
    /// E4.3: the analytics day selector (7 / 30 / 90 trailing days).
    AnalyticsRange7,
    AnalyticsRange30,
    AnalyticsRange90,
    /// E4.4: sort the per-model table by the next column / flip its direction.
    AnalyticsSortNext,
    AnalyticsSortDirection,
    OpenPalette,
    Quit,
    PaletteMoveUp,
    PaletteMoveDown,
    PaletteCommit,
    PaletteCancel,
    /// Q3 kanban keyboard: the selected-card cursor, the drill-in, the
    /// board tabs, column collapse and the detail actions. Each is executed
    /// by the QML page through the kanban bridge (see `kanban_command_name`).
    KanbanMoveLeft,
    KanbanMoveRight,
    KanbanMoveUp,
    KanbanMoveDown,
    KanbanFirst,
    KanbanLast,
    KanbanOpen,
    KanbanClose,
    KanbanRefresh,
    KanbanTabPrev,
    KanbanTabNext,
    KanbanToggleColumn,
    KanbanFocusAnswer,
    KanbanSubmit,
    KanbanTriage,
    KanbanReady,
    KanbanUnblock,
    KanbanBlock,
    KanbanComplete,
    KanbanArchive,
    /// t_d9c20e3c: open the highlighted card's worker session as a read-only
    /// live view (the QML page runs it; falls back to opening the card).
    KanbanWorkerOpen,
    /// t_4379e8a5: maximize the open detail's live worker log (in-app).
    KanbanLogOpen,
    /// t_4379e8a5: leave the maximized live log (Esc / Back); polling stops.
    KanbanLogClose,
    /// Confirm prompt open on the kanban detail: Enter runs the gated action.
    KanbanConfirm,
    /// Confirm prompt open on the kanban detail: Esc / Backspace cancel it.
    KanbanConfirmCancel,
    /// t_83fc458a: Alt+1..4 select a visible board tab (kanban scope only).
    KanbanBoardTab1,
    KanbanBoardTab2,
    KanbanBoardTab3,
    KanbanBoardTab4,
    /// t_83fc458a: Alt+F opens the board filter (also the "…" tab's list).
    KanbanBoardFilter,
    /// t_83fc458a: Enter in the open filter opens the top match.
    KanbanBoardFilterCommit,
    /// t_83fc458a: Esc closes the open filter.
    KanbanBoardFilterCancel,
    /// Q5 chat transcript: scroll one page up/down, jump to the top/bottom,
    /// copy the last agent message. Resolved to a QML command by
    /// `chat_command_name` (the transcript runs it, see ChatTranscript.qml).
    ChatPageUp,
    ChatPageDown,
    ChatTop,
    ChatBottom,
    ChatCopyLastAgent,
    /// t_01bee4c7 transcript focus (scope `ChatTranscript`, live only while the
    /// transcript holds keyboard focus): move the focused message, jump to the
    /// first or last one, toggle the focused thinking/tool block, and leave to
    /// the composer (or interrupt a running turn, as Esc does in the composer).
    ChatTranscriptUp,
    ChatTranscriptDown,
    ChatTranscriptFirst,
    ChatTranscriptLast,
    ChatTranscriptToggle,
    ChatTranscriptLeave,
    /// QoL Q22: copy the focused message's plain text (transcript focus only).
    /// The code-block copy buttons sit on the message rows and need no key.
    ChatTranscriptCopy,
    /// Ctrl+O: expand all thinking and tool blocks, or collapse all of them when
    /// none is collapsed. Live on the chat screen, from either focus.
    ChatToggleBlocks,
    /// Q6 composer and chat shortcuts (rows under the chat registry block).
    NewChat,
    ChatSend,
    ChatRecallPrev,
    ChatRecallNext,
    ChatEscape,
    ChatInterrupt,
    /// Card t_aaa23a8e: queue the composer text behind the running turn.
    ChatQueue,
    ChatToggleProcesses,
    ChatSessionPrev,
    ChatSessionNext,
    /// Q10 inline prompt (scope `ChatPrompt`): the n-th choice of the first
    /// pending prompt, allow once, deny, and focus into the prompt block.
    PromptChoice1,
    PromptChoice2,
    PromptChoice3,
    PromptChoice4,
    PromptAllowOnce,
    PromptDeny,
    PromptFocus,
    /// Card Q10b batch clarify: Alt+5..9 (Alt+1..4 above), Shift+Tab back a
    /// section, Ctrl+Enter submit all, Esc leave the answer box.
    PromptChoice5,
    PromptChoice6,
    PromptChoice7,
    PromptChoice8,
    PromptChoice9,
    PromptFocusPrev,
    PromptSubmit,
    PromptEscape,
    /// Card t_1f7cf180: Space toggles the focused multi-select chip.
    PromptToggle,
    /// Card Q11 slash popup (scope `SlashPopup`): move the selection, accept
    /// (Tab, or Enter on a partial name), and close (Esc). Registered before
    /// the chat send/recall/escape rows so the open popup takes those keys.
    SlashNext,
    SlashPrev,
    SlashAccept,
    SlashClose,
    /// Q23 chat pickers. Alt+M and Alt+R open them from the composer (scope
    /// Screen(chat)); the open picker's keys (scope ChatPicker) move the
    /// selection, commit and close it.
    ChatModelPicker,
    ChatReasoningPicker,
    ChatPickerUp,
    ChatPickerDown,
    ChatPickerCommit,
    ChatPickerCancel,
    /// Q6 session switcher (Ctrl+K): open it and drive the popup.
    OpenSwitcher,
    SwitcherMoveUp,
    SwitcherMoveDown,
    SwitcherCommit,
    SwitcherCancel,
    /// Q7 shell: cycle the rail screens forward / backward (wraps).
    ShellNextScreen,
    ShellPrevScreen,
    /// Q7 shell: zoom the whole UI one step in / out, or back to 100%.
    ZoomIn,
    ZoomOut,
    ZoomReset,
    /// Q7 shell: collapse / expand the nav rail to its initials strip.
    ToggleRail,
    /// Q7 shell: refresh the current screen (QML runs the page's reload).
    AppRefresh,
    /// Q8: flip the app-local desktop notifications switch (palette only).
    ToggleDesktopNotifications,
}

/// Screens exposed by the nav rail. The registry derives their nav actions
/// from this table, so the rail, the palette and the shortcuts cannot drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    /// Stable id surfaced to QML (also the `Screen(id)` scope name).
    pub id: &'static str,
    /// Human label shown on the rail and in the palette.
    pub label: &'static str,
}

pub const SCREENS: [Screen; 8] = [
    Screen {
        id: "chat",
        label: "Chat",
    },
    Screen {
        id: "sessions",
        label: "Sessions",
    },
    Screen {
        id: "connect",
        label: "Connect",
    },
    Screen {
        id: "logs",
        label: "Logs",
    },
    // E2.2: APPEND-ONLY growth — the four E1.4 entries sit exactly where
    // they stood (hotspot serialization: E2.4 kanban is parent-serialized on
    // this table); cron joins as the 5th rail entry (Ctrl+5, mirrors
    // mobile's AUTOMATE grouping with cron before kanban).
    Screen {
        id: "cron",
        label: "Cron",
    },
    // E2.4: the appended 6th rail seat — cron keeps its place, kanban sits
    // after it (Ctrl+6, mobile's AUTOMATE grouping order cron→kanban).
    Screen {
        id: "kanban",
        label: "Kanban",
    },
    // E3.4: the appended 7th and FINAL rail seat for the whole E3 epic —
    // the six earlier seats keep their exact place. No further SCREENS
    // entries are ever added by an E3.5-E3.10 section card (locked
    // architecture); settings hosts every config/model/toolsets/skills/
    // plugins/providers/keys section behind the ONE nav rail seat.
    Screen {
        id: "settings",
        label: "Settings",
    },
    // E4.3: the appended 8th rail seat (Ctrl+8, mobile's analytics screen
    // after the AUTOMATE group). The seven earlier seats keep their place.
    // This is the E4 epic's only SCREENS growth; the E3 "no further
    // entries" lock covered the settings section cards, not this epic.
    Screen {
        id: "analytics",
        label: "Analytics",
    },
];

// Qt int constants mirrored from Qt 6 (cxx-qt-lib 0.10 has no QKeySequence
// wrapper — traced in docs/protocol-notes.md, card T6).
pub mod qt {
    /// Qt::KeyboardModifier bits.
    pub const MOD_SHIFT: i32 = 0x0200_0000;
    pub const MOD_CTRL: i32 = 0x0400_0000;
    pub const MOD_ALT: i32 = 0x0800_0000;
    pub const MOD_META: i32 = 0x1000_0000;
    /// Keypad bit — deliberately NOT in RELEVANT_MODS so numpad Enter/digits
    /// still match their normal-code entries; only tests pin that behaviour.
    #[cfg(test)]
    pub const MOD_KEYPAD: i32 = 0x2000_0000;
    /// The four modifiers strict combos may forbid; keypad deliberately
    /// excluded so numpad Enter/digits match their normal-code entries.
    pub const RELEVANT_MODS: i32 = MOD_SHIFT | MOD_CTRL | MOD_ALT | MOD_META;

    /// Ctrl/Alt/Meta — forbidden on palette text edits and text combos.
    pub const FORBIDDEN_EDIT_MODS: i32 = MOD_CTRL | MOD_ALT | MOD_META;

    /// Qt::Key values (functional keys live above 0x0100_0000).
    pub const KEY_ESCAPE: i32 = 0x0100_0000;
    pub const KEY_BACKSPACE: i32 = 0x0100_0003;
    pub const KEY_RETURN: i32 = 0x0100_0004;
    pub const KEY_ENTER: i32 = 0x0100_0005;
    pub const KEY_HOME: i32 = 0x0100_0010;
    pub const KEY_END: i32 = 0x0100_0011;
    pub const KEY_PAGE_UP: i32 = 0x0100_0016;
    pub const KEY_PAGE_DOWN: i32 = 0x0100_0017;
    pub const KEY_LEFT: i32 = 0x0100_0012;
    pub const KEY_UP: i32 = 0x0100_0013;
    pub const KEY_RIGHT: i32 = 0x0100_0014;
    pub const KEY_DOWN: i32 = 0x0100_0015;
    /// Kanban refresh alias (Q3); function keys are otherwise unbound.
    pub const KEY_F5: i32 = 0x0100_0034;
    /// Q7: F1 is the palette alias; Tab / Backtab cycle the rail screens.
    pub const KEY_F1: i32 = 0x0100_0030;
    pub const KEY_TAB: i32 = 0x0100_0001;
    pub const KEY_BACKTAB: i32 = 0x0100_0002;
    /// ASCII-range keys share their character codes in Qt::Key.
    pub const KEY_QUESTION: i32 = 0x3f;
    pub const KEY_EQUAL: i32 = 0x3d;
    pub const KEY_PLUS: i32 = 0x2b;
    pub const KEY_MINUS: i32 = 0x2d;
    pub const KEY_COMMA: i32 = 0x2c;
    pub const fn key_ascii(c: u8) -> i32 {
        c as i32
    }
}

/// A key combination: Qt::Key code plus required modifier bits. Text combos
/// additionally accept a printable fallback so layout variants (e.g. `Shift+/`
/// emitting `?`) still match with their own key code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCombo {
    /// Qt::Key constant as i32.
    pub key: i32,
    /// Required Qt::KeyboardModifier bits (0 = none required).
    pub mods: i32,
    /// Alternative printable text that also matches this combo.
    pub alt_text: Option<&'static str>,
}

impl KeyCombo {
    /// Strict combo: requires `mods`, rejects any other relevant modifier.
    pub const fn key(key: i32, mods: i32) -> Self {
        Self {
            key,
            mods,
            alt_text: None,
        }
    }

    /// Lenient text combo: matches the key code OR the printable text with
    /// Ctrl/Alt/Meta absent; Shift unrestricted (needed for `?`).
    pub const fn text(key: i32, alt_text: &'static str) -> Self {
        Self {
            key,
            mods: 0,
            alt_text: Some(alt_text),
        }
    }
}

/// Which context an action is enabled in (protocol-notes, card T6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Everywhere, including over an open palette.
    Always,
    /// On the shell whenever the palette is closed (screen navigation).
    Main,
    /// Only while the named screen is current.
    Screen(&'static str),
    /// Only while the command palette is open.
    Palette,
    /// Only while the session switcher is open (Q6).
    Switcher,
    /// Q10: the chat screen is current, no popup is open, and an inline
    /// approval or clarify prompt is pending (the shell reports the flag).
    ChatPrompt,
    /// Q11: the chat screen is current and the slash-command popup is open
    /// (the chat screen reports the flag through the shell).
    SlashPopup,
    /// The kanban task detail is current and its confirm prompt (archive,
    /// block, complete) is open. The page reports the flag through the shell.
    ConfirmDialog,
    /// t_01bee4c7: the chat screen is current and the transcript holds the
    /// keyboard (the page reports the flag through the shell). The composer
    /// never holds it, so its typing and caret keys stay its own.
    ChatTranscript,
    /// Q23: the chat screen is current and a model or reasoning picker is
    /// open (the chat screen reports the flag through the shell). Screen and
    /// transcript keys stand down while it is open.
    ChatPicker,
    /// t_4379e8a5: the maximized live worker log is open on the kanban screen
    /// (the page reports the flag through the shell). Its Esc shadows the
    /// detail's Esc while it is open.
    KanbanLog,
    /// t_83fc458a: the kanban screen is current and its board filter is open
    /// (the page reports the flag through the shell). Listed before the
    /// kanban rows so Enter and Esc resolve to the filter while it is open.
    KanbanBoardFilter,
}

/// One registered action.
pub struct ShortcutAction {
    /// Stable dotted id (palette filter field, probe name, test handle).
    pub id: &'static str,
    /// Executable enum resolved by the bridge.
    pub action_id: ActionId,
    /// Human label.
    pub label: &'static str,
    /// Display sequence shown in the palette and rail tooltips.
    pub sequence: &'static str,
    /// Key combinations that trigger the action (any one of).
    pub keys: &'static [KeyCombo],
    /// Scopes that enable the action.
    pub scopes: &'static [Scope],
}

const CTRL: i32 = qt::MOD_CTRL;

// Named const arrays: every table field references a named constant so the
// registry can live in a static without borrowing temporaries.
const KEYS_CTRL_1: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'1'), CTRL)];
const KEYS_CTRL_2: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'2'), CTRL)];
const KEYS_CTRL_3: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'3'), CTRL)];
const KEYS_CTRL_4: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'4'), CTRL)];
const KEYS_CTRL_5: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'5'), CTRL)];
const KEYS_CTRL_6: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'6'), CTRL)];
const KEYS_CTRL_7: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'7'), CTRL)];
const KEYS_CTRL_8: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'8'), CTRL)];
// E4.3 day selector: Alt+1/2/3 (7 / 30 / 90 days). Alt, not plain digits —
// plain keys must keep typing into text fields; Ctrl+digit is the rail.
const ALT: i32 = qt::MOD_ALT;
const KEYS_ALT_1: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'1'), ALT)];
const KEYS_ALT_2: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'2'), ALT)];
const KEYS_ALT_3: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'3'), ALT)];
// E4.4 per-model table sort: Alt+S next column, Alt+D flip direction.
const KEYS_ALT_S: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'S'), ALT)];
const KEYS_ALT_D: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'D'), ALT)];
// Q10 inline prompt keys: Alt+1..9 pick a choice (the hint caps at Alt+9, see
// choice_keys_hint), Alt+Y allows once, Alt+N denies (no Ctrl+Enter approve:
// an accidental approval must take two keys).
const KEYS_ALT_4: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'4'), ALT)];
const KEYS_ALT_Y: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'Y'), ALT)];
const KEYS_ALT_N: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'N'), ALT)];
// Q23: the chat picker chords (Screen(chat), no prompt keys on these letters).
const KEYS_ALT_M: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'M'), ALT)];
const KEYS_ALT_R: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'R'), ALT)];
const KEYS_TAB: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_TAB, 0)];
const KEYS_ESCAPE: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_ESCAPE, 0)];
const SCOPE_CHAT_PROMPT: [Scope; 1] = [Scope::ChatPrompt];
const SCOPE_CONFIRM_DIALOG: [Scope; 1] = [Scope::ConfirmDialog];
const SCOPE_SLASH_POPUP: [Scope; 1] = [Scope::SlashPopup];
const KEYS_SLASH_ACCEPT: [KeyCombo; 3] = [
    KeyCombo::key(qt::KEY_TAB, 0),
    KeyCombo::key(qt::KEY_RETURN, 0),
    KeyCombo::key(qt::KEY_ENTER, 0),
];
const KEYS_ALT_5: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'5'), ALT)];
const KEYS_ALT_6: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'6'), ALT)];
const KEYS_ALT_7: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'7'), ALT)];
const KEYS_ALT_8: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'8'), ALT)];
const KEYS_ALT_9: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'9'), ALT)];
const KEYS_SPACE: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b' '), 0)];
const KEYS_SHIFT_TAB: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_TAB, qt::MOD_SHIFT)];
const KEYS_CTRL_RETURN: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_RETURN, CTRL)];

const KEYS_CTRL_L: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'L'), CTRL)];
// Q6 chat shortcuts. Ctrl+N is global; the rest are chat-scoped.
const KEYS_CTRL_N: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'N'), CTRL)];
const KEYS_CTRL_K: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'K'), CTRL)];
const KEYS_CTRL_PERIOD: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'.'), CTRL)];
const KEYS_ALT_ENTER: [KeyCombo; 2] = [
    KeyCombo::key(qt::KEY_RETURN, ALT),
    KeyCombo::key(qt::KEY_ENTER, ALT),
];
const KEYS_CTRL_SHIFT_P: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'P'), CTRL | qt::MOD_SHIFT)];
const KEYS_ALT_UP: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_UP, ALT)];
const KEYS_ALT_DOWN: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_DOWN, ALT)];
const KEYS_CTRL_F: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'F'), CTRL)];
// Q7 shell keys. F1 is the palette alias of `?` (same row, second combo).
const KEYS_PALETTE: [KeyCombo; 2] = [
    KeyCombo::text(qt::KEY_QUESTION, "?"),
    KeyCombo::key(qt::KEY_F1, 0),
];
const KEYS_CTRL_TAB: [KeyCombo; 2] = [
    KeyCombo::key(qt::KEY_TAB, CTRL),
    KeyCombo::key(qt::KEY_PAGE_DOWN, CTRL),
];
// Qt reports Ctrl+Shift+Tab as Backtab (or Tab with Shift); both are listed.
const KEYS_CTRL_SHIFT_TAB: [KeyCombo; 4] = [
    KeyCombo::key(qt::KEY_BACKTAB, CTRL | qt::MOD_SHIFT),
    KeyCombo::key(qt::KEY_TAB, CTRL | qt::MOD_SHIFT),
    KeyCombo::key(qt::KEY_BACKTAB, CTRL),
    KeyCombo::key(qt::KEY_PAGE_UP, CTRL),
];
const KEYS_ZOOM_IN: [KeyCombo; 3] = [
    KeyCombo::key(qt::KEY_EQUAL, CTRL),
    KeyCombo::key(qt::KEY_PLUS, CTRL),
    KeyCombo::key(qt::KEY_PLUS, CTRL | qt::MOD_SHIFT),
];
const KEYS_ZOOM_OUT: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_MINUS, CTRL)];
const KEYS_ZOOM_RESET: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'0'), CTRL)];
const KEYS_CTRL_B: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'B'), CTRL)];
const KEYS_CTRL_COMMA: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_COMMA, CTRL)];
const KEYS_REFRESH: [KeyCombo; 2] = [
    KeyCombo::key(qt::KEY_F5, 0),
    KeyCombo::key(qt::key_ascii(b'R'), CTRL),
];
const KEYS_CTRL_Q: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'Q'), CTRL)];
const KEYS_UP: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_UP, 0)];
const KEYS_DOWN: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_DOWN, 0)];
const KEYS_COMMIT: [KeyCombo; 2] = [
    KeyCombo::key(qt::KEY_RETURN, 0),
    KeyCombo::key(qt::KEY_ENTER, 0),
];
// Composer send (QML owner rule: Shift+Enter sends, plain Enter is a newline).
// Keypad Enter follows the same rule, so only the Shift forms are listed.
const KEYS_CHAT_SEND: [KeyCombo; 2] = [
    KeyCombo::key(qt::KEY_RETURN, qt::MOD_SHIFT),
    KeyCombo::key(qt::KEY_ENTER, qt::MOD_SHIFT),
];

// Q3 kanban keyboard. Plain letters are TEXT combos (key code OR printable
// text, Ctrl/Alt/Meta absent): they only reach this table when no text field
// has focus, because a focused TextEdit/TextField accepts printable keys
// before they bubble to the shell key sink.
const KEYS_KANBAN_H: [KeyCombo; 2] = [
    KeyCombo::text(qt::key_ascii(b'H'), "h"),
    KeyCombo::key(qt::KEY_LEFT, 0),
];
const KEYS_KANBAN_L: [KeyCombo; 2] = [
    KeyCombo::text(qt::key_ascii(b'L'), "l"),
    KeyCombo::key(qt::KEY_RIGHT, 0),
];
const KEYS_KANBAN_K: [KeyCombo; 2] = [
    KeyCombo::text(qt::key_ascii(b'K'), "k"),
    KeyCombo::key(qt::KEY_UP, 0),
];
const KEYS_KANBAN_J: [KeyCombo; 2] = [
    KeyCombo::text(qt::key_ascii(b'J'), "j"),
    KeyCombo::key(qt::KEY_DOWN, 0),
];
const KEYS_KANBAN_HOME: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_HOME, 0)];
const KEYS_KANBAN_END: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_END, 0)];
const KEYS_KANBAN_OPEN: [KeyCombo; 2] = [
    KeyCombo::key(qt::KEY_RETURN, 0),
    KeyCombo::key(qt::KEY_ENTER, 0),
];
const KEYS_KANBAN_REFRESH: [KeyCombo; 2] = [
    KeyCombo::text(qt::key_ascii(b'R'), "r"),
    KeyCombo::key(qt::KEY_F5, 0),
];
const KEYS_KANBAN_TAB_PREV: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b'['), "[")];
const KEYS_KANBAN_TAB_NEXT: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b']'), "]")];
const KEYS_KANBAN_C: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b'C'), "c")];
const KEYS_KANBAN_A: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b'A'), "a")];
const KEYS_KANBAN_T: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b'T'), "t")];
const KEYS_KANBAN_P: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b'P'), "p")];
const KEYS_KANBAN_U: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b'U'), "u")];
const KEYS_KANBAN_B: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b'B'), "b")];
const KEYS_KANBAN_D: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b'D'), "d")];
const KEYS_KANBAN_X: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b'X'), "x")];
const KEYS_KANBAN_W: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b'W'), "w")];
const KEYS_KANBAN_O: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b'O'), "o")];
// Confirm prompt (scope ConfirmDialog, listed before the kanban screen rows so
// it shadows Enter (kanban.open) and Esc (kanban.close) while it is open).
const KEYS_CONFIRM_ENTER: [KeyCombo; 2] = [
    KeyCombo::key(qt::KEY_RETURN, 0),
    KeyCombo::key(qt::KEY_ENTER, 0),
];
const KEYS_CONFIRM_CANCEL: [KeyCombo; 2] = [
    KeyCombo::key(qt::KEY_ESCAPE, 0),
    KeyCombo::key(qt::KEY_BACKSPACE, 0),
];
const KEYS_ALT_F: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'F'), ALT)];
// Board filter (scope KanbanBoardFilter, listed before the kanban rows).
const KEYS_BOARD_FILTER_ENTER: [KeyCombo; 2] = [
    KeyCombo::key(qt::KEY_RETURN, 0),
    KeyCombo::key(qt::KEY_ENTER, 0),
];
const KEYS_BOARD_FILTER_CANCEL: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_ESCAPE, 0)];
const KEYS_PAGE_UP: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_PAGE_UP, 0)];
const KEYS_PAGE_DOWN: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_PAGE_DOWN, 0)];
const KEYS_CTRL_HOME: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_HOME, CTRL)];
const KEYS_CTRL_END: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_END, CTRL)];
const KEYS_CTRL_SHIFT_C: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'C'), CTRL | qt::MOD_SHIFT)];
// t_01bee4c7 transcript focus keys (scope ChatTranscript). Plain keys: they
// reach the registry only while the transcript holds focus (no text field).
const SCOPE_CHAT_TRANSCRIPT: [Scope; 1] = [Scope::ChatTranscript];
const SCOPE_CHAT_PICKER: [Scope; 1] = [Scope::ChatPicker];
const KEYS_TRANSCRIPT_UP: [KeyCombo; 2] = [
    KeyCombo::key(qt::KEY_UP, 0),
    KeyCombo::text(qt::key_ascii(b'K'), "k"),
];
const KEYS_TRANSCRIPT_DOWN: [KeyCombo; 2] = [
    KeyCombo::key(qt::KEY_DOWN, 0),
    KeyCombo::text(qt::key_ascii(b'J'), "j"),
];
const KEYS_TRANSCRIPT_FIRST: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_HOME, 0)];
const KEYS_TRANSCRIPT_LAST: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_END, 0)];
const KEYS_TRANSCRIPT_TOGGLE: [KeyCombo; 3] = [
    KeyCombo::key(qt::KEY_RETURN, 0),
    KeyCombo::key(qt::KEY_ENTER, 0),
    KeyCombo::key(qt::key_ascii(b' '), 0),
];
const KEYS_TRANSCRIPT_LEAVE: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_ESCAPE, 0)];
// QoL Q22: plain Y copies the focused message. Ctrl+C is not bound here: a
// text selection copies through Qt's own handling (see the Ctrl+C test).
const KEYS_TRANSCRIPT_COPY: [KeyCombo; 1] = [KeyCombo::text(qt::key_ascii(b'Y'), "y")];
const KEYS_CTRL_O: [KeyCombo; 1] = [KeyCombo::key(qt::key_ascii(b'O'), CTRL)];
const KEYS_KANBAN_SUBMIT: [KeyCombo; 1] = [KeyCombo::key(qt::KEY_RETURN, CTRL)];
const SCOPE_MAIN: [Scope; 1] = [Scope::Main];
/// Q8: palette-only actions carry no key combos.
const NO_KEYS: [KeyCombo; 0] = [];
const SCOPE_SWITCHER: [Scope; 1] = [Scope::Switcher];
const SCOPE_ALWAYS: [Scope; 1] = [Scope::Always];
const SCOPE_PALETTE: [Scope; 1] = [Scope::Palette];
const SCOPE_SCREEN_CHAT: [Scope; 1] = [Scope::Screen(SCREENS[0].id)];
const SCOPE_SCREEN_SESSIONS: [Scope; 1] = [Scope::Screen(SCREENS[1].id)];
const SCOPE_SCREEN_ANALYTICS: [Scope; 1] = [Scope::Screen(SCREENS[7].id)];
const SCOPE_SCREEN_KANBAN: [Scope; 1] = [Scope::Screen(SCREENS[5].id)];
const SCOPE_KANBAN_LOG: [Scope; 1] = [Scope::KanbanLog];
const SCOPE_KANBAN_BOARD_FILTER: [Scope; 1] = [Scope::KanbanBoardFilter];

/// The whole table. First match in registry order wins.
pub static REGISTRY: [ShortcutAction; 116] = [
    ShortcutAction {
        id: "nav.chat",
        action_id: ActionId::NavChat,
        label: SCREENS[0].label,
        sequence: "Ctrl+1",
        keys: &KEYS_CTRL_1,
        scopes: &SCOPE_MAIN,
    },
    ShortcutAction {
        id: "nav.sessions",
        action_id: ActionId::NavSessions,
        label: SCREENS[1].label,
        sequence: "Ctrl+2",
        keys: &KEYS_CTRL_2,
        scopes: &SCOPE_MAIN,
    },
    ShortcutAction {
        id: "nav.connect",
        action_id: ActionId::NavConnect,
        label: SCREENS[2].label,
        sequence: "Ctrl+3",
        keys: &KEYS_CTRL_3,
        scopes: &SCOPE_MAIN,
    },
    ShortcutAction {
        id: "nav.logs",
        action_id: ActionId::NavLogs,
        label: SCREENS[3].label,
        sequence: "Ctrl+4",
        keys: &KEYS_CTRL_4,
        scopes: &SCOPE_MAIN,
    },
    // E2.2: the appended 5th rail seat; the earlier seats did not move.
    ShortcutAction {
        id: "nav.cron",
        action_id: ActionId::NavCron,
        label: SCREENS[4].label,
        sequence: "Ctrl+5",
        keys: &KEYS_CTRL_5,
        scopes: &SCOPE_MAIN,
    },
    // E2.4: the appended 6th rail seat; the earlier seats did not move.
    ShortcutAction {
        id: "nav.kanban",
        action_id: ActionId::NavKanban,
        label: SCREENS[5].label,
        sequence: "Ctrl+6",
        keys: &KEYS_CTRL_6,
        scopes: &SCOPE_MAIN,
    },
    // E3.4: the appended 7th rail seat; the earlier seats did not move.
    ShortcutAction {
        id: "nav.settings",
        action_id: ActionId::NavSettings,
        label: SCREENS[6].label,
        sequence: "Ctrl+7",
        keys: &KEYS_CTRL_7,
        scopes: &SCOPE_MAIN,
    },
    // E4.3: the appended 8th rail seat; the earlier seats did not move.
    ShortcutAction {
        id: "nav.analytics",
        action_id: ActionId::NavAnalytics,
        label: SCREENS[7].label,
        sequence: "Ctrl+8",
        keys: &KEYS_CTRL_8,
        scopes: &SCOPE_MAIN,
    },
    // Q7 shell rows: screen cycling, zoom, rail, settings. Main scope, so
    // they never fire over the palette or the switcher.
    ShortcutAction {
        id: "shell.screen_next",
        action_id: ActionId::ShellNextScreen,
        label: "Next screen (Ctrl+PgDn also)",
        sequence: "Ctrl+Tab",
        keys: &KEYS_CTRL_TAB,
        scopes: &SCOPE_MAIN,
    },
    ShortcutAction {
        id: "shell.screen_prev",
        action_id: ActionId::ShellPrevScreen,
        label: "Previous screen (Ctrl+PgUp also)",
        sequence: "Ctrl+Shift+Tab",
        keys: &KEYS_CTRL_SHIFT_TAB,
        scopes: &SCOPE_MAIN,
    },
    ShortcutAction {
        id: "app.zoom_in",
        action_id: ActionId::ZoomIn,
        label: "Zoom in",
        sequence: "Ctrl+=",
        keys: &KEYS_ZOOM_IN,
        scopes: &SCOPE_MAIN,
    },
    ShortcutAction {
        id: "app.zoom_out",
        action_id: ActionId::ZoomOut,
        label: "Zoom out",
        sequence: "Ctrl+-",
        keys: &KEYS_ZOOM_OUT,
        scopes: &SCOPE_MAIN,
    },
    ShortcutAction {
        id: "app.zoom_reset",
        action_id: ActionId::ZoomReset,
        label: "Reset zoom to 100%",
        sequence: "Ctrl+0",
        keys: &KEYS_ZOOM_RESET,
        scopes: &SCOPE_MAIN,
    },
    ShortcutAction {
        id: "app.toggle_rail",
        action_id: ActionId::ToggleRail,
        label: "Hide or show the nav rail",
        sequence: "Ctrl+B",
        keys: &KEYS_CTRL_B,
        scopes: &SCOPE_MAIN,
    },
    // Q8: palette-only (no key binding — `keys` is empty, so dispatch never
    // matches it; the `?` palette still lists it).
    ShortcutAction {
        id: "app.toggle_desktop_notifications",
        action_id: ActionId::ToggleDesktopNotifications,
        label: "Toggle desktop notifications",
        sequence: "",
        keys: &NO_KEYS,
        scopes: &SCOPE_MAIN,
    },
    ShortcutAction {
        id: "app.settings",
        action_id: ActionId::NavSettings,
        label: "Open settings",
        sequence: "Ctrl+,",
        keys: &KEYS_CTRL_COMMA,
        scopes: &SCOPE_MAIN,
    },
    // E4.3 day selector (analytics screen only; palette lists them there).
    ShortcutAction {
        id: "analytics.range_7",
        action_id: ActionId::AnalyticsRange7,
        label: "Show last 7 days",
        sequence: "Alt+1",
        keys: &KEYS_ALT_1,
        scopes: &SCOPE_SCREEN_ANALYTICS,
    },
    ShortcutAction {
        id: "analytics.range_30",
        action_id: ActionId::AnalyticsRange30,
        label: "Show last 30 days",
        sequence: "Alt+2",
        keys: &KEYS_ALT_2,
        scopes: &SCOPE_SCREEN_ANALYTICS,
    },
    ShortcutAction {
        id: "analytics.range_90",
        action_id: ActionId::AnalyticsRange90,
        label: "Show last 90 days",
        sequence: "Alt+3",
        keys: &KEYS_ALT_3,
        scopes: &SCOPE_SCREEN_ANALYTICS,
    },
    // E4.4 per-model table sort (analytics screen only).
    ShortcutAction {
        id: "analytics.sort_next",
        action_id: ActionId::AnalyticsSortNext,
        label: "Sort models by next column",
        sequence: "Alt+S",
        keys: &KEYS_ALT_S,
        scopes: &SCOPE_SCREEN_ANALYTICS,
    },
    ShortcutAction {
        id: "analytics.sort_direction",
        action_id: ActionId::AnalyticsSortDirection,
        label: "Reverse model sort direction",
        sequence: "Alt+D",
        keys: &KEYS_ALT_D,
        scopes: &SCOPE_SCREEN_ANALYTICS,
    },
    ShortcutAction {
        id: "chat.focus_composer",
        action_id: ActionId::FocusComposer,
        label: "Focus composer",
        sequence: "Ctrl+L",
        keys: &KEYS_CTRL_L,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "sessions.focus_search",
        action_id: ActionId::FocusSearch,
        label: "Focus session search",
        sequence: "Ctrl+F",
        keys: &KEYS_CTRL_F,
        scopes: &SCOPE_SCREEN_SESSIONS,
    },
    ShortcutAction {
        id: "app.open_palette",
        action_id: ActionId::OpenPalette,
        label: "Open command palette",
        sequence: "? / F1",
        keys: &KEYS_PALETTE,
        scopes: &SCOPE_ALWAYS,
    },
    ShortcutAction {
        id: "app.quit",
        action_id: ActionId::Quit,
        label: "Quit",
        sequence: "Ctrl+Q",
        keys: &KEYS_CTRL_Q,
        scopes: &SCOPE_ALWAYS,
    },
    ShortcutAction {
        id: "palette.move_up",
        action_id: ActionId::PaletteMoveUp,
        label: "Move selection up",
        sequence: "Up",
        keys: &KEYS_UP,
        scopes: &SCOPE_PALETTE,
    },
    ShortcutAction {
        id: "palette.move_down",
        action_id: ActionId::PaletteMoveDown,
        label: "Move selection down",
        sequence: "Down",
        keys: &KEYS_DOWN,
        scopes: &SCOPE_PALETTE,
    },
    ShortcutAction {
        id: "palette.commit",
        action_id: ActionId::PaletteCommit,
        label: "Run selected command",
        sequence: "Enter",
        keys: &KEYS_COMMIT,
        scopes: &SCOPE_PALETTE,
    },
    ShortcutAction {
        id: "palette.cancel",
        action_id: ActionId::PaletteCancel,
        label: "Close palette",
        sequence: "Esc",
        keys: &KEYS_ESCAPE,
        scopes: &SCOPE_PALETTE,
    },
    // t_4379e8a5: the maximized live log (scope KanbanLog: only while the page
    // reports it open). Listed before the kanban rows so its Esc shadows the
    // detail's Esc (kanban.close) while the log is up.
    ShortcutAction {
        id: "kanban.log_close",
        action_id: ActionId::KanbanLogClose,
        label: "Leave the maximized worker log",
        sequence: "Esc",
        keys: &KEYS_ESCAPE,
        scopes: &SCOPE_KANBAN_LOG,
    },
    // Confirm prompt on the kanban detail (scope ConfirmDialog: only while the
    // page reports an open confirm). Listed before the kanban screen rows so
    // Enter and Esc resolve here first; the palette lists them while it is open.
    ShortcutAction {
        id: "kanban.confirm",
        action_id: ActionId::KanbanConfirm,
        label: "Confirm the open task action",
        sequence: "Enter",
        keys: &KEYS_CONFIRM_ENTER,
        scopes: &SCOPE_CONFIRM_DIALOG,
    },
    ShortcutAction {
        id: "kanban.confirm_cancel",
        action_id: ActionId::KanbanConfirmCancel,
        label: "Cancel the open task action",
        sequence: "Esc / Backspace",
        keys: &KEYS_CONFIRM_CANCEL,
        scopes: &SCOPE_CONFIRM_DIALOG,
    },
    // t_83fc458a board filter (scope KanbanBoardFilter: only while open).
    // Listed before the kanban rows so Enter and Esc resolve here first.
    ShortcutAction {
        id: "kanban.board_filter_commit",
        action_id: ActionId::KanbanBoardFilterCommit,
        label: "Open the top board match in the filter",
        sequence: "Enter",
        keys: &KEYS_BOARD_FILTER_ENTER,
        scopes: &SCOPE_KANBAN_BOARD_FILTER,
    },
    ShortcutAction {
        id: "kanban.board_filter_cancel",
        action_id: ActionId::KanbanBoardFilterCancel,
        label: "Close the board filter",
        sequence: "Esc",
        keys: &KEYS_BOARD_FILTER_CANCEL,
        scopes: &SCOPE_KANBAN_BOARD_FILTER,
    },
    // t_83fc458a board tabs: Alt+1..4 pick a visible tab (kanban scope; the
    // Alt+1..9 prompt keys live in the chat prompt scope, never both at once).
    ShortcutAction {
        id: "kanban.board_tab_1",
        action_id: ActionId::KanbanBoardTab1,
        label: "Select board tab 1",
        sequence: "Alt+1",
        keys: &KEYS_ALT_1,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.board_tab_2",
        action_id: ActionId::KanbanBoardTab2,
        label: "Select board tab 2",
        sequence: "Alt+2",
        keys: &KEYS_ALT_2,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.board_tab_3",
        action_id: ActionId::KanbanBoardTab3,
        label: "Select board tab 3",
        sequence: "Alt+3",
        keys: &KEYS_ALT_3,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.board_tab_4",
        action_id: ActionId::KanbanBoardTab4,
        label: "Select board tab 4",
        sequence: "Alt+4",
        keys: &KEYS_ALT_4,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.board_filter",
        action_id: ActionId::KanbanBoardFilter,
        label: "Filter the kanban boards",
        sequence: "Alt+F",
        keys: &KEYS_ALT_F,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    // Q3 kanban keyboard (scope: the kanban screen; palette lists them there).
    ShortcutAction {
        id: "kanban.move_left",
        action_id: ActionId::KanbanMoveLeft,
        label: "Select card to the left",
        sequence: "H / Left",
        keys: &KEYS_KANBAN_H,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.move_right",
        action_id: ActionId::KanbanMoveRight,
        label: "Select card to the right",
        sequence: "L / Right",
        keys: &KEYS_KANBAN_L,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.move_up",
        action_id: ActionId::KanbanMoveUp,
        label: "Select card above",
        sequence: "K / Up",
        keys: &KEYS_KANBAN_K,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.move_down",
        action_id: ActionId::KanbanMoveDown,
        label: "Select card below",
        sequence: "J / Down",
        keys: &KEYS_KANBAN_J,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.first",
        action_id: ActionId::KanbanFirst,
        label: "Select first card in column",
        sequence: "Home",
        keys: &KEYS_KANBAN_HOME,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.last",
        action_id: ActionId::KanbanLast,
        label: "Select last card in column",
        sequence: "End",
        keys: &KEYS_KANBAN_END,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.open",
        action_id: ActionId::KanbanOpen,
        label: "Open selected card",
        sequence: "Enter",
        keys: &KEYS_KANBAN_OPEN,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    // t_d9c20e3c: W opens the highlighted card's worker session read-only.
    ShortcutAction {
        id: "kanban.worker_open",
        action_id: ActionId::KanbanWorkerOpen,
        label: "Open worker session (read-only)",
        sequence: "W",
        keys: &KEYS_KANBAN_W,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    // t_4379e8a5: O maximizes the open detail's live worker log (in-app).
    ShortcutAction {
        id: "kanban.log_open",
        action_id: ActionId::KanbanLogOpen,
        label: "Maximize the worker log (live)",
        sequence: "O",
        keys: &KEYS_KANBAN_O,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.close",
        action_id: ActionId::KanbanClose,
        label: "Close task detail",
        sequence: "Esc",
        keys: &KEYS_ESCAPE,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.refresh",
        action_id: ActionId::KanbanRefresh,
        label: "Refresh board",
        sequence: "R / F5",
        keys: &KEYS_KANBAN_REFRESH,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.tab_prev",
        action_id: ActionId::KanbanTabPrev,
        label: "Previous board tab",
        sequence: "[",
        keys: &KEYS_KANBAN_TAB_PREV,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.tab_next",
        action_id: ActionId::KanbanTabNext,
        label: "Next board tab",
        sequence: "]",
        keys: &KEYS_KANBAN_TAB_NEXT,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.toggle_column",
        action_id: ActionId::KanbanToggleColumn,
        label: "Collapse or expand the selected column",
        sequence: "C",
        keys: &KEYS_KANBAN_C,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.focus_answer",
        action_id: ActionId::KanbanFocusAnswer,
        label: "Answer a blocked task (detail)",
        sequence: "A",
        keys: &KEYS_KANBAN_A,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.submit",
        action_id: ActionId::KanbanSubmit,
        label: "Post comment or answer (detail)",
        sequence: "Ctrl+Enter",
        keys: &KEYS_KANBAN_SUBMIT,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.triage",
        action_id: ActionId::KanbanTriage,
        label: "Move task to triage (detail)",
        sequence: "T",
        keys: &KEYS_KANBAN_T,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.ready",
        action_id: ActionId::KanbanReady,
        label: "Mark task ready (detail)",
        sequence: "P",
        keys: &KEYS_KANBAN_P,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.unblock",
        action_id: ActionId::KanbanUnblock,
        label: "Unblock task (detail)",
        sequence: "U",
        keys: &KEYS_KANBAN_U,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.block",
        action_id: ActionId::KanbanBlock,
        label: "Block task (detail, confirms)",
        sequence: "B",
        keys: &KEYS_KANBAN_B,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.complete",
        action_id: ActionId::KanbanComplete,
        label: "Complete task (detail, asks for a summary)",
        sequence: "D",
        keys: &KEYS_KANBAN_D,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    ShortcutAction {
        id: "kanban.archive",
        action_id: ActionId::KanbanArchive,
        label: "Archive task (detail, confirms)",
        sequence: "X",
        keys: &KEYS_KANBAN_X,
        scopes: &SCOPE_SCREEN_KANBAN,
    },
    // Q5 chat transcript keys. PgUp/PgDn also reach the transcript from an
    // empty composer (ChatScreen forwards them); Ctrl+Home/End and
    // Ctrl+Shift+C only fire when the composer does not consume them.
    ShortcutAction {
        id: "chat.page_up",
        action_id: ActionId::ChatPageUp,
        label: "Transcript: page up",
        sequence: "PgUp",
        keys: &KEYS_PAGE_UP,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.page_down",
        action_id: ActionId::ChatPageDown,
        label: "Transcript: page down",
        sequence: "PgDn",
        keys: &KEYS_PAGE_DOWN,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.scroll_top",
        action_id: ActionId::ChatTop,
        label: "Transcript: first message",
        sequence: "Ctrl+Home",
        keys: &KEYS_CTRL_HOME,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.scroll_bottom",
        action_id: ActionId::ChatBottom,
        label: "Transcript: latest message",
        sequence: "Ctrl+End",
        keys: &KEYS_CTRL_END,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.copy_last_agent",
        action_id: ActionId::ChatCopyLastAgent,
        label: "Copy last agent message",
        sequence: "Ctrl+Shift+C",
        keys: &KEYS_CTRL_SHIFT_C,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.toggle_blocks",
        action_id: ActionId::ChatToggleBlocks,
        label: "Expand or collapse all blocks",
        sequence: "Ctrl+O",
        keys: &KEYS_CTRL_O,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    // Q6 new chat: global, from any screen (switches to the chat screen).
    ShortcutAction {
        id: "app.new_chat",
        action_id: ActionId::NewChat,
        label: "New chat",
        sequence: "Ctrl+N",
        keys: &KEYS_CTRL_N,
        scopes: &SCOPE_ALWAYS,
    },
    // Q6 composer-local keys. The composer forwards these keys to the
    // registry only under the conditions QML checks (Shift+Enter always;
    // Up/Down in an empty or recalled composer; PgUp/PgDn in an empty
    // composer), so the palette lists exactly what the keyboard does.
    ShortcutAction {
        id: "chat.open_switcher",
        action_id: ActionId::OpenSwitcher,
        label: "Switch session",
        sequence: "Ctrl+K",
        keys: &KEYS_CTRL_K,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.model_picker",
        action_id: ActionId::ChatModelPicker,
        label: "Pick the session model",
        sequence: "Alt+M",
        keys: &KEYS_ALT_M,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.reasoning_picker",
        action_id: ActionId::ChatReasoningPicker,
        label: "Pick the session reasoning level",
        sequence: "Alt+R",
        keys: &KEYS_ALT_R,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    // Q11 slash popup: registered before the chat send/recall/escape rows so
    // an open popup takes Up/Down/Tab/Enter/Esc. The chat screen runs them
    // (ChatScreen + SlashPopup.qml); the palette lists them on chat.
    ShortcutAction {
        id: "chat.slash_next",
        action_id: ActionId::SlashNext,
        label: "Next slash suggestion",
        sequence: "Down",
        keys: &KEYS_DOWN,
        scopes: &SCOPE_SLASH_POPUP,
    },
    ShortcutAction {
        id: "chat.slash_prev",
        action_id: ActionId::SlashPrev,
        label: "Previous slash suggestion",
        sequence: "Up",
        keys: &KEYS_UP,
        scopes: &SCOPE_SLASH_POPUP,
    },
    ShortcutAction {
        id: "chat.slash_accept",
        action_id: ActionId::SlashAccept,
        label: "Complete slash suggestion",
        sequence: "Tab",
        keys: &KEYS_SLASH_ACCEPT,
        scopes: &SCOPE_SLASH_POPUP,
    },
    ShortcutAction {
        id: "chat.slash_close",
        action_id: ActionId::SlashClose,
        label: "Dismiss slash suggestions",
        sequence: "Esc",
        keys: &KEYS_ESCAPE,
        scopes: &SCOPE_SLASH_POPUP,
    },
    // Q23 picker keys: registered before the chat rows, so an open model or
    // reasoning picker takes Up/Down/Enter/Esc (the chat screen runs them,
    // ChatPicker.qml). Enter also commits from the filter field.
    ShortcutAction {
        id: "chat.picker_up",
        action_id: ActionId::ChatPickerUp,
        label: "Picker: move up",
        sequence: "Up",
        keys: &KEYS_UP,
        scopes: &SCOPE_CHAT_PICKER,
    },
    ShortcutAction {
        id: "chat.picker_down",
        action_id: ActionId::ChatPickerDown,
        label: "Picker: move down",
        sequence: "Down",
        keys: &KEYS_DOWN,
        scopes: &SCOPE_CHAT_PICKER,
    },
    ShortcutAction {
        id: "chat.picker_commit",
        action_id: ActionId::ChatPickerCommit,
        label: "Picker: choose the selected row",
        sequence: "Enter",
        keys: &KEYS_COMMIT,
        scopes: &SCOPE_CHAT_PICKER,
    },
    ShortcutAction {
        id: "chat.picker_cancel",
        action_id: ActionId::ChatPickerCancel,
        label: "Picker: close without choosing",
        sequence: "Esc",
        keys: &KEYS_ESCAPE,
        scopes: &SCOPE_CHAT_PICKER,
    },
    ShortcutAction {
        id: "chat.transcript_up",
        action_id: ActionId::ChatTranscriptUp,
        label: "Transcript: focus previous message",
        sequence: "K / Up",
        keys: &KEYS_TRANSCRIPT_UP,
        scopes: &SCOPE_CHAT_TRANSCRIPT,
    },
    ShortcutAction {
        id: "chat.transcript_down",
        action_id: ActionId::ChatTranscriptDown,
        label: "Transcript: focus next message",
        sequence: "J / Down",
        keys: &KEYS_TRANSCRIPT_DOWN,
        scopes: &SCOPE_CHAT_TRANSCRIPT,
    },
    ShortcutAction {
        id: "chat.transcript_first",
        action_id: ActionId::ChatTranscriptFirst,
        label: "Transcript: focus first message",
        sequence: "Home",
        keys: &KEYS_TRANSCRIPT_FIRST,
        scopes: &SCOPE_CHAT_TRANSCRIPT,
    },
    ShortcutAction {
        id: "chat.transcript_last",
        action_id: ActionId::ChatTranscriptLast,
        label: "Transcript: focus last message",
        sequence: "End",
        keys: &KEYS_TRANSCRIPT_LAST,
        scopes: &SCOPE_CHAT_TRANSCRIPT,
    },
    ShortcutAction {
        id: "chat.transcript_toggle",
        action_id: ActionId::ChatTranscriptToggle,
        label: "Transcript: expand or collapse the focused block",
        sequence: "Enter / Space",
        keys: &KEYS_TRANSCRIPT_TOGGLE,
        scopes: &SCOPE_CHAT_TRANSCRIPT,
    },
    ShortcutAction {
        id: "chat.transcript_leave",
        action_id: ActionId::ChatTranscriptLeave,
        label: "Transcript: back to the composer",
        sequence: "Esc",
        keys: &KEYS_TRANSCRIPT_LEAVE,
        scopes: &SCOPE_CHAT_TRANSCRIPT,
    },
    ShortcutAction {
        id: "chat.transcript_copy",
        action_id: ActionId::ChatTranscriptCopy,
        label: "Transcript: copy the focused message",
        sequence: "Y",
        keys: &KEYS_TRANSCRIPT_COPY,
        scopes: &SCOPE_CHAT_TRANSCRIPT,
    },
    ShortcutAction {
        id: "chat.send",
        action_id: ActionId::ChatSend,
        label: "Send message (steers a running turn)",
        sequence: "Shift+Enter",
        keys: &KEYS_CHAT_SEND,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.recall_prev",
        action_id: ActionId::ChatRecallPrev,
        label: "Recall previous message (empty composer)",
        sequence: "Up",
        keys: &KEYS_UP,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.recall_next",
        action_id: ActionId::ChatRecallNext,
        label: "Recall next message, or clear back to empty",
        sequence: "Down",
        keys: &KEYS_DOWN,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.escape",
        action_id: ActionId::ChatEscape,
        label: "Interrupt running turn, or leave the composer",
        sequence: "Esc",
        keys: &KEYS_ESCAPE,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.interrupt",
        action_id: ActionId::ChatInterrupt,
        label: "Interrupt running turn",
        sequence: "Ctrl+.",
        keys: &KEYS_CTRL_PERIOD,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.queue",
        action_id: ActionId::ChatQueue,
        label: "Queue message (sent when the turn ends)",
        sequence: "Alt+Enter",
        keys: &KEYS_ALT_ENTER,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.toggle_processes",
        action_id: ActionId::ChatToggleProcesses,
        label: "Toggle processes drawer",
        sequence: "Ctrl+Shift+P",
        keys: &KEYS_CTRL_SHIFT_P,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.switch_prev",
        action_id: ActionId::ChatSessionPrev,
        label: "Previous session in the list",
        sequence: "Alt+Up",
        keys: &KEYS_ALT_UP,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    ShortcutAction {
        id: "chat.switch_next",
        action_id: ActionId::ChatSessionNext,
        label: "Next session in the list",
        sequence: "Alt+Down",
        keys: &KEYS_ALT_DOWN,
        scopes: &SCOPE_SCREEN_CHAT,
    },
    // Q10 inline prompt (scope ChatPrompt: only while a prompt waits). The
    // rows come before the Q7 shell rows, so Tab lands in the prompt first.
    ShortcutAction {
        id: "chat.prompt_choice_1",
        action_id: ActionId::PromptChoice1,
        label: "Prompt: choose the 1st option",
        sequence: "Alt+1",
        keys: &KEYS_ALT_1,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_choice_2",
        action_id: ActionId::PromptChoice2,
        label: "Prompt: choose the 2nd option",
        sequence: "Alt+2",
        keys: &KEYS_ALT_2,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_choice_3",
        action_id: ActionId::PromptChoice3,
        label: "Prompt: choose the 3rd option",
        sequence: "Alt+3",
        keys: &KEYS_ALT_3,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_choice_4",
        action_id: ActionId::PromptChoice4,
        label: "Prompt: choose the 4th option",
        sequence: "Alt+4",
        keys: &KEYS_ALT_4,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_allow_once",
        action_id: ActionId::PromptAllowOnce,
        label: "Prompt: allow this command once",
        sequence: "Alt+Y",
        keys: &KEYS_ALT_Y,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_deny",
        action_id: ActionId::PromptDeny,
        label: "Prompt: deny",
        sequence: "Alt+N",
        keys: &KEYS_ALT_N,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_focus",
        action_id: ActionId::PromptFocus,
        label: "Prompt: move focus into the prompt",
        sequence: "Tab",
        keys: &KEYS_TAB,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    // Card Q10b batch clarify keys (same scope). Alt+1..9 answer the focused
    // question; Shift+Tab steps back a section; Ctrl+Enter submits when every
    // question is answered; Esc leaves a section field for the block.
    ShortcutAction {
        id: "chat.prompt_choice_5",
        action_id: ActionId::PromptChoice5,
        label: "Prompt: choose the 5th option",
        sequence: "Alt+5",
        keys: &KEYS_ALT_5,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_choice_6",
        action_id: ActionId::PromptChoice6,
        label: "Prompt: choose the 6th option",
        sequence: "Alt+6",
        keys: &KEYS_ALT_6,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_choice_7",
        action_id: ActionId::PromptChoice7,
        label: "Prompt: choose the 7th option",
        sequence: "Alt+7",
        keys: &KEYS_ALT_7,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_choice_8",
        action_id: ActionId::PromptChoice8,
        label: "Prompt: choose the 8th option",
        sequence: "Alt+8",
        keys: &KEYS_ALT_8,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_choice_9",
        action_id: ActionId::PromptChoice9,
        label: "Prompt: choose the 9th option",
        sequence: "Alt+9",
        keys: &KEYS_ALT_9,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_focus_prev",
        action_id: ActionId::PromptFocusPrev,
        label: "Prompt: previous question",
        sequence: "Shift+Tab",
        keys: &KEYS_SHIFT_TAB,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_submit",
        action_id: ActionId::PromptSubmit,
        label: "Prompt: submit all answers",
        sequence: "Ctrl+Enter",
        keys: &KEYS_CTRL_RETURN,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    ShortcutAction {
        id: "chat.prompt_escape",
        action_id: ActionId::PromptEscape,
        label: "Prompt: leave the answer box",
        sequence: "Esc",
        keys: &KEYS_ESCAPE,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    // Card t_1f7cf180: Space toggles a multi-select choice. The registry only
    // takes the key when a multi-select chip holds focus; otherwise the
    // command declines and the key stays with the composer or the button.
    ShortcutAction {
        id: "chat.prompt_toggle",
        action_id: ActionId::PromptToggle,
        label: "Prompt: toggle the focused choice",
        sequence: "Space",
        keys: &KEYS_SPACE,
        scopes: &SCOPE_CHAT_PROMPT,
    },
    // Q6 session switcher keys (Switcher scope: the popup is open).
    ShortcutAction {
        id: "switcher.move_up",
        action_id: ActionId::SwitcherMoveUp,
        label: "Switcher: move selection up",
        sequence: "Up",
        keys: &KEYS_UP,
        scopes: &SCOPE_SWITCHER,
    },
    ShortcutAction {
        id: "switcher.move_down",
        action_id: ActionId::SwitcherMoveDown,
        label: "Switcher: move selection down",
        sequence: "Down",
        keys: &KEYS_DOWN,
        scopes: &SCOPE_SWITCHER,
    },
    ShortcutAction {
        id: "switcher.commit",
        action_id: ActionId::SwitcherCommit,
        label: "Switcher: open selected session",
        sequence: "Enter",
        keys: &KEYS_COMMIT,
        scopes: &SCOPE_SWITCHER,
    },
    ShortcutAction {
        id: "switcher.cancel",
        action_id: ActionId::SwitcherCancel,
        label: "Switcher: close",
        sequence: "Esc",
        keys: &KEYS_ESCAPE,
        scopes: &SCOPE_SWITCHER,
    },
    // Q7: F5 / Ctrl+R refresh the current screen. Listed LAST on purpose:
    // screen-scoped rows earlier in the table (kanban.refresh on F5) win.
    ShortcutAction {
        id: "app.refresh",
        action_id: ActionId::AppRefresh,
        label: "Refresh this screen",
        sequence: "F5 / Ctrl+R",
        keys: &KEYS_REFRESH,
        scopes: &SCOPE_MAIN,
    },
];

/// The QML command name a chat registry action runs on the chat transcript
/// (the shell emits it as `chatCommandRequested`); None for other actions.
pub fn chat_command_name(id: ActionId) -> Option<&'static str> {
    Some(match id {
        ActionId::ChatPageUp => "chat.page_up",
        ActionId::ChatPageDown => "chat.page_down",
        ActionId::ChatTop => "chat.scroll_top",
        ActionId::ChatBottom => "chat.scroll_bottom",
        ActionId::ChatCopyLastAgent => "chat.copy_last_agent",
        ActionId::ChatTranscriptUp => "chat.transcript_up",
        ActionId::ChatTranscriptDown => "chat.transcript_down",
        ActionId::ChatTranscriptFirst => "chat.transcript_first",
        ActionId::ChatTranscriptLast => "chat.transcript_last",
        ActionId::ChatTranscriptToggle => "chat.transcript_toggle",
        ActionId::ChatTranscriptLeave => "chat.transcript_leave",
        ActionId::ChatTranscriptCopy => "chat.transcript_copy",
        ActionId::ChatToggleBlocks => "chat.toggle_blocks",
        ActionId::ChatSend => "chat.send",
        ActionId::ChatRecallPrev => "chat.recall_prev",
        ActionId::ChatRecallNext => "chat.recall_next",
        ActionId::ChatEscape => "chat.escape",
        ActionId::ChatInterrupt => "chat.interrupt",
        ActionId::ChatQueue => "chat.queue",
        ActionId::ChatToggleProcesses => "chat.toggle_processes",
        ActionId::PromptChoice1 => "chat.prompt_choice_1",
        ActionId::PromptChoice2 => "chat.prompt_choice_2",
        ActionId::PromptChoice3 => "chat.prompt_choice_3",
        ActionId::PromptChoice4 => "chat.prompt_choice_4",
        ActionId::PromptAllowOnce => "chat.prompt_allow_once",
        ActionId::PromptDeny => "chat.prompt_deny",
        ActionId::PromptFocus => "chat.prompt_focus",
        ActionId::PromptChoice5 => "chat.prompt_choice_5",
        ActionId::PromptChoice6 => "chat.prompt_choice_6",
        ActionId::PromptChoice7 => "chat.prompt_choice_7",
        ActionId::PromptChoice8 => "chat.prompt_choice_8",
        ActionId::PromptChoice9 => "chat.prompt_choice_9",
        ActionId::PromptFocusPrev => "chat.prompt_focus_prev",
        ActionId::PromptSubmit => "chat.prompt_submit",
        ActionId::PromptEscape => "chat.prompt_escape",
        ActionId::PromptToggle => "chat.prompt_toggle",
        ActionId::SlashNext => "chat.slash_next",
        ActionId::SlashPrev => "chat.slash_prev",
        ActionId::SlashAccept => "chat.slash_accept",
        ActionId::SlashClose => "chat.slash_close",
        ActionId::ChatModelPicker => "chat.model_picker",
        ActionId::ChatReasoningPicker => "chat.reasoning_picker",
        ActionId::ChatPickerUp => "chat.picker_up",
        ActionId::ChatPickerDown => "chat.picker_down",
        ActionId::ChatPickerCommit => "chat.picker_commit",
        ActionId::ChatPickerCancel => "chat.picker_cancel",
        _ => return None,
    })
}

/// The QML command name a kanban registry action runs on the kanban page
/// (the shell emits it as `kanbanCommandRequested`); None for other actions.
pub fn kanban_command_name(id: ActionId) -> Option<&'static str> {
    Some(match id {
        ActionId::KanbanMoveLeft => "kanban.move_left",
        ActionId::KanbanMoveRight => "kanban.move_right",
        ActionId::KanbanMoveUp => "kanban.move_up",
        ActionId::KanbanMoveDown => "kanban.move_down",
        ActionId::KanbanFirst => "kanban.first",
        ActionId::KanbanLast => "kanban.last",
        ActionId::KanbanOpen => "kanban.open",
        ActionId::KanbanClose => "kanban.close",
        ActionId::KanbanRefresh => "kanban.refresh",
        ActionId::KanbanTabPrev => "kanban.tab_prev",
        ActionId::KanbanTabNext => "kanban.tab_next",
        ActionId::KanbanToggleColumn => "kanban.toggle_column",
        ActionId::KanbanFocusAnswer => "kanban.focus_answer",
        ActionId::KanbanSubmit => "kanban.submit",
        ActionId::KanbanTriage => "kanban.triage",
        ActionId::KanbanReady => "kanban.ready",
        ActionId::KanbanUnblock => "kanban.unblock",
        ActionId::KanbanBlock => "kanban.block",
        ActionId::KanbanComplete => "kanban.complete",
        ActionId::KanbanArchive => "kanban.archive",
        ActionId::KanbanWorkerOpen => "kanban.worker_open",
        ActionId::KanbanLogOpen => "kanban.log_open",
        ActionId::KanbanLogClose => "kanban.log_close",
        ActionId::KanbanConfirm => "kanban.confirm",
        ActionId::KanbanConfirmCancel => "kanban.confirm_cancel",
        ActionId::KanbanBoardTab1 => "kanban.board_tab_1",
        ActionId::KanbanBoardTab2 => "kanban.board_tab_2",
        ActionId::KanbanBoardTab3 => "kanban.board_tab_3",
        ActionId::KanbanBoardTab4 => "kanban.board_tab_4",
        ActionId::KanbanBoardFilter => "kanban.board_filter",
        ActionId::KanbanBoardFilterCommit => "kanban.board_filter_commit",
        ActionId::KanbanBoardFilterCancel => "kanban.board_filter_cancel",
        _ => return None,
    })
}

/// The registry as a slice (first match in order wins).
pub fn registry() -> &'static [ShortcutAction] {
    &REGISTRY
}

/// Look up a registered action by its dotted id.
pub fn action_by_id(id: &str) -> Option<&'static ShortcutAction> {
    registry().iter().find(|a| a.id == id)
}

/// A raw key event forwarded from QML (no Qt types cross this boundary).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent<'a> {
    /// Qt::Key as i32 (`event.key`).
    pub key: i32,
    /// Qt::KeyboardModifier bits (`event.modifiers`).
    pub mods: i32,
    /// `event.text` — printable characters carry the typed character.
    pub text: &'a str,
}

/// Where a key event is being matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchCtx<'a> {
    pub palette_open: bool,
    /// Q6: the session switcher popup is open (modal, like the palette).
    pub switcher_open: bool,
    /// Q10: an inline approval or clarify prompt is waiting for an answer.
    pub prompt_pending: bool,
    /// Q11: the slash-command autocomplete popup is open above the composer.
    pub slash_open: bool,
    /// Q23: the model or reasoning picker is open above the composer.
    pub picker_open: bool,
    /// The kanban detail's confirm prompt is open (drives the ConfirmDialog scope).
    pub confirm_open: bool,
    /// t_4379e8a5: the maximized live worker log is open (drives KanbanLog).
    pub log_open: bool,
    /// t_83fc458a: the kanban board filter is open (drives KanbanBoardFilter).
    pub board_filter_open: bool,
    /// t_01bee4c7: the transcript holds keyboard focus on the chat screen
    /// (drives the ChatTranscript scope; the composer never sets it).
    pub transcript_focus: bool,
    pub current_screen: &'a str,
}

/// Is this event a palette query edit appending exactly one character?
pub fn is_edit_char(ev: &KeyEvent) -> bool {
    let mut chars = ev.text.chars();
    let single = matches!((chars.next(), chars.next()), (Some(_), None));
    single && ev.text.chars().all(|c| !c.is_control()) && ev.mods & qt::FORBIDDEN_EDIT_MODS == 0
}

/// Is this event a palette query edit erasing the last character?
pub fn is_edit_backspace(ev: &KeyEvent) -> bool {
    ev.key == qt::KEY_BACKSPACE && ev.mods & qt::FORBIDDEN_EDIT_MODS == 0
}

fn combo_matches(combo: &KeyCombo, ev: &KeyEvent) -> bool {
    match combo.alt_text {
        // Strict key combo: required mods present, the rest of RELEVANT absent.
        None => {
            combo.key == ev.key
                && (ev.mods & combo.mods) == combo.mods
                && (ev.mods & !combo.mods & qt::RELEVANT_MODS) == 0
        }
        // Text combo: key code OR printable text, Ctrl/Alt/Meta forbidden so
        // ordinary typing never triggers it.
        Some(text) => {
            ev.mods & qt::FORBIDDEN_EDIT_MODS == 0 && (combo.key == ev.key || ev.text == text)
        }
    }
}

fn scope_enabled(scopes: &[Scope], ctx: &MatchCtx) -> bool {
    scopes.iter().any(|s| match *s {
        Scope::Always => true,
        Scope::Main => !ctx.palette_open && !ctx.switcher_open,
        Scope::Screen(id) => {
            !ctx.palette_open && !ctx.switcher_open && !ctx.picker_open && ctx.current_screen == id
        }
        Scope::Palette => ctx.palette_open,
        Scope::Switcher => ctx.switcher_open,
        Scope::ChatPrompt => {
            !ctx.palette_open
                && !ctx.switcher_open
                && ctx.prompt_pending
                && ctx.current_screen == SCREENS[0].id
        }
        Scope::SlashPopup => {
            !ctx.palette_open
                && !ctx.switcher_open
                && ctx.slash_open
                && ctx.current_screen == SCREENS[0].id
        }
        Scope::ConfirmDialog => {
            !ctx.palette_open
                && !ctx.switcher_open
                && ctx.confirm_open
                && ctx.current_screen == SCREENS[5].id
        }
        Scope::ChatTranscript => {
            !ctx.palette_open
                && !ctx.switcher_open
                && !ctx.picker_open
                && ctx.transcript_focus
                && ctx.current_screen == SCREENS[0].id
        }
        Scope::ChatPicker => {
            !ctx.palette_open
                && !ctx.switcher_open
                && ctx.picker_open
                && ctx.current_screen == SCREENS[0].id
        }
        Scope::KanbanLog => {
            !ctx.palette_open
                && !ctx.switcher_open
                && ctx.log_open
                && ctx.current_screen == SCREENS[5].id
        }
        Scope::KanbanBoardFilter => {
            !ctx.palette_open
                && !ctx.switcher_open
                && ctx.board_filter_open
                && ctx.current_screen == SCREENS[5].id
        }
    })
}

/// Match a key event against the registry within the ctx's active scopes.
///
/// While the palette is open the BRIDGE consumes printable characters and
/// Backspace as query edits BEFORE consulting this — the modal-dispatch order
/// lives there, the pure matching lives here.
pub fn dispatch(ctx: &MatchCtx, ev: &KeyEvent) -> Option<&'static ShortcutAction> {
    registry()
        .iter()
        .find(|a| scope_enabled(a.scopes, ctx) && a.keys.iter().any(|c| combo_matches(c, ev)))
}

/// Actions offered as palette commands given the screen it opened from:
/// `Always`, `Main` and `Screen(current)` scopes. `Palette`-scope bindings
/// (the palette-internal Up/Down/Enter/Esc) are never listed.
/// `confirm_open` is the kanban detail's confirm prompt: while it is set on the
/// kanban screen, the confirm keys are listed too.
pub fn listed_actions(current_screen: &str, confirm_open: bool) -> Vec<&'static ShortcutAction> {
    // The slash popup keys are documented on the chat screen, so the listing
    // counts that scope as open (it is only enabled on chat, like the rest).
    let ctx = MatchCtx {
        palette_open: false,
        switcher_open: false,
        prompt_pending: false,
        slash_open: true,
        picker_open: false,
        confirm_open,
        // t_4379e8a5: listed as if the log were open, like the slash popup.
        log_open: true,
        board_filter_open: false,
        // Listed as if the transcript held focus, like the slash popup above.
        transcript_focus: true,
        current_screen,
    };
    registry()
        .iter()
        .filter(|a| {
            a.scopes.iter().any(|s| {
                matches!(
                    s,
                    Scope::Always
                        | Scope::Main
                        | Scope::Screen(_)
                        | Scope::SlashPopup
                        | Scope::ConfirmDialog
                        | Scope::ChatTranscript
                        | Scope::KanbanLog
                )
            }) && scope_enabled(a.scopes, &ctx)
        })
        .collect()
}

/// [`listed_actions`] filtered by a fuzzy query, best match first. An empty
/// query returns the full list in registry order.
pub fn fuzzy_filter(
    current_screen: &str,
    confirm_open: bool,
    query: &str,
) -> Vec<&'static ShortcutAction> {
    let commands = listed_actions(current_screen, confirm_open);
    if query.is_empty() {
        return commands;
    }
    let mut ranked: Vec<(i32, usize, &'static ShortcutAction)> = commands
        .into_iter()
        .enumerate()
        .filter_map(|(i, a)| fuzzy_over(a, query).map(|score| (score, i, a)))
        .collect();
    ranked.sort_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(&y.1)));
    ranked.into_iter().map(|(_, _, a)| a).collect()
}

/// Best fuzzy score of one action across its matchable fields (label and id).
fn fuzzy_over(action: &ShortcutAction, query: &str) -> Option<i32> {
    let label = fuzzy_match(action.label, query);
    let id = fuzzy_match(action.id, query);
    label.into_iter().chain(id).max()
}

/// Case-insensitive subsequence match with a small deterministic score:
/// +10 word start, +8 adjacency, gap penalty. Higher is better, `None` is
/// no match.
pub(crate) fn fuzzy_match(haystack: &str, needle: &str) -> Option<i32> {
    if needle.is_empty() {
        return Some(0);
    }
    let hay: Vec<char> = haystack.to_lowercase().chars().collect();
    let ned: Vec<char> = needle.to_lowercase().chars().collect();
    let mut ni = 0usize;
    let mut score = 0i32;
    let mut prev: Option<usize> = None;
    for (hi, &c) in hay.iter().enumerate() {
        if ni == ned.len() {
            break;
        }
        if c != ned[ni] {
            continue;
        }
        let word_start = hi == 0 || !hay[hi - 1].is_alphanumeric();
        score += i32::from(word_start) * 10;
        score += match prev {
            Some(p) if p + 1 == hi => 8,
            // gap penalty: one point per skipped char, bounded small
            Some(p) => -((hi - p) as i32).min(9),
            None => 0,
        };
        prev = Some(hi);
        ni += 1;
    }
    (ni == ned.len()).then_some(score)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(key: i32, mods: i32, text: &str) -> KeyEvent<'_> {
        KeyEvent { key, mods, text }
    }

    fn ctx(screen: &str) -> MatchCtx<'_> {
        MatchCtx {
            palette_open: false,
            switcher_open: false,
            slash_open: false,
            picker_open: false,
            confirm_open: false,
            log_open: false,
            board_filter_open: false,
            transcript_focus: false,
            prompt_pending: false,
            current_screen: screen,
        }
    }

    fn ctx_open(screen: &str) -> MatchCtx<'_> {
        MatchCtx {
            palette_open: true,
            switcher_open: false,
            slash_open: false,
            picker_open: false,
            confirm_open: false,
            log_open: false,
            board_filter_open: false,
            transcript_focus: false,
            prompt_pending: false,
            current_screen: screen,
        }
    }

    #[test]
    fn table_integrity() {
        let mut ids = std::collections::HashSet::new();
        for a in registry() {
            assert!(!a.id.is_empty() && !a.label.is_empty());
            // Palette-only actions (Q8) have no keys and no sequence; every
            // key-bound action must show its sequence.
            assert!(
                a.keys.is_empty() || !a.sequence.is_empty(),
                "{} has keys but no sequence",
                a.id
            );
            assert!(!a.scopes.is_empty(), "{} has no scopes", a.id);
            assert!(ids.insert(a.id), "duplicate id {}", a.id);
        }
        // nav actions track the screens table (rail/palette derive from it).
        for s in SCREENS {
            assert!(action_by_id(&format!("nav.{}", s.id)).is_some());
        }
    }

    /// t_83fc458a: the board tabs (Alt+1..4, kanban scope) and the prompt
    /// keys (Alt+1..9, chat prompt scope) share combos but never fire
    /// together: the prompt scope is live only on the chat screen, the tabs
    /// only on kanban, so each combo resolves to one of them per screen.
    #[test]
    fn board_tab_and_prompt_keys_never_fire_together() {
        let reg = registry();
        let tabs: Vec<&ShortcutAction> = reg
            .iter()
            .filter(|a| a.id.starts_with("kanban.board_tab_"))
            .collect();
        assert_eq!(tabs.len(), 4, "Alt+1..4 board tabs");
        for tab in &tabs {
            assert!(
                tab.scopes.contains(&Scope::Screen(SCREENS[5].id)),
                "{}",
                tab.id
            );
        }
        // The combos do overlap (Alt+1..4 are also prompt keys), so the rule
        // is the scope: on every screen, with a prompt pending or not, Alt+1
        // resolves to at most one of the two, and only on its own screen.
        let alt_1 = ev(qt::key_ascii(b'1'), ALT, "");
        for screen in SCREENS {
            for pending in [false, true] {
                let mut c = ctx(screen.id);
                c.prompt_pending = pending;
                let hit = dispatch(&c, &alt_1).map(|a| a.id);
                let is_tab = hit.is_some_and(|id| id.starts_with("kanban.board_tab_"));
                let is_prompt = hit.is_some_and(|id| id.starts_with("chat.prompt_"));
                assert!(!(is_tab && is_prompt), "{} pending={pending}", screen.id);
                if is_tab {
                    assert_eq!(screen.id, SCREENS[5].id, "tab outside kanban");
                }
                if is_prompt {
                    assert_eq!(screen.id, SCREENS[0].id, "prompt outside chat");
                }
            }
        }
        let mut on_kanban = ctx(SCREENS[5].id);
        on_kanban.prompt_pending = true;
        assert_eq!(
            dispatch(&on_kanban, &alt_1).map(|a| a.id),
            Some("kanban.board_tab_1")
        );
    }

    /// t_83fc458a: the board filter keys. Enter and Esc belong to the filter
    /// only while it is open on the kanban screen; Alt+F is bound to the
    /// filter on kanban and to nothing on any other screen.
    #[test]
    fn board_filter_keys_live_only_while_the_filter_is_open() {
        let enter = ev(qt::KEY_RETURN, 0, "\r");
        let esc = ev(qt::KEY_ESCAPE, 0, "");
        let alt_f = ev(qt::key_ascii(b'F'), ALT, "");
        fn open(screen: &str) -> MatchCtx<'_> {
            MatchCtx {
                board_filter_open: true,
                ..ctx(screen)
            }
        }
        let kanban = SCREENS[5].id;
        assert_eq!(
            dispatch(&open(kanban), &enter).map(|a| a.id),
            Some("kanban.board_filter_commit")
        );
        assert_eq!(
            dispatch(&open(kanban), &esc).map(|a| a.id),
            Some("kanban.board_filter_cancel")
        );
        assert_eq!(
            dispatch(&ctx(kanban), &enter).map(|a| a.id),
            Some("kanban.open")
        );
        assert_eq!(
            dispatch(&ctx(kanban), &esc).map(|a| a.id),
            Some("kanban.close")
        );
        assert_ne!(
            dispatch(&open(SCREENS[0].id), &enter).map(|a| a.id),
            Some("kanban.board_filter_commit")
        );
        assert_eq!(
            dispatch(&ctx(kanban), &alt_f).map(|a| a.id),
            Some("kanban.board_filter")
        );
        for screen in SCREENS {
            if screen.id != kanban {
                assert_ne!(
                    dispatch(&ctx(screen.id), &alt_f).map(|a| a.id),
                    Some("kanban.board_filter"),
                    "Alt+F must stay kanban-only ({})",
                    screen.id
                );
            }
        }
        // The filter rows are not offered in the palette while it is closed.
        let listed: Vec<&str> = listed_actions(kanban, false).iter().map(|a| a.id).collect();
        assert!(!listed.contains(&"kanban.board_filter_commit"));
        assert!(listed.contains(&"kanban.board_filter"));
    }

    /// Q12: two actions collide when some event could be claimed by both — a
    /// shared scope (or one of them `Always`), and an identical key/mods pair.
    /// `Main` and `Screen(_)` are both live on a plain screen, so they overlap.
    /// Deliberate shadows are listed in `INTENTIONAL_SHADOWS`: the screen row
    /// sits earlier in the table and `dispatch` takes the first match.
    #[test]
    fn no_key_combo_collides_within_a_scope() {
        const INTENTIONAL_SHADOWS: &[(&str, &str)] = &[
            ("kanban.refresh", "app.refresh"),
            // The confirm prompt sits over the kanban detail: while it is open
            // Enter and Esc are its keys (listed earlier, so dispatch takes them).
            ("kanban.confirm", "kanban.open"),
            ("kanban.confirm_cancel", "kanban.close"),
            // t_01bee4c7: with the transcript focused, its keys shadow the chat
            // rows listed after them (Up/Down recall, Esc interrupt/leave), so
            // the focused transcript owns those keys. Space: a focused prompt
            // chip never coexists with transcript focus, so the transcript toggle
            // wins while the transcript holds focus.
            ("chat.transcript_up", "chat.recall_prev"),
            ("chat.transcript_down", "chat.recall_next"),
            ("chat.transcript_leave", "chat.escape"),
            ("chat.transcript_leave", "chat.prompt_escape"),
            ("chat.transcript_toggle", "chat.prompt_toggle"),
            // t_4379e8a5: the maximized log's Esc shadows the detail's Esc.
            ("kanban.log_close", "kanban.close"),
            // t_83fc458a: the open board filter's Enter and Esc shadow the
            // kanban rows (listed earlier, so dispatch takes them).
            ("kanban.board_filter_commit", "kanban.open"),
            ("kanban.board_filter_cancel", "kanban.close"),
        ];
        fn overlaps(a: Scope, b: Scope) -> bool {
            match (a, b) {
                (Scope::Always, _) | (_, Scope::Always) => true,
                (Scope::Main, Scope::Screen(_)) | (Scope::Screen(_), Scope::Main) => true,
                (Scope::Main, Scope::ConfirmDialog) | (Scope::ConfirmDialog, Scope::Main) => true,
                (Scope::Main, Scope::KanbanLog) | (Scope::KanbanLog, Scope::Main) => true,
                (Scope::Main, Scope::KanbanBoardFilter)
                | (Scope::KanbanBoardFilter, Scope::Main) => true,
                (Scope::KanbanBoardFilter, Scope::Screen(x))
                | (Scope::Screen(x), Scope::KanbanBoardFilter) => x == SCREENS[5].id,
                (Scope::KanbanLog, Scope::Screen(x)) | (Scope::Screen(x), Scope::KanbanLog) => {
                    x == SCREENS[5].id
                }
                (Scope::ConfirmDialog, Scope::Screen(x))
                | (Scope::Screen(x), Scope::ConfirmDialog) => x == SCREENS[5].id,
                (Scope::Screen(x), Scope::Screen(y)) => x == y,
                // t_01bee4c7: the transcript scope sits over the chat screen,
                // the palette-closed shell, and an open prompt (the prompt
                // keys are live there too). Slash popup and transcript focus
                // never hold at once (the popup opens from the composer).
                (Scope::ChatTranscript, Scope::Screen(x))
                | (Scope::Screen(x), Scope::ChatTranscript) => x == SCREENS[0].id,
                (Scope::ChatPicker, Scope::Main) | (Scope::Main, Scope::ChatPicker) => true,
                (Scope::ChatTranscript, Scope::Main)
                | (Scope::Main, Scope::ChatTranscript)
                | (Scope::ChatTranscript, Scope::ChatPrompt)
                | (Scope::ChatPrompt, Scope::ChatTranscript) => true,
                (x, y) => x == y,
            }
        }
        let reg = registry();
        for (i, a) in reg.iter().enumerate() {
            for b in reg.iter().skip(i + 1) {
                let shared = a
                    .scopes
                    .iter()
                    .any(|sa| b.scopes.iter().any(|sb| overlaps(*sa, *sb)));
                if !shared {
                    continue;
                }
                let shadow = INTENTIONAL_SHADOWS.contains(&(a.id, b.id));
                for ka in a.keys {
                    for kb in b.keys {
                        if ka.key == kb.key && ka.mods == kb.mods {
                            assert!(
                                shadow,
                                "{} and {} both bind key {:#x} with mods {:#x}",
                                a.id, b.id, ka.key, ka.mods
                            );
                        }
                    }
                }
            }
        }
    }

    /// Q12: the keyboard reference mirrors the registry. Every row is
    /// `| `id` | action | `keys` |`; the id must exist and the keys must equal
    /// the registry sequence, and every key-bound action must have a row.
    #[test]
    fn keyboard_doc_table_matches_registry() {
        let doc = include_str!("../../../docs/KEYBOARD.md");
        let mut documented = std::collections::HashSet::new();
        for line in doc.lines().filter(|l| l.starts_with("| `")) {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            assert!(cells.len() >= 5, "malformed keyboard row: {line}");
            let id = cells[1].trim_matches('`');
            let keys = cells[3].trim_matches('`');
            let action =
                action_by_id(id).unwrap_or_else(|| panic!("keyboard doc lists unknown id {id}"));
            assert_eq!(keys, action.sequence, "keyboard doc keys for {id}");
            assert!(documented.insert(id), "keyboard doc lists {id} twice");
        }
        for a in registry() {
            if !a.sequence.is_empty() {
                assert!(
                    documented.contains(a.id),
                    "{} is missing from the keyboard reference",
                    a.id
                );
            }
        }
    }

    #[test]
    fn strict_modifiers_matching() {
        let q = qt::key_ascii(b'Q');
        // exact match: anywhere
        assert!(dispatch(&ctx("chat"), &ev(q, qt::MOD_CTRL, "")).is_some());
        // missing / extra modifiers rejected
        assert!(dispatch(&ctx("chat"), &ev(q, 0, "q")).is_none());
        assert!(dispatch(&ctx("chat"), &ev(q, qt::MOD_CTRL | qt::MOD_SHIFT, "")).is_none());
        assert!(dispatch(&ctx("chat"), &ev(q, qt::MOD_CTRL | qt::MOD_ALT, "")).is_none());
        // keypad modifier is tolerated on strict combos
        assert!(dispatch(&ctx("chat"), &ev(q, qt::MOD_CTRL | qt::MOD_KEYPAD, "q")).is_some());
    }

    #[test]
    fn text_combo_matches_question_mark() {
        let shift = qt::MOD_SHIFT;
        // ? via its Qt key code (shifted or unshifted)
        assert!(dispatch(&ctx("chat"), &ev(qt::KEY_QUESTION, shift, "?")).is_some());
        assert!(dispatch(&ctx("chat"), &ev(qt::KEY_QUESTION, 0, "")).is_some());
        // ? via printable text with an unrelated key code (layout variants)
        assert!(dispatch(&ctx("chat"), &ev(qt::key_ascii(b'/'), shift, "?")).is_some());
        // Ctrl/Alt/Meta + ? never matches (that is a real combo, not typing)
        assert!(dispatch(&ctx("chat"), &ev(qt::KEY_QUESTION, qt::MOD_ALT, "?")).is_none());
        // other printable characters never match
        assert!(dispatch(&ctx("chat"), &ev(qt::key_ascii(b'7'), shift, "&")).is_none());
    }

    fn ctx_prompt(screen: &str, pending: bool) -> MatchCtx<'_> {
        MatchCtx {
            palette_open: false,
            switcher_open: false,
            slash_open: false,
            picker_open: false,
            confirm_open: false,
            log_open: false,
            board_filter_open: false,
            transcript_focus: false,
            prompt_pending: pending,
            current_screen: screen,
        }
    }

    fn focus_ctx(screen: &str) -> MatchCtx<'_> {
        MatchCtx {
            transcript_focus: true,
            ..ctx(screen)
        }
    }

    /// t_01bee4c7: the transcript keys are live only while the transcript
    /// holds focus on the chat screen; the composer keeps Up/Down recall and
    /// Enter/Space typing.
    #[test]
    fn transcript_keys_need_transcript_focus_on_chat() {
        let id = |c: MatchCtx, e: &KeyEvent| dispatch(&c, e).map(|a| a.id);
        let up = ev(qt::KEY_UP, 0, "");
        let k = ev(qt::key_ascii(b'K'), 0, "k");
        let down = ev(qt::KEY_DOWN, 0, "");
        let j = ev(qt::key_ascii(b'J'), 0, "j");
        let home = ev(qt::KEY_HOME, 0, "");
        let end = ev(qt::KEY_END, 0, "");
        assert_eq!(id(focus_ctx("chat"), &up), Some("chat.transcript_up"));
        assert_eq!(id(focus_ctx("chat"), &k), Some("chat.transcript_up"));
        assert_eq!(id(focus_ctx("chat"), &down), Some("chat.transcript_down"));
        assert_eq!(id(focus_ctx("chat"), &j), Some("chat.transcript_down"));
        assert_eq!(id(focus_ctx("chat"), &home), Some("chat.transcript_first"));
        assert_eq!(id(focus_ctx("chat"), &end), Some("chat.transcript_last"));
        // Without transcript focus (the composer), Up recalls and j/k are text.
        assert_eq!(id(ctx("chat"), &up), Some("chat.recall_prev"));
        assert_eq!(id(ctx("chat"), &down), Some("chat.recall_next"));
        assert_eq!(id(ctx("chat"), &k), None);
        assert_eq!(id(ctx("chat"), &j), None);
        assert_eq!(id(ctx("chat"), &home), None);
        // Other screens and open popups never see them.
        assert_eq!(id(focus_ctx("sessions"), &k), None);
        assert_eq!(id(focus_ctx("sessions"), &home), None);
        assert_eq!(
            id(
                MatchCtx {
                    transcript_focus: true,
                    ..ctx_open("chat")
                },
                &k
            ),
            None
        );
    }

    /// t_01bee4c7: Enter and Space toggle the focused block only while the
    /// transcript has focus; Esc leaves the transcript (or interrupts a turn,
    /// as chat.escape does) and falls back to chat.escape without focus.
    #[test]
    fn transcript_toggle_and_leave_keys() {
        let id = |c: MatchCtx, e: &KeyEvent| dispatch(&c, e).map(|a| a.id);
        let enter = ev(qt::KEY_RETURN, 0, "\r");
        let keypad_enter = ev(qt::KEY_ENTER, 0, "\r");
        let space = ev(qt::key_ascii(b' '), 0, " ");
        let esc = ev(qt::KEY_ESCAPE, 0, "");
        assert_eq!(
            id(focus_ctx("chat"), &enter),
            Some("chat.transcript_toggle")
        );
        assert_eq!(
            id(focus_ctx("chat"), &keypad_enter),
            Some("chat.transcript_toggle")
        );
        assert_eq!(
            id(focus_ctx("chat"), &space),
            Some("chat.transcript_toggle")
        );
        assert_eq!(id(ctx("chat"), &enter), None);
        assert_eq!(id(ctx("chat"), &space), None);
        assert_eq!(id(focus_ctx("chat"), &esc), Some("chat.transcript_leave"));
        assert_eq!(id(ctx("chat"), &esc), Some("chat.escape"));
        // A pending prompt keeps its Space chip toggle when it is focused
        // (the transcript never holds focus at the same time in practice).
        let prompt = MatchCtx {
            prompt_pending: true,
            ..focus_ctx("chat")
        };
        assert_eq!(id(prompt, &space), Some("chat.transcript_toggle"));
    }

    /// QoL Q22: Y copies the focused message while the transcript has focus
    /// only. Ctrl+C is never bound, so a text selection keeps Qt's own copy.
    #[test]
    fn transcript_copy_key_and_ctrl_c_passthrough() {
        let id = |c: MatchCtx, e: &KeyEvent| dispatch(&c, e).map(|a| a.id);
        let y = ev(qt::key_ascii(b'Y'), 0, "y");
        assert_eq!(id(focus_ctx("chat"), &y), Some("chat.transcript_copy"));
        assert_eq!(id(ctx("chat"), &y), None);
        assert_eq!(id(focus_ctx("sessions"), &y), None);
        let ctrl_c = ev(qt::key_ascii(b'C'), qt::MOD_CTRL, "\x03");
        assert_eq!(id(focus_ctx("chat"), &ctrl_c), None);
        assert_eq!(id(ctx("chat"), &ctrl_c), None);
        assert!(
            registry().iter().all(|a| a
                .keys
                .iter()
                .all(|k| !(k.key == qt::key_ascii(b'C') && k.mods == qt::MOD_CTRL))),
            "no action binds Ctrl+C"
        );
    }

    /// t_01bee4c7: Ctrl+O toggles every block from either focus on the chat
    /// screen, and never over a popup or on another screen.
    #[test]
    fn ctrl_o_toggles_all_blocks_on_chat_only() {
        let id = |c: MatchCtx, e: &KeyEvent| dispatch(&c, e).map(|a| a.id);
        let ctrl_o = ev(qt::key_ascii(b'O'), qt::MOD_CTRL, "\x0f");
        assert_eq!(id(ctx("chat"), &ctrl_o), Some("chat.toggle_blocks"));
        assert_eq!(id(focus_ctx("chat"), &ctrl_o), Some("chat.toggle_blocks"));
        assert_eq!(id(ctx_open("chat"), &ctrl_o), None);
        assert_eq!(id(ctx("sessions"), &ctrl_o), None);
    }

    /// t_01bee4c7: the `?` palette lists the transcript keys and Ctrl+O on the
    /// chat screen, whether or not the transcript holds focus.
    #[test]
    fn palette_lists_transcript_keys_on_chat() {
        let chat = listed_actions("chat", false);
        for want in [
            "chat.transcript_up",
            "chat.transcript_down",
            "chat.transcript_first",
            "chat.transcript_last",
            "chat.transcript_toggle",
            "chat.transcript_leave",
            "chat.transcript_copy",
            "chat.toggle_blocks",
        ] {
            assert!(
                chat.iter().any(|a| a.id == want),
                "{want} is listed on chat"
            );
        }
        let sessions = listed_actions("sessions", false);
        assert!(!sessions.iter().any(|a| a.id == "chat.transcript_up"));
    }

    /// Q10: the prompt keys are live only on the chat screen while a prompt
    /// waits, and never over a popup.
    #[test]
    fn prompt_keys_need_a_pending_prompt_on_the_chat_screen() {
        let alt_y = ev(qt::key_ascii(b'Y'), qt::MOD_ALT, "y");
        let alt_2 = ev(qt::key_ascii(b'2'), qt::MOD_ALT, "2");
        let tab = ev(qt::KEY_TAB, 0, "");
        let id = |c: MatchCtx, e: &KeyEvent| dispatch(&c, e).map(|a| a.id);
        assert_eq!(
            id(ctx_prompt("chat", true), &alt_y),
            Some("chat.prompt_allow_once")
        );
        assert_eq!(
            id(ctx_prompt("chat", true), &alt_2),
            Some("chat.prompt_choice_2")
        );
        assert_eq!(
            id(ctx_prompt("chat", true), &tab),
            Some("chat.prompt_focus")
        );
        assert_eq!(id(ctx_prompt("chat", false), &alt_y), None);
        assert_eq!(id(ctx_prompt("kanban", true), &alt_y), None);
        assert_eq!(id(ctx_open("chat"), &alt_y), None, "palette is modal");
        let open_palette = MatchCtx {
            prompt_pending: true,
            ..ctx_open("chat")
        };
        assert_eq!(id(open_palette, &tab), None);
        // Alt+N is deny; Ctrl+Enter is deliberately NOT an approve key.
        let alt_n = ev(qt::key_ascii(b'N'), qt::MOD_ALT, "n");
        assert_eq!(
            id(ctx_prompt("chat", true), &alt_n),
            Some("chat.prompt_deny")
        );
        // Ctrl+Enter submits a batch (Q10b); it is never an approve key.
        let ctrl_enter = ev(qt::KEY_RETURN, qt::MOD_CTRL, "");
        assert_eq!(
            id(ctx_prompt("chat", true), &ctrl_enter),
            Some("chat.prompt_submit")
        );
        assert_eq!(
            chat_command_name(ActionId::PromptAllowOnce),
            Some("chat.prompt_allow_once")
        );
    }

    #[test]
    fn space_toggles_only_while_a_prompt_is_pending() {
        let space = ev(qt::key_ascii(b' '), 0, " ");
        let id = |ctx: MatchCtx, e: &KeyEvent| dispatch(&ctx, e).map(|a| a.id);
        assert_eq!(
            id(ctx_prompt("chat", true), &space),
            Some("chat.prompt_toggle")
        );
        assert_eq!(
            id(ctx_prompt("chat", false), &space),
            None,
            "no pending clarify: Space is plain text"
        );
        assert_eq!(
            id(ctx_prompt("kanban", true), &space),
            None,
            "chat scope only"
        );
        assert_eq!(id(ctx_open("chat"), &space), None, "palette is modal");
        assert_eq!(
            chat_command_name(ActionId::PromptToggle),
            Some("chat.prompt_toggle")
        );
        let ctrl_space = ev(qt::key_ascii(b' '), qt::MOD_CTRL, " ");
        assert_eq!(
            id(ctx_prompt("chat", true), &ctrl_space),
            None,
            "Ctrl+Space is no toggle"
        );
    }

    #[test]
    fn kanban_keys_live_on_the_kanban_screen_only() {
        let on_kanban = ctx("kanban");
        let id = |key: i32, mods: i32, text: &str| {
            dispatch(&on_kanban, &ev(key, mods, text)).map(|a| a.id)
        };
        assert_eq!(id(qt::key_ascii(b'H'), 0, "h"), Some("kanban.move_left"));
        assert_eq!(id(qt::KEY_LEFT, 0, ""), Some("kanban.move_left"));
        assert_eq!(id(qt::KEY_RETURN, 0, "\r"), Some("kanban.open"));
        assert_eq!(id(qt::KEY_ESCAPE, 0, ""), Some("kanban.close"));
        assert_eq!(id(qt::KEY_F5, 0, ""), Some("kanban.refresh"));
        assert_eq!(id(qt::key_ascii(b'U'), 0, "u"), Some("kanban.unblock"));
        assert_eq!(id(qt::key_ascii(b'['), 0, "["), Some("kanban.tab_prev"));
        // Ctrl+Enter submits from a text field (the registry, not QML).
        assert_eq!(
            id(qt::KEY_RETURN, qt::MOD_CTRL, "\r"),
            Some("kanban.submit")
        );
        // A Ctrl-modified letter never matches a plain-letter combo.
        assert_eq!(id(qt::key_ascii(b'H'), qt::MOD_CTRL, "h"), None);
        // Plain letters are unbound off the kanban screen.
        let on_chat = ctx("chat");
        assert_eq!(
            dispatch(&on_chat, &ev(qt::key_ascii(b'H'), 0, "h")).map(|a| a.id),
            None
        );
        // Every kanban registry action has a QML command name.
        for action in registry().iter().filter(|a| a.id.starts_with("kanban.")) {
            assert!(
                kanban_command_name(action.action_id).is_some(),
                "{} has no command",
                action.id
            );
        }
    }

    /// The confirm prompt keys live only while the kanban detail's confirm is
    /// open: Enter confirms, Esc and Backspace cancel, and nothing else changes.
    #[test]
    fn confirm_keys_live_only_while_the_confirm_is_open() {
        let enter = ev(qt::KEY_RETURN, 0, "\r");
        let keypad_enter = ev(qt::KEY_ENTER, qt::MOD_KEYPAD, "\r");
        let esc = ev(qt::KEY_ESCAPE, 0, "");
        let backspace = ev(qt::KEY_BACKSPACE, 0, "");
        fn open(screen: &str) -> MatchCtx<'_> {
            MatchCtx {
                confirm_open: true,
                log_open: false,
                board_filter_open: false,
                transcript_focus: false,
                ..ctx(screen)
            }
        }
        let id = |c: MatchCtx, e: &KeyEvent| dispatch(&c, e).map(|a| a.id);
        assert_eq!(id(open("kanban"), &enter), Some("kanban.confirm"));
        assert_eq!(id(open("kanban"), &keypad_enter), Some("kanban.confirm"));
        assert_eq!(id(open("kanban"), &esc), Some("kanban.confirm_cancel"));
        assert_eq!(
            id(open("kanban"), &backspace),
            Some("kanban.confirm_cancel")
        );
        // Closed: Enter and Esc keep their kanban meanings, Backspace is unbound.
        assert_eq!(id(ctx("kanban"), &enter), Some("kanban.open"));
        assert_eq!(id(ctx("kanban"), &esc), Some("kanban.close"));
        assert_eq!(id(ctx("kanban"), &backspace), None);
        // Other screens never see the confirm keys, even with the flag set.
        assert_eq!(id(open("chat"), &backspace), None);
        assert_ne!(id(open("chat"), &esc), Some("kanban.confirm_cancel"));
        // A palette over the prompt is modal: the confirm keys stand down.
        let palette = MatchCtx {
            palette_open: true,
            ..open("kanban")
        };
        assert_eq!(id(palette, &esc), Some("palette.cancel"));
    }

    /// `?` lists the confirm keys only while the confirm prompt is open.
    /// t_4379e8a5: O maximizes the live log on the kanban screen; Esc leaves it
    /// only while the log is open (the detail's Esc is the fallback otherwise).
    #[test]
    fn log_keys_are_live_only_while_the_log_is_open() {
        let kanban = SCREENS[5].id;
        let mut closed = ctx(kanban);
        assert_eq!(
            dispatch(&closed, &ev(qt::key_ascii(b'O'), 0, "o")).map(|a| a.id),
            Some("kanban.log_open")
        );
        assert_eq!(
            dispatch(&closed, &ev(qt::KEY_ESCAPE, 0, "")).map(|a| a.id),
            Some("kanban.close"),
            "closed log: Esc closes the detail"
        );
        closed.log_open = true;
        assert_eq!(
            dispatch(&closed, &ev(qt::KEY_ESCAPE, 0, "")).map(|a| a.id),
            Some("kanban.log_close"),
            "open log: Esc leaves the log first"
        );
        assert_ne!(
            dispatch(&ctx("chat"), &ev(qt::KEY_ESCAPE, 0, "")).map(|a| a.id),
            Some("kanban.log_close"),
            "the log scope never holds on another screen"
        );
    }

    #[test]
    fn confirm_keys_are_listed_only_while_the_confirm_is_open() {
        let ids = |open: bool| -> Vec<&'static str> {
            listed_actions("kanban", open)
                .iter()
                .map(|a| a.id)
                .collect()
        };
        let closed = ids(false);
        assert!(!closed.contains(&"kanban.confirm"));
        assert!(!closed.contains(&"kanban.confirm_cancel"));
        // t_d9c20e3c worker open (+1); t_4379e8a5 log open + log close (+2),
        // listed like the slash popup (the palette always lists its keys);
        // t_83fc458a board tabs 1-4 + Alt+F (+5).
        assert_eq!(
            closed.len(),
            48,
            "the closed listing (+ worker, + log keys)"
        );
        let open = ids(true);
        assert!(open.contains(&"kanban.confirm"));
        assert!(open.contains(&"kanban.confirm_cancel"));
        assert_eq!(open.len(), 50); // + t_d9c20e3c worker open; the log keys are listed in both; t_83fc458a tabs + Alt+F (+5)
        let filtered: Vec<&str> = fuzzy_filter("kanban", true, "cancel")
            .iter()
            .map(|a| a.id)
            .collect();
        assert!(filtered.contains(&"kanban.confirm_cancel"));
    }

    #[test]
    fn screen_scopes() {
        let l = qt::key_ascii(b'L');
        let f = qt::key_ascii(b'F');
        // focus composer only on chat
        assert_eq!(
            dispatch(&ctx("chat"), &ev(l, qt::MOD_CTRL, "l")).map(|a| a.id),
            Some("chat.focus_composer")
        );
        assert!(dispatch(&ctx("connect"), &ev(l, qt::MOD_CTRL, "l")).is_none());
        // focus search only on sessions
        assert_eq!(
            dispatch(&ctx("sessions"), &ev(f, qt::MOD_CTRL, "f")).map(|a| a.id),
            Some("sessions.focus_search")
        );
        assert!(dispatch(&ctx("chat"), &ev(f, qt::MOD_CTRL, "f")).is_none());
        assert!(dispatch(&ctx("connect"), &ev(f, qt::MOD_CTRL, "f")).is_none());
        // nav works on any screen while the palette is closed (Ctrl+1/2/3)...
        for (code, id) in [
            (b'1', "nav.chat"),
            (b'2', "nav.sessions"),
            (b'3', "nav.connect"),
        ] {
            assert_eq!(
                dispatch(&ctx("sessions"), &ev(qt::key_ascii(code), qt::MOD_CTRL, ""))
                    .map(|a| a.id),
                Some(id),
            );
        }
        // ...but not while it is open
        assert!(
            dispatch(
                &ctx_open("sessions"),
                &ev(qt::key_ascii(b'2'), qt::MOD_CTRL, "2")
            )
            .is_none()
        );
        // quit stays available over the palette
        assert!(
            dispatch(
                &ctx_open("chat"),
                &ev(qt::key_ascii(b'Q'), qt::MOD_CTRL, "q")
            )
            .is_some()
        );
    }

    #[test]
    fn composer_send_is_shift_enter_and_listed_as_such() {
        // Owner rule: Shift+Enter sends; plain Enter is a newline in the
        // composer, so no registry row may claim it in chat scope.
        let send = action_by_id("chat.send").expect("chat.send is registered");
        assert_eq!(send.sequence, "Shift+Enter");
        assert_eq!(
            dispatch(&ctx("chat"), &ev(qt::KEY_RETURN, qt::MOD_SHIFT, "\r")).map(|a| a.id),
            Some("chat.send")
        );
        assert_eq!(
            dispatch(
                &ctx("chat"),
                &ev(qt::KEY_ENTER, qt::MOD_KEYPAD | qt::MOD_SHIFT, "\r")
            )
            .map(|a| a.id),
            Some("chat.send")
        );
        assert!(dispatch(&ctx("chat"), &ev(qt::KEY_RETURN, 0, "\r")).is_none());
        assert!(dispatch(&ctx("chat"), &ev(qt::KEY_ENTER, qt::MOD_KEYPAD, "\r")).is_none());
        // The palette lists the same keys the keyboard does.
        let listed = listed_actions("chat", false)
            .into_iter()
            .find(|a| a.id == "chat.send")
            .expect("chat.send is listed on chat");
        assert_eq!(listed.sequence, "Shift+Enter");
    }

    #[test]
    fn palette_scope_bindings() {
        assert_eq!(
            dispatch(&ctx_open("chat"), &ev(qt::KEY_UP, 0, "")).map(|a| a.id),
            Some("palette.move_up")
        );
        assert!(dispatch(&ctx("connect"), &ev(qt::KEY_UP, 0, "")).is_none());
        assert_eq!(
            dispatch(&ctx_open("chat"), &ev(qt::KEY_ENTER, qt::MOD_KEYPAD, "\r")).map(|a| a.id),
            Some("palette.commit")
        );
        assert_eq!(
            dispatch(&ctx_open("chat"), &ev(qt::KEY_RETURN, 0, "\r")).map(|a| a.id),
            Some("palette.commit")
        );
        assert_eq!(
            dispatch(&ctx_open("chat"), &ev(qt::KEY_ESCAPE, 0, "")).map(|a| a.id),
            Some("palette.cancel")
        );
    }

    #[test]
    fn palette_edit_classification() {
        assert!(is_edit_char(&ev(qt::key_ascii(b'N'), 0, "n")));
        assert!(is_edit_char(&ev(qt::key_ascii(b'N'), qt::MOD_SHIFT, "N")));
        assert!(is_edit_char(&ev(0x20, 0, " "))); // space filters too
        assert!(!is_edit_char(&ev(qt::key_ascii(b'N'), qt::MOD_CTRL, "n")));
        assert!(!is_edit_char(&ev(qt::KEY_RETURN, 0, "\r")));
        assert!(!is_edit_char(&ev(qt::key_ascii(b'N'), 0, "na")));
        assert!(!is_edit_char(&ev(qt::KEY_UP, 0, "")));
        assert!(is_edit_backspace(&ev(qt::KEY_BACKSPACE, 0, "")));
        assert!(!is_edit_backspace(&ev(qt::KEY_BACKSPACE, qt::MOD_CTRL, "")));
        // backspace is not a bound action; only the edit path consumes it
        assert!(dispatch(&ctx("chat"), &ev(qt::KEY_BACKSPACE, 0, "")).is_none());
    }

    #[test]
    fn command_listing_per_screen() {
        let chat = listed_actions("chat", false);
        let sessions = listed_actions("sessions", false);
        let connect = listed_actions("connect", false);
        let logs = listed_actions("logs", false);
        let cron = listed_actions("cron", false);
        let kanban = listed_actions("kanban", false);
        let settings = listed_actions("settings", false);
        let analytics = listed_actions("analytics", false);
        // Q8 adds one palette-only Main action (desktop toggle) to every screen.
        assert_eq!(chat.len(), 50); // 8 nav + Q7 shell 8 + Ctrl+N + composer/chat (Q5 transcript 5, Q6 9) + Q11 slash popup 4 + palette + quit + Q8 toggle + t_aaa23a8e queue + t_01bee4c7 transcript focus 6 + Ctrl+O + Q22 transcript copy + Q23 Alt+M / Alt+R pickers
        assert_eq!(sessions.len(), 21); // 8 nav + Q7 shell 8 + Ctrl+N + focus_search + palette + quit + Q8 toggle
        assert_eq!(connect.len(), 20); // 8 nav + Q7 shell 8 + Ctrl+N + palette + quit + Q8 toggle
        assert_eq!(logs.len(), 20); // E1.4: 8 nav + Q7 shell 8 + Ctrl+N + palette + quit (no screen action) + Q8 toggle
        assert_eq!(cron.len(), 20); // E2.2: 8 nav + Q7 shell 8 + Ctrl+N + palette + quit + Q8 toggle
        assert_eq!(kanban.len(), 48); // t_83fc458a Alt+1..4 tabs + Alt+F filter; t_4379e8a5 O log open + Esc log close; t_d9c20e3c W worker open; E2.4: 8 nav + palette + quit; Q3: 20 kanban keys; Q6: + Ctrl+N; Q7: + 8 shell; Q8: + toggle
        assert_eq!(settings.len(), 20); // E3.4: 8 nav + Q7 shell 8 + Ctrl+N + palette + quit + Q8 toggle
        assert_eq!(analytics.len(), 25); // E4.3: 8 nav + 3 day selector; E4.4: + 2 table sort + palette + quit; Q6: + Ctrl+N; Q7: + 8 shell
        assert!(chat.iter().any(|a| a.id == "chat.focus_composer"));
        assert!(sessions.iter().any(|a| a.id == "sessions.focus_search"));
        assert!(chat.iter().any(|a| a.id == "nav.sessions"));
        assert!(chat.iter().any(|a| a.id == "nav.logs"));
        assert!(chat.iter().any(|a| a.id == "nav.cron"));
        assert!(chat.iter().any(|a| a.id == "nav.kanban"));
        assert!(chat.iter().any(|a| a.id == "nav.settings"));
        assert!(chat.iter().any(|a| a.id == "nav.analytics"));
        // The day selector is analytics-scoped only.
        assert!(analytics.iter().any(|a| a.id == "analytics.range_30"));
        assert!(!chat.iter().any(|a| a.id.starts_with("analytics.range_")));
        assert_eq!(
            logs.iter().map(|a| a.id).collect::<Vec<&str>>(),
            vec![
                "nav.chat",
                "nav.sessions",
                "nav.connect",
                "nav.logs",
                "nav.cron",
                "nav.kanban",
                "nav.settings",
                "nav.analytics",
                "shell.screen_next",
                "shell.screen_prev",
                "app.zoom_in",
                "app.zoom_out",
                "app.zoom_reset",
                "app.toggle_rail",
                "app.toggle_desktop_notifications",
                "app.settings",
                "app.open_palette",
                "app.quit",
                "app.new_chat",
                "app.refresh",
            ],
            "the logs screen lists the full nav row + shell actions"
        );
        assert!(!connect.iter().any(|a| a.id == "chat.focus_composer"));
        assert!(!connect.iter().any(|a| a.id == "sessions.focus_search"));
        // E1.4 table growth rule: Ctrl+4 is nav.logs, the earlier seats did
        // not move (Ctrl+3 stays nav.connect). E2.2: Ctrl+5 is nav.cron.
        // E2.4: Ctrl+6 is nav.kanban. E3.4: Ctrl+7 is nav.settings. E4.3:
        // Ctrl+8 is nav.analytics — the whole 8-seat row in order.
        for (code, id) in [
            (b'1', "nav.chat"),
            (b'2', "nav.sessions"),
            (b'3', "nav.connect"),
            (b'4', "nav.logs"),
            (b'5', "nav.cron"),
            (b'6', "nav.kanban"),
            (b'7', "nav.settings"),
            (b'8', "nav.analytics"),
        ] {
            assert_eq!(
                dispatch(&ctx("logs"), &ev(qt::key_ascii(code), qt::MOD_CTRL, "")).map(|a| a.id),
                Some(id),
            );
        }
        // Alt+1/2/3 select the day window on the analytics screen only.
        for (code, id) in [
            (b'1', "analytics.range_7"),
            (b'2', "analytics.range_30"),
            (b'3', "analytics.range_90"),
        ] {
            assert_eq!(
                dispatch(&ctx("analytics"), &ev(qt::key_ascii(code), qt::MOD_ALT, ""))
                    .map(|a| a.id),
                Some(id),
            );
            assert!(dispatch(&ctx("chat"), &ev(qt::key_ascii(code), qt::MOD_ALT, "")).is_none());
        }
        assert_eq!(fuzzy_filter("chat", false, "").len(), chat.len());
        assert_eq!(fuzzy_filter("sessions", false, "").len(), sessions.len());
        assert_eq!(fuzzy_filter("connect", false, "").len(), connect.len());
        assert_eq!(fuzzy_filter("logs", false, "").len(), logs.len());
        assert_eq!(fuzzy_filter("cron", false, "").len(), cron.len());
        assert_eq!(fuzzy_filter("kanban", false, "").len(), kanban.len());
        assert_eq!(fuzzy_filter("settings", false, "").len(), settings.len());
        assert_eq!(fuzzy_filter("analytics", false, "").len(), analytics.len());
    }

    #[test]
    fn fuzzy_query_results() {
        let ids = |q: &str| -> Vec<&'static str> {
            fuzzy_filter("chat", false, q)
                .iter()
                .map(|a| a.id)
                .collect()
        };
        assert_eq!(ids("conn"), vec!["nav.connect", "chat.reasoning_picker"]);
        assert_eq!(
            ids("ch"),
            vec![
                "nav.chat",
                "chat.focus_composer",
                "chat.page_up",
                "chat.page_down",
                "chat.scroll_top",
                "chat.scroll_bottom",
                "chat.copy_last_agent",
                "chat.toggle_blocks",
                "app.new_chat",
                "chat.open_switcher",
                "chat.model_picker",
                "chat.reasoning_picker",
                "chat.slash_next",
                "chat.slash_prev",
                "chat.slash_accept",
                "chat.slash_close",
                "chat.transcript_up",
                "chat.transcript_down",
                "chat.transcript_first",
                "chat.transcript_last",
                "chat.transcript_toggle",
                "chat.transcript_leave",
                "chat.transcript_copy",
                "chat.send",
                "chat.recall_prev",
                "chat.recall_next",
                "chat.escape",
                "chat.interrupt",
                "chat.queue",
                "chat.toggle_processes",
                "chat.switch_prev",
                "chat.switch_next",
            ]
        );
        assert_eq!(
            ids("na"),
            vec![
                "nav.chat",
                "nav.sessions",
                "nav.connect",
                "nav.logs",
                "nav.cron",
                "nav.kanban",
                "nav.settings",
                "nav.analytics",
                "app.toggle_rail",
                "shell.screen_next",
                "app.new_chat",
                "app.toggle_desktop_notifications",
                "chat.slash_next",
                "shell.screen_prev",
                "chat.recall_next",
                "app.open_palette",
                "chat.reasoning_picker",
                "chat.copy_last_agent",
                "chat.send",
                "chat.page_up",
                "chat.page_down",
                "chat.scroll_top",
                "chat.scroll_bottom",
                "chat.toggle_blocks",
                "chat.transcript_up",
                "chat.transcript_down",
                "chat.transcript_first",
                "chat.transcript_last",
                "chat.transcript_toggle",
                "chat.transcript_leave",
                "chat.transcript_copy",
                "chat.escape",
            ]
        );
        assert_eq!(ids("zzz"), Vec::<&'static str>::new());
        // partial typing narrows deterministically
        let n = ids("n");
        assert!(n.contains(&"nav.chat"));
        assert!(!n.contains(&"app.quit"));
    }

    /// Q23: Alt+M / Alt+R open the pickers from the chat screen only. The
    /// prompt keys keep Alt+Y / Alt+N / Alt+1..9 (live only while a prompt
    /// waits), and the picker keys take Up / Down / Enter / Esc only while a
    /// picker is open (the chat rows and the chat chords stand down then).
    #[test]
    fn chat_picker_chords_do_not_collide_with_prompt_or_picker_keys() {
        let alt_m = ev(qt::key_ascii(b'M'), ALT, "");
        let alt_r = ev(qt::key_ascii(b'R'), ALT, "");
        let id = |c: &MatchCtx, e: &KeyEvent| dispatch(c, e).map(|a| a.id);

        assert_eq!(id(&ctx("chat"), &alt_m), Some("chat.model_picker"));
        assert_eq!(id(&ctx("chat"), &alt_r), Some("chat.reasoning_picker"));
        assert_eq!(
            chat_command_name(ActionId::ChatModelPicker),
            Some("chat.model_picker")
        );
        assert_eq!(
            chat_command_name(ActionId::ChatReasoningPicker),
            Some("chat.reasoning_picker")
        );
        // Other screens do not open the chat pickers.
        assert_eq!(id(&ctx("kanban"), &alt_m), None);
        assert_eq!(id(&ctx("sessions"), &alt_r), None);
        // The palette and the switcher own the keys while open.
        assert_eq!(id(&ctx_open("chat"), &alt_m), None);

        // Prompt keys are unchanged: live with a prompt pending, dead without.
        let mut prompt = ctx("chat");
        prompt.prompt_pending = true;
        let alt_y = ev(qt::key_ascii(b'Y'), ALT, "");
        let alt_n = ev(qt::key_ascii(b'N'), ALT, "");
        let alt_1 = ev(qt::key_ascii(b'1'), ALT, "");
        assert_eq!(id(&prompt, &alt_y), Some("chat.prompt_allow_once"));
        assert_eq!(id(&prompt, &alt_n), Some("chat.prompt_deny"));
        assert_eq!(id(&prompt, &alt_1), Some("chat.prompt_choice_1"));
        assert_eq!(id(&ctx("chat"), &alt_y), None);
        assert_eq!(id(&ctx("chat"), &alt_n), None);
        assert_eq!(id(&ctx("chat"), &alt_1), None);

        // The picker's keys, while it is open.
        let mut open = ctx("chat");
        open.picker_open = true;
        assert_eq!(id(&open, &ev(qt::KEY_UP, 0, "")), Some("chat.picker_up"));
        assert_eq!(
            id(&open, &ev(qt::KEY_DOWN, 0, "")),
            Some("chat.picker_down")
        );
        assert_eq!(
            id(&open, &ev(qt::KEY_RETURN, 0, "")),
            Some("chat.picker_commit")
        );
        assert_eq!(
            id(&open, &ev(qt::KEY_ENTER, 0, "")),
            Some("chat.picker_commit")
        );
        assert_eq!(
            id(&open, &ev(qt::KEY_ESCAPE, 0, "")),
            Some("chat.picker_cancel")
        );
        // The chat chords and the chat rows stand down under the picker.
        assert_eq!(id(&open, &alt_m), None);
        assert_eq!(id(&open, &alt_r), None);
        assert_ne!(id(&open, &ev(qt::KEY_ESCAPE, 0, "")), Some("chat.escape"));
        // With the picker closed, Up is not the picker's.
        assert_ne!(
            id(&ctx("chat"), &ev(qt::KEY_UP, 0, "")),
            Some("chat.picker_up")
        );
        // The palette keeps its own Up/Down/Enter/Esc while it is open.
        let mut palette_and_picker = ctx_open("chat");
        palette_and_picker.picker_open = true;
        assert_ne!(
            id(&palette_and_picker, &ev(qt::KEY_UP, 0, "")),
            Some("chat.picker_up")
        );
    }

    #[test]
    fn ids_resolve_to_actions() {
        for a in registry() {
            assert_eq!(action_by_id(a.id).map(|x| x.id), Some(a.id));
        }
        assert!(action_by_id("nope.missing").is_none());
    }
}
