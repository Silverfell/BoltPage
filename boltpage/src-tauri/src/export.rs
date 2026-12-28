//! HTML export: the rendered document, its images and its styles in one file.

use std::fs;
use std::path::Path;
use tauri::{AppHandle, Manager};

use crate::io::{doc_asset_payload, off_main_thread, pick_save_path, render_file_to_html};
use crate::styles::get_custom_css;
use crate::AppState;

/// Replace relative `<img src>` and `<source srcset>` values with data: URIs
/// produced by `resolve` (src → (mime, base64)); tags whose asset can't be
/// resolved are left untouched. Split from the AppHandle so the string
/// mechanics are testable.
fn embed_images_with<F>(html: &str, resolve: F) -> String
where
    F: Fn(&str) -> Option<(String, String)>,
{
    const TAGS: [(&str, &str); 2] = [("<img", "src=\""), ("<source", "srcset=\"")];

    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some((i, attribute)) = TAGS
        .iter()
        .filter_map(|(tag, attribute)| rest.find(tag).map(|i| (i, *attribute)))
        .min()
    {
        out.push_str(&rest[..i]);
        let tag_rest = &rest[i..];
        let end = tag_rest.find('>').map(|e| e + 1).unwrap_or(tag_rest.len());
        out.push_str(&embed_attribute_with(&tag_rest[..end], attribute, &resolve));
        rest = &tag_rest[end..];
    }
    out.push_str(rest);
    out
}

fn embed_attribute_with<F>(tag: &str, attribute: &str, resolve: &F) -> String
where
    F: Fn(&str) -> Option<(String, String)>,
{
    let Some(s) = tag.find(attribute) else {
        return tag.to_string();
    };
    let val_start = s + attribute.len();
    let Some(rel_end) = tag[val_start..].find('"') else {
        return tag.to_string();
    };
    let val = &tag[val_start..val_start + rel_end];
    let lower = val.to_ascii_lowercase();
    if lower.starts_with("data:")
        || lower.starts_with("http:")
        || lower.starts_with("https:")
        || lower.starts_with("blob:")
    {
        return tag.to_string();
    }
    let src = markrust_core::unescape_html(val);
    match resolve(&src) {
        Some((mime, b64)) => format!(
            "{}data:{mime};base64,{b64}{}",
            &tag[..val_start],
            &tag[val_start + rel_end..]
        ),
        None => tag.to_string(),
    }
}

/// `embed_images_with`, reading the images the document at `base` may use.
fn embed_local_images(app: &AppHandle, html: &str, base: &str) -> String {
    embed_images_with(html, |src| doc_asset_payload(app, base, src).ok())
}

// --- Tauri commands: export ---

/// Math or a diagram the preview has rendered: its kind (`math-inline`,
/// `math-display` or `mermaid`), the source as written in the document, and
/// the markup to show in its place.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct RenderedBlock {
    pub kind: String,
    pub source: String,
    pub html: String,
}

/// Replace the math and Mermaid sources in a rendered fragment with their
/// rendered form. Those renderers are JavaScript, so the preview supplies the
/// results; a block it has not rendered keeps its source.
fn insert_rendered_blocks(fragment: &str, rendered: &[RenderedBlock]) -> String {
    use std::collections::HashMap;

    // The HTML parser may drop or rewrite newlines on the way through the
    // preview, so sources are compared without regard to blank runs.
    fn key(source: &str) -> String {
        source.split_whitespace().collect::<Vec<_>>().join(" ")
    }
    let by_source: HashMap<(&str, String), &str> = rendered
        .iter()
        .map(|block| {
            (
                (block.kind.as_str(), key(&block.source)),
                block.html.as_str(),
            )
        })
        .collect();

    let mut out = String::with_capacity(fragment.len());
    let mut rest = fragment;
    while let Some((i, block)) = markrust_core::SOURCE_BLOCKS
        .iter()
        .filter_map(|block| rest.find(block.open).map(|i| (i, block)))
        .min_by_key(|(i, _)| *i)
    {
        let start = i + block.open.len();
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(block.close).unwrap_or(rest.len());
        let source = markrust_core::unescape_html(&rest[..end]);
        out.push_str(
            by_source
                .get(&(block.kind, key(&source)))
                .unwrap_or(&&rest[..end]),
        );
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

async fn export_html_inner(
    app: &AppHandle,
    path: &str,
    theme: &str,
    document_font_stack: Option<&str>,
    rendered: Vec<RenderedBlock>,
) -> Result<String, String> {
    let fragment = render_file_to_html(app.clone(), path.to_string()).await?;
    let fragment = insert_rendered_blocks(&fragment, &rendered);
    // Inline relative images so the exported file stands alone.
    let fragment = {
        let app = app.clone();
        let base = path.to_string();
        off_main_thread(move || Ok(embed_local_images(&app, &fragment, &base))).await?
    };
    let syntax_css = markrust_core::get_syntax_theme_css(theme).unwrap_or_default();
    let base_css = concat!(
        include_str!("../../src/shared.css"),
        include_str!("../../src/styles.css")
    );

    let data_theme = match theme {
        "dark" => r#" data-theme="dark""#,
        "drac" => r#" data-theme="drac""#,
        _ => "",
    };

    let title = markrust_core::escape_html(
        Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Exported Document"),
    );
    // Syntax colours follow the theme on screen and are dark-on-white on paper.
    let print_syntax_css = markrust_core::get_syntax_theme_css("light").unwrap_or_default();

    let font_override = document_font_stack
        .map(|stack| format!("<style>:root{{--document-font-family:{stack};}}</style>"))
        .unwrap_or_default();

    // User stylesheet last, mirroring the preview's cascade order.
    let custom_css = get_custom_css(app.clone()).unwrap_or_default();
    let custom_block = if custom_css.trim().is_empty() {
        String::new()
    } else {
        format!("<style>\n{custom_css}\n</style>")
    };

    Ok(format!(
        r#"<!DOCTYPE html>
<html lang="en"{data_theme}>
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<title>{title}</title>
<style>
{base_css}
</style>
<style>
@media screen {{
{syntax_css}
}}
@media print {{
{print_syntax_css}
}}
/* The app scrolls a pane inside a fixed window; a page scrolls itself. */
html, body {{ height: auto; overflow: visible; background: var(--content-bg); }}
.content-wrapper {{ overflow: visible; }}
</style>
{font_override}
{custom_block}
</head>
<body>
<div class="content-wrapper">
<div class="markdown-body">
{fragment}
</div>
</div>
</body>
</html>"#
    ))
}

/// Export the document at `path` to a file the user picks. False when they
/// picked none.
#[tauri::command]
pub(crate) async fn save_html_export(
    app: AppHandle,
    path: String,
    theme: String,
    document_font_stack: Option<String>,
    rendered: Vec<RenderedBlock>,
) -> Result<bool, String> {
    app.state::<AppState>().grants.authorize(&path)?;

    let html = export_html_inner(
        &app,
        &path,
        &theme,
        document_font_stack.as_deref(),
        rendered,
    )
    .await?;

    let Some(save_path) = pick_save_path(&app, &[("HTML", &["html"])]).await? else {
        return Ok(false);
    };
    off_main_thread(move || {
        fs::write(&save_path, html).map_err(|e| format!("Failed to write HTML: {e}"))
    })
    .await?;

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embed_images_with_rewrites_only_resolvable_relative_srcs() {
        let resolve = |src: &str| -> Option<(String, String)> {
            if src.starts_with("http") || src.starts_with("data:") {
                panic!("resolver must not be called for absolute/data srcs: {src}");
            }
            if ["ok.png", "a&b.png", "a\"b.png"].contains(&src) {
                Some(("image/png".to_string(), "QUJD".to_string()))
            } else {
                None
            }
        };

        // Resolvable src → data URI; alt and the rest of the tag preserved.
        let out = embed_images_with(r#"<p>x</p><img src="ok.png" alt="a"><p>y</p>"#, resolve);
        assert_eq!(
            out,
            r#"<p>x</p><img src="data:image/png;base64,QUJD" alt="a"><p>y</p>"#
        );

        // Unresolvable src → untouched. Multiple imgs handled independently.
        let out = embed_images_with(r#"<img src="ok.png"><img src="missing.png">"#, resolve);
        assert!(out.contains("data:image/png;base64,QUJD"), "got: {out}");
        assert!(out.contains(r#"<img src="missing.png">"#), "got: {out}");

        // http/data srcs skipped without consulting the resolver (it panics).
        let out = embed_images_with(
            r#"<img src="https://x/y.png"><img src="data:image/png;base64,zz">"#,
            resolve,
        );
        assert!(out.contains("https://x/y.png"), "got: {out}");

        // The sanitizer's escapes are undone before the resolver sees the path.
        for html in [r#"<img src="a&amp;b.png">"#, r#"<img src="a&quot;b.png">"#] {
            let out = embed_images_with(html, resolve);
            assert!(out.contains("data:image/png"), "got: {out}");
        }

        // No src, truncated tag, or no imgs at all: passthrough, no panic.
        assert_eq!(
            embed_images_with("<img alt=\"x\">", resolve),
            "<img alt=\"x\">"
        );
        assert_eq!(embed_images_with("<img src=\"q", resolve), "<img src=\"q");
        assert_eq!(
            embed_images_with("plain <b>html</b>", resolve),
            "plain <b>html</b>"
        );
    }

    #[test]
    fn embed_images_with_handles_picture_sources() {
        let resolve =
            |src: &str| (src == "dark.png").then(|| ("image/png".to_string(), "QUJD".to_string()));
        assert_eq!(
            embed_images_with(
                r#"<source media="x" srcset="dark.png"><source srcset="a.png 1x, b.png 2x"><img src="l.png">"#,
                resolve
            ),
            r#"<source media="x" srcset="data:image/png;base64,QUJD"><source srcset="a.png 1x, b.png 2x"><img src="l.png">"#
        );
    }

    #[test]
    fn rendered_blocks_replace_their_source() {
        let block = |kind: &str, source: &str, html: &str| RenderedBlock {
            kind: kind.to_string(),
            source: source.to_string(),
            html: html.to_string(),
        };
        let fragment = "<p><span class=\"math math-inline\">a &lt; b</span> x \
             <span class=\"math math-inline\">unseen</span></p>\
             <pre class=\"mermaid\">\ngraph TD;\nA--&gt;B\n</pre>";
        assert_eq!(
            insert_rendered_blocks(
                fragment,
                &[
                    block("math-inline", "a < b", "<math>1</math>"),
                    block("math-display", "a < b", "<math>2</math>"),
                    block("mermaid", "graph TD;\nA-->B\n", "<svg></svg>"),
                ]
            ),
            "<p><span class=\"math math-inline\"><math>1</math></span> x \
             <span class=\"math math-inline\">unseen</span></p>\
             <pre class=\"mermaid\"><svg></svg></pre>"
        );
        assert_eq!(insert_rendered_blocks(fragment, &[]), fragment);
    }
}
