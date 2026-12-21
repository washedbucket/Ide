//! Markdown rendered to HTML for the preview, and JSON checking and formatting.

use pulldown_cmark::{Event, Options, Parser, html};

pub fn render_html(source: &str) -> String {
    let events = Parser::new_ext(source, Options::all()).map(|e| match e {
        Event::Html(raw) | Event::InlineHtml(raw) => Event::Text(raw),
        other => other,
    });
    let mut out = String::with_capacity(source.len() * 2);
    html::push_html(&mut out, events);
    out
}

pub fn json_check(text: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(text).map_err(|e| format!("Invalid JSON at line {}, column {}: {e}", e.line(), e.column()))
}

pub fn json_pretty(text: &str) -> Result<String, String> {
    json_check(text).and_then(|v| serde_json::to_string_pretty(&v).map_err(|e| e.to_string()))
}

pub fn json_minify(text: &str) -> Result<String, String> {
    json_check(text).map(|v| v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_escapes_raw_html() {
        let h = render_html("# Title\n\n<script>alert(1)</script> **b**");
        assert!(h.contains("<h1>Title</h1>"));
        assert!(h.contains("&lt;script&gt;"));
        assert!(!h.contains("<script>"));
    }

    #[test]
    fn json_tools() {
        assert_eq!(json_minify("{ \"a\" : [1, 2] }").unwrap(), "{\"a\":[1,2]}");
        assert!(json_pretty("{\"a\":1}").unwrap().contains("\n"));
        assert!(json_check("{\"a\":}").unwrap_err().contains("line 1"));
    }
}
