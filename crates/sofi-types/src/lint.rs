//! Markup inputs and lint findings.

use core::fmt;
use std::path::Path;

use crate::element::TagName;

/// Identifies the markup syntax of a linted source file.
///
/// # Examples
///
/// ```
/// use sofi_types::lint::Syntax;
/// assert_eq!(Syntax::of("view.rs".as_ref()), Syntax::Maud);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Syntax {
    /// Plain HTML.
    Html,
    /// Rust with maud `html! { … }` blocks.
    Maud,
}

impl Syntax {
    /// The markup `path` holds: maud in a `.rs` file, else HTML.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::lint::Syntax;
    /// assert_eq!(Syntax::of("view.rs".as_ref()), Syntax::Maud);
    /// assert_eq!(Syntax::of("page.html".as_ref()), Syntax::Html);
    /// ```
    #[must_use]
    pub fn of(path: &Path) -> Self {
        path.extension().filter(|ext| *ext == "rs").map(|_| Self::Maud).unwrap_or(Self::Html)
    }
}

/// One mistake in markup: the 1-based `line` of the element's start, its
/// `tag`, and what is wrong.
///
/// # Examples
///
/// ```
/// # use sofi_types::{element::InvalidTagName, lint::MarkupFinding};
/// # fn main() -> Result<(), InvalidTagName> {
/// let finding = MarkupFinding::UnknownElement {
///     line: 3,
///     tag: "sl-buton".parse()?,
///     suggestion: Some("sl-button".to_owned()),
/// };
/// assert_eq!(finding.to_string(), "unknown element <sl-buton> (did you mean <sl-button>?)");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MarkupFinding {
    /// A tag with the library's prefix that the manifest does not define.
    #[error("unknown element <{tag}>{}", did_you_mean(.suggestion.as_deref(), '<', '>'))]
    UnknownElement {
        /// 1-based line of the element's start.
        line: usize,
        /// The element with the mistake.
        tag: TagName,
        /// The closest known tag.
        suggestion: Option<String>,
    },
    /// An attribute the element does not have and that is not global.
    #[error(
        "<{tag}> unknown attribute \"{name}\"{}",
        did_you_mean(.suggestion.as_deref(), '"', '"')
    )]
    UnknownAttribute {
        /// 1-based line of the element's start.
        line: usize,
        /// The element with the mistake.
        tag: TagName,
        /// The attribute as written.
        name: String,
        /// The closest attribute of the element.
        suggestion: Option<String>,
    },
    /// A literal value outside the attribute's union.
    #[error("<{tag}> {name}: value \"{value}\" not in {}", quoted(.allowed))]
    BadValue {
        /// 1-based line of the element's start.
        line: usize,
        /// The element with the mistake.
        tag: TagName,
        /// The attribute.
        name: String,
        /// The value as written.
        value: String,
        /// The values the union allows.
        allowed: Vec<String>,
    },
    /// A child's `slot="…"` naming a slot the parent does not have.
    #[error("<{tag}> unknown slot \"{slot}\"{}", did_you_mean(.suggestion.as_deref(), '"', '"'))]
    UnknownSlot {
        /// 1-based line of the element's start.
        line: usize,
        /// The element with the mistake.
        tag: TagName,
        /// The slot as written.
        slot: String,
        /// The closest slot of the parent.
        suggestion: Option<String>,
    },
}

impl MarkupFinding {
    /// Returns the stable code accepted by `sofi explain`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{element::InvalidTagName, lint::MarkupFinding};
    /// # fn main() -> Result<(), InvalidTagName> {
    /// let finding = MarkupFinding::UnknownElement {
    ///     line: 3, tag: "x-a".parse()?, suggestion: None,
    /// };
    /// assert_eq!(finding.diagnostic_code(), "SOFI0701");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::UnknownElement { .. } => "SOFI0701",
            Self::UnknownAttribute { .. } => "SOFI0702",
            Self::BadValue { .. } => "SOFI0703",
            Self::UnknownSlot { .. } => "SOFI0704",
        }
    }

    /// The 1-based line of the element's start.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{element::InvalidTagName, lint::MarkupFinding};
    /// # fn main() -> Result<(), InvalidTagName> {
    /// let finding =
    ///     MarkupFinding::UnknownElement { line: 3, tag: "x-a".parse()?, suggestion: None };
    /// assert_eq!(finding.line(), 3);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn line(&self) -> usize {
        match self {
            Self::UnknownElement { line, .. }
            | Self::UnknownAttribute { line, .. }
            | Self::BadValue { line, .. }
            | Self::UnknownSlot { line, .. } => *line,
        }
    }

    /// The element's tag.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{element::InvalidTagName, lint::MarkupFinding};
    /// # fn main() -> Result<(), InvalidTagName> {
    /// let finding =
    ///     MarkupFinding::UnknownElement { line: 3, tag: "x-a".parse()?, suggestion: None };
    /// assert_eq!(finding.tag().as_str(), "x-a");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn tag(&self) -> &TagName {
        match self {
            Self::UnknownElement { tag, .. }
            | Self::UnknownAttribute { tag, .. }
            | Self::BadValue { tag, .. }
            | Self::UnknownSlot { tag, .. } => tag,
        }
    }
}

fn did_you_mean(suggestion: Option<&str>, open: char, close: char) -> impl fmt::Display {
    fmt::from_fn(move |f| match suggestion {
        Some(s) => write!(f, " (did you mean {open}{s}{close}?)"),
        None => Ok(()),
    })
}

fn quoted(allowed: &[String]) -> impl fmt::Display {
    fmt::from_fn(move |f| write_quoted(f, allowed))
}

fn write_quoted(f: &mut fmt::Formatter<'_>, allowed: &[String]) -> fmt::Result {
    let Some((first, rest)) = allowed.split_first() else { return Ok(()) };
    write!(f, "\"{first}\"")?;
    for value in rest {
        write!(f, " | \"{value}\"")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::{
        element::TagName,
        lint::{MarkupFinding, Syntax},
    };

    fn tag() -> TagName {
        "sl-button".parse().unwrap()
    }

    #[rstest]
    #[case::element(
        MarkupFinding::UnknownElement { line: 1, tag: tag(), suggestion: None },
        "unknown element <sl-button>",
        "SOFI0701"
    )]
    #[case::element_suggested(
        MarkupFinding::UnknownElement { line: 1, tag: tag(), suggestion: Some("sl-buton".into()) },
        "unknown element <sl-button> (did you mean <sl-buton>?)",
        "SOFI0701"
    )]
    #[case::attribute_suggested(
        MarkupFinding::UnknownAttribute {
            line: 2,
            tag: tag(),
            name: "colour".into(),
            suggestion: Some("color".into()),
        },
        "<sl-button> unknown attribute \"colour\" (did you mean \"color\"?)",
        "SOFI0702"
    )]
    #[case::attribute(
        MarkupFinding::UnknownAttribute { line: 2, tag: tag(), name: "colour".into(), suggestion: None },
        "<sl-button> unknown attribute \"colour\"",
        "SOFI0702"
    )]
    #[case::value(
        MarkupFinding::BadValue {
            line: 3,
            tag: tag(),
            name: "size".into(),
            value: "huge".into(),
            allowed: vec!["small".into(), "large".into()],
        },
        "<sl-button> size: value \"huge\" not in \"small\" | \"large\"",
        "SOFI0703"
    )]
    #[case::slot_suggested(
        MarkupFinding::UnknownSlot {
            line: 4,
            tag: tag(),
            slot: "icn".into(),
            suggestion: Some("icon".into()),
        },
        "<sl-button> unknown slot \"icn\" (did you mean \"icon\"?)",
        "SOFI0704"
    )]
    #[case::slot(
        MarkupFinding::UnknownSlot { line: 4, tag: tag(), slot: "icn".into(), suggestion: None },
        "<sl-button> unknown slot \"icn\"",
        "SOFI0704"
    )]
    fn formats_markup_finding_diagnostics(
        #[case] finding: MarkupFinding,
        #[case] expected: &str,
        #[case] code: &str,
    ) {
        assert_eq!(finding.to_string(), expected);
        assert_eq!(finding.diagnostic_code(), code);
    }

    #[test]
    fn exposes_finding_line_and_tag() {
        let finding =
            MarkupFinding::UnknownSlot { line: 4, tag: tag(), slot: "a".into(), suggestion: None };

        assert_eq!((finding.line(), finding.tag()), (4, &tag()));
    }

    #[rstest]
    #[case::maud("view.rs", Syntax::Maud)]
    #[case::html("page.html", Syntax::Html)]
    #[case::no_extension("page", Syntax::Html)]
    #[case::double_extension("a.rs.html", Syntax::Html)]
    fn classifies_syntax_by_file_extension(#[case] path: &str, #[case] syntax: Syntax) {
        assert_eq!(Syntax::of(path.as_ref()), syntax);
    }
}
