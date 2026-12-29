//! Server-Sent Events helpers for streaming HTML fragments to HTMX clients.

fn write_event(f: &mut core::fmt::Formatter<'_>, name: &str, html: &str) -> core::fmt::Result {
    f.write_str("event: ")?;
    for part in name.split(['\r', '\n']) {
        f.write_str(part)?;
    }
    f.write_str("\n")?;
    if html.is_empty() {
        return f.write_str("data: \n\n");
    }
    let mut lines = html.split_inclusive(['\r', '\n']).peekable();
    while let Some(line) = lines.next() {
        lines.next_if(|&next| line.ends_with('\r') && next == "\n");
        writeln!(f, "data: {}", line.trim_end_matches(['\r', '\n']))?;
    }
    f.write_str("\n")
}

/// Formats a named Server-Sent Events frame, splitting multi-line markup across `data:` lines.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
///
/// let frame = sofi::sse::event("badge", &html! { span { "3" } });
/// assert_eq!(frame, "event: badge\ndata: <span>3</span>\n\n");
/// ```
#[must_use]
pub fn event(name: &str, markup: &crate::Markup) -> String {
    let html = crate::components::render::markup_text(markup);
    core::fmt::from_fn(|f| write_event(f, name, &html)).to_string()
}

#[cfg(test)]
mod tests {
    use crate::{components::render::trusted, sse::event};

    #[test]
    fn keeps_carriage_returns_from_injecting_sse_fields() {
        let body = trusted("one\r\rid: two\r\nthree\nfour\r".to_owned());
        assert_eq!(
            event("update", &body),
            "event: update\ndata: one\ndata: \ndata: id: two\ndata: three\ndata: four\n\n"
        );
    }

    #[test]
    fn formats_single_and_multiline_sse_frames() {
        assert_eq!(event("ping", &trusted(String::new())), "event: ping\ndata: \n\n");
        assert_eq!(
            event("update", &trusted("<p>one</p>\n<p>two</p>\n".to_owned())),
            "event: update\ndata: <p>one</p>\ndata: <p>two</p>\n\n"
        );
        assert_eq!(
            event("bad\r\nname", &trusted("<div></div>".to_owned())),
            "event: badname\ndata: <div></div>\n\n"
        );
    }
}
