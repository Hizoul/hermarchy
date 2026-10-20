//! Card Q4 — CommonMark + GFM agent-text renderer producing Qt RichText.
//!
//! Agent output is untrusted, so the output is built from an allowlist:
//! raw HTML from the markdown is escaped and shown as text, and only
//! http/https/mailto/file destinations become `<a href>`. The tags emitted
//! are the RichText subset: p, br, b, i, s, code, pre, h1–h4, ul, ol, li,
//! blockquote, a, table/tr/th/td, hr.
//!
//! Rust owns the markup; QML stays dumb. The renderer also returns the plain
//! text of every fenced/indented code block so a later card can offer
//! "copy code" buttons (bridge property `rowCodeBlocks`, docs/protocol-notes.md).

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::chat::escape_html;

/// One parse, two products: the RichText HTML and the plain code blocks.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub html: String,
    pub code_blocks: Vec<String>,
}

/// Render agent markdown. Never panics; an unfinished stream renders what
/// it has (an unclosed fence is a code block running to the end of text).
pub fn render(src: &str) -> Rendered {
    // Tables, strikethrough and task lists are the GFM extensions the agent
    // uses. Autolinks (`<https://…>`) are core CommonMark and always on.
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut renderer = Renderer::default();
    for event in Parser::new_ext(src, options) {
        renderer.event(event);
    }
    Rendered {
        html: renderer.out,
        code_blocks: renderer.code_blocks,
    }
}

/// Only these destinations become anchors; everything else renders as text
/// (`javascript:`, `vbscript:`, `data:`, relative paths, …). The check runs
/// on the parser's decoded destination, so entity tricks cannot slip past.
fn link_allowed(dest: &str) -> bool {
    let lower = dest.trim().to_ascii_lowercase();
    ["http://", "https://", "mailto:", "file:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

/// Headings are scaled down (RichText's default h1 is huge); h5/h6 fold into h4.
fn heading_tags(level: HeadingLevel) -> (&'static str, &'static str) {
    match level {
        HeadingLevel::H1 => ("<h1 style=\"font-size: 1.3em\">", "</h1>"),
        HeadingLevel::H2 => ("<h2 style=\"font-size: 1.2em\">", "</h2>"),
        HeadingLevel::H3 => ("<h3 style=\"font-size: 1.1em\">", "</h3>"),
        HeadingLevel::H4 | HeadingLevel::H5 | HeadingLevel::H6 => {
            ("<h4 style=\"font-size: 1em\">", "</h4>")
        }
    }
}

#[derive(Default)]
struct Renderer {
    out: String,
    /// Inside a fenced/indented block: text is buffered raw and emitted
    /// escaped as one `<pre>` when the block closes.
    in_code: bool,
    code_buf: String,
    code_blocks: Vec<String>,
    /// One entry per open link: true when an `<a>` was emitted for it.
    links: Vec<bool>,
    table_aligns: Vec<Alignment>,
    in_table_head: bool,
    cell_index: usize,
}

impl Renderer {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(end) => self.end(end),
            Event::Text(text) => {
                if self.in_code {
                    self.code_buf.push_str(&text);
                } else {
                    self.out.push_str(&escape_html(&text));
                }
            }
            Event::Code(code) => {
                self.out.push_str("<code>");
                self.out.push_str(&escape_html(&code));
                self.out.push_str("</code>");
            }
            // Raw HTML is untrusted: shown as text, never passed through.
            Event::Html(raw) | Event::InlineHtml(raw) => {
                self.out.push_str(&escape_html(&raw).replace('\n', "<br>"));
            }
            Event::SoftBreak | Event::HardBreak => self.out.push_str("<br>"),
            Event::Rule => self.out.push_str("<hr>"),
            Event::TaskListMarker(checked) => {
                self.out.push_str(if checked { "☑ " } else { "☐ " });
            }
            // Footnotes, math and metadata blocks are not enabled.
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => self.out.push_str("<p>"),
            Tag::Heading { level, .. } => self.out.push_str(heading_tags(level).0),
            Tag::BlockQuote(_) => self.out.push_str("<blockquote>"),
            Tag::CodeBlock(kind) => {
                // The language tag is kept as a small caption above the block.
                if let CodeBlockKind::Fenced(info) = kind
                    && let Some(lang) = info.split_whitespace().next()
                {
                    self.out.push_str("<p style=\"font-size: 0.85em\">");
                    self.out.push_str(&escape_html(lang));
                    self.out.push_str("</p>");
                }
                self.in_code = true;
                self.code_buf.clear();
            }
            Tag::List(None) => self.out.push_str("<ul>"),
            Tag::List(Some(1)) => self.out.push_str("<ol>"),
            Tag::List(Some(start)) => self.out.push_str(&format!("<ol start=\"{start}\">")),
            Tag::Item => self.out.push_str("<li>"),
            Tag::Table(aligns) => {
                self.table_aligns = aligns;
                self.out
                    .push_str("<table border=\"1\" cellspacing=\"0\" cellpadding=\"4\">");
            }
            Tag::TableHead => {
                self.in_table_head = true;
                self.cell_index = 0;
                self.out.push_str("<tr>");
            }
            Tag::TableRow => {
                self.cell_index = 0;
                self.out.push_str("<tr>");
            }
            Tag::TableCell => {
                let align = match self.table_aligns.get(self.cell_index) {
                    Some(Alignment::Left) => " align=\"left\"",
                    Some(Alignment::Center) => " align=\"center\"",
                    Some(Alignment::Right) => " align=\"right\"",
                    Some(Alignment::None) | None => "",
                };
                let tag = if self.in_table_head { "th" } else { "td" };
                self.out.push_str(&format!("<{tag}{align}>"));
                self.cell_index += 1;
            }
            Tag::Emphasis => self.out.push_str("<i>"),
            Tag::Strong => self.out.push_str("<b>"),
            Tag::Strikethrough => self.out.push_str("<s>"),
            Tag::Link { dest_url, .. } => {
                let allowed = link_allowed(&dest_url);
                if allowed {
                    self.out
                        .push_str(&format!("<a href=\"{}\">", escape_html(&dest_url)));
                }
                self.links.push(allowed);
            }
            // Images are not in the subset: their alt text renders as plain text.
            _ => {}
        }
    }

    fn end(&mut self, end: TagEnd) {
        match end {
            TagEnd::Paragraph => self.out.push_str("</p>"),
            TagEnd::Heading(level) => self.out.push_str(heading_tags(level).1),
            TagEnd::BlockQuote(_) => self.out.push_str("</blockquote>"),
            TagEnd::CodeBlock => {
                let code = std::mem::take(&mut self.code_buf);
                let code = code.trim_end_matches('\n').to_owned();
                self.out.push_str("<pre>");
                self.out.push_str(&escape_html(&code));
                self.out.push_str("</pre>");
                self.code_blocks.push(code);
                self.in_code = false;
            }
            TagEnd::List(true) => self.out.push_str("</ol>"),
            TagEnd::List(false) => self.out.push_str("</ul>"),
            TagEnd::Item => self.out.push_str("</li>"),
            TagEnd::Table => self.out.push_str("</table>"),
            TagEnd::TableHead => {
                self.in_table_head = false;
                self.out.push_str("</tr>");
            }
            TagEnd::TableRow => self.out.push_str("</tr>"),
            TagEnd::TableCell => {
                self.out
                    .push_str(if self.in_table_head { "</th>" } else { "</td>" });
            }
            TagEnd::Emphasis => self.out.push_str("</i>"),
            TagEnd::Strong => self.out.push_str("</b>"),
            TagEnd::Strikethrough => self.out.push_str("</s>"),
            TagEnd::Link => {
                let opened = self.links.pop().unwrap_or(false);
                if opened {
                    self.out.push_str("</a>");
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(src: &str) -> String {
        render(src).html
    }

    /// Every tag name the output contains (a literal `<` in the output is
    /// always a tag, because text and attributes escape `<`).
    fn tag_names(html: &str) -> Vec<String> {
        let mut names = Vec::new();
        let mut rest = html;
        while let Some(idx) = rest.find('<') {
            rest = &rest[idx + 1..];
            let end = rest.find(['>', ' ']).unwrap_or(rest.len());
            names.push(rest[..end].trim_start_matches('/').to_ascii_lowercase());
        }
        names
    }

    const ALLOWED_TAGS: &[&str] = &[
        "p",
        "br",
        "b",
        "i",
        "s",
        "code",
        "pre",
        "h1",
        "h2",
        "h3",
        "h4",
        "ul",
        "ol",
        "li",
        "blockquote",
        "a",
        "table",
        "tr",
        "th",
        "td",
        "hr",
    ];

    // ── the recorded subset (kept from the first renderer) ───────────────

    #[test]
    fn markdown_renders_the_recorded_subset() {
        let rendered = html("plain **bold** and `code`.\n\n```rust\nlet x = 1;\n```\ntail");
        assert_eq!(
            rendered,
            "<p>plain <b>bold</b> and <code>code</code>.</p>\
             <p style=\"font-size: 0.85em\">rust</p><pre>let x = 1;</pre><p>tail</p>"
        );
        assert_eq!(render("").html, "");
    }

    #[test]
    fn soft_line_breaks_stay_visible() {
        assert_eq!(html("a\nb"), "<p>a<br>b</p>");
    }

    // ── lists ────────────────────────────────────────────────────────────

    #[test]
    fn bullet_and_ordered_lists() {
        assert_eq!(html("- a\n- b"), "<ul><li>a</li><li>b</li></ul>");
        assert_eq!(html("1. a\n2. b"), "<ol><li>a</li><li>b</li></ol>");
        assert_eq!(html("3. c"), "<ol start=\"3\"><li>c</li></ol>");
    }

    #[test]
    fn nested_lists() {
        let out = html("- a\n  - b\n    - c\n- d");
        assert_eq!(out.matches("<ul>").count(), 3, "{out}");
        assert!(
            out.contains("<li>a<ul><li>b<ul><li>c</li></ul></li></ul></li>"),
            "{out}"
        );
        assert!(out.ends_with("<li>d</li></ul>"), "{out}");
    }

    #[test]
    fn task_list_markers_are_text() {
        let out = html("- [x] done\n- [ ] todo");
        assert!(out.contains("☑ done") && out.contains("☐ todo"), "{out}");
    }

    // ── links ────────────────────────────────────────────────────────────

    #[test]
    fn http_https_mailto_and_file_links_become_anchors() {
        assert_eq!(
            html("[site](https://example.com/a?b=1&c=2)"),
            "<p><a href=\"https://example.com/a?b=1&amp;c=2\">site</a></p>"
        );
        assert_eq!(
            html("[m](mailto:a@example.com)"),
            "<p><a href=\"mailto:a@example.com\">m</a></p>"
        );
        assert_eq!(
            html("[f](file:///tmp/x.txt)"),
            "<p><a href=\"file:///tmp/x.txt\">f</a></p>"
        );
    }

    #[test]
    fn autolinks_become_anchors() {
        assert_eq!(
            html("<https://example.com/x>"),
            "<p><a href=\"https://example.com/x\">https://example.com/x</a></p>"
        );
    }

    #[test]
    fn javascript_link_is_text_not_a_link() {
        let out = html("[click](javascript:alert(1))");
        assert_eq!(out, "<p>click</p>", "{out}");
        assert!(!out.contains("<a"), "{out}");
    }

    #[test]
    fn other_schemes_and_relative_links_are_text() {
        assert_eq!(html("[f](ftp://example.com/x)"), "<p>f</p>");
        assert_eq!(html("[r](../secret)"), "<p>r</p>");
        assert_eq!(html("[v](vbscript:msgbox)"), "<p>v</p>");
    }

    #[test]
    fn link_destinations_are_escaped() {
        let out = html("[q](<https://example.com/\"x\">)");
        assert!(
            out.contains("href=\"https://example.com/&quot;x&quot;\""),
            "{out}"
        );
    }

    #[test]
    fn images_render_their_alt_text() {
        assert_eq!(
            html("![alt text](https://example.com/y.png)"),
            "<p>alt text</p>"
        );
    }

    // ── headings ─────────────────────────────────────────────────────────

    #[test]
    fn headings_use_h1_to_h4_scaled_down() {
        let h1 = html("# Title");
        assert!(h1.starts_with("<h1 style=\"font-size: "), "{h1}");
        assert!(h1.ends_with(">Title</h1>"), "{h1}");
        assert!(html("## Two").starts_with("<h2"));
        assert!(html("### Three").starts_with("<h3"));
        assert!(html("#### Four").starts_with("<h4"));
    }

    #[test]
    fn h5_and_h6_fold_into_h4() {
        let out = html("##### five\n\n###### six");
        assert!(!out.contains("<h5") && !out.contains("<h6"), "{out}");
        assert_eq!(out.matches("<h4").count(), 2, "{out}");
    }

    // ── tables ───────────────────────────────────────────────────────────

    #[test]
    fn gfm_tables_with_borders_and_alignment() {
        let out = html("| a | b |\n|:--|:-:|\n| 1 | 2 |");
        assert!(out.starts_with("<table border=\"1\""), "{out}");
        assert!(out.contains("<th align=\"left\">a</th>"), "{out}");
        assert!(out.contains("<th align=\"center\">b</th>"), "{out}");
        assert!(out.contains("<td align=\"left\">1</td>"), "{out}");
        assert!(out.contains("<td align=\"center\">2</td>"), "{out}");
        assert!(out.ends_with("</table>"), "{out}");
    }

    #[test]
    fn half_written_table_streams_as_text() {
        let out = html("| a | b |\n|---");
        assert!(out.contains('a') && out.contains('b'), "{out}");
    }

    // ── blockquote, rule, emphasis ───────────────────────────────────────

    #[test]
    fn blockquote_and_rule() {
        assert_eq!(html("> quoted"), "<blockquote><p>quoted</p></blockquote>");
        assert_eq!(html("---"), "<hr>");
    }

    #[test]
    fn emphasis_strikethrough_and_hard_break() {
        assert_eq!(html("*it* ~~gone~~"), "<p><i>it</i> <s>gone</s></p>");
        assert_eq!(html("a  \nb"), "<p>a<br>b</p>");
    }

    // ── code ─────────────────────────────────────────────────────────────

    #[test]
    fn inline_code_escapes_angle_brackets() {
        assert_eq!(html("`a<b>c`"), "<p><code>a&lt;b&gt;c</code></p>");
    }

    #[test]
    fn fenced_code_keeps_its_language_caption_and_plain_text() {
        let r = render("```rust\nlet x = 1;\n```");
        assert!(
            r.html.contains("rust</p><pre>let x = 1;</pre>"),
            "{}",
            r.html
        );
        assert_eq!(r.code_blocks, vec!["let x = 1;".to_owned()]);
    }

    #[test]
    fn code_blocks_without_language_have_no_caption() {
        let r = render("```\n<b>\n```");
        assert_eq!(r.html, "<pre>&lt;b&gt;</pre>");
        assert_eq!(r.code_blocks, vec!["<b>".to_owned()]);
    }

    #[test]
    fn code_block_list_keeps_every_block_in_order() {
        let r = render("```a\none\n```\n\ntext\n\n```\ntwo\n\nlines\n```");
        assert_eq!(
            r.code_blocks,
            vec!["one".to_owned(), "two\n\nlines".to_owned()]
        );
    }

    #[test]
    fn unterminated_fence_while_streaming_keeps_the_text() {
        let r = render("before\n\n```go\nx");
        assert!(r.html.contains("<p>before</p>"), "{}", r.html);
        assert!(r.html.contains("<pre>x</pre>"), "{}", r.html);
        assert_eq!(r.code_blocks, vec!["x".to_owned()]);
    }

    #[test]
    fn half_written_inline_constructs_stream_without_panic() {
        assert!(html("[text](https://exa").contains("text"));
        assert!(html("**bold").contains("bold"));
        assert!(html("`open").contains("open"));
        assert!(html("~~gone").contains("gone"));
    }

    // ── security: raw HTML is escaped, never passed through ──────────────

    #[test]
    fn raw_script_block_is_escaped() {
        let out = html("<script>alert(1)</script>");
        assert!(!out.contains("<script"), "{out}");
        assert!(
            out.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
            "{out}"
        );
    }

    #[test]
    fn raw_inline_html_is_escaped() {
        let out = html("a <img src=x onerror=alert(1)> b");
        assert!(!out.contains("<img"), "{out}");
        assert!(out.contains("&lt;img"), "{out}");
    }

    #[test]
    fn only_allowlisted_tags_are_ever_emitted() {
        let samples = [
            "# h\n\n- [x] a\n  1. *b* **c** ~~d~~\n\n| a | b |\n|:-|-:|\n| `<x>` | [l](https://e.com) |",
            "> quote\n>\n> ```js\n> <script>\n> ```\n\n---\n\n<details><summary>x</summary></details>",
            "<https://e.com> ![i](https://e.com/i.png) line  \nnext [bad](javascript:x)",
        ];
        for sample in samples {
            for name in tag_names(&html(sample)) {
                assert!(
                    ALLOWED_TAGS.contains(&name.as_str()),
                    "tag <{name}> from {sample:?}"
                );
            }
        }
    }

    #[test]
    fn empty_input_renders_nothing() {
        assert_eq!(render(""), Rendered::default());
        assert_eq!(render("   \n\n  "), Rendered::default());
    }
}
