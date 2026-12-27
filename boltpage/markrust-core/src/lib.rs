use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag, TagEnd};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use syntect::highlighting::ThemeSet;
use syntect::html::{css_for_theme_with_class_style, ClassStyle, ClassedHTMLGenerator};
use syntect::parsing::{SyntaxDefinition, SyntaxSet};

static SYNTAX_SET: OnceLock<SyntaxSet> = OnceLock::new();
static THEME_SET: OnceLock<ThemeSet> = OnceLock::new();
static SANITIZER: OnceLock<ammonia::Builder<'static>> = OnceLock::new();
static TAG_RE: OnceLock<regex::Regex> = OnceLock::new();
static ATTR_RE: OnceLock<regex::Regex> = OnceLock::new();
static SLUG_STRIP_RE: OnceLock<regex::Regex> = OnceLock::new();

// Vendored .sublime-syntax packs for languages absent from syntect's
// default-fancy bundle. Embedded at compile-time via include_str! so the
// shipped binary carries them without runtime filesystem access.
// Sources: sharkdp/bat (Apache-2.0) for INI/Kotlin/Swift/TypeScript/TSX;
// asbjornenge/Docker.tmbundle (MIT) for Dockerfile; braver/SublimeSass (MIT)
// for SCSS; sublimehq/Packages (permissive) for TOML.
const EXTRA_SYNTAXES: &[(&str, &str)] = &[
    ("INI", include_str!("../syntaxes/INI.sublime-syntax")),
    ("Kotlin", include_str!("../syntaxes/Kotlin.sublime-syntax")),
    ("Swift", include_str!("../syntaxes/Swift.sublime-syntax")),
    (
        "TypeScript",
        include_str!("../syntaxes/TypeScript.sublime-syntax"),
    ),
    (
        "TSX",
        include_str!("../syntaxes/TypeScriptReact.sublime-syntax"),
    ),
    (
        "Dockerfile",
        include_str!("../syntaxes/Dockerfile.sublime-syntax"),
    ),
    ("SCSS", include_str!("../syntaxes/SCSS.sublime-syntax")),
    ("TOML", include_str!("../syntaxes/TOML.sublime-syntax")),
];

fn get_syntax_set() -> &'static SyntaxSet {
    SYNTAX_SET.get_or_init(|| {
        let mut builder = SyntaxSet::load_defaults_newlines().into_builder();
        for (name, src) in EXTRA_SYNTAXES {
            let def = SyntaxDefinition::load_from_str(src, true, Some(name))
                .unwrap_or_else(|e| panic!("bundled syntax {name} failed to parse: {e}"));
            builder.add(def);
        }
        builder.build()
    })
}

fn get_theme_set() -> &'static ThemeSet {
    THEME_SET.get_or_init(ThemeSet::load_defaults)
}

/// Cached ammonia sanitizer.
///
/// Adds `class` to the generic-attribute whitelist so that syntect's
/// `ClassedHTMLGenerator` output (many dot-split class names per token)
/// survives sanitization, along with our own trusted classes on
/// `<div class="callout …">`, `<span class="math …">`, `<pre class="mermaid">`.
/// Dangerous tags (script, iframe, object, etc.) are still excluded by
/// ammonia's default tag whitelist.
fn sanitizer() -> &'static ammonia::Builder<'static> {
    SANITIZER.get_or_init(|| {
        let mut b = ammonia::Builder::default();
        b.add_generic_attributes(&["class"]);
        // `id` is needed for in-document anchors (footnote refs/definitions,
        // raw-HTML ids). The frontend prefixes every preview id with "md-"
        // after insertion, so a document id can never clobber an app element.
        b.add_generic_attributes(&["id"]);
        // Task-list checkboxes emitted by pulldown-cmark's ENABLE_TASKLISTS
        // option: <input type="checkbox" disabled [checked]>. `input` is not
        // in ammonia's default tag set.
        b.add_tags(&["input"]);
        b.add_tag_attributes("input", &["type", "checked", "disabled"]);
        // Front-matter blocks render as a collapsed <details>.
        b.add_tags(&["details", "summary"]);
        b.add_tag_attributes("details", &["open"]);
        // Column alignment: pulldown-cmark writes it as `style="text-align: …"`,
        // the one style property allowed through.
        b.add_tag_attributes("th", &["style"]);
        b.add_tag_attributes("td", &["style"]);
        b.filter_style_properties(HashSet::from(["text-align"]));
        for tag in ["p", "div", "h1", "h2", "h3", "h4", "h5", "h6"] {
            b.add_tag_attributes(tag, &["align"]);
        }
        b.add_tags(&["picture", "source"]);
        b.add_tag_attributes("source", &["srcset", "media", "type", "sizes"]);
        // `data:` is for embedded images only, never a link target.
        b.add_url_schemes(&["data"]);
        b.attribute_filter(|element, attribute, value| {
            let is_url = matches!(attribute, "href" | "src");
            match data_url_media_type(value) {
                Some(media) if is_url && !(element == "img" && media.starts_with("image/")) => None,
                _ => Some(value.into()),
            }
        });
        b
    })
}

/// What follows `data:` in a data URL, lowercased; `None` for any other
/// value. Leading blanks and embedded tabs or newlines are ignored, as they
/// are when a browser parses a URL.
fn data_url_media_type(value: &str) -> Option<String> {
    let url: String = value
        .trim_start_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .take(64)
        .collect();
    url.to_ascii_lowercase()
        .strip_prefix("data:")
        .map(str::to_string)
}

/// Escape text for use in HTML content or a quoted attribute.
pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            _ => out.push(ch),
        }
    }
    out
}

fn highlight_code(text: &str, syntax_tokens: &[&str], lang_class: &str) -> Result<String, String> {
    let syntax_set = get_syntax_set();
    let syntax = syntax_tokens
        .iter()
        .find_map(|token| syntax_set.find_syntax_by_token(token))
        .ok_or_else(|| format!("{lang_class} syntax not found"))?;

    let mut generator =
        ClassedHTMLGenerator::new_with_class_style(syntax, syntax_set, ClassStyle::Spaced);
    for line in text.lines() {
        let _ = generator.parse_html_for_line_which_includes_newline(&format!("{line}\n"));
    }
    let highlighted = generator.finalize();
    Ok(format!(
        "<div class=\"highlight\"><pre><code class=\"language-{lang_class}\">{highlighted}</code></pre></div>"
    ))
}

const CALLOUT_KINDS: [&str; 5] = ["NOTE", "TIP", "IMPORTANT", "WARNING", "CAUTION"];

/// Read a `[!KIND]` marker off the events that follow a blockquote's start:
/// the kind, how many events the marker spans (the paragraph start included)
/// and the text after it on the same line.
fn callout_marker(events: &[Event]) -> Option<(&'static str, usize, String)> {
    if !matches!(events.first(), Some(Event::Start(Tag::Paragraph))) {
        return None;
    }
    let mut end = 1;
    let mut text = String::new();
    while let Some(Event::Text(part)) = events.get(end) {
        text.push_str(part);
        end += 1;
    }
    let (kind, rest) = text.strip_prefix("[!")?.split_once(']')?;
    let kind = CALLOUT_KINDS.into_iter().find(|k| *k == kind)?;
    let rest = rest.trim_start();
    if rest.is_empty() && matches!(events.get(end), Some(Event::SoftBreak | Event::HardBreak)) {
        end += 1;
    }
    Some((kind, end, rest.to_string()))
}

/// Turn blockquotes that open with `[!KIND]` into callout blocks. Works on
/// the events rather than the HTML, so quotes nested in a callout stay in it.
fn rewrite_callouts(events: Vec<Event>) -> Vec<Event> {
    let mut out = Vec::with_capacity(events.len());
    // Whether each open blockquote is a callout.
    let mut open: Vec<bool> = Vec::new();
    let mut i = 0;
    while i < events.len() {
        match &events[i] {
            Event::Start(Tag::BlockQuote(_)) => {
                let marker = callout_marker(&events[i + 1..]);
                open.push(marker.is_some());
                let Some((kind, len, rest)) = marker else {
                    out.push(events[i].clone());
                    i += 1;
                    continue;
                };
                out.push(Event::Html(CowStr::from(format!(
                    r#"<div class="callout callout-{}"><div class="callout-title">{kind}</div><div class="callout-body">"#,
                    kind.to_ascii_lowercase()
                ))));
                i += 1 + len;
                if rest.is_empty() && matches!(events.get(i), Some(Event::End(TagEnd::Paragraph))) {
                    // The marker was the whole paragraph.
                    i += 1;
                } else {
                    out.push(Event::Start(Tag::Paragraph));
                    if !rest.is_empty() {
                        out.push(Event::Text(CowStr::from(rest)));
                    }
                }
                continue;
            }
            Event::End(TagEnd::BlockQuote(_)) if open.pop() == Some(true) => {
                out.push(Event::Html(CowStr::from("</div></div>\n")));
            }
            event => out.push(event.clone()),
        }
        i += 1;
    }
    out
}

/// The language named by a fence's info string: its first word, up to a `,`
/// or `{` (`rust,ignore`, `js {1,3}`).
fn fence_language(info: &str) -> &str {
    info.trim_start()
        .split(|c: char| c.is_whitespace() || c == ',' || c == '{')
        .next()
        .unwrap_or_default()
}

/// Common fence names that no bundled grammar answers to, mapped to one that
/// does.
fn syntax_token(language: &str) -> String {
    let language = language.to_ascii_lowercase();
    match language.as_str() {
        "shell" | "console" | "shellsession" | "shell-session" => "bash",
        "csharp" => "cs",
        "golang" => "go",
        "jsx" => "tsx",
        "mjs" | "cjs" | "node" => "js",
        "mts" | "cts" => "ts",
        "jsonc" | "json5" => "json",
        "objc" | "objectivec" | "obj-c" => "m",
        "docker" => "dockerfile",
        _ => return language,
    }
    .to_string()
}

// The three regexes below read ammonia's serialized output, where every
// attribute is written `name="value"` and `<` in text is always escaped.

/// One tag: closing slash, name, attribute run.
fn tag_regex() -> &'static regex::Regex {
    TAG_RE.get_or_init(|| {
        regex::Regex::new(r#"<(/?)([a-zA-Z][a-zA-Z0-9]*)((?:[^>"]|"[^"]*")*)>"#)
            .expect("tag regex must compile")
    })
}

/// One attribute inside a tag's attribute run: name, value.
fn attr_regex() -> &'static regex::Regex {
    ATTR_RE.get_or_init(|| {
        regex::Regex::new(r#"\s([^\s="]+)="([^"]*)""#).expect("attr regex must compile")
    })
}

fn slug_strip_regex() -> &'static regex::Regex {
    SLUG_STRIP_RE
        .get_or_init(|| regex::Regex::new(r"[^\p{L}\p{N}_\- ]+").expect("slug regex must compile"))
}

/// GitHub-style heading slug: lowercase, punctuation stripped, spaces to
/// dashes. Unicode letters/digits are kept (GitHub keeps them too), so
/// non-ASCII headings get distinct, linkable slugs.
fn slugify(text: &str) -> String {
    // The whitespace set of JavaScript's `trim`, where this rule came from.
    let trimmed =
        text.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}');
    slug_strip_regex()
        .replace_all(&trimmed.to_lowercase(), "")
        .replace(' ', "-")
}

/// Undo the escapes the HTML serializer writes in text and attribute values.
pub fn unescape_html(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&nbsp;", "\u{a0}")
        .replace("&amp;", "&")
}

/// Percent-decode a URL fragment; `None` for a malformed escape or bytes
/// that are not UTF-8.
fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = input.get(i + 1..i + 3)?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn is_heading(tag_name: &str) -> bool {
    matches!(tag_name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

/// Give every heading in sanitized `html` its slug as id, with document-wide
/// duplicate counters (`intro`, `intro-1`, ...). The slug wins over a
/// raw-HTML id on a heading, matching GitHub's anchor behavior. An
/// `href="#name"` whose name is not an id in the document but whose slug is
/// gets rewritten to the slug.
///
/// Runs after the sanitizer: the slugs hold only letters, digits, `_` and
/// `-`, so they need no escaping and nothing downstream rewrites them.
fn assign_heading_ids(html: &str) -> String {
    let tag_re = tag_regex();
    let attr_re = attr_regex();

    // Heading text in start-tag order, and the ids of everything else.
    let mut heading_text: Vec<String> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut ids: HashSet<String> = HashSet::new();
    let mut last = 0;
    for caps in tag_re.captures_iter(html) {
        let whole = caps.get(0).expect("group 0 always matches");
        if !open.is_empty() {
            let text = unescape_html(&html[last..whole.start()]);
            for &i in &open {
                heading_text[i].push_str(&text);
            }
        }
        last = whole.end();
        let closing = !caps[1].is_empty();
        if is_heading(&caps[2]) {
            if closing {
                open.pop();
            } else {
                open.push(heading_text.len());
                heading_text.push(String::new());
            }
        } else if !closing {
            ids.extend(
                attr_re
                    .captures_iter(&caps[3])
                    .filter(|a| &a[1] == "id")
                    .map(|a| unescape_html(&a[2])),
            );
        }
    }

    let mut used: HashMap<String, usize> = HashMap::new();
    let slugs: Vec<String> = heading_text
        .iter()
        .map(|text| {
            let mut base = slugify(text);
            if base.is_empty() {
                base.push_str("section");
            }
            let n = used.entry(base.clone()).or_insert(0);
            let slug = if *n == 0 { base } else { format!("{base}-{n}") };
            *n += 1;
            slug
        })
        .collect();
    ids.extend(slugs.iter().cloned());

    let mut next_heading = 0;
    tag_re
        .replace_all(html, |caps: &regex::Captures| {
            let (name, attrs) = (&caps[2], &caps[3]);
            if !caps[1].is_empty() {
                return caps[0].to_string();
            }
            if is_heading(name) {
                let kept: String = attr_re
                    .captures_iter(attrs)
                    .filter(|a| &a[1] != "id")
                    .map(|a| a[0].to_string())
                    .collect();
                let slug = &slugs[next_heading];
                next_heading += 1;
                return format!(r#"<{name}{kept} id="{slug}">"#);
            }
            if name == "a" {
                let attrs = attr_re.replace_all(attrs, |a: &regex::Captures| {
                    if let Some(raw) = a[2].strip_prefix('#').filter(|_| &a[1] == "href") {
                        let raw = unescape_html(raw);
                        let target = percent_decode(&raw).unwrap_or(raw);
                        let slug = slugify(&target);
                        if !ids.contains(&target) && ids.contains(&slug) {
                            return format!(r##" href="#{slug}""##);
                        }
                    }
                    a[0].to_string()
                });
                return format!("<{name}{attrs}>");
            }
            caps[0].to_string()
        })
        .into_owned()
}

/// What a document is rendered as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Markdown,
    Json,
    Yaml,
    Txt,
}

impl Kind {
    /// Kind for a file extension (no dot, any case); `None` when the
    /// extension is not one this crate renders.
    pub fn from_extension(ext: &str) -> Option<Kind> {
        match ext.to_ascii_lowercase().as_str() {
            "md" | "markdown" | "mdown" | "mkd" | "mkdn" => Some(Kind::Markdown),
            "json" => Some(Kind::Json),
            "yaml" | "yml" => Some(Kind::Yaml),
            "txt" => Some(Kind::Txt),
            _ => None,
        }
    }
}

/// Render `source` to preview HTML. Theming is applied by CSS on the
/// frontend, so the output does not depend on the theme.
pub fn render(kind: Kind, source: &str) -> Result<String, String> {
    // A byte order mark is not content; left in, it hides whatever the first
    // line means (front matter, a heading, the opening brace).
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    match kind {
        Kind::Markdown => Ok(render_markdown(source)),
        Kind::Json => render_json(source),
        // Shown as written: a parse and reprint would lose comments and
        // reject multi-document files and templates.
        Kind::Yaml => highlight_code(source, &["yaml"], "yaml"),
        Kind::Txt => Ok(format!(
            r#"<div class="markdown-body"><pre class="plain-text">{}</pre></div>"#,
            escape_html(source)
        )),
    }
}

fn render_markdown(content: &str) -> String {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_FOOTNOTES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_MATH);
    options.insert(Options::ENABLE_YAML_STYLE_METADATA_BLOCKS);

    let parser = Parser::new_ext(content, options).into_offset_iter();

    let mut in_code_block = false;
    let mut code_block_lang = String::new();
    let mut code_block_content = String::new();
    // YAML front matter (`---` fences at the very start of the document) is
    // captured out of the event stream and re-emitted as a collapsed
    // <details> block instead of leaking into the body as a broken heading.
    let mut in_metadata = false;
    let mut front_matter = String::new();

    let mut events = Vec::new();

    for (event, range) in parser {
        match event {
            Event::Start(Tag::MetadataBlock(_)) => {
                in_metadata = true;
            }
            Event::End(TagEnd::MetadataBlock(_)) => {
                in_metadata = false;
            }
            Event::Text(text) if in_metadata => {
                front_matter.push_str(&text);
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                in_code_block = true;
                code_block_lang = match kind {
                    pulldown_cmark::CodeBlockKind::Fenced(info) => {
                        fence_language(&info).to_string()
                    }
                    _ => String::new(),
                };
                code_block_content.clear();
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                if code_block_lang.eq_ignore_ascii_case("mermaid") {
                    events.push(Event::Html(CowStr::from(format!(
                        r#"<pre class="mermaid">{}</pre>"#,
                        escape_html(&code_block_content)
                    ))));
                } else if !code_block_lang.is_empty() {
                    if let Ok(block) = highlight_code(
                        &code_block_content,
                        &[&syntax_token(&code_block_lang)],
                        &code_block_lang,
                    ) {
                        events.push(Event::Html(CowStr::from(block)));
                    } else {
                        events.push(Event::Start(Tag::CodeBlock(
                            pulldown_cmark::CodeBlockKind::Fenced(CowStr::from(
                                code_block_lang.clone(),
                            )),
                        )));
                        events.push(Event::Text(CowStr::from(code_block_content.clone())));
                        events.push(Event::End(TagEnd::CodeBlock));
                    }
                } else {
                    events.push(Event::Start(Tag::CodeBlock(
                        pulldown_cmark::CodeBlockKind::Fenced(CowStr::from(
                            code_block_lang.clone(),
                        )),
                    )));
                    events.push(Event::Text(CowStr::from(code_block_content.clone())));
                    events.push(Event::End(TagEnd::CodeBlock));
                }

                code_block_lang.clear();
                code_block_content.clear();
            }
            Event::Text(text) if in_code_block => {
                code_block_content.push_str(&text);
            }
            // `$5-$10` is two prices, not math: a closing `$` is never
            // followed by a digit (Pandoc's rule).
            Event::InlineMath(text)
                if content
                    .as_bytes()
                    .get(range.end)
                    .is_some_and(u8::is_ascii_digit) =>
            {
                events.push(Event::Text(CowStr::from(format!("${text}$"))));
            }
            Event::InlineMath(text) => {
                events.push(Event::Html(CowStr::from(format!(
                    r#"<span class="math math-inline">{}</span>"#,
                    escape_html(&text)
                ))));
            }
            Event::DisplayMath(text) => {
                events.push(Event::Html(CowStr::from(format!(
                    r#"<div class="math math-display">{}</div>"#,
                    escape_html(&text)
                ))));
            }
            Event::TaskListMarker(_) => {
                // The item just opened, with a paragraph between in a loose
                // list. The class lets the stylesheet drop its bullet.
                if let Some(item) = events
                    .iter_mut()
                    .rev()
                    .take(2)
                    .find(|e| matches!(e, Event::Start(Tag::Item)))
                {
                    *item = Event::Html(CowStr::from(r#"<li class="task-list-item">"#));
                }
                events.push(event);
            }
            _ => events.push(event),
        }
    }

    let mut html_output = String::new();
    if !front_matter.trim().is_empty() {
        html_output.push_str(&format!(
            r#"<details class="front-matter"><summary>Front matter</summary><pre>{}</pre></details>"#,
            escape_html(front_matter.trim_end())
        ));
    }
    html::push_html(&mut html_output, rewrite_callouts(events).into_iter());

    assign_heading_ids(&sanitizer().clean(&html_output).to_string())
}

pub fn get_syntax_theme_css(theme_name: &str) -> Option<String> {
    let theme_set = get_theme_set();
    let theme = match theme_name {
        "dark" | "drac" => theme_set
            .themes
            .get("Monokai")
            .or_else(|| theme_set.themes.get("base16-ocean.dark"))
            .or_else(|| theme_set.themes.get("Solarized (dark)")),
        _ => theme_set
            .themes
            .get("InspiredGitHub")
            .or_else(|| theme_set.themes.get("base16-ocean.light"))
            .or_else(|| theme_set.themes.get("Solarized (light)")),
    }
    .or_else(|| theme_set.themes.values().next())?;

    let css = css_for_theme_with_class_style(theme, ClassStyle::Spaced).ok()?;
    Some(css)
}

/// Deepest JSON nesting laid out; the limit serde_json applies to values.
const MAX_JSON_DEPTH: usize = 128;

/// A piece of laid-out JSON.
#[derive(Clone, Copy)]
enum JsonPiece {
    String,
    Number,
    /// true, false or null
    Word,
    /// One of `{` `}` `[` `]` `,` `:`
    Mark,
    Space,
}

/// Lay out JSON source for reading: one member per line, two-space indent.
/// Only the whitespace between tokens changes. Key order, repeated keys,
/// number text, string escapes and a final newline stay as written, so the
/// result can be saved over the source.
pub fn format_json(source: &str) -> Result<String, String> {
    let mut out = String::with_capacity(source.len() + source.len() / 2);
    lay_out_json(source, |_, text| out.push_str(text))?;
    if source.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

/// JSON as the preview shows it. The general highlighter wraps every token,
/// quote mark and nesting level; on a large file that made most of the page
/// and seconds of waiting. This writes only the spans that change a colour:
/// quotes, colons and square brackets take the colour of the block itself
/// (`.json-document` in styles.css).
fn render_json(source: &str) -> Result<String, String> {
    let mut page = JsonPage {
        html: String::with_capacity(source.len() * 6),
        in_text: false,
        depth: 0,
        object_depth: None,
        value: JsonValue::None,
    };
    page.html.push_str(
        r#"<div class="highlight"><pre class="json-document"><code class="language-json">"#,
    );
    lay_out_json(source, |piece, text| page.push(piece, text))?;
    page.end_text();
    page.html.push_str("\n</code></pre></div>");
    Ok(page.html)
}

/// The value of an outermost object's member.
#[derive(PartialEq)]
enum JsonValue {
    None,
    /// The colon is written, the value is not.
    Next,
    /// Inside the span around the value.
    Open,
}

struct JsonPage {
    html: String,
    /// Inside a run of braces and commas, which have the text colour.
    in_text: bool,
    /// Brackets open now.
    depth: usize,
    /// The light theme tells the keys of an outermost object from everything
    /// deeper by the spans around the object and around each of its values.
    /// This is the depth of its members while inside one.
    object_depth: Option<usize>,
    value: JsonValue,
}

impl JsonPage {
    fn push(&mut self, piece: JsonPiece, text: &str) {
        if self.value == JsonValue::Next
            && (matches!(piece, JsonPiece::String) || matches!(text, "{" | "["))
        {
            self.end_text();
            self.html
                .push_str(r#"<span class="meta structure dictionary value json">"#);
            self.value = JsonValue::Open;
        }
        match piece {
            JsonPiece::Space => self.html.push_str(text),
            JsonPiece::Mark => self.push_mark(text),
            JsonPiece::Number => self.push_span("constant numeric json", text),
            JsonPiece::Word => self.push_span("constant language json", text),
            JsonPiece::String => {
                self.end_text();
                self.html.push_str("&quot;");
                if text.len() > 2 {
                    self.html
                        .push_str(r#"<span class="string quoted double json">"#);
                    push_json_string(&mut self.html, &text[1..text.len() - 1]);
                    self.html.push_str("</span>");
                }
                self.html.push_str("&quot;");
            }
        }
    }

    fn push_mark(&mut self, mark: &str) {
        let of_object = self.object_depth == Some(self.depth);
        match mark {
            "{" if self.object_depth.is_none() => {
                self.end_text();
                self.html
                    .push_str(r#"<span class="meta structure dictionary json">"#);
                self.object_depth = Some(self.depth + 1);
            }
            ":" if of_object => self.value = JsonValue::Next,
            "," | "}" if of_object => {
                if self.value == JsonValue::Open {
                    self.end_text();
                    self.html.push_str("</span>");
                }
                self.value = JsonValue::None;
            }
            _ => {}
        }
        if matches!(mark, "{" | "}" | ",") {
            if !self.in_text {
                self.html.push_str(r#"<span class="json-text">"#);
                self.in_text = true;
            }
        } else {
            self.end_text();
        }
        self.html.push_str(mark);
        match mark {
            "{" | "[" => self.depth += 1,
            "}" | "]" => self.depth -= 1,
            _ => {}
        }
        if mark == "}" && of_object {
            self.end_text();
            self.html.push_str("</span>");
            self.object_depth = None;
        }
    }

    fn push_span(&mut self, class: &str, text: &str) {
        self.end_text();
        self.html
            .push_str(&format!(r#"<span class="{class}">{text}</span>"#));
    }

    fn end_text(&mut self) {
        if self.in_text {
            self.html.push_str("</span>");
            self.in_text = false;
        }
    }
}

/// The inside of a string token as HTML, its backslash escapes marked for the
/// theme.
fn push_json_string(out: &mut String, text: &str) {
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        out.push_str(&escape_html(&rest[..at]));
        // Valid JSON: \uXXXX, or one ASCII character after the backslash.
        let len = if rest.as_bytes()[at + 1] == b'u' {
            6
        } else {
            2
        };
        out.push_str(r#"<span class="constant character escape json">"#);
        out.push_str(&escape_html(&rest[at..at + len]));
        out.push_str("</span>");
        rest = &rest[at + len..];
    }
    out.push_str(&escape_html(rest));
}

/// Pass laid-out JSON to `emit`, piece by piece.
fn lay_out_json(source: &str, mut emit: impl FnMut(JsonPiece, &str)) -> Result<(), String> {
    use JsonPiece::{Mark, Number, Space, String, Word};

    serde_json::from_str::<serde::de::IgnoredAny>(source)
        .map_err(|e| format!("Invalid JSON: {e}"))?;

    fn new_line(emit: &mut impl FnMut(JsonPiece, &str), depth: usize) {
        emit(Space, "\n");
        for _ in 0..depth {
            emit(Space, "  ");
        }
    }

    // The source is valid JSON from here on, so every string is closed and
    // every bracket matched.
    let bytes = source.as_bytes();
    let mut depth = 0;
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        i += 1;
        match bytes[start] {
            b' ' | b'\t' | b'\n' | b'\r' => {}
            b'"' => {
                while bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                emit(String, &source[start..i]);
            }
            b'{' | b'[' => {
                emit(Mark, &source[start..i]);
                while bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if matches!(bytes[i], b'}' | b']') {
                    emit(Mark, &source[i..i + 1]);
                    i += 1;
                } else {
                    depth += 1;
                    if depth > MAX_JSON_DEPTH {
                        return Err("Invalid JSON: nested too deeply".to_string());
                    }
                    new_line(&mut emit, depth);
                }
            }
            b'}' | b']' => {
                depth -= 1;
                new_line(&mut emit, depth);
                emit(Mark, &source[start..i]);
            }
            b',' => {
                emit(Mark, ",");
                new_line(&mut emit, depth);
            }
            b':' => {
                emit(Mark, ":");
                emit(Space, " ");
            }
            first => {
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && !matches!(bytes[i], b',' | b'}' | b']')
                {
                    i += 1;
                }
                let piece = if first.is_ascii_alphabetic() {
                    Word
                } else {
                    Number
                };
                emit(piece, &source[start..i]);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn markdown(source: &str) -> String {
        render(Kind::Markdown, source).unwrap()
    }

    #[test]
    fn json_preview_is_the_formatted_text_marked_up() {
        let source = r#"{"a\"\\\u00e9":"<b>&\n","n":-1.5e10,"t":true,"z":[null,{},[]],"é":""}"#;
        let html = render(Kind::Json, source).unwrap();
        let text = regex::Regex::new("<[^>]*>").unwrap().replace_all(&html, "");
        assert_eq!(
            unescape_html(&text),
            format_json(source).unwrap() + "\n",
            "{html}"
        );
        for piece in [
            r#"&quot;<span class="string quoted double json">a<span class="constant character escape json">\&quot;</span>"#,
            r#"<span class="constant character escape json">\u00e9</span></span>&quot;: "#,
            r#"&lt;b&gt;&amp;"#,
            r#"<span class="constant numeric json">-1.5e10</span>"#,
            r#"<span class="constant language json">true</span>"#,
        ] {
            assert!(html.contains(piece), "{piece} missing from {html}");
        }
        assert_eq!(
            html.matches("<span").count(),
            html.matches("</span>").count()
        );
        // One final line break, whether or not the source ends in one.
        assert_eq!(html, render(Kind::Json, &format!("{source}\n")).unwrap());
    }

    #[test]
    fn kind_from_extension() {
        assert_eq!(Kind::from_extension("md"), Some(Kind::Markdown));
        for ext in ["markdown", "mdown", "mkd", "mkdn"] {
            assert_eq!(Kind::from_extension(ext), Some(Kind::Markdown));
        }
        assert_eq!(Kind::from_extension("JSON"), Some(Kind::Json));
        assert_eq!(Kind::from_extension("yaml"), Some(Kind::Yaml));
        assert_eq!(Kind::from_extension("yml"), Some(Kind::Yaml));
        assert_eq!(Kind::from_extension("txt"), Some(Kind::Txt));
        assert_eq!(Kind::from_extension("pdf"), None);
        assert_eq!(Kind::from_extension(""), None);
    }

    #[test]
    fn txt_is_escaped_inside_plain_text_pre() {
        let out = render(Kind::Txt, "<b>a & 'b'</b>\n# not a heading\n").unwrap();
        assert_eq!(
            out,
            "<div class=\"markdown-body\"><pre class=\"plain-text\">\
             &lt;b&gt;a &amp; &#039;b&#039;&lt;/b&gt;\n# not a heading\n</pre></div>"
        );
    }

    #[test]
    fn json_is_pretty_printed_and_highlighted() {
        let out = render(Kind::Json, r#"{"a":1}"#).unwrap();
        assert!(out.contains(r#"class="language-json""#), "got: {out}");
        assert!(render(Kind::Json, "{")
            .unwrap_err()
            .starts_with("Invalid JSON"));
    }

    #[test]
    fn yaml_is_highlighted() {
        let out = render(Kind::Yaml, "a: 1\n").unwrap();
        assert!(out.contains(r#"class="language-yaml""#), "got: {out}");
    }

    /// The text a highlighted block shows, tags and escapes undone.
    fn shown_text(html: &str) -> String {
        unescape_html(&tag_regex().replace_all(html, ""))
    }

    #[test]
    fn yaml_is_shown_as_written() {
        for source in [
            "# note\nb: 0x1F # hex\na: 1.10\n",
            "a: 1\n---\na: 2\n",
            "name: {{ .Values.name }}\n{{- if .Values.on }}\non: yes\n{{- end }}\n",
        ] {
            assert_eq!(shown_text(&render(Kind::Yaml, source).unwrap()), source);
        }
    }

    #[test]
    fn json_layout_changes_only_whitespace() {
        let source = r#"{"z":1,"a":[1.10,12345678901234567890,1E400,-0],"a":{},"s":"a\"}, [\\","u":"\u00e9","e":[ ],"t":true,"n":null}"#;
        let pretty = r#"{
  "z": 1,
  "a": [
    1.10,
    12345678901234567890,
    1E400,
    -0
  ],
  "a": {},
  "s": "a\"}, [\\",
  "u": "\u00e9",
  "e": [],
  "t": true,
  "n": null
}"#;
        assert_eq!(format_json(source).unwrap(), pretty);
        // Formatting its own output changes nothing, and a final newline is
        // kept only where there was one.
        assert_eq!(format_json(pretty).unwrap(), pretty);
        assert_eq!(format_json("[1]\r\n").unwrap(), "[\n  1\n]\n");
        assert_eq!(format_json(" 7 ").unwrap(), "7");
    }

    #[test]
    fn json_errors_do_not_reach_the_layout() {
        for source in ["", "{", "[1,]", "{\"a\" 1}", "[1] 2", "\"open", "[\"a\\\"]"] {
            assert!(
                format_json(source).unwrap_err().starts_with("Invalid JSON"),
                "{source}"
            );
        }
        let deep = |n: usize| format!("{}1{}", "[".repeat(n), "]".repeat(n));
        assert!(format_json(&deep(MAX_JSON_DEPTH)).is_ok());
        assert!(format_json(&deep(200_000)).is_err());
        // RUSTSEC-2026-0650: this key used to reach serde_json's RawValue.
        let raw = r#"{"$serde_json::private::RawValue":"{\"a\":1}"}"#;
        assert!(shown_text(&render(Kind::Json, raw).unwrap()).contains("private::RawValue"));
    }

    #[test]
    fn byte_order_mark_is_ignored() {
        let out = markdown("\u{feff}---\ntitle: x\n---\n\n# Hello\n");
        assert!(out.contains("front-matter"), "got: {out}");
        assert!(markdown("\u{feff}# Hello\n").contains(r#"<h1 id="hello">"#));
        assert!(render(Kind::Json, "\u{feff}{\"a\":1}").is_ok());
    }

    #[test]
    fn table_alignment_survives_sanitization() {
        let out = markdown("| a | b |\n|:-:|--:|\n| 1 | 2 |\n");
        assert!(out.contains("text-align:center"), "got: {out}");
        assert!(out.contains("text-align:right"), "got: {out}");
        let out =
            markdown("<table><tr><td style=\"position:fixed;color:red\">x</td></tr></table>\n");
        assert!(!out.contains("fixed") && !out.contains("red"), "got: {out}");
    }

    #[test]
    fn readme_html_survives_sanitization() {
        let out = markdown("<h1 align=\"center\">T</h1>\n\n<p align=\"right\">x</p>\n");
        assert!(out.contains(r#"<h1 align="center" id="t">"#), "got: {out}");
        assert!(out.contains(r#"<p align="right">"#), "got: {out}");

        let out = markdown("<details open><summary>s</summary>\n\nbody\n\n</details>\n");
        assert!(out.contains("<details open"), "got: {out}");

        let out = markdown(
            "<picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"dark.png\">\
             <img src=\"light.png\"></picture>\n",
        );
        assert!(out.contains("<picture>"), "got: {out}");
        assert!(out.contains(r#"srcset="dark.png""#), "got: {out}");
    }

    #[test]
    fn data_urls_are_for_images_only() {
        let out = markdown("![x](data:image/png;base64,QUJD)\n");
        assert!(
            out.contains(r#"src="data:image/png;base64,QUJD""#),
            "got: {out}"
        );
        for source in [
            "[x](data:text/html,hi)",
            "<a href=\"da&#9;ta:text/html,hi\">x</a>",
            "<a href=\" DATA:image/svg+xml,hi\">x</a>",
            "<img src=\"data:text/html,hi\">",
            "[x](javascript:alert)",
        ] {
            let out = markdown(source);
            assert!(
                !out.contains("href=") && !out.contains("src="),
                "{source}: {out}"
            );
        }
    }

    #[test]
    fn fence_names_find_a_grammar() {
        for name in [
            "shell",
            "console",
            "zsh",
            "csharp",
            "C#",
            "golang",
            "jsx",
            "jsonc",
            "objc",
            "docker",
            "mjs",
            "Python",
            "c++",
            "rust,ignore",
            "js {1,3}",
            "js{1,3}",
            "py title=\"x.py\"",
        ] {
            let out = markdown(&format!("```{name}\nx = 1\n```\n"));
            assert!(out.contains(r#"<div class="highlight">"#), "{name}: {out}");
        }
        assert!(markdown("```rust,ignore\nfn a() {}\n```\n").contains("language-rust\""));
        assert!(markdown("```Mermaid\ngraph TD\n```\n").contains(r#"<pre class="mermaid">"#));
        // No grammar: still a plain code block.
        assert!(markdown("```nosuchlang\nx\n```\n").contains("<pre><code"));
    }

    #[test]
    fn prices_are_not_math() {
        let out = markdown("It costs $5-$10, or $20/$30, with $x^2$ in between.\n");
        assert!(out.contains("$5-$10, or $20/$30, with"), "got: {out}");
        assert_eq!(out.matches("math-inline").count(), 1, "got: {out}");
    }

    #[test]
    fn callout_keeps_nested_quote_and_title_line() {
        let out = markdown("> [!TIP]\n> one\n>\n> > inner\n>\n> two\n\nafter\n");
        assert_eq!(out.matches("<blockquote>").count(), 1, "got: {out}");
        let callout_end = out.rfind("</div></div>").unwrap();
        assert!(out.find("two").unwrap() < callout_end, "got: {out}");
        assert!(out.find("after").unwrap() > callout_end, "got: {out}");

        let out = markdown("> [!NOTE] same line *here*\n");
        assert!(out.contains("<p>same line <em>here</em></p>"), "got: {out}");
        let out = markdown("> [!NOTE]\n>\n> - a\n");
        assert!(!out.contains("<p></p>"), "got: {out}");
        assert!(markdown("> [!OTHER]\n> x\n").contains("<blockquote>"));
    }

    #[test]
    fn task_items_are_marked() {
        let out = markdown("- [x] done\n- plain\n\n1. [ ] loose\n\n2. [ ] items\n");
        assert_eq!(
            out.matches(r#"<li class="task-list-item">"#).count(),
            3,
            "got: {out}"
        );
        assert!(out.contains("<li>plain</li>"), "got: {out}");
    }

    #[test]
    fn inline_math_emits_math_inline_span() {
        let out = markdown("A $\\alpha + \\beta$ B");
        assert!(
            out.contains(r#"<span class="math math-inline">"#),
            "got: {out}"
        );
        assert!(out.contains(r"\alpha + \beta"), "got: {out}");
    }

    #[test]
    fn display_math_emits_math_display_div() {
        let out = markdown("$$\\int_0^1 x\\,dx$$");
        assert!(
            out.contains(r#"<div class="math math-display">"#),
            "got: {out}"
        );
        assert!(out.contains(r"\int_0^1 x\,dx"), "got: {out}");
    }

    #[test]
    fn mermaid_fence_emits_pre_class() {
        let out = markdown("```mermaid\ngraph TD;A-->B\n```\n");
        assert!(out.contains(r#"<pre class="mermaid">"#), "got: {out}");
        assert!(out.contains("graph TD;A--&gt;B"), "got: {out}");
    }

    #[test]
    fn callout_note_rewrites_blockquote() {
        let out = markdown("> [!NOTE]\n> Hello\n");
        assert!(
            out.contains(r#"<div class="callout callout-note">"#),
            "got: {out}"
        );
        assert!(
            out.contains(r#"<div class="callout-title">NOTE</div>"#),
            "got: {out}"
        );
        assert!(out.contains("Hello"), "got: {out}");
    }

    #[test]
    fn callout_all_kinds_render() {
        for kind in ["NOTE", "TIP", "IMPORTANT", "WARNING", "CAUTION"] {
            let input = format!("> [!{kind}]\n> body\n");
            let out = markdown(&input);
            let expected = format!(
                r#"<div class="callout callout-{}">"#,
                kind.to_ascii_lowercase()
            );
            assert!(out.contains(&expected), "kind={kind} got: {out}");
        }
    }

    #[test]
    fn front_matter_renders_as_details_block() {
        let out = markdown("---\ntitle: Test Doc\ntags: [a, b]\n---\n\n# Hello\n");
        assert!(
            out.contains(r#"<details class="front-matter">"#),
            "got: {out}"
        );
        assert!(out.contains("title: Test Doc"), "got: {out}");
        // The body still renders normally after the metadata block.
        assert!(out.contains("<h1"), "got: {out}");
        assert!(out.contains("Hello"), "got: {out}");
    }

    #[test]
    fn no_front_matter_no_details_block() {
        let out = markdown("# Hi\n\nBody text.\n");
        assert!(!out.contains("front-matter"), "got: {out}");
    }

    #[test]
    fn mid_document_thematic_break_is_not_front_matter() {
        let out = markdown("para\n\n---\n\nafter\n");
        assert!(out.contains("<hr"), "got: {out}");
        assert!(!out.contains("front-matter"), "got: {out}");
    }

    #[test]
    fn unclosed_leading_dashes_stay_a_thematic_break() {
        // A doc that opens with `---` but never closes it must not have its
        // body swallowed as metadata (verified against pulldown-cmark 0.12).
        let out = markdown("---\n\nHello world\n");
        assert!(out.contains("<hr"), "got: {out}");
        assert!(out.contains("Hello world"), "got: {out}");
        assert!(!out.contains("front-matter"), "got: {out}");
    }

    #[test]
    fn relative_image_src_survives_sanitization() {
        // The preview's data-URI hydration and the export embedder both read
        // the relative src back out of the sanitized HTML; if ammonia's URL
        // policy ever strips relative URLs, local images silently die.
        let out = markdown("![diagram](assets/my%20chart.png)\n");
        assert!(
            out.contains(r#"src="assets/my%20chart.png""#),
            "relative img src stripped: {out}"
        );
        assert!(out.contains(r#"alt="diagram""#), "alt stripped: {out}");
    }

    #[test]
    fn relative_link_href_survives_sanitization() {
        // Same contract for relative file links (resolve_doc_link flow).
        let out = markdown("[guide](docs/guide.md)\n");
        assert!(
            out.contains(r#"href="docs/guide.md""#),
            "relative href stripped: {out}"
        );
    }

    #[test]
    fn footnote_ids_survive_sanitization() {
        let out = markdown("ref[^1]\n\n[^1]: note\n");
        // Both the reference link (href="#...") and the definition's id must
        // survive, or in-document footnote navigation has nothing to target.
        assert!(out.contains("href=\"#"), "footnote href stripped: {out}");
        assert!(out.contains("id=\""), "footnote id stripped: {out}");
    }

    #[test]
    fn unicode_heading_gets_unicode_slug() {
        let out = markdown("# Über uns: Straße 1.2\n\n[up](<#Über uns: Straße 1.2>)\n");
        assert!(
            out.contains(r#"<h1 id="über-uns-straße-12">"#),
            "got: {out}"
        );
        assert!(
            out.contains(r##"href="#über-uns-straße-12""##),
            "got: {out}"
        );
    }

    #[test]
    fn duplicate_headings_count_document_wide() {
        let out = markdown("# Intro\n\n## Intro\n\n> ### intro\n\n# Intro 1\n");
        assert!(out.contains(r#"<h1 id="intro">"#), "got: {out}");
        assert!(out.contains(r#"<h2 id="intro-1">"#), "got: {out}");
        assert!(out.contains(r#"<h3 id="intro-2">"#), "got: {out}");
        // No collision check against an earlier counter id: same as before.
        assert!(out.contains(r#"<h1 id="intro-1">"#), "got: {out}");
    }

    #[test]
    fn punctuation_only_heading_is_section() {
        let out = markdown("# !!!\n\n## ???\n");
        assert!(out.contains(r#"<h1 id="section">"#), "got: {out}");
        assert!(out.contains(r#"<h2 id="section-1">"#), "got: {out}");
    }

    #[test]
    fn heading_slug_wins_over_raw_html_id() {
        let out = markdown("<h2 id=\"custom\" class=\"x\">Raw <em>Title</em> &amp; more</h2>\n");
        assert!(
            out.contains(r#"<h2 class="x" id="raw-title--more">"#),
            "got: {out}"
        );
        assert!(!out.contains("custom"), "got: {out}");
    }

    #[test]
    fn fragment_links_are_rewritten_to_heading_slugs() {
        let out = markdown(
            "# Hello, World!\n\n# Exact\n\n<span id=\"Exact\">x</span>\n\n\
             [a](#Hello,%20World!) [b](#hello-world) [c](#Nope) [d](#Exact) \
             [e](#Hello%ZZ) [f](other.md#Hello)\n",
        );
        assert!(out.contains(r#"<h1 id="hello-world">"#), "got: {out}");
        assert!(out.contains(r##"href="#hello-world" rel="##), "got: {out}");
        assert!(!out.contains("#Hello,"), "a not rewritten: {out}");
        // No heading or id to point at: left alone.
        assert!(out.contains(r##"href="#Nope""##), "got: {out}");
        // An exact id match beats the heading whose slug also matches.
        assert!(out.contains(r##"href="#Exact""##), "got: {out}");
        // A malformed escape is taken literally; other documents are not ours.
        assert!(out.contains(r##"href="#Hello%ZZ""##), "got: {out}");
        assert!(out.contains(r#"href="other.md#Hello""#), "got: {out}");
    }

    #[test]
    fn syntect_classes_survive_sanitization() {
        let out = markdown("```rust\nfn main() { println!(\"hi\"); }\n```\n");
        // syntect emits spans with `class="source rust …"` (ClassStyle::Spaced).
        // The old ammonia::clean stripped them; the Builder keeps class now.
        assert!(
            out.contains(r#"<span class="source rust"#),
            "syntect classes stripped; got: {out}"
        );
        assert!(
            out.contains(r#"class="language-rust""#),
            "language-rust class stripped; got: {out}"
        );
    }

    #[test]
    fn preserves_core_features() {
        let out = markdown("| a | b |\n|---|---|\n| 1 | 2 |\n");
        assert!(out.contains("<table>"), "table missing: {out}");

        let out = markdown("- [x] done\n- [ ] todo\n");
        assert!(
            out.contains(r#"type="checkbox""#),
            "task list missing: {out}"
        );

        let out = markdown("~~gone~~\n");
        assert!(out.contains("<del>"), "strikethrough missing: {out}");

        let out = markdown("ref[^1]\n\n[^1]: note\n");
        assert!(out.contains("footnote"), "footnote missing: {out}");
    }

    /// Verifies that the syntaxes we expect to be present in syntect's
    /// `default-fancy` feature are, in fact, present. These are the ones
    /// confirmed by an audit run against syntect 5.2 on 2026-04-23.
    #[test]
    fn syntax_set_covers_core_languages() {
        let set = SyntaxSet::load_defaults_newlines();
        let required = [
            "rust", "js", "python", "go", "c", "cpp", "java", "ruby", "bash", "sh", "html", "css",
            "json", "yaml", "md", "sql", "diff",
        ];
        let mut missing = Vec::new();
        for token in required {
            if set.find_syntax_by_token(token).is_none() {
                missing.push(token);
            }
        }
        assert!(
            missing.is_empty(),
            "core language missing from default-fancy: {missing:?}"
        );
    }

    /// Asserts that every token covered by the vendored `syntaxes/` pack is
    /// resolvable via `get_syntax_set()` — i.e. the previously-reported gaps
    /// (ts, tsx, swift, scss, kotlin, toml, dockerfile, ini) are all bundled.
    #[test]
    fn bundled_syntax_set_covers_previously_reported_gaps() {
        let set = get_syntax_set();
        let required = [
            "ts",
            "tsx",
            "swift",
            "scss",
            "kotlin",
            "toml",
            "dockerfile",
            "ini",
        ];
        let missing: Vec<&str> = required
            .into_iter()
            .filter(|tok| set.find_syntax_by_token(tok).is_none())
            .collect();
        assert!(
            missing.is_empty(),
            "vendored syntaxes fail to cover: {missing:?}"
        );
    }
}
