use super::*;
use gpui::{AnyElement, HighlightStyle, StyledText};
use std::{ops::Range, path::Path, sync::LazyLock};
use syntect::{easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet};

// Only Files can request a local preview. In particular, never interpret paths
// supplied by an extension's detail metadata as instructions to open a file.
pub(super) fn active(snapshot: &UiSnapshot) -> bool {
    snapshot.visible
        && snapshot
            .breadcrumbs
            .last()
            .is_some_and(|id| id == "builtin.files")
        && matches!(snapshot.active_view, Some(ViewNode::Detail { .. }))
}

type Spans = Vec<(Range<usize>, u32)>;

#[derive(Default)]
pub(super) struct Preview {
    colors: Option<(u32, Spans)>,
    job: Option<gpui::Task<()>>,
    #[cfg(target_os = "macos")]
    native: Option<quick_look::Document>,
}

// Files wraps plain source in a fence longer than any run in the file.
fn source(markdown: &str) -> Option<&str> {
    let (opening, body) = markdown.split_once('\n')?;
    let fence = opening.trim_end_matches(|c| c != '`');
    if fence.len() < 3 || !fence.bytes().all(|b| b == b'`') {
        return None;
    }
    body.strip_suffix(fence)?.strip_suffix('\n')
}

fn highlight(name: &str, code: &str, panel: u32) -> Spans {
    static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
    static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);
    let ext = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    let Some(syntax) = SYNTAXES
        .find_syntax_by_extension(ext)
        .or_else(|| SYNTAXES.find_syntax_by_first_line(code.lines().next()?))
    else {
        return Vec::new();
    };
    let scheme = if theme::icon_fg(panel) == 0 {
        "InspiredGitHub"
    } else {
        "base16-ocean.dark"
    };
    let mut highlighter = HighlightLines::new(syntax, &THEMES.themes[scheme]);
    let mut spans = Vec::new();
    let mut offset = 0;
    for line in code.split_inclusive('\n') {
        // Avoid expensive regex work on minified bundles.
        if line.len() > 4096 {
            break;
        }
        let Ok(tokens) = highlighter.highlight_line(line, &SYNTAXES) else {
            break;
        };
        for (style, text) in tokens {
            let end = offset + text.len();
            let c = style.foreground;
            let color = theme::readable(u32::from_be_bytes([0, c.r, c.g, c.b]), panel);
            spans.push((offset..end, color));
            offset = end;
        }
    }
    spans
}

impl Preview {
    pub(super) fn render(
        &mut self,
        title: &str,
        markdown: &str,
        _metadata: &[cast_protocol::MetadataEntry],
        theme: &theme::Theme,
        _window: &mut Window,
        cx: &mut Context<LauncherView>,
    ) -> Option<AnyElement> {
        if matches!(
            Path::new(title)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "md" | "markdown"
        ) {
            return None;
        }
        #[cfg(target_os = "macos")]
        if markdown.is_empty() {
            let path = &_metadata.iter().find(|entry| entry.label == "Path")?.value;
            if self.native.is_none() {
                self.native = quick_look::Document::new(path, _window, cx);
            }
            return self.native.as_ref().map(|doc| doc.render(theme, cx));
        }
        let code = source(markdown)?;
        let panel = theme.panel;
        if self.colors.as_ref().map(|c| c.0) != Some(panel) {
            self.colors = Some((panel, Vec::new()));
            let name = title.to_owned();
            let text = code.to_owned();
            // Dropping the preview on navigation cancels publication of stale spans.
            self.job = Some(cx.spawn(async move |this, cx| {
                let colors = cx
                    .background_spawn(async move { highlight(&name, &text, panel) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if let Some((bg, spans)) = &mut view.file_preview.colors
                        && *bg == panel
                    {
                        *spans = colors;
                        cx.notify();
                    }
                });
            }));
        }
        let (_, spans) = self.colors.as_ref()?;
        let styled = StyledText::new(SharedString::from(code.to_owned())).with_highlights(
            spans.iter().map(|(range, color)| {
                (
                    range.clone(),
                    HighlightStyle {
                        color: Some(rgb(*color).into()),
                        ..Default::default()
                    },
                )
            }),
        );
        Some(
            div()
                .id("file-source")
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .bg(rgb(panel))
                .text_color(rgb(theme::readable(theme.text, panel)))
                .font_family("monospace")
                .text_sm()
                .p(px(16.))
                .child(styled)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_fences_and_highlights_utf8_source() {
        let code = "const café: string = \"```\";\n// 🦀\n";
        let wrapped = format!("````ts\n{code}\n````");
        assert_eq!(source(&wrapped), Some(code));
        for bg in [0x181820, 0xffffff] {
            let spans = highlight("sample.ts", code, bg);
            assert!(spans.windows(2).any(|pair| pair[0].1 != pair[1].1));
            let joined: String = spans.into_iter().map(|(range, _)| &code[range]).collect();
            assert_eq!(joined, code);
        }
    }
}
