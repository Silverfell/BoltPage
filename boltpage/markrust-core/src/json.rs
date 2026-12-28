//! JSON laid out for reading, as text and as preview HTML.

use crate::escape_html;

/// Deepest JSON nesting laid out; the limit serde_json applies to values.
pub(crate) const MAX_JSON_DEPTH: usize = 128;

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
/// quote mark and nesting level, which makes large files slow to show. This
/// writes only the spans that change a colour:
/// quotes, colons and square brackets take the colour of the block itself
/// (`.json-document` in styles.css).
pub(crate) fn render_json(source: &str) -> Result<String, String> {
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
