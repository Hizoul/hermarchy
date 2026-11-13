//! Terminal (shell) tool turns in the chat: the pure model behind the tool
//! row's command block. Rust builds it; QML only lays it out (via the JSON
//! that `rowTerminals` publishes).
//!
//! Three things are derived here:
//! - the command list: a compound command split at `;`, `&&`, `||` and
//!   newlines (one command per line), and real `|` pipelines. Pipeline stages
//!   get a `<` marker when they read the previous stage's stdout, `>` when
//!   their stdout feeds the next stage, `<>` for both. `;`/`&&`/`||` lines get
//!   no marker (owner decision on card t_3db6ec4f).
//! - the output: the full stdout and stderr of the call, capped at
//!   [`MAX_OUTPUT_LINES`] lines (the raw payload keeps everything).
//! - the exit code: per command when the payload gives per-command codes or
//!   the call is a single command; otherwise the call's overall exit code.

use serde_json::{Value, json};

/// Output lines kept per call. Beyond this the view shows a "more lines"
/// note; the raw payload (tool row expand) still has every line.
pub const MAX_OUTPUT_LINES: usize = 2000;

/// Tool names that run a shell command (the terminal tool and its aliases).
pub(crate) fn is_shell_tool(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "terminal" | "bash" | "shell"
    )
}

/// One command line of the block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermCmd {
    /// `""`, `"<"`, `">"` or `"<>"` (see module docs).
    pub marker: &'static str,
    pub text: String,
    /// Exit code when known; `None` otherwise.
    pub exit: Option<i64>,
}

/// One output line; `err` marks stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermLine {
    pub err: bool,
    pub text: String,
}

/// The whole command block of one shell tool call.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TerminalView {
    pub commands: Vec<TermCmd>,
    pub output: Vec<TermLine>,
    /// Output lines dropped by the [`MAX_OUTPUT_LINES`] cap.
    pub truncated: usize,
    /// The call's overall exit code, when the result carried one.
    pub exit: Option<i64>,
    /// While the call runs: the latest non-empty line of its progress
    /// preview (live follow). Not part of equality-relevant output; cleared
    /// when the result lands.
    pub live: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sep {
    Start,
    /// `;`, newline, `&&`, `||`: no data flows between the two commands.
    Seq,
    /// A real `|` (or `|&`): stdout of the left feeds stdin of the right.
    Pipe,
}

/// Split a shell command at top-level separators, respecting quotes,
/// `$(...)` / parentheses and backticks. Returns (separator before, text).
fn segments(command: &str) -> Vec<(Sep, String)> {
    let chars: Vec<char> = command.chars().collect();
    let mut out: Vec<(Sep, String)> = Vec::new();
    let mut cur = String::new();
    let mut pending = Sep::Start;
    let mut quote: Option<char> = None;
    let mut depth: u32 = 0;
    let mut backtick = false;
    let mut i = 0;
    let flush = |out: &mut Vec<(Sep, String)>, cur: &mut String, pending: Sep| {
        let t = cur.trim();
        if !t.is_empty() {
            out.push((pending, t.to_owned()));
        }
        cur.clear();
    };
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            cur.push(c);
            if c == '\\' && q == '"' && i + 1 < chars.len() {
                i += 1;
                cur.push(chars[i]);
            } else if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        let next = chars.get(i + 1).copied();
        match c {
            '\\' => {
                cur.push(c);
                if let Some(n) = next {
                    cur.push(n);
                    i += 1;
                }
            }
            '\'' | '"' => {
                quote = Some(c);
                cur.push(c);
            }
            '`' => {
                backtick = !backtick;
                cur.push(c);
            }
            '(' => {
                depth += 1;
                cur.push(c);
            }
            ')' => {
                depth = depth.saturating_sub(1);
                cur.push(c);
            }
            _ if depth > 0 || backtick => cur.push(c),
            '\n' | ';' => {
                flush(&mut out, &mut cur, pending);
                pending = Sep::Seq;
            }
            '&' if next == Some('&') => {
                flush(&mut out, &mut cur, pending);
                pending = Sep::Seq;
                i += 1;
            }
            '|' if next == Some('|') => {
                flush(&mut out, &mut cur, pending);
                pending = Sep::Seq;
                i += 1;
            }
            '|' => {
                flush(&mut out, &mut cur, pending);
                pending = Sep::Pipe;
                if next == Some('&') {
                    i += 1;
                }
            }
            _ => cur.push(c),
        }
        i += 1;
    }
    flush(&mut out, &mut cur, pending);
    out
}

/// The command lines of a shell command, with pipeline markers.
pub fn command_lines(command: &str) -> Vec<TermCmd> {
    let segs = segments(command);
    let n = segs.len();
    segs.iter()
        .enumerate()
        .map(|(i, (sep, text))| {
            let pipe_in = *sep == Sep::Pipe;
            let pipe_out = i + 1 < n && segs[i + 1].0 == Sep::Pipe;
            let marker = match (pipe_in, pipe_out) {
                (true, true) => "<>",
                (true, false) => "<",
                (false, true) => ">",
                (false, false) => "",
            };
            TermCmd {
                marker,
                text: text.clone(),
                exit: None,
            }
        })
        .collect()
}

/// Command text of a tool payload: `args.command`, else the gateway's
/// one-line `context`. Empty when neither is present.
pub(crate) fn command_of(payload: &Value) -> String {
    payload
        .get("args")
        .and_then(|a| a.get("command"))
        .and_then(Value::as_str)
        .or_else(|| payload.get("context").and_then(Value::as_str))
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// The result object of a payload: `result` as an object, or a JSON string
/// holding one. A plain string `result` is returned as `None` (stdout).
fn result_object(payload: &Value) -> Option<Value> {
    match payload.get("result")? {
        v @ Value::Object(_) => Some(v.clone()),
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(v @ Value::Object(_)) => Some(v),
            _ => None,
        },
        _ => None,
    }
}

/// First string field among `keys`, looking at the payload then its result.
fn text_field(payload: &Value, result: Option<&Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| {
        payload
            .get(*k)
            .or_else(|| result.and_then(|r| r.get(*k)))
            .and_then(Value::as_str)
            .map(str::to_owned)
    })
}

fn int_field(payload: &Value, result: Option<&Value>, keys: &[&str]) -> Option<i64> {
    keys.iter().find_map(|k| {
        payload
            .get(*k)
            .or_else(|| result.and_then(|r| r.get(*k)))
            .and_then(Value::as_i64)
    })
}

fn push_lines(out: &mut Vec<TermLine>, text: &str, err: bool) {
    let body = text.strip_suffix('\n').unwrap_or(text);
    if text.is_empty() {
        return;
    }
    for line in body.split('\n') {
        out.push(TermLine {
            err,
            text: line.strip_suffix('\r').unwrap_or(line).to_owned(),
        });
    }
}

impl TerminalView {
    /// Command block for a shell call, with no output yet (tool start).
    pub fn from_command(command: &str) -> TerminalView {
        TerminalView {
            commands: command_lines(command),
            ..TerminalView::default()
        }
    }

    /// Fill output, exit codes and the overall exit from a tool result
    /// payload. Keeps the command lines. Stdout comes first, then stderr.
    pub fn apply_result(&mut self, payload: &Value) {
        let result = result_object(payload);
        let r = result.as_ref();
        let stdout = text_field(payload, r, &["stdout", "output", "result_text"]).or_else(|| {
            // A plain string result is the stdout itself.
            payload
                .get("result")
                .and_then(Value::as_str)
                .filter(|_| r.is_none())
                .map(str::to_owned)
        });
        let stderr = text_field(payload, r, &["stderr"]);
        let mut lines = Vec::new();
        push_lines(&mut lines, stdout.as_deref().unwrap_or(""), false);
        push_lines(&mut lines, stderr.as_deref().unwrap_or(""), true);
        self.truncated = lines.len().saturating_sub(MAX_OUTPUT_LINES);
        lines.truncate(MAX_OUTPUT_LINES);
        self.output = lines;
        self.exit = int_field(payload, r, &["exit_code", "exit", "returncode"]);
        self.live.clear();
        let codes = payload
            .get("exit_codes")
            .or_else(|| r.and_then(|r| r.get("exit_codes")))
            .and_then(Value::as_array);
        match codes {
            Some(codes) => {
                for (cmd, code) in self.commands.iter_mut().zip(codes) {
                    cmd.exit = code.as_i64();
                }
            }
            None if self.commands.len() == 1 => self.commands[0].exit = self.exit,
            None => {}
        }
    }

    /// The JSON QML lays out: `{cmds:[{m,t,x}], out:[{e,t}], exit, more,
    /// live}`. `m` marker, `t` text, `x` exit (null = unknown), `e` stderr
    /// flag, `more` dropped output lines, `live` the running preview tail.
    pub fn to_json(&self) -> String {
        json!({
            "cmds": self.commands.iter().map(|c| json!({
                "m": c.marker,
                "t": c.text,
                "x": c.exit,
            })).collect::<Vec<_>>(),
            "out": self.output.iter().map(|l| json!({
                "e": l.err,
                "t": l.text,
            })).collect::<Vec<_>>(),
            "exit": self.exit,
            "more": self.truncated,
            "live": self.live,
        })
        .to_string()
    }
}

/// Command block at tool start (shell tools only).
pub(crate) fn start_view(name: Option<&str>, payload: &Value) -> Option<TerminalView> {
    is_shell_tool(name.unwrap_or("")).then(|| TerminalView::from_command(&command_of(payload)))
}

/// Command block of a finished call (shell tools only). Used when the row
/// has no start view (a completion without its start).
pub(crate) fn result_view(name: Option<&str>, payload: &Value) -> Option<TerminalView> {
    is_shell_tool(name.unwrap_or("")).then(|| {
        let mut view = TerminalView::from_command(&command_of(payload));
        view.apply_result(payload);
        view
    })
}

/// The payload to persist for a finished shell call: when the gateway's
/// completion carries no command, insert the one the row started with, so a
/// reload still shows the command lines.
pub(crate) fn with_command(payload: &Value, command: &str) -> Value {
    let command = command.trim();
    let mut out = payload.clone();
    if command.is_empty() || !command_of(payload).is_empty() {
        return out;
    }
    if let Value::Object(map) = &mut out {
        let args = map
            .entry("args")
            .or_insert_with(|| Value::Object(Default::default()));
        if let Value::Object(args) = args {
            args.insert("command".into(), Value::String(command.to_owned()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cmds(s: &str) -> Vec<(&'static str, String)> {
        command_lines(s)
            .into_iter()
            .map(|c| (c.marker, c.text))
            .collect()
    }

    #[test]
    fn acceptance_turn_is_four_lines_with_pipeline_markers() {
        let got = cmds("cd x && make 2>&1 | tee log | grep ERR");
        assert_eq!(
            got,
            vec![
                ("", "cd x".to_owned()),
                (">", "make 2>&1".to_owned()),
                ("<>", "tee log".to_owned()),
                ("<", "grep ERR".to_owned()),
            ]
        );
    }

    #[test]
    fn seq_separators_get_no_marker() {
        assert_eq!(
            cmds("a; b || c\nd"),
            vec![
                ("", "a".to_owned()),
                ("", "b".to_owned()),
                ("", "c".to_owned()),
                ("", "d".to_owned()),
            ]
        );
    }

    #[test]
    fn single_command_has_no_marker_and_ampersand_redirect_is_not_split() {
        assert_eq!(cmds("make 2>&1"), vec![("", "make 2>&1".to_owned())]);
    }

    #[test]
    fn quotes_and_subshells_hide_separators() {
        assert_eq!(
            cmds(r#"echo "a | b; c" && echo $(x | y)"#),
            vec![
                ("", r#"echo "a | b; c""#.to_owned()),
                ("", "echo $(x | y)".to_owned()),
            ]
        );
        assert_eq!(cmds(r"echo a\;b"), vec![("", r"echo a\;b".to_owned())]);
    }

    #[test]
    fn pipeline_after_seq_restarts_markers() {
        assert_eq!(
            cmds("a | b && c | d"),
            vec![
                (">", "a".to_owned()),
                ("<", "b".to_owned()),
                (">", "c".to_owned()),
                ("<", "d".to_owned()),
            ]
        );
    }

    #[test]
    fn output_keeps_stdout_and_stderr_apart_and_all_lines() {
        let mut view = TerminalView::from_command("make");
        let payload = json!({
            "result": {"stdout": "one\ntwo\r\n", "stderr": "ERR bad\n", "exit_code": 2}
        });
        view.apply_result(&payload);
        assert_eq!(
            view.output,
            vec![
                TermLine {
                    err: false,
                    text: "one".into()
                },
                TermLine {
                    err: false,
                    text: "two".into()
                },
                TermLine {
                    err: true,
                    text: "ERR bad".into()
                },
            ]
        );
        assert_eq!(view.exit, Some(2));
        assert_eq!(view.commands[0].exit, Some(2));
    }

    #[test]
    fn compound_call_shows_exit_in_footer_not_per_line() {
        let mut view = TerminalView::from_command("cd x && make");
        view.apply_result(&json!({"output": "boom", "exit_code": 1}));
        assert_eq!(view.exit, Some(1));
        assert!(view.commands.iter().all(|c| c.exit.is_none()));
        assert_eq!(view.output[0].text, "boom");
    }

    #[test]
    fn per_command_exit_codes_when_payload_gives_them() {
        let mut view = TerminalView::from_command("cd x && make");
        view.apply_result(&json!({"exit_codes": [0, 2]}));
        assert_eq!(view.commands[0].exit, Some(0));
        assert_eq!(view.commands[1].exit, Some(2));
    }

    #[test]
    fn json_string_result_and_plain_string_result() {
        let mut a = TerminalView::default();
        a.apply_result(&json!({"result": "{\"output\":\"hi\",\"exit_code\":0}"}));
        assert_eq!(a.output[0].text, "hi");
        assert_eq!(a.exit, Some(0));
        let mut b = TerminalView::default();
        b.apply_result(&json!({"result": "plain\n"}));
        assert_eq!(
            b.output,
            vec![TermLine {
                err: false,
                text: "plain".into()
            }]
        );
    }

    #[test]
    fn output_is_capped_and_reports_the_rest() {
        let big: String = (0..MAX_OUTPUT_LINES + 5)
            .map(|i| format!("l{i}\n"))
            .collect();
        let mut view = TerminalView::default();
        view.apply_result(&json!({"stdout": big}));
        assert_eq!(view.output.len(), MAX_OUTPUT_LINES);
        assert_eq!(view.truncated, 5);
        let v: Value = serde_json::from_str(&view.to_json()).unwrap();
        assert_eq!(v["more"], 5);
    }

    #[test]
    fn json_for_qml_has_markers_text_and_exit() {
        let mut view = TerminalView::from_command("cd x && make 2>&1 | grep ERR");
        view.apply_result(&json!({"stdout": "ERR x\n", "exit_code": 0}));
        let v: Value = serde_json::from_str(&view.to_json()).unwrap();
        assert_eq!(v["cmds"][1]["m"], ">");
        assert_eq!(v["cmds"][2]["m"], "<");
        assert_eq!(v["out"][0]["t"], "ERR x");
        assert_eq!(v["exit"], 0);
    }

    #[test]
    fn shell_tool_names() {
        assert!(is_shell_tool("terminal"));
        assert!(is_shell_tool("Bash"));
        assert!(!is_shell_tool("read_file"));
    }

    #[test]
    fn replayed_completion_keeps_the_command_it_started_with() {
        // A completion without its command is stored with the row's command,
        // so a reload rebuilds the same command lines.
        let stored = with_command(
            &json!({"result": {"output": "x", "exit_code": 0}}),
            "cd x && make",
        );
        let view = result_view(Some("terminal"), &stored).expect("shell row");
        assert_eq!(view.commands.len(), 2);
        assert_eq!(view.commands[1].text, "make");
        assert_eq!(view.output[0].text, "x");
        // An existing command is left alone.
        let kept = with_command(&json!({"args": {"command": "ls"}}), "other");
        assert_eq!(command_of(&kept), "ls");
        // Non-shell tools get no command block.
        assert!(result_view(Some("read_file"), &stored).is_none());
    }

    #[test]
    fn command_comes_from_args_then_context() {
        assert_eq!(
            command_of(&json!({"args": {"command": "ls"}, "context": "list"})),
            "ls"
        );
        assert_eq!(command_of(&json!({"context": "list"})), "list");
        assert_eq!(command_of(&json!({})), "");
    }
}
