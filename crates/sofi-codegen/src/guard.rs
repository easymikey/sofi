//! Static head guard for bundled custom elements.
use core::fmt;

use sofi_types::element::TagName;

fn write_selector(f: &mut dyn fmt::Write, name: &str) -> fmt::Result {
    let mut parts = name.split('.');
    f.write_str(parts.next().unwrap_or_default())?;
    for part in parts {
        write!(f, "\\.{part}")?;
    }
    Ok(())
}

fn write_rules(f: &mut dyn fmt::Write, tags: &[&TagName]) -> fmt::Result {
    for tag in tags {
        f.write_str("html:not([data-sofi-ready]) ")?;
        write_selector(f, tag.as_str())?;
        f.write_str(":is(:not(:defined),[defer-hydration]){visibility:hidden}")?;
    }
    Ok(())
}

fn ready_script(f: &mut dyn fmt::Write, tags: &[&TagName]) -> fmt::Result {
    f.write_str(r#"(()=>{const r=document.documentElement,d=()=>r.setAttribute("data-sofi-ready",""),t=setTimeout(d,120);if(!window.customElements){d();return}Promise.all(["#)?;
    write_names(f, tags)?;
    f.write_str("].map(n=>customElements.whenDefined(n))).then(()=>{clearTimeout(t);d()})})()")
}

fn write_names(f: &mut dyn fmt::Write, tags: &[&TagName]) -> fmt::Result {
    let Some((first, rest)) = tags.split_first() else { return Ok(()) };
    write!(f, "\"{first}\"")?;
    for name in rest {
        write!(f, ",\"{name}\"")?;
    }
    Ok(())
}

fn escaped_char(ch: Option<char>) -> &'static str {
    match ch {
        Some('&') => "&amp;",
        Some('"') => "&quot;",
        Some('<') => "&lt;",
        Some('>') => "&gt;",
        Some('\'') => "&#39;",
        Some(_) | None => "",
    }
}

pub(crate) fn write_escaped_attr(f: &mut dyn fmt::Write, mut value: &str) -> fmt::Result {
    while let Some((head, tail)) =
        value.find(['&', '"', '<', '>', '\'']).and_then(|pos| value.split_at_checked(pos))
    {
        f.write_str(head)?;
        let mut chars = tail.chars();
        f.write_str(escaped_char(chars.next()))?;
        value = chars.as_str();
    }
    f.write_str(value)
}

pub(crate) fn render(write: &mut dyn FnMut(&mut dyn fmt::Write) -> fmt::Result) -> String {
    let mut out = String::new();
    if write(&mut out).is_err() {
        return String::new();
    }
    out
}

#[cfg(any(feature = "assets", test))]
pub(crate) fn escape_attr(value: &str) -> String {
    render(&mut |f| write_escaped_attr(f, value))
}

/// Renders the page head for a prebuilt bundle, including its preload hint.
///
/// The URL is escaped for use in attributes. For nonempty `tags`, the
/// hydration guard hides unregistered elements until their definitions load
/// or a timeout expires.
///
/// # Examples
///
/// ```
/// # use sofi_types::element::InvalidTagName;
/// let panel = "x-panel".parse()?;
/// let head = sofi_codegen::bundle_head("/assets/kit.js", &[&panel]);
/// # Ok::<(), InvalidTagName>(())
/// ```
#[must_use]
pub fn bundle_head(url: &str, tags: &[&TagName]) -> String {
    render(&mut |f| write_bundle_head(f, url, tags))
}

fn write_bundle_head(f: &mut dyn fmt::Write, url: &str, tags: &[&TagName]) -> fmt::Result {
    f.write_str(r#"<link rel="modulepreload" href=""#)?;
    write_escaped_attr(f, url)?;
    f.write_str(r#"">"#)?;
    if !tags.is_empty() {
        write_markup(f, tags)?;
    }
    f.write_str(r#"<script type="module" src=""#)?;
    write_escaped_attr(f, url)?;
    f.write_str(r#""></script>"#)
}

fn write_markup(f: &mut dyn fmt::Write, tags: &[&TagName]) -> fmt::Result {
    f.write_str("<style>")?;
    write_rules(f, tags)?;
    f.write_str("</style><script>")?;
    ready_script(f, tags)?;
    f.write_str("</script>")
}

#[cfg(feature = "assets")]
pub(crate) fn markup(tags: &[&TagName]) -> Option<String> {
    (!tags.is_empty()).then(|| render(&mut |f| write_markup(f, tags)))
}

pub(crate) fn stylesheet_links(urls: &mut dyn Iterator<Item = &str>) -> String {
    render(&mut |f| write_stylesheets(f, urls))
}

fn write_stylesheets(f: &mut dyn fmt::Write, urls: &mut dyn Iterator<Item = &str>) -> fmt::Result {
    for url in urls {
        write_stylesheet(f, url)?;
    }
    Ok(())
}

#[cfg(feature = "assets")]
pub(crate) fn prefixed_stylesheet_links(prefix: &str, names: &[&str]) -> String {
    render(&mut |f| write_prefixed_stylesheets(f, prefix, names))
}

#[cfg(feature = "assets")]
fn write_prefixed_stylesheets(f: &mut dyn fmt::Write, prefix: &str, names: &[&str]) -> fmt::Result {
    for name in names {
        f.write_str("<link rel=\"stylesheet\" href=\"")?;
        write_escaped_attr(f, prefix)?;
        f.write_str("/")?;
        write_escaped_attr(f, name)?;
        f.write_str("\">")?;
    }
    Ok(())
}

fn write_stylesheet(f: &mut dyn fmt::Write, url: &str) -> fmt::Result {
    f.write_str("<link rel=\"stylesheet\" href=\"")?;
    write_escaped_attr(f, url)?;
    f.write_str("\">")
}

#[cfg(test)]
mod tests {
    use crate::guard::escape_attr;

    #[test]
    fn escapes_all_attribute_metacharacters_in_one_pass() {
        assert_eq!(escape_attr("/plain/url.js"), "/plain/url.js");
        assert_eq!(escape_attr(r#"a&b"c<d>e'f"#), "a&amp;b&quot;c&lt;d&gt;e&#39;f");
    }
}
