//! Slash commands for the chat composer (QoL card Q11).
//!
//! Pure logic: parsing, routing, autocomplete ranking, catalog parsing and
//! the notice texts. The chat engine runs the routes (local actions and the
//! gateway calls) and the chat bridge serves the suggestions. The split
//! mirrors mobile `SlashCommandDispatcher.kt` and `CommandBlocklist` in
//! `ui/chat/ChatViewModel.kt` (`handleSlashCommand`, `dispatchViaRpc`); the
//! traced facts live in docs/protocol-notes.md, "Slash commands (QoL Q11)".

use serde_json::Value;

/// Gateway method names. Called raw, like mobile's `SLASH_EXEC` /
/// `COMMAND_DISPATCH` (no typed contract wrapper: the drift test iterates
/// the typed list only).
pub const COMMANDS_CATALOG: &str = "commands.catalog";
pub const SLASH_EXEC: &str = "slash.exec";
pub const COMMAND_DISPATCH: &str = "command.dispatch";

/// Commands the desktop answers without a gateway round-trip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Local {
    /// Start a new chat (the next prompt creates the session).
    New,
    /// Interrupt the turn and kill background processes (mobile `/stop`).
    Stop,
    /// Interrupt the running turn (mobile `/interrupt`).
    Interrupt,
    /// List the commands as a system notice.
    Help,
}

/// Where a typed slash line goes. Anything not starting with `/` is a
/// prompt; every slash line is one of the other variants, so an unknown
/// command can never reach the model as chat text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Prompt,
    Local(Local),
    /// `/model reset`: drop the session model pin (`config.set` key `model`,
    /// value `reset`; mobile `ChatModelSwitchDelegate.resetSessionModel`).
    ModelReset,
    /// Sent to the gateway. `name` is `/name` (lowercase); `command` is the
    /// typed line without its leading slash (mobile `slash.exec` params).
    Gateway {
        name: String,
        command: String,
    },
    /// Desktop/CLI- or TUI-only on mobile (`CommandBlocklist.UNSUPPORTED`).
    Unsupported {
        name: String,
    },
    /// A real gateway command the desktop has no typed path for yet.
    Deferred {
        name: String,
    },
    /// Neither local nor in the gateway catalog (or no catalog yet).
    Unknown {
        name: String,
    },
}

/// One command row: the name with its leading slash, a description and an
/// argument hint (the gateway's subcommands when it lists them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub desc: String,
    pub args: String,
}

/// Local commands with their descriptions (name, args hint, description).
const LOCAL: [(&str, &str, &str); 4] = [
    ("/help", "", "List the slash commands"),
    ("/interrupt", "", "Interrupt the running turn"),
    ("/new", "", "Start a new chat"),
    (
        "/stop",
        "",
        "Interrupt the turn and stop background processes",
    ),
];

/// Mobile `CommandBlocklist.UNSUPPORTED` (data/ws/CommandModels.kt):
/// desktop/CLI- and TUI-only commands that do not work outside the terminal.
/// Hidden from the menu, refused on dispatch. The list is copied verbatim
/// from the mobile source, so a change there must be mirrored here.
const UNSUPPORTED: [&str; 31] = [
    "/clear",
    "/redraw",
    "/save",
    "/prompt",
    "/snapshot",
    "/handoff",
    "/journey",
    "/config",
    "/statusbar",
    "/timestamps",
    "/verbose",
    "/skin",
    "/indicator",
    "/busy",
    "/tools",
    "/toolsets",
    "/skills",
    "/pet",
    "/hatch",
    "/cron",
    "/reload",
    "/browser",
    "/plugins",
    "/billing",
    "/platforms",
    "/copy",
    "/paste",
    "/image",
    "/quit",
    "/logs",
    "/mouse",
];

/// Commands mobile handles with their own RPC or client-side flow, which the
/// desktop has no path for yet: `/model` (except `/model reset`, see
/// [`is_model_reset`]), `/reasoning` (`config.set`), `/fork`
/// and `/branch` (`session.branch_whole`), `/queue` and `/q` (`prompt.submit`
/// queued), `/btw` (`prompt.btw`), `/undo` (`command.dispatch` + composer
/// prefill), `/compress` and `/compact` (`session.compress`), `/update` (REST
/// update flow), `/resume` and `/history` (session history tab). The generic
/// `slash.exec` route would be wrong for them, so they are hidden from the
/// menu and typing one gets a notice instead of a call.
const DEFERRED: [&str; 13] = [
    "/model",
    "/reasoning",
    "/fork",
    "/branch",
    "/queue",
    "/q",
    "/btw",
    "/undo",
    "/compress",
    "/compact",
    "/update",
    "/resume",
    "/history",
];

/// True for exactly `/model reset` (any case, no further arguments).
pub fn is_model_reset(line: &str) -> bool {
    let mut words = line.split_whitespace();
    matches!(
        (words.next(), words.next(), words.next()),
        (Some(name), Some(arg), None)
            if name.eq_ignore_ascii_case("/model") && arg.eq_ignore_ascii_case("reset")
    )
}

fn local_of(name: &str) -> Option<Local> {
    match name {
        "/new" => Some(Local::New),
        "/stop" => Some(Local::Stop),
        "/interrupt" => Some(Local::Interrupt),
        "/help" => Some(Local::Help),
        _ => None,
    }
}

/// The lowercase `/name` token of a slash line, or None for a prompt.
fn command_name(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if !trimmed.starts_with('/') {
        return None;
    }
    let token = trimmed.split_whitespace().next()?;
    Some(token.to_lowercase())
}

/// Route one composer line. `catalog` is the gateway's command list (empty
/// when it has not been fetched); local names always win over it.
pub fn route(line: &str, catalog: &[Entry]) -> Route {
    let Some(name) = command_name(line) else {
        return Route::Prompt;
    };
    if name == "/" {
        return Route::Local(Local::Help);
    }
    if let Some(local) = local_of(&name) {
        return Route::Local(local);
    }
    if UNSUPPORTED.contains(&name.as_str()) {
        return Route::Unsupported { name };
    }
    if is_model_reset(line) {
        return Route::ModelReset;
    }
    if DEFERRED.contains(&name.as_str()) {
        return Route::Deferred { name };
    }
    if catalog.iter().any(|entry| entry.name == name) {
        let command = line.trim()[1..].to_string();
        return Route::Gateway { name, command };
    }
    Route::Unknown { name }
}

/// The commands the menu and `/help` show: the local set plus the catalog,
/// minus blocked and deferred names, one row per name (local wins), sorted.
/// `/model reset` is the one `/model` row the desktop runs itself.
pub fn menu(catalog: &[Entry]) -> Vec<Entry> {
    let mut rows: Vec<Entry> = LOCAL
        .iter()
        .map(|(name, args, desc)| Entry {
            name: (*name).to_string(),
            desc: (*desc).to_string(),
            args: (*args).to_string(),
        })
        .collect();
    rows.push(Entry {
        name: "/model".to_string(),
        desc: "Reset the session model to the configured default".to_string(),
        args: "reset".to_string(),
    });
    for entry in catalog {
        if rows.iter().any(|row| row.name == entry.name) {
            continue;
        }
        if UNSUPPORTED.contains(&entry.name.as_str()) || DEFERRED.contains(&entry.name.as_str()) {
            continue;
        }
        rows.push(entry.clone());
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows
}

/// Autocomplete rows for the composer text. Empty unless the text is a
/// single `/token` (no whitespace yet). Prefix matches rank before matches
/// inside the name; ties sort by name.
pub fn suggest(text: &str, catalog: &[Entry]) -> Vec<Entry> {
    if !text.starts_with('/') || text.chars().any(char::is_whitespace) {
        return Vec::new();
    }
    let needle = text.to_lowercase();
    let mut ranked: Vec<(u8, Entry)> = Vec::new();
    for entry in menu(catalog) {
        if entry.name.starts_with(&needle) {
            ranked.push((0, entry));
        } else if entry.name[1..].contains(&needle[1..]) {
            ranked.push((1, entry));
        }
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    ranked.into_iter().map(|(_, entry)| entry).collect()
}

/// `/help` body: one line per menu row.
pub fn help_text(catalog: &[Entry]) -> String {
    let mut lines = vec!["Slash commands:".to_string()];
    for entry in menu(catalog) {
        let head = if entry.args.is_empty() {
            entry.name.clone()
        } else {
            format!("{} {}", entry.name, entry.args)
        };
        if entry.desc.is_empty() {
            lines.push(head);
        } else {
            lines.push(format!("{head} — {}", entry.desc));
        }
    }
    lines.join("\n")
}

/// Notice for a `/x` that is neither local nor in the catalog.
pub fn unknown_notice(name: &str) -> String {
    format!("Unknown command {name} — type / to see commands")
}

pub fn unsupported_notice(name: &str) -> String {
    format!("{name} is not supported in the desktop app")
}

pub fn deferred_notice(name: &str) -> String {
    format!("{name} is not available in the desktop app yet")
}

/// Parse a `commands.catalog` result (mobile `CommandCatalog`: `pairs` of
/// `[name, description]`, `sub` map of subcommands). Tolerant: malformed
/// rows are skipped, a missing field means an empty list.
pub fn parse_catalog(result: &Value) -> Vec<Entry> {
    let subs = result.get("sub").and_then(Value::as_object);
    let Some(pairs) = result.get("pairs").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out: Vec<Entry> = Vec::new();
    for pair in pairs {
        let Some(row) = pair.as_array() else { continue };
        let Some(raw_name) = row.first().and_then(Value::as_str) else {
            continue;
        };
        let desc = row.get(1).and_then(Value::as_str).unwrap_or("").trim();
        let name = normalize_name(raw_name);
        if name.len() < 2 || name.contains(char::is_whitespace) {
            continue;
        }
        if out.iter().any(|entry| entry.name == name) {
            continue;
        }
        let args = subs
            .and_then(|map| {
                map.get(&name)
                    .or_else(|| map.get(name.trim_start_matches('/')))
            })
            .and_then(Value::as_array)
            .map(|items| {
                let words: Vec<&str> = items.iter().filter_map(Value::as_str).collect();
                if words.is_empty() {
                    String::new()
                } else {
                    format!("<{}>", words.join("|"))
                }
            })
            .unwrap_or_default();
        out.push(Entry {
            name,
            desc: desc.to_string(),
            args,
        });
    }
    out
}

fn normalize_name(raw: &str) -> String {
    let trimmed = raw.trim().to_lowercase();
    if trimmed.starts_with('/') {
        trimmed
    } else {
        format!("/{trimmed}")
    }
}

/// The system notice for a `slash.exec` (or `command.dispatch`) result:
/// its output, or `/name: no output`, with a warning line when present.
pub fn exec_output(name: &str, result: &Value) -> String {
    let output = result
        .get("output")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let warning = result
        .get("warning")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let body = if output.is_empty() {
        format!("{name}: no output")
    } else {
        output.to_string()
    };
    if warning.is_empty() {
        body
    } else {
        format!("warning: {warning}\n{body}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn e(name: &str, desc: &str) -> Entry {
        Entry {
            name: name.to_string(),
            desc: desc.to_string(),
            args: String::new(),
        }
    }

    fn names(rows: &[Entry]) -> Vec<&str> {
        rows.iter().map(|row| row.name.as_str()).collect()
    }

    #[test]
    fn plain_text_is_a_prompt() {
        assert_eq!(route("hello", &[]), Route::Prompt);
        assert_eq!(route("  look at /tmp", &[]), Route::Prompt);
        assert_eq!(route("", &[]), Route::Prompt);
    }

    #[test]
    fn local_commands_route_locally_whatever_the_case_or_args() {
        assert_eq!(route("/new", &[]), Route::Local(Local::New));
        assert_eq!(route("/NEW now", &[]), Route::Local(Local::New));
        assert_eq!(route("/stop", &[]), Route::Local(Local::Stop));
        assert_eq!(route("/interrupt", &[]), Route::Local(Local::Interrupt));
        assert_eq!(route("/help", &[]), Route::Local(Local::Help));
        assert_eq!(route("/", &[]), Route::Local(Local::Help));
    }

    #[test]
    fn gateway_commands_carry_the_line_without_its_slash() {
        let catalog = [e("/usage", "Show usage")];
        assert_eq!(
            route("/usage 7d", &catalog),
            Route::Gateway {
                name: "/usage".into(),
                command: "usage 7d".into(),
            }
        );
    }

    #[test]
    fn unknown_commands_never_fall_through_to_a_prompt() {
        let catalog = [e("/usage", "Show usage")];
        assert_eq!(
            route("/bogus", &catalog),
            Route::Unknown {
                name: "/bogus".into()
            }
        );
        // No catalog fetched yet: a gateway name is still unknown.
        assert_eq!(
            route("/usage", &[]),
            Route::Unknown {
                name: "/usage".into()
            }
        );
    }

    #[test]
    fn local_names_beat_the_catalog() {
        let catalog = [e("/new", "gateway new")];
        assert_eq!(route("/new", &catalog), Route::Local(Local::New));
    }

    #[test]
    fn desktop_only_and_deferred_commands_are_refused_not_sent() {
        let catalog = [e("/clear", "x"), e("/model", "x")];
        assert_eq!(
            route("/clear", &catalog),
            Route::Unsupported {
                name: "/clear".into()
            }
        );
        assert_eq!(
            route("/model gpt-x --session", &catalog),
            Route::Deferred {
                name: "/model".into()
            }
        );
        assert_eq!(
            route("/model reset now", &catalog),
            Route::Deferred {
                name: "/model".into()
            }
        );
        assert_eq!(
            route("/resume", &[]),
            Route::Deferred {
                name: "/resume".into()
            }
        );
    }

    #[test]
    fn model_reset_is_a_registry_route_with_no_other_args() {
        let catalog = [e("/model", "x")];
        assert_eq!(route("/model reset", &[]), Route::ModelReset);
        assert_eq!(route("/MODEL  Reset ", &catalog), Route::ModelReset);
        assert!(is_model_reset("/model reset"));
        assert!(!is_model_reset("/model reset later"));
        assert!(!is_model_reset("/model resetting"));
        assert!(!is_model_reset("/model"));
        assert!(!is_model_reset("reset"));
    }

    #[test]
    fn model_reset_shows_in_the_menu_with_its_argument_hint() {
        let rows = menu(&[]);
        let row = rows.iter().find(|row| row.name == "/model").expect("row");
        assert_eq!(row.args, "reset");
        assert!(help_text(&[]).contains("/model reset — Reset the session model"));
        assert_eq!(
            names(&suggest("/mo", &[])),
            ["/model"],
            "typing /mo offers the reset row"
        );
    }

    #[test]
    fn menu_hides_blocked_and_deferred_and_keeps_locals_once() {
        let catalog = [
            e("/clear", "x"),
            e("/model", "x"),
            e("/usage", "Show usage"),
            e("/new", "dup"),
        ];
        assert_eq!(
            names(&menu(&catalog)),
            ["/help", "/interrupt", "/model", "/new", "/stop", "/usage"]
        );
    }

    #[test]
    fn bare_slash_lists_the_whole_menu() {
        assert_eq!(
            names(&suggest("/", &[])),
            ["/help", "/interrupt", "/model", "/new", "/stop"]
        );
    }

    #[test]
    fn typing_filters_by_prefix() {
        assert_eq!(names(&suggest("/ne", &[])), ["/new"]);
        assert_eq!(names(&suggest("/NE", &[])), ["/new"]);
        assert!(suggest("/zzz", &[]).is_empty());
    }

    #[test]
    fn prefix_matches_rank_before_inside_matches() {
        let catalog = [e("/reset-usage", "a"), e("/usage", "b")];
        assert_eq!(names(&suggest("/us", &catalog)), ["/usage", "/reset-usage"]);
    }

    #[test]
    fn suggestions_need_a_single_leading_slash_token() {
        assert!(suggest("new", &[]).is_empty());
        assert!(suggest("/new x", &[]).is_empty());
        assert!(suggest("", &[]).is_empty());
    }

    #[test]
    fn suggestions_skip_blocked_and_deferred_names() {
        let catalog = [e("/clear", "x"), e("/reasoning", "x")];
        assert!(suggest("/cl", &catalog).is_empty());
        assert!(suggest("/rea", &catalog).is_empty());
    }

    #[test]
    fn catalog_parses_pairs_and_subcommand_hints() {
        let result = json!({
            "pairs": [
                ["/usage", "Show usage"],
                ["reload-mcp", "Reload MCP servers"],
                ["/usage", "duplicate"],
                [42, "not a name"],
                ["/has space", "bad"]
            ],
            "sub": { "/usage": ["7d", "30d"] }
        });
        let parsed = parse_catalog(&result);
        assert_eq!(
            parsed,
            vec![
                Entry {
                    name: "/usage".into(),
                    desc: "Show usage".into(),
                    args: "<7d|30d>".into(),
                },
                Entry {
                    name: "/reload-mcp".into(),
                    desc: "Reload MCP servers".into(),
                    args: String::new(),
                },
            ]
        );
    }

    #[test]
    fn catalog_tolerates_missing_or_odd_fields() {
        assert!(parse_catalog(&json!({})).is_empty());
        assert!(parse_catalog(&json!({"pairs": "nope"})).is_empty());
        assert!(parse_catalog(&Value::Null).is_empty());
    }

    #[test]
    fn help_lists_the_menu_as_text() {
        let text = help_text(&[e("/usage", "Show usage"), e("/model", "x")]);
        assert!(text.starts_with("Slash commands:"));
        assert!(text.contains("/new — Start a new chat"));
        assert!(text.contains("/usage — Show usage"));
        assert!(text.contains("/model reset — Reset the session model"));
    }

    #[test]
    fn notices_match_the_spec_wording() {
        assert_eq!(
            unknown_notice("/x"),
            "Unknown command /x — type / to see commands"
        );
        assert_eq!(
            unsupported_notice("/clear"),
            "/clear is not supported in the desktop app"
        );
        assert_eq!(
            deferred_notice("/model"),
            "/model is not available in the desktop app yet"
        );
    }

    #[test]
    fn exec_output_prefers_output_and_adds_warnings() {
        assert_eq!(exec_output("/usage", &json!({"output": " ok "})), "ok");
        assert_eq!(
            exec_output("/usage", &json!({"output": "  "})),
            "/usage: no output"
        );
        assert_eq!(
            exec_output("/usage", &json!({"output": "ok", "warning": "stale"})),
            "warning: stale\nok"
        );
    }
}
