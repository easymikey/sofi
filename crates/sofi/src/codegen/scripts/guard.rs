//! Static head guard for bundled custom elements.
use core::fmt::{self, Display};

struct FoucCss<'a>(&'a [&'a str]);
struct FoucGuardJs<'a>(&'a [&'a str]);

impl Display for FoucCss<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_rules(f, self.0)
    }
}

fn write_rules(f: &mut fmt::Formatter<'_>, tags: &[&str]) -> fmt::Result {
    for tag in tags {
        write!(f, "html:not([data-sofi-ready]) {}", super::Rule(tag))?;
    }
    Ok(())
}

impl Display for FoucGuardJs<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(r#"(()=>{const r=document.documentElement,d=()=>r.setAttribute("data-sofi-ready",""),t=setTimeout(d,120);if(!window.customElements){d();return}Promise.all(["#)?;
        write_names(f, self.0)?;
        f.write_str("].map(n=>customElements.whenDefined(n))).then(()=>{clearTimeout(t);d()})})()")
    }
}

fn write_names(f: &mut fmt::Formatter<'_>, tags: &[&str]) -> fmt::Result {
    let mut names = tags.iter();
    if let Some(first) = names.next() {
        write!(f, "\"{first}\"")?;
    }
    for name in names {
        write!(f, ",\"{name}\"")?;
    }
    Ok(())
}

pub(crate) fn fouc_guard(tags: &[&str]) -> Option<String> {
    (!tags.is_empty())
        .then(|| format!("<style>{}</style><script>{}</script>", FoucCss(tags), FoucGuardJs(tags)))
}
