//! Card t_c86771c2: session-switch load bench. MEASUREMENT ONLY — no render
//! path is changed here. Builds stress fixtures (500 / 5,000 / 20,000
//! messages, mixed markdown, code, tables, very long lines, three 120 KB+
//! assistant messages) and times the Rust phases of a session switch.
//!
//! Run (ignored by default, so the smoke gate never executes it):
//!   container/run.sh cargo test -p hermes-app load_bench -- --ignored --nocapture
//!
//! Output: one `BENCH|` line per size, phase medians (see reps_for).

use std::time::Instant;

use serde_json::{Value, json};

use crate::chat::{EngineState, RowView, build_canonical_rows, merge_canonical_rows};
use hermes_store::Store;

const SIZES: [usize; 3] = [500, 5_000, 20_000];

/// Reps per size: the 20k merge is quadratic (per-key DELETE scan), so it
/// runs once; the smaller sizes take the median of three.
fn reps_for(count: usize) -> usize {
    if count >= 20_000 { 1 } else { 3 }
}
const HUGE_BYTES: usize = 120_000;

/// xorshift64: deterministic fixtures, no rand dependency.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
}

const WORDS: &[&str] = &[
    "lorem",
    "ipsum",
    "dolor",
    "session",
    "gateway",
    "stream",
    "render",
    "token",
    "queue",
    "markdown",
    "**bold**",
    "`inline`",
    "[link](https://example.com)",
    "<b>html</b>",
    "α·β",
];

fn words(rng: &mut Rng, n: usize) -> String {
    let mut s = String::new();
    for i in 0..n {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(WORDS[rng.below(WORDS.len() as u64) as usize]);
    }
    s
}

/// Mixed markdown until `target` bytes: headings, lists, fenced code,
/// tables, very long single lines, plain paragraphs.
fn markdown_block(rng: &mut Rng, target: usize) -> String {
    let mut out = String::with_capacity(target + 4096);
    while out.len() < target {
        match rng.below(6) {
            0 => out.push_str(&format!("## {}\n\n", words(rng, 3))),
            1 => {
                for _ in 0..(2 + rng.below(5)) {
                    out.push_str(&format!("- {}\n", words(rng, 8)));
                }
                out.push('\n');
            }
            2 => {
                out.push_str("```rust\n");
                for _ in 0..(5 + rng.below(60)) {
                    out.push_str(&format!(
                        "let x_{} = compute({}, \"{}\");\n",
                        rng.below(999),
                        rng.below(99),
                        words(rng, 2)
                    ));
                }
                out.push_str("```\n\n");
            }
            3 => {
                out.push_str("| name | value | note |\n|---|---|---|\n");
                for _ in 0..(3 + rng.below(20)) {
                    out.push_str(&format!(
                        "| {} | {} | {} |\n",
                        words(rng, 2),
                        rng.below(100_000),
                        words(rng, 3)
                    ));
                }
                out.push('\n');
            }
            4 => {
                // very long single line (no newline)
                let n = 400 + rng.below(1600) as usize;
                out.push_str(&words(rng, n));
                out.push_str("\n\n");
            }
            _ => {
                let n = 20 + rng.below(60) as usize;
                out.push_str(&words(rng, n));
                out.push_str("\n\n");
            }
        }
    }
    out
}

/// `count` wire TranscriptMessage rows: 40% user, 45% assistant markdown,
/// 15% tool (JSON content), plus three huge assistant messages at 1/4, 1/2,
/// 3/4 of the history.
fn fixture(count: usize) -> Vec<Value> {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ count as u64);
    let huge = [count / 4, count / 2, count * 3 / 4];
    (0..count)
        .map(|i| {
            let row_id = i as i64 + 1;
            let timestamp = 1_700_000_000.0 + i as f64 * 7.0;
            if huge.contains(&i) {
                return json!({
                    "row_id": row_id, "role": "assistant", "timestamp": timestamp,
                    "text": markdown_block(&mut rng, HUGE_BYTES), "reasoning": "",
                });
            }
            let kind = rng.below(100);
            let user_len = 20 + rng.below(60) as usize;
            let md_len = 300 + rng.below(2_500) as usize;
            let tool_len = 40 + rng.below(200) as usize;
            match kind {
                0..=39 => json!({
                    "row_id": row_id, "role": "user", "timestamp": timestamp,
                    "text": words(&mut rng, user_len),
                }),
                40..=84 => {
                    let text = markdown_block(&mut rng, md_len);
                    json!({
                        "row_id": row_id, "role": "assistant", "timestamp": timestamp,
                        "text": text, "reasoning": words(&mut rng, 30),
                    })
                }
                _ => {
                    let output = words(&mut rng, tool_len);
                    json!({
                        "row_id": row_id, "role": "tool", "timestamp": timestamp,
                        "name": "terminal", "tool_call_id": format!("call_{i}"),
                        "content": json!({"output": output}).to_string(),
                    })
                }
            }
        })
        .collect()
}

fn temp_store_dir(tag: &str, count: usize, rep: usize) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "hermes-load-bench-{tag}-{count}-{rep}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("bench dir");
    dir
}

/// The per-field projection `chat_bridge` does on every flush (one
/// QStringList per field). Pure Rust; the Qt conversion itself is not here.
fn flush_projection(rows: &[RowView]) -> usize {
    let mut bytes = 0usize;
    bytes += rows.iter().map(|r| r.id.len()).sum::<usize>();
    bytes += rows.iter().map(|r| r.kind.len()).sum::<usize>();
    bytes += rows.iter().map(|r| r.text.clone().len()).sum::<usize>();
    bytes += rows
        .iter()
        .map(|r| serde_json::to_string(&r.code_blocks).map_or(0, |s| s.len()))
        .sum::<usize>();
    bytes += rows.iter().map(|r| r.status.len()).sum::<usize>();
    bytes += rows.iter().map(|r| r.raw.clone().len()).sum::<usize>();
    bytes += rows
        .iter()
        .map(|r| r.timestamp.to_string().len())
        .sum::<usize>();
    bytes += rows
        .iter()
        .map(|r| r.reasoning.clone().len())
        .sum::<usize>();
    bytes += rows
        .iter()
        .map(|r| r.image_path.clone().len())
        .sum::<usize>();
    bytes += rows
        .iter()
        .map(|r| {
            if r.status == crate::chat::STATUS_RUNNING && !r.preview.is_empty() {
                r.preview.len()
            } else {
                r.detail.len()
            }
        })
        .sum::<usize>();
    bytes += rows
        .iter()
        .map(|r| {
            if r.kind == crate::chat::KIND_TOOL && r.terminal.is_none() {
                crate::chat::tool_result_text(&r.raw).len()
            } else {
                0
            }
        })
        .sum::<usize>();
    bytes
}

fn median(mut xs: Vec<f64>) -> f64 {
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    xs[xs.len() / 2]
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1e3
}

#[test]
#[ignore = "load bench: run with --ignored --nocapture (card t_c86771c2)"]
fn session_switch_load_bench() {
    for &count in &SIZES {
        let wire_rows = fixture(count);
        let envelope = json!({"session_id": "rt-bench", "messages": wire_rows});
        let wire_bytes = serde_json::to_vec(&envelope).expect("encode");
        let huge_count = wire_rows
            .iter()
            .filter(|r| r["text"].as_str().map_or(0, str::len) >= HUGE_BYTES)
            .count();
        println!(
            "BENCH|size|{count}|wire_mb|{:.2}|huge_msgs|{huge_count}",
            wire_bytes.len() as f64 / 1e6
        );

        let (mut decode, mut canon, mut merge, mut load, mut flush) =
            (vec![], vec![], vec![], vec![], vec![]);
        let mut upsert = vec![];
        let (mut rows_out, mut warm_merge, mut warm_load) = (0usize, vec![], vec![]);
        let mut last_store = None;

        let reps = reps_for(count);
        for rep in 0..reps {
            // Phase 1: the resume result crosses the WS as text JSON; the
            // client decodes it. Decode timing is the transfer proxy.
            let t = Instant::now();
            let decoded: Value = serde_json::from_slice(&wire_bytes).expect("decode");
            decode.push(ms(t));
            let messages = decoded["messages"].as_array().expect("messages").clone();

            // Phase 2: projection to canonical store rows (no markdown yet).
            let t = Instant::now();
            let canonical = build_canonical_rows("rt-bench", &messages);
            canon.push(ms(t));

            // Phase 3: cold merge into a fresh store (first visit).
            let dir = temp_store_dir("cold", count, rep);
            let store = Store::open(dir.join("chat.db")).expect("store open");
            // Upsert alone (fresh store B) vs the full merge (store A):
            // reconcile DELETE pass = merge − upsert.
            let upsert_dir = temp_store_dir("upsert", count, rep);
            let upsert_store = Store::open(upsert_dir.join("chat.db")).expect("store open");
            let t = Instant::now();
            upsert_store
                .upsert_messages(canonical.clone())
                .expect("upsert");
            upsert.push(ms(t));
            let _ = std::fs::remove_dir_all(upsert_dir);
            let t = Instant::now();
            merge_canonical_rows(&store, "rt-bench", canonical).expect("merge");
            merge.push(ms(t));

            // Phase 4: store read + RowView projection (markdown render for
            // agent rows happens here, inside RowView::from_message).
            let mut state = EngineState {
                stored_id: "rt-bench".into(),
                ..EngineState::default()
            };
            let t = Instant::now();
            state.load_rows_from_store(&store).expect("load");
            load.push(ms(t));
            rows_out = state.rows.len();

            // Phase 5: per-flush field projection (the chat_bridge side).
            let t = Instant::now();
            let _bytes = flush_projection(&state.rows);
            flush.push(ms(t));

            // Warm revisit on the same store: merge is an upsert of existing rows.
            if rep == reps - 1 {
                let canonical = build_canonical_rows("rt-bench", &messages);
                let t = Instant::now();
                merge_canonical_rows(&store, "rt-bench", canonical).expect("warm merge");
                warm_merge.push(ms(t));
                let t = Instant::now();
                state.load_rows_from_store(&store).expect("warm load");
                warm_load.push(ms(t));
            }
            last_store = Some(dir);
        }
        if let Some(dir) = last_store {
            let _ = std::fs::remove_dir_all(dir);
        }

        println!(
            "BENCH|size|{count}|reps|{reps}|rows|{rows_out}|decode_ms|{:.1}|canonical_ms|{:.1}|upsert_ms|{:.1}|merge_cold_ms|{:.1}|load_project_ms|{:.1}|flush_proj_ms|{:.1}|merge_warm_ms|{:.1}|load_warm_ms|{:.1}",
            median(decode),
            median(canon),
            median(upsert),
            median(merge),
            median(load),
            median(flush),
            median(warm_merge),
            median(warm_load),
        );
    }
}
