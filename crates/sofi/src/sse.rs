//! Server-Sent Events helpers for streaming HTML fragments to HTMX clients.

fn write_event(f: &mut core::fmt::Formatter<'_>, name: &str, html: &str) -> core::fmt::Result {
    f.write_str("event: ")?;
    for part in name.split(['\r', '\n']) {
        f.write_str(part)?;
    }
    f.write_str("\n")?;
    let mut lines = html.lines().peekable();
    if lines.peek().is_none() {
        return f.write_str("data: \n\n");
    }
    for line in lines {
        writeln!(f, "data: {line}")?;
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
pub fn event(name: &str, markup: &::maud::Markup) -> String {
    core::fmt::from_fn(|f| write_event(f, name, &markup.0)).to_string()
}

#[cfg(test)]
mod tests {
    use maud::PreEscaped;

    use crate::sse::event;

    #[test]
    fn formats_single_and_multiline_sse_frames() {
        assert_eq!(event("ping", &PreEscaped(String::new())), "event: ping\ndata: \n\n");
        assert_eq!(
            event("update", &PreEscaped("<p>one</p>\n<p>two</p>\n".to_owned())),
            "event: update\ndata: <p>one</p>\ndata: <p>two</p>\n\n"
        );
        assert_eq!(
            event("bad\r\nname", &PreEscaped("<div></div>".to_owned())),
            "event: badname\ndata: <div></div>\n\n"
        );
    }
}
