//! Readable `view!` and `rsx!` bodies. prettyplease prints macro bodies on
//! one long line, so components put a placeholder in the macro and the body
//! the backend printed as text is spliced in here, indented to the macro.

use std::collections::BTreeSet;

#[cfg(any(test, feature = "dioxus", feature = "leptos"))]
use proc_macro2::Ident;
use proc_macro2::{TokenStream, TokenTree};
#[cfg(any(test, feature = "dioxus", feature = "leptos"))]
use quote::{format_ident, quote};
use syn::ext::IdentExt as _;

use crate::{Error, error::GenerationError};

/// Macro bodies by placeholder. A component names its body by the struct it
/// belongs to and a role, the macro it goes into: the placeholder of the
/// `view` body of `SlButton` is `__sofi_body_SlButton_view`.
#[derive(Debug, Default)]
pub(crate) struct Bodies(Vec<(String, String)>);

impl Bodies {
    /// The identifier to put in the macro where the `role` body of `name`
    /// goes. [`Bodies::with`] keys the body by the text of this identifier,
    /// so raw identifiers (`r#type`) find their way back.
    #[cfg(any(test, feature = "dioxus", feature = "leptos"))]
    #[must_use]
    pub(crate) fn placeholder(name: &Ident, role: &str) -> Ident {
        format_ident!("{PREFIX}{}_{role}", name.unraw())
    }

    /// These bodies and `body` as the `role` body of `name`. A second body
    /// under the same name and role is an error when the file is printed.
    #[cfg(any(test, feature = "dioxus", feature = "leptos"))]
    #[must_use]
    pub(crate) fn with(self, name: &Ident, role: &str, body: String) -> Self {
        Self(
            self.0
                .into_iter()
                .chain(std::iter::once((Self::placeholder(name, role).to_string(), body)))
                .collect(),
        )
    }

    /// The bodies of both.
    #[must_use]
    pub(crate) fn merge(self, other: Self) -> Self {
        Self(self.0.into_iter().chain(other.0).collect())
    }

    /// Checks the printed `tokens` against the bodies.
    ///
    /// A text occurrence of a placeholder in printed code is then always the
    /// identifier in the macro: `tokens` has none in a doc or a string, and no
    /// body has one.
    ///
    /// # Errors
    ///
    /// [`Error::Internal`] when two bodies share a placeholder, when a doc, a
    /// string or a body contains one, when a body's placeholder is not exactly
    /// one identifier of `tokens` or a placeholder identifier has no body.
    pub(super) fn verify(&self, tokens: &TokenStream) -> Result<(), Error> {
        self.check(&Scan::of(tokens)).map_err(Error::from)
    }

    /// `code`, the printed module or a file of it, with each
    /// `{ placeholder }` replaced by its body, indented one level deeper than
    /// the placeholder's line. A placeholder `code` lacks is skipped.
    pub(super) fn apply(&self, code: String) -> String {
        self.0.iter().fold(code, |code, (placeholder, body)| splice_one(code, placeholder, body))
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

    fn check(&self, scan: &Scan) -> Result<(), GenerationError> {
        let placeholders: BTreeSet<&str> =
            self.0.iter().map(|(placeholder, _)| placeholder.as_str()).collect();
        let count =
            |placeholder: &str| scan.idents.iter().filter(|ident| *ident == placeholder).count();
        let texts = || scan.literals.iter().chain(self.0.iter().map(|(_, body)| body));
        let in_text = placeholders
            .iter()
            .find(|placeholder| texts().any(|text| text.contains(**placeholder)))
            .map(|placeholder| GenerationError::PlaceholderInText((*placeholder).to_owned()));
        let unmatched = placeholders
            .iter()
            .copied()
            .find(|placeholder| count(placeholder) != 1)
            .or_else(|| unknown_placeholder(scan, &placeholders))
            .map(|placeholder| GenerationError::UnmatchedPlaceholder(placeholder.to_owned()));
        let duplicate = duplicate(&self.0)
            .map(|placeholder| GenerationError::DuplicateBody(placeholder.clone()));
        duplicate.or(in_text).or(unmatched).map(Err).unwrap_or(Ok(()))
    }
}

/// The first placeholder of `bodies` that a later body has too.
fn duplicate(bodies: &[(String, String)]) -> Option<&String> {
    bodies.iter().enumerate().find_map(|(at, (placeholder, _))| {
        bodies.iter().skip(at + 1).any(|(other, _)| other == placeholder).then_some(placeholder)
    })
}

/// The first placeholder identifier of `scan` that has no body.
fn unknown_placeholder<'a>(scan: &'a Scan, placeholders: &BTreeSet<&str>) -> Option<&'a str> {
    scan.idents.iter().map(String::as_str).find(|ident| !placeholders.contains(ident))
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
        tokens.clone().into_iter().fold(Self::default(), scan_tree)
    }
}

/// `scan` with what `tree` adds.
fn scan_tree(scan: Scan, tree: TokenTree) -> Scan {
    match tree {
        TokenTree::Literal(literal) => Scan {
            literals: scan.literals.into_iter().chain([literal.to_string()]).collect(),
            ..scan
        },
        TokenTree::Ident(ident) => scan_ident(scan, ident.unraw().to_string()),
        TokenTree::Group(group) => {
            let inner = Scan::of(&group.stream());
            Scan {
                literals: scan.literals.into_iter().chain(inner.literals).collect(),
                idents: scan.idents.into_iter().chain(inner.idents).collect(),
            }
        }
        TokenTree::Punct(_) => scan,
    }
}

/// `scan` with the identifier `text` when it starts like a placeholder.
fn scan_ident(scan: Scan, text: String) -> Scan {
    if text.starts_with(PREFIX) {
        Scan { idents: scan.idents.into_iter().chain([text]).collect(), ..scan }
    } else {
        scan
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
    let close = code.get(at..).and_then(|after| after.find('}')).map(|end| at + end);
    let (Some(open), Some(close)) = (open, close) else {
        return code;
    };
    let line =
        code.get(..open).and_then(|before| before.rfind('\n')).map(|start| start + 1).unwrap_or(0);
    let indent: String =
        code.get(line..).unwrap_or_default().chars().take_while(|c| *c == ' ').collect();
    let lines: String = body
        .lines()
        .map(|body_line| match body_line {
            "" => "\n".to_owned(),
            body_line => format!("{indent}    {body_line}\n"),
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
        let after = code.get(at + word.len()..).and_then(|rest| rest.chars().next());
        !before.is_some_and(ident_char) && !after.is_some_and(ident_char)
    })
}

/// `text` with every line after the first indented one level, for a
/// multi-line value or child nested in a markup body.
#[cfg(any(test, feature = "dioxus", feature = "leptos"))]
#[must_use]
pub(crate) fn indent_lines(text: &str) -> String {
    text.replace('\n', "\n    ")
}

/// One line per child of a markup body, each indented one level.
#[cfg(any(test, feature = "dioxus", feature = "leptos"))]
#[must_use]
pub(crate) fn markup_children(children: &[String]) -> String {
    children.iter().map(|child| ["\n    ", &indent_lines(child)].concat()).collect()
}

/// The expression `tokens` as prettyplease prints it, without indentation:
/// an attribute value in a markup body.
#[cfg(any(test, feature = "dioxus", feature = "leptos"))]
#[must_use]
pub(crate) fn markup_expr(tokens: &TokenStream) -> String {
    let file = syn::parse2::<syn::File>(quote! { fn f() { #tokens } });
    let Ok(file) = file else {
        return tokens.to_string();
    };
    let text = prettyplease::unparse(&file);
    let lines: Vec<&str> = text.lines().collect();
    let body = lines.get(1..lines.len().saturating_sub(1)).unwrap_or_default();
    body.iter().map(|line| line.strip_prefix("    ").unwrap_or(line)).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use proc_macro2::Span;
    use rstest::rstest;

    use super::*;

    #[test]
    fn indents_continuation_lines() {
        assert_eq!(indent_lines("a\nb"), "a\n    b");
    }

    #[test]
    fn indents_each_line_of_each_child() {
        assert_eq!(markup_children(&["a".to_owned(), "b\nc".to_owned()]), "\n    a\n    b\n    c");
    }

    #[test]
    fn formats_attribute_expressions() {
        assert_eq!(markup_expr(&quote!(a + b)), "a + b");
    }

    fn name(text: &str) -> Ident {
        Ident::new(text, Span::call_site())
    }

    fn view(name: &Ident) -> String {
        format!("view! {{ {} }}", Bodies::placeholder(name, "view"))
    }

    /// `code` spliced, its tokens and `extra` the tokens checked.
    fn spliced(bodies: &Bodies, extra: &TokenStream, code: &str) -> String {
        let tokens: TokenStream = code.parse().unwrap_or_default();
        bodies
            .verify(&quote! { #extra #tokens })
            .map(|()| bodies.apply(code.to_owned()))
            .unwrap_or_else(|error| error.source().map(ToString::to_string).unwrap_or_default())
    }

    const ONCE: &str =
        "markup placeholder __sofi_body_One_view must occur once in the code, with one body";
    const IN_TEXT: &str =
        "a doc, a string or a body contains the markup placeholder __sofi_body_One_view";

    #[rstest]
    #[case::a_name_that_prefixes_another(
        Bodies::default().with(&name("Sl"), "view", "short".to_owned()).with(
            &name("SlButton"),
            "view",
            "long".to_owned()
        ),
        quote! {},
        format!("{}\n{}\n", view(&name("SlButton")), view(&name("Sl"))),
        "view! {\n    long\n}\nview! {\n    short\n}\n"
    )]
    #[case::inside_a_longer_identifier(
        Bodies::default().with(&name("Sl"), "view", "body".to_owned()),
        quote! {},
        format!("view! {{ x{} }}", Bodies::placeholder(&name("Sl"), "view")),
        "markup placeholder __sofi_body_Sl_view must occur once in the code, with one body"
    )]
    #[case::twice(
        Bodies::default().with(&name("One"), "view", "a".to_owned()),
        quote! {},
        format!("{}\n{}", view(&name("One")), view(&name("One"))),
        ONCE
    )]
    #[case::without_a_body(
        Bodies::default().with(&name("One"), "view", "a".to_owned()),
        quote! {},
        format!("{}\n{}", view(&name("One")), view(&name("Two"))),
        "markup placeholder __sofi_body_Two_view must occur once in the code, with one body"
    )]
    #[case::a_raw_identifier(
        Bodies::default().with(
            &Ident::new_raw("type", Span::call_site()),
            "view",
            "<x-type>".to_owned()
        ),
        quote! {},
        view(&Ident::new_raw("type", Span::call_site())),
        "view! {\n    <x-type>\n}"
    )]
    #[case::two_bodies_under_one_key(
        Bodies::default().with(&name("One"), "view", "a".to_owned()).with(
            &name("One"),
            "view",
            "b".to_owned()
        ),
        quote! {},
        view(&name("One")),
        "two markup bodies for __sofi_body_One_view"
    )]
    #[case::roles_are_separate(
        Bodies::default().with(&name("One"), "view", "a".to_owned()).with(
            &name("One"),
            "rsx",
            "b".to_owned()
        ),
        quote! {},
        format!(
            "{}\nrsx! {{ {} }}",
            view(&name("One")),
            Bodies::placeholder(&name("One"), "rsx")
        ),
        "view! {\n    a\n}\nrsx! {\n    b\n}"
    )]
    #[case::placeholder_in_a_doc(
        Bodies::default().with(&name("One"), "view", "a".to_owned()),
        quote! { #[doc = "__sofi_body_One_view"] struct One; },
        view(&name("One")),
        IN_TEXT
    )]
    #[case::placeholder_in_a_string(
        Bodies::default().with(&name("One"), "view", "a".to_owned()),
        quote! { fn f() { let _ = ("__sofi_body_One_view"); } },
        view(&name("One")),
        IN_TEXT
    )]
    #[case::placeholder_in_a_body(
        Bodies::default().with(&name("One"), "view", "a".to_owned()).with(
            &name("Two"),
            "view",
            "__sofi_body_One_view".to_owned()
        ),
        quote! {},
        view(&name("One")),
        IN_TEXT
    )]
    #[case::an_empty_body_leaves_no_blank_line(
        Bodies::default().with(&name("One"), "view", String::new()),
        quote! {},
        format!("fn f() {{\n    {}\n}}\n", view(&name("One"))),
        "fn f() {\n    view! {\n    }\n}\n"
    )]
    fn splicing_bodies(
        #[case] bodies: Bodies,
        #[case] extra: TokenStream,
        #[case] code: String,
        #[case] expected: &str,
    ) {
        assert_eq!(spliced(&bodies, &extra, &code), expected);
    }
}
