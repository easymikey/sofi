//! Readable `view!` and `rsx!` bodies. prettyplease prints macro bodies on
//! one long line, so components put a placeholder in the macro and the body
//! sofi built is printed here as text: one attribute per line, children
//! indented, the closing tag aligned with the opening one.

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};

/// Macro bodies printed so far; the placeholder of body `n` is
/// `__sofi_body_n`.
#[derive(Default)]
pub(super) struct Bodies(Vec<String>);

impl Bodies {
    /// Keeps `body` and returns its placeholder.
    pub(super) fn add(&mut self, body: String) -> Ident {
        self.0.push(body);
        format_ident!("__sofi_body_{}", self.0.len() - 1)
    }

    /// Whether a body mentions `name`.
    pub(super) fn mention(&self, name: &str) -> bool {
        self.0.iter().any(|body| body.contains(name))
    }

    /// `code` with each `{ placeholder }` replaced by its body, indented one
    /// level deeper than the placeholder's line.
    pub(super) fn splice(&self, mut code: String) -> String {
        // From the last, so `__sofi_body_1` never matches inside
        // `__sofi_body_10`.
        for (index, body) in self.0.iter().enumerate().rev() {
            let placeholder = format!("__sofi_body_{index}");
            let Some(at) = code.find(&placeholder) else {
                continue;
            };
            let (Some(open), Some(close)) = (
                code.get(..at).and_then(|before| before.rfind('{')),
                code.get(at..)
                    .and_then(|after| after.find('}'))
                    .map(|end| at + end),
            ) else {
                continue;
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
            let inner = format!("{indent}    ");
            let mut text = String::from("{\n");
            for body_line in body.lines() {
                if !body_line.is_empty() {
                    text.push_str(&inner);
                    text.push_str(body_line);
                }
                text.push('\n');
            }
            text.push_str(&indent);
            text.push('}');
            code.replace_range(open..=close, &text);
        }
        code
    }
}

/// `<tag` with one `key=value` per line, `>`, the children, `</tag>`: a
/// `view!` body.
pub(super) fn leptos(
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
pub(super) fn dioxus(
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
