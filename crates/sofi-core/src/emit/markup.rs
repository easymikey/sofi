// style: legacy
//! Readable `view!` and `rsx!` bodies. prettyplease prints macro bodies on
//! one long line, so components put a placeholder in the macro and the body
//! sofi built is printed here as text: one attribute per line, children
//! indented, the closing tag aligned with the opening one.

use std::collections::BTreeSet;

use proc_macro2::{Ident, TokenStream, TokenTree};
use quote::{format_ident, quote};
use syn::ext::IdentExt as _;

use crate::Error;

/// Macro bodies by placeholder. A component names its body by the struct it
/// belongs to and a role, the macro it goes into: the placeholder of the
/// `view` body of `SlButton` is `__sofi_body_SlButton_view`.
#[derive(Debug, Default)]
pub struct Bodies(Vec<(String, String)>);

impl Bodies {
    /// The identifier to put in the macro where the `role` body of `name`
    /// goes. [`Bodies::with`] keys the body by the text of this identifier,
    /// so raw identifiers (`r#type`) find their way back.
    #[must_use]
    pub fn placeholder(name: &Ident, role: &str) -> Ident {
        format_ident!("{PREFIX}{}_{role}", name.unraw())
    }

    /// These bodies and `body` as the `role` body of `name`. A second body
    /// under the same name and role is an error when the file is printed.
    #[must_use]
    pub fn with(self, name: &Ident, role: &str, body: String) -> Self {
        Self(
            self.0
                .into_iter()
                .chain(std::iter::once((
                    Self::placeholder(name, role).to_string(),
                    body,
                )))
                .collect(),
        )
    }

    /// The bodies of both.
    #[must_use]
    pub fn merge(self, other: Self) -> Self {
        Self(self.0.into_iter().chain(other.0).collect())
    }

    /// Whether a body mentions `name`.
    pub(super) fn mention(&self, name: &str) -> bool {
        self.0.iter().any(|(_, body)| body.contains(name))
    }

    /// Checks the printed `tokens` against the bodies.
    ///
    /// A text occurrence of a placeholder in printed code is then always the
    /// identifier in the macro: `tokens` has none in a doc or a string, and no
    /// body has one.
    ///
    /// # Errors
    ///
    /// [`Error::DuplicateBody`] when two bodies share a placeholder,
    /// [`Error::PlaceholderInText`] when a doc, a string or a body contains
    /// one, [`Error::UnmatchedPlaceholder`] when a body's placeholder is not
    /// exactly one identifier of `tokens` or a placeholder identifier has no
    /// body.
    pub(super) fn verify(&self, tokens: &TokenStream) -> Result<(), Error> {
        self.check(&Scan::of(tokens))
    }

    /// `code`, the printed module or a file of it, with each
    /// `{ placeholder }` replaced by its body, indented one level deeper than
    /// the placeholder's line. A placeholder `code` lacks is skipped.
    pub(super) fn apply(&self, code: String) -> String {
        self.0.iter().fold(code, |code, (placeholder, body)| {
            splice_one(code, placeholder, body)
        })
    }

    /// The tokens of the body behind `placeholder`; none for any other name,
    /// or for a body that does not lex.
    pub(super) fn tokens(&self, placeholder: &str) -> TokenStream {
        self.0
            .iter()
            .find(|(name, _)| name == placeholder)
            .and_then(|(_, body)| body.parse().ok())
            .unwrap_or_default()
    }

    fn check(&self, scan: &Scan) -> Result<(), Error> {
        let placeholders: BTreeSet<&str> = self
            .0
            .iter()
            .map(|(placeholder, _)| placeholder.as_str())
            .collect();
        let count = |placeholder: &str| {
            scan.idents
                .iter()
                .filter(|ident| *ident == placeholder)
                .count()
        };
        let texts = || {
            scan.literals
                .iter()
                .chain(self.0.iter().map(|(_, body)| body))
        };
        let duplicate = self.0.iter().enumerate().find(|(at, (placeholder, _))| {
            self.0
                .iter()
                .skip(at + 1)
                .any(|(other, _)| other == placeholder)
        });
        let in_text = placeholders
            .iter()
            .find(|placeholder| texts().any(|text| text.contains(**placeholder)));
        let unmatched = placeholders
            .iter()
            .copied()
            .find(|placeholder| count(placeholder) != 1)
            .or_else(|| {
                scan.idents
                    .iter()
                    .map(String::as_str)
                    .find(|ident| !placeholders.contains(ident))
            });
        match (duplicate, in_text, unmatched) {
            (Some((_, (placeholder, _))), _, _) => {
                Err(Error::DuplicateBody(placeholder.clone()))
            }
            (None, Some(placeholder), _) => {
                Err(Error::PlaceholderInText((*placeholder).to_owned()))
            }
            (None, None, Some(placeholder)) => {
                Err(Error::UnmatchedPlaceholder(placeholder.to_owned()))
            }
            (None, None, None) => Ok(()),
        }
    }
}

/// What [`Bodies::check`] looks at in the tokens, collected in one walk: the
/// text of every literal (docs are `#[doc = "…"]`) and every identifier
/// that starts like a placeholder.
#[derive(Debug, Default)]
struct Scan {
    literals: Vec<String>,
    idents: Vec<String>,
}

impl Scan {
    fn of(tokens: &TokenStream) -> Self {
        tokens
            .clone()
            .into_iter()
            .fold(Self::default(), |scan, tree| match tree {
                TokenTree::Literal(literal) => Self {
                    literals: scan
                        .literals
                        .into_iter()
                        .chain([literal.to_string()])
                        .collect(),
                    ..scan
                },
                TokenTree::Ident(ident) => {
                    let text = ident.unraw().to_string();
                    if text.starts_with(PREFIX) {
                        Self {
                            idents: scan.idents.into_iter().chain([text]).collect(),
                            ..scan
                        }
                    } else {
                        scan
                    }
                }
                TokenTree::Group(group) => {
                    let inner = Self::of(&group.stream());
                    Self {
                        literals: scan
                            .literals
                            .into_iter()
                            .chain(inner.literals)
                            .collect(),
                        idents: scan.idents.into_iter().chain(inner.idents).collect(),
                    }
                }
                TokenTree::Punct(_) => scan,
            })
    }
}

/// How every placeholder starts.
const PREFIX: &str = "__sofi_body_";

/// `code` with the braces around `placeholder` replaced by `body`; `code`
/// as is when it has none.
fn splice_one(code: String, placeholder: &str, body: &str) -> String {
    let Some(at) = whole_word(&code, placeholder) else {
        return code;
    };
    let open = code.get(..at).and_then(|before| before.rfind('{'));
    let close = code
        .get(at..)
        .and_then(|after| after.find('}'))
        .map(|end| at + end);
    let (Some(open), Some(close)) = (open, close) else {
        return code;
    };
    let line = code
        .get(..open)
        .and_then(|before| before.rfind('\n'))
        .map_or(0, |start| start + 1);
    let indent: String = code
        .get(line..)
        .unwrap_or_default()
        .chars()
        .take_while(|c| *c == ' ')
        .collect();
    let lines: String = body
        .lines()
        .map(|body_line| {
            if body_line.is_empty() {
                "\n".to_owned()
            } else {
                format!("{indent}    {body_line}\n")
            }
        })
        .collect();
    format!(
        "{}{{\n{lines}{indent}}}{}",
        code.get(..open).unwrap_or_default(),
        code.get(close + 1..).unwrap_or_default(),
    )
}

/// Where `word` first occurs in `code` with no identifier character on
/// either side, so `__sofi_body_Sl_view` never matches inside
/// `__sofi_body_SlButton_view` or `x__sofi_body_Sl_view`.
fn whole_word(code: &str, word: &str) -> Option<usize> {
    let ident_char = |c: char| c.is_alphanumeric() || c == '_';
    code.match_indices(word).map(|(at, _)| at).find(|at| {
        let before = code.get(..*at).and_then(|text| text.chars().next_back());
        let after = code
            .get(at + word.len()..)
            .and_then(|rest| rest.chars().next());
        !before.is_some_and(ident_char) && !after.is_some_and(ident_char)
    })
}

/// `<tag` with one `key=value` per line, `>`, the children, `</tag>`: a
/// `view!` body.
#[must_use]
pub fn leptos(
    tag: &str,
    attributes: &[(String, TokenStream)],
    children: &[String],
) -> String {
    let mut text = format!("<{tag}");
    for (key, value) in attributes {
        text.push_str("\n    ");
        text.push_str(key);
        text.push('=');
        text.push_str(&indent(&expr(value)));
    }
    text.push_str(if attributes.is_empty() { ">" } else { "\n>" });
    for child in children {
        text.push_str("\n    ");
        text.push_str(&indent(child));
    }
    text.push_str("\n</");
    text.push_str(tag);
    text.push('>');
    text
}

/// `tag {` with one `key: value,` per line, the children, `}`: an `rsx!`
/// body.
#[must_use]
pub fn dioxus(
    tag: &str,
    attributes: &[(String, TokenStream)],
    children: &[String],
) -> String {
    let mut text = format!("{tag} {{");
    for (key, value) in attributes {
        text.push_str("\n    ");
        text.push_str(key);
        text.push_str(": ");
        text.push_str(&indent(&expr(value)));
        text.push(',');
    }
    for child in children {
        text.push_str("\n    ");
        text.push_str(&indent(child));
    }
    text.push_str("\n}");
    text
}

/// `text` with every line after the first indented one level.
fn indent(text: &str) -> String {
    text.replace('\n', "\n    ")
}

/// The expression `tokens` as prettyplease prints it, without indentation.
fn expr(tokens: &TokenStream) -> String {
    let file = syn::parse2::<syn::File>(quote! { fn f() { #tokens } });
    let Ok(file) = file else {
        return tokens.to_string();
    };
    let text = prettyplease::unparse(&file);
    let lines: Vec<&str> = text.lines().collect();
    let body = lines
        .get(1..lines.len().saturating_sub(1))
        .unwrap_or_default();
    body.iter()
        .map(|line| line.strip_prefix("    ").unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use proc_macro2::Span;

    use super::*;

    fn name(text: &str) -> Ident {
        Ident::new(text, Span::call_site())
    }

    fn view(name: &Ident) -> String {
        format!("view! {{ {} }}", Bodies::placeholder(name, "view"))
    }

    /// `code` spliced, its tokens and `extra` the tokens checked.
    fn spliced(bodies: &Bodies, extra: &TokenStream, code: &str) -> String {
        let tokens: TokenStream = code.parse().unwrap_or_default();
        bodies.verify(&quote! { #extra #tokens }).map_or_else(
            |error| error.to_string(),
            |()| bodies.apply(code.to_owned()),
        )
    }

    #[test]
    fn a_name_that_prefixes_another_never_takes_its_body() {
        let (short, long) = (name("Sl"), name("SlButton"));
        let bodies = Bodies::default()
            .with(&short, "view", "short".to_owned())
            .with(&long, "view", "long".to_owned());
        let code = format!("{}\n{}\n", view(&long), view(&short));
        assert_eq!(
            spliced(&bodies, &quote! {}, &code),
            "view! {\n    long\n}\nview! {\n    short\n}\n"
        );
    }

    #[test]
    fn a_placeholder_inside_a_longer_identifier_is_not_one() {
        let sl = name("Sl");
        let bodies = Bodies::default().with(&sl, "view", "body".to_owned());
        let code = format!("view! {{ x{} }}", Bodies::placeholder(&sl, "view"));
        assert_eq!(
            spliced(&bodies, &quote! {}, &code),
            "markup placeholder __sofi_body_Sl_view must occur once in the code, with one body"
        );
    }

    #[test]
    fn a_placeholder_twice_or_without_a_body_is_an_error() {
        let one = name("One");
        let bodies = Bodies::default().with(&one, "view", "a".to_owned());
        let twice = format!("{}\n{}", view(&one), view(&one));
        assert_eq!(
            spliced(&bodies, &quote! {}, &twice),
            "markup placeholder __sofi_body_One_view must occur once in the code, with one body"
        );
        let orphan = format!("{}\n{}", view(&one), view(&name("Two")));
        assert_eq!(
            spliced(&bodies, &quote! {}, &orphan),
            "markup placeholder __sofi_body_Two_view must occur once in the code, with one body"
        );
    }

    #[test]
    fn a_raw_identifier_finds_its_body() {
        let raw = Ident::new_raw("type", Span::call_site());
        let bodies = Bodies::default().with(&raw, "view", "<x-type>".to_owned());
        assert_eq!(
            spliced(&bodies, &quote! {}, &view(&raw)),
            "view! {\n    <x-type>\n}"
        );
    }

    #[test]
    fn two_bodies_under_one_key_are_an_error_but_roles_are_separate() {
        let one = name("One");
        let twice = Bodies::default().with(&one, "view", "a".to_owned()).with(
            &one,
            "view",
            "b".to_owned(),
        );
        assert_eq!(
            spliced(&twice, &quote! {}, &view(&one)),
            "two markup bodies for __sofi_body_One_view"
        );
        let roles = Bodies::default().with(&one, "view", "a".to_owned()).with(
            &one,
            "rsx",
            "b".to_owned(),
        );
        let rsx = format!("rsx! {{ {} }}", Bodies::placeholder(&one, "rsx"));
        assert_eq!(
            spliced(&roles, &quote! {}, &format!("{}\n{rsx}", view(&one))),
            "view! {\n    a\n}\nrsx! {\n    b\n}"
        );
    }

    #[test]
    fn placeholder_text_in_a_doc_or_a_string_is_an_error() {
        let one = name("One");
        let bodies = Bodies::default().with(&one, "view", "a".to_owned());
        let text = Bodies::placeholder(&one, "view").to_string();
        let doc = quote! { #[doc = #text] struct One; };
        let nested = quote! { fn f() { let _ = (#text); } };
        let expected =
            format!("a doc, a string or a body contains the markup placeholder {text}");
        assert_eq!(spliced(&bodies, &doc, &view(&one)), expected);
        assert_eq!(spliced(&bodies, &nested, &view(&one)), expected);
        let other = Bodies::default().with(&one, "view", "a".to_owned()).with(
            &name("Two"),
            "view",
            text,
        );
        assert_eq!(spliced(&other, &quote! {}, &view(&one)), expected);
    }

    #[test]
    fn an_empty_body_leaves_no_blank_line() {
        let one = name("One");
        let bodies = Bodies::default().with(&one, "view", String::new());
        let code = format!("fn f() {{\n    {}\n}}\n", view(&one));
        assert_eq!(
            spliced(&bodies, &quote! {}, &code),
            "fn f() {\n    view! {\n    }\n}\n"
        );
    }
}
