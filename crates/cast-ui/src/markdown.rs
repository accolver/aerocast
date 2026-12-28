//! Lightweight, safe Markdown block and inline renderer for `ViewNode::Detail`.

use super::theme;
use gpui::{
    Div, FontStyle, FontWeight, HighlightStyle, SharedString, StyledText, UnderlineStyle, div,
    prelude::*, px, rgb,
};
use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
enum Block {
    Heading { level: u8, text: String },
    CodeBlock { lang: String, code: String },
    Rule,
    Blockquote(Vec<String>),
    BulletList(Vec<String>),
    OrderedList(Vec<(String, String)>),
    Paragraph(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineStyle {
    Bold,
    Italic,
    Code,
    Link,
}

#[derive(Debug, PartialEq, Eq)]
struct InlineDoc {
    text: String,
    spans: Vec<(Range<usize>, InlineStyle)>,
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|c| c == '-')
            || compact.chars().all(|c| c == '*')
            || compact.chars().all(|c| c == '_'))
}

fn parse_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = trimmed[hashes..].strip_prefix(' ')?;
    Some((hashes as u8, rest.trim()))
}

fn parse_bullet(trimmed: &str) -> Option<&str> {
    trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("• "))
}

fn parse_ordered(trimmed: &str) -> Option<(&str, &str)> {
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 || digits > 4 {
        return None;
    }
    let rest = trimmed[digits..].strip_prefix(". ")?;
    Some((&trimmed[..digits], rest))
}

fn parse_blocks(src: &str) -> Vec<Block> {
    let lines: Vec<&str> = src.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        if let Some(fence_rest) = trimmed.strip_prefix("```") {
            let lang = fence_rest.trim().to_string();
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            blocks.push(Block::CodeBlock {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        if is_horizontal_rule(trimmed) {
            blocks.push(Block::Rule);
            i += 1;
            continue;
        }

        if let Some((level, text)) = parse_heading(trimmed) {
            blocks.push(Block::Heading {
                level,
                text: text.to_string(),
            });
            i += 1;
            continue;
        }

        if trimmed.starts_with("> ") || trimmed == ">" {
            let mut quote_lines = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(rest) = t.strip_prefix("> ") {
                    quote_lines.push(rest.to_string());
                } else if t == ">" {
                    quote_lines.push(String::new());
                } else {
                    break;
                }
                i += 1;
            }
            blocks.push(Block::Blockquote(quote_lines));
            continue;
        }

        if parse_bullet(trimmed).is_some() {
            let mut items = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(item) = parse_bullet(t) {
                    items.push(item.to_string());
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(Block::BulletList(items));
            continue;
        }

        if parse_ordered(trimmed).is_some() {
            let mut items = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some((num, item)) = parse_ordered(t) {
                    items.push((num.to_string(), item.to_string()));
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(Block::OrderedList(items));
            continue;
        }

        let mut para_lines = Vec::new();
        while i < lines.len() {
            let t = lines[i].trim();
            if t.is_empty()
                || t.starts_with("```")
                || is_horizontal_rule(t)
                || parse_heading(t).is_some()
                || t.starts_with("> ")
                || t == ">"
                || parse_bullet(t).is_some()
                || parse_ordered(t).is_some()
            {
                break;
            }
            para_lines.push(lines[i]);
            i += 1;
        }
        blocks.push(Block::Paragraph(para_lines.join("\n")));
    }

    blocks
}

fn parse_inline(src: &str) -> InlineDoc {
    let mut text = String::with_capacity(src.len());
    let mut spans = Vec::new();
    let bytes = src.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        // Inline code: `...`
        if bytes[i] == b'`'
            && let Some(rel_end) = src[i + 1..].find('`')
            && rel_end > 0
            && !src[i + 1..i + 1 + rel_end].contains('\n')
        {
            let inner = &src[i + 1..i + 1 + rel_end];
            let start = text.len();
            text.push_str(inner);
            let end = text.len();
            spans.push((start..end, InlineStyle::Code));
            i += rel_end + 2;
            continue;
        }

        // Bold: **...**
        if src[i..].starts_with("**")
            && let Some(rel_end) = src[i + 2..].find("**")
            && rel_end > 0
            && !src[i + 2..i + 2 + rel_end].contains('\n')
        {
            let inner = &src[i + 2..i + 2 + rel_end];
            let start = text.len();
            text.push_str(inner);
            let end = text.len();
            spans.push((start..end, InlineStyle::Bold));
            i += rel_end + 4;
            continue;
        }

        // Italic: *...* (single asterisk, non-empty, no leading/trailing space)
        if bytes[i] == b'*'
            && !src[i..].starts_with("**")
            && let Some(rel_end) = src[i + 1..].find('*')
            && rel_end > 0
            && !src[i + 1..i + 1 + rel_end].contains('\n')
        {
            let inner = &src[i + 1..i + 1 + rel_end];
            if !inner.starts_with(' ') && !inner.ends_with(' ') {
                let start = text.len();
                text.push_str(inner);
                let end = text.len();
                spans.push((start..end, InlineStyle::Italic));
                i += rel_end + 2;
                continue;
            }
        }

        // Link: [label](url)
        if bytes[i] == b'['
            && let Some(close_bracket) = src[i + 1..].find("](")
            && close_bracket > 0
            && !src[i + 1..i + 1 + close_bracket].contains('\n')
        {
            let url_start = i + 1 + close_bracket + 2;
            if let Some(close_paren) = src[url_start..].find(')')
                && !src[url_start..url_start + close_paren].contains('\n')
            {
                let label = &src[i + 1..i + 1 + close_bracket];
                let start = text.len();
                text.push_str(label);
                let end = text.len();
                spans.push((start..end, InlineStyle::Link));
                i = url_start + close_paren + 1;
                continue;
            }
        }

        let ch = src[i..].chars().next().expect("valid utf-8 boundary");
        text.push(ch);
        i += ch.len_utf8();
    }

    InlineDoc { text, spans }
}

fn render_inline(src: &str, theme: &theme::Theme, base_bg: u32) -> StyledText {
    let doc = parse_inline(src);
    let code_bg = theme.panel;
    let code_fg = theme::readable(theme.text, code_bg);
    let link_fg = theme::readable(theme.accent, base_bg);

    let mut highlights = Vec::with_capacity(doc.spans.len());
    let mut mono_ranges = Vec::new();
    for (range, style) in doc.spans {
        let hs = match style {
            InlineStyle::Bold => HighlightStyle {
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            },
            InlineStyle::Italic => HighlightStyle {
                font_style: Some(FontStyle::Italic),
                ..Default::default()
            },
            InlineStyle::Code => {
                mono_ranges.push((range.clone(), SharedString::from("monospace")));
                HighlightStyle {
                    color: Some(rgb(code_fg).into()),
                    background_color: Some(rgb(code_bg).into()),
                    ..Default::default()
                }
            }
            InlineStyle::Link => HighlightStyle {
                color: Some(rgb(link_fg).into()),
                underline: Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: None,
                    wavy: false,
                }),
                ..Default::default()
            },
        };
        highlights.push((range, hs));
    }

    let mut styled = StyledText::new(SharedString::from(doc.text));
    if !highlights.is_empty() {
        styled = styled.with_highlights(highlights);
    }
    if !mono_ranges.is_empty() {
        styled = styled.with_font_family_overrides(mono_ranges);
    }
    styled
}

/// Render Markdown content as native GPUI elements using the active theme.
pub(super) fn render(src: &str, theme: &theme::Theme) -> Div {
    let text_primary = rgb(theme.text);
    let text_muted = rgb(theme.muted);
    let border = rgb(theme.border);
    let panel_bg = rgb(theme.panel);
    let panel_text = rgb(theme::readable(theme.text, theme.panel));
    let panel_muted = rgb(theme::readable(theme.muted, theme.panel));

    let mut col = div().flex().flex_col().gap(px(8.0));

    for block in parse_blocks(src) {
        match block {
            Block::Heading { level, text } => {
                let heading = match level {
                    1 => div()
                        .pt(px(4.0))
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text_primary)
                        .child(render_inline(&text, theme, theme.bg)),
                    2 => div()
                        .pt(px(6.0))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text_muted)
                        .child(render_inline(&text, theme, theme.bg)),
                    _ => div()
                        .pt(px(4.0))
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text_primary)
                        .child(render_inline(&text, theme, theme.bg)),
                };
                col = col.child(heading);
            }
            Block::CodeBlock { lang, code } => {
                let mut box_div = div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(8.0))
                    .bg(panel_bg)
                    .border_1()
                    .border_color(border)
                    .flex()
                    .flex_col()
                    .gap(px(4.0));
                if !lang.is_empty() {
                    box_div = box_div.child(
                        div()
                            .text_xs()
                            .text_color(panel_muted)
                            .child(SharedString::from(lang)),
                    );
                }
                box_div = box_div.child(
                    div()
                        .font_family("monospace")
                        .text_xs()
                        .text_color(panel_text)
                        .child(SharedString::from(code)),
                );
                col = col.child(box_div);
            }
            Block::Rule => {
                col = col.child(div().w_full().h(px(1.0)).my(px(4.0)).bg(border));
            }
            Block::Blockquote(lines) => {
                let text = lines.join("\n");
                col = col.child(
                    div()
                        .pl(px(10.0))
                        .py(px(2.0))
                        .border_l_2()
                        .border_color(rgb(theme.accent))
                        .text_sm()
                        .text_color(text_muted)
                        .child(render_inline(&text, theme, theme.bg)),
                );
            }
            Block::BulletList(items) => {
                let mut list = div().flex().flex_col().gap(px(5.0));
                for item in items {
                    list = list.child(
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .gap(px(8.0))
                            .child(div().text_sm().text_color(text_muted).child("•"))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(text_primary)
                                    .child(render_inline(&item, theme, theme.bg)),
                            ),
                    );
                }
                col = col.child(list);
            }
            Block::OrderedList(items) => {
                let mut list = div().flex().flex_col().gap(px(5.0));
                for (num, item) in items {
                    list = list.child(
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(text_muted)
                                    .child(SharedString::from(format!("{num}."))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(text_primary)
                                    .child(render_inline(&item, theme, theme.bg)),
                            ),
                    );
                }
                col = col.child(list);
            }
            Block::Paragraph(text) => {
                col = col.child(
                    div()
                        .text_sm()
                        .text_color(text_primary)
                        .child(render_inline(&text, theme, theme.bg)),
                );
            }
        }
    }

    col
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_uninstaller_markdown_into_structured_blocks() {
        let md = "\
Moving **AeroSpace** and 1 leftover item to Trash will free **14.3 MB**.

## Application
- `/Applications/AeroSpace.app` — 14.3 MB

## User Leftovers
- `/Users/alice/Library/Preferences/bobko.aerospace.plist` — 92 B";

        let blocks = parse_blocks(md);
        assert_eq!(blocks.len(), 5);
        assert!(matches!(&blocks[0], Block::Paragraph(p) if p.contains("**AeroSpace**")));
        assert_eq!(
            blocks[1],
            Block::Heading {
                level: 2,
                text: "Application".into()
            }
        );
        assert_eq!(
            blocks[2],
            Block::BulletList(vec!["`/Applications/AeroSpace.app` — 14.3 MB".into()])
        );
        assert_eq!(
            blocks[3],
            Block::Heading {
                level: 2,
                text: "User Leftovers".into()
            }
        );
        assert_eq!(
            blocks[4],
            Block::BulletList(vec![
                "`/Users/alice/Library/Preferences/bobko.aerospace.plist` — 92 B".into()
            ])
        );
    }

    #[test]
    fn parses_inline_formatting_and_preserves_unmatched_delimiters() {
        let doc = parse_inline("Move **AeroSpace** at `/Applications/AeroSpace.app` (*safe*) [docs](https://example.com)");
        assert_eq!(
            doc.text,
            "Move AeroSpace at /Applications/AeroSpace.app (safe) docs"
        );
        assert_eq!(doc.spans.len(), 4);
        assert_eq!(&doc.text[doc.spans[0].0.clone()], "AeroSpace");
        assert_eq!(doc.spans[0].1, InlineStyle::Bold);
        assert_eq!(
            &doc.text[doc.spans[1].0.clone()],
            "/Applications/AeroSpace.app"
        );
        assert_eq!(doc.spans[1].1, InlineStyle::Code);
        assert_eq!(&doc.text[doc.spans[2].0.clone()], "safe");
        assert_eq!(doc.spans[2].1, InlineStyle::Italic);
        assert_eq!(&doc.text[doc.spans[3].0.clone()], "docs");
        assert_eq!(doc.spans[3].1, InlineStyle::Link);

        // Unmatched markers stay literal so plain script logs are not corrupted.
        let raw = parse_inline("2 * 3 = 6 and `unclosed and **also");
        assert_eq!(raw.text, "2 * 3 = 6 and `unclosed and **also");
        assert!(raw.spans.is_empty());
    }

    #[test]
    fn parses_code_blocks_blockquotes_ordered_lists_and_rules() {
        let md = "# Title\n\n> Quoted note\n\n---\n\n1. First\n2. Second\n\n```rust\nfn main() {}\n```";
        let blocks = parse_blocks(md);
        assert_eq!(
            blocks,
            vec![
                Block::Heading {
                    level: 1,
                    text: "Title".into()
                },
                Block::Blockquote(vec!["Quoted note".into()]),
                Block::Rule,
                Block::OrderedList(vec![
                    ("1".into(), "First".into()),
                    ("2".into(), "Second".into()),
                ]),
                Block::CodeBlock {
                    lang: "rust".into(),
                    code: "fn main() {}".into()
                },
            ]
        );
    }
}
