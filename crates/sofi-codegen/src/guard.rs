//! Static head guard for bundled custom elements.
use core::fmt::{self, Display};

use sofi_types::element::TagName;

pub(crate) struct Rule<'a>(pub(crate) &'a TagName);

impl Display for Rule<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_selector(f, self.0)?;
        f.write_str(":is(:not(:defined),[defer-hydration]){visibility:hidden}")
    }
}

fn write_selector(f: &mut fmt::Formatter<'_>, name: &str) -> fmt::Result {
    let mut parts = name.split('.');
    f.write_str(parts.next().unwrap_or_default())?;
    for part in parts {
        write!(f, "\\.{part}")?;
    }
    Ok(())
}

struct Styles<'a>(&'a [&'a TagName]);
struct ReadyScript<'a>(&'a [&'a TagName]);

impl Display for Styles<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_rules(f, self.0)
    }
}

fn write_rules(f: &mut fmt::Formatter<'_>, tags: &[&TagName]) -> fmt::Result {
    for tag in tags {
        write!(f, "html:not([data-sofi-ready]) {}", Rule(tag))?;
    }
    Ok(())
}

impl Display for ReadyScript<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(r#"(()=>{const r=document.documentElement,d=()=>r.setAttribute("data-sofi-ready",""),t=setTimeout(d,120);if(!window.customElements){d();return}Promise.all(["#)?;
        write_names(f, self.0)?;
        f.write_str("].map(n=>customElements.whenDefined(n))).then(()=>{clearTimeout(t);d()})})()")
    }
}

fn write_names(f: &mut fmt::Formatter<'_>, tags: &[&TagName]) -> fmt::Result {
    let mut names = tags.iter();
    if let Some(first) = names.next() {
        write!(f, "\"{first}\"")?;
    }
    for name in names {
        write!(f, ",\"{name}\"")?;
    }
    Ok(())
}

pub(crate) fn escape_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&#39;")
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
    let guard = markup(tags).unwrap_or_default();
    let url = escape_attr(url);
    format!(
        r#"<link rel="modulepreload" href="{url}">{guard}<script type="module" src="{url}"></script>"#
    )
}

pub(crate) fn markup(tags: &[&TagName]) -> Option<String> {
    (!tags.is_empty())
        .then(|| format!("<style>{}</style><script>{}</script>", Styles(tags), ReadyScript(tags)))
}
