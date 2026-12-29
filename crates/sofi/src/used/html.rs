//! Collect custom tags and data attributes without retaining the document tree.

use crate::used::{Scan, record_attribute, record_tag};

pub(in crate::used) fn scan(mut source: &str, mentions: &mut Scan) {
    while let Some((_, rest)) = source.split_once('<') {
        source = start_tag(rest, mentions);
    }
}

fn start_tag<'a>(source: &'a str, mentions: &mut Scan) -> &'a str {
    if source.starts_with("!--") {
        return source.split_once("-->").map(|(_, rest)| rest).unwrap_or_default();
    }
    let (name, rest) = take_while(source, |c| {
        c == ':' || sofi_types::element::is_tag_char(c.to_ascii_lowercase())
    });
    if name.is_empty() {
        return rest;
    }
    if name.contains('-') {
        record_tag(mentions, name.to_ascii_lowercase());
    }
    let rest = attributes(rest, mentions);
    if name.eq_ignore_ascii_case("script") || name.eq_ignore_ascii_case("style") {
        return skip_raw_text(rest, name);
    }
    rest
}

// A longer name like `</scripture>` does not end a raw-text element.
fn skip_raw_text<'a>(source: &'a str, name: &str) -> &'a str {
    source
        .match_indices("</")
        .find_map(|(offset, prefix)| {
            let (candidate, tail) =
                source.get(offset + prefix.len()..)?.split_at_checked(name.len())?;
            (candidate.eq_ignore_ascii_case(name)
                && tail.starts_with(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>')))
            .then_some(tail)
        })
        .unwrap_or_default()
}

fn attributes<'a>(mut source: &'a str, mentions: &mut Scan) -> &'a str {
    while let Some(rest) = attribute(source, mentions) {
        source = rest;
    }
    source.trim_start_matches(separator).strip_prefix('>').unwrap_or_default()
}

fn separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, '/' | '=')
}

fn attribute<'a>(source: &'a str, mentions: &mut Scan) -> Option<&'a str> {
    let (name, rest) =
        take_while(source.trim_start_matches(separator), |c| !separator(c) && c != '>');
    if name.is_empty() {
        return None;
    }
    if name.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("data-")) {
        record_attribute(mentions, name.to_ascii_lowercase());
    }
    Some(skip_value(rest.trim_start()))
}

fn skip_value(source: &str) -> &str {
    let Some(value) = source.strip_prefix('=') else { return source };
    let value = value.trim_start();
    match value.chars().next() {
        Some(quote @ ('"' | '\'')) => value
            .strip_prefix(quote)
            .and_then(|tail| tail.split_once(quote))
            .map(|(_, rest)| rest)
            .unwrap_or_default(),
        _ => take_while(value, |c| !c.is_whitespace() && c != '>').1,
    }
}

fn take_while(source: &str, keep: impl Fn(char) -> bool) -> (&str, &str) {
    source.find(|c| !keep(c)).and_then(|len| source.split_at_checked(len)).unwrap_or((source, ""))
}
