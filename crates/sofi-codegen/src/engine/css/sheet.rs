//! Read declarations and theme selectors from CSS Syntax tokens; values are opaque.
use css_tokenize::Token;

use crate::engine::{Seen, record};

const MAX_DEPTH: usize = 64;

#[derive(Default)]
pub(in crate::engine::css) struct Vocabulary {
    pub(in crate::engine::css) tokens: Seen<String>,
    pub(in crate::engine::css) themes: Seen<(String, String)>,
}

pub(in crate::engine::css) fn parse(sheets: &[String]) -> Vocabulary {
    sheets.iter().map(String::as_str).fold(Vocabulary::default(), read_sheet)
}

fn custom_property(tokens: &[Token]) -> Option<&str> {
    let mut significant = tokens.iter().filter(|token| !matches!(token, Token::Whitespace));
    let Token::Ident(name) = significant.next()? else { return None };
    (name.starts_with("--") && name.len() > 2 && matches!(significant.next(), Some(Token::Colon)))
        .then_some(name)
}

fn opens_group(token: &Token) -> bool {
    matches!(token, Token::Function(_) | Token::OpenParen | Token::OpenSquare | Token::OpenCurly)
}

fn group_depth(depth: usize, token: &Token) -> usize {
    if opens_group(token) {
        return depth + 1;
    }
    if matches!(token, Token::CloseParen | Token::CloseSquare | Token::CloseCurly) {
        return depth.saturating_sub(1);
    }
    depth
}

#[derive(Default)]
struct Cursor {
    start: usize,
    rule_depth: usize,
    group_depth: usize,
}

fn read_sheet(vocabulary: Vocabulary, css: &str) -> Vocabulary {
    let tokens = css_tokenize::tokenize(css);
    let (_, vocabulary) = tokens.iter().enumerate().fold(
        (Cursor::default(), vocabulary),
        |(mut cursor, mut vocabulary), (index, token)| {
            let statement = tokens.get(cursor.start..index).unwrap_or_default();
            advance(&mut cursor, &mut vocabulary, token, statement);
            (cursor, vocabulary)
        },
    );
    vocabulary
}

fn advance(cursor: &mut Cursor, vocabulary: &mut Vocabulary, token: &Token, statement: &[Token]) {
    match (token, cursor.group_depth) {
        (Token::OpenCurly, 0) if custom_property(statement).is_none() => {
            selector(vocabulary, statement, cursor.rule_depth);
            cursor.rule_depth += 1;
            cursor.start += statement.len() + 1;
        }
        (Token::CloseCurly | Token::Semicolon | Token::Eof, 0) => {
            declaration(vocabulary, statement, cursor.rule_depth);
            cursor.rule_depth =
                cursor.rule_depth.saturating_sub(usize::from(matches!(token, Token::CloseCurly)));
            cursor.start += statement.len() + 1;
        }
        _ => cursor.group_depth = group_depth(cursor.group_depth, token),
    }
}

fn declaration(vocabulary: &mut Vocabulary, statement: &[Token], depth: usize) {
    if (1..=MAX_DEPTH).contains(&depth)
        && let Some(name) = custom_property(statement)
    {
        record(&mut vocabulary.tokens, name.to_owned());
    }
}

fn selector(vocabulary: &mut Vocabulary, statement: &[Token], depth: usize) {
    let first = statement.iter().find(|token| !matches!(token, Token::Whitespace));
    if depth >= MAX_DEPTH || matches!(first, Some(Token::AtKeyword(_))) {
        return;
    }
    statement.iter().fold((0, 0, false), |(ignored, parens, dot), token| {
        let ignored = ignored_depth(ignored, token, parens);
        record_theme(vocabulary, token, dot && ignored == 0);
        let next_dot = ignored == 0 && matches!(token, Token::Delim('.'));
        (ignored, group_depth(parens, token), next_dot)
    });
}

fn record_theme(vocabulary: &mut Vocabulary, token: &Token, dot: bool) {
    if dot
        && let Token::Ident(class) = token
        && let Some(name) = theme_name(class)
    {
        record(&mut vocabulary.themes, (name.to_owned(), class.clone()));
    }
}

fn ignored_depth(previous: usize, token: &Token, depth: usize) -> usize {
    if previous > 0 || ignore_group(token, depth) { group_depth(previous, token) } else { 0 }
}

fn ignore_group(token: &Token, depth: usize) -> bool {
    let Token::Function(name) = token else {
        return matches!(token, Token::OpenSquare | Token::OpenParen);
    };
    depth >= MAX_DEPTH
        || ![
            "is",
            "where",
            "has",
            "not",
            "host",
            "host-context",
            "slotted",
            "nth-child",
            "nth-last-child",
        ]
        .iter()
        .any(|f| name.eq_ignore_ascii_case(f))
}

fn theme_name(class: &str) -> Option<&str> {
    class.strip_prefix("theme-").filter(|v| !v.is_empty()).or_else(|| {
        let base = class.strip_suffix("ThemeClass")?;
        ["Day", "Night"].into_iter().find(|mode| base.ends_with(mode))
    })
}

/// These identifiers already start with `--`, so leading digits need no special case.
pub(in crate::engine::css) fn css_identifier(name: &str) -> String {
    if name.chars().all(ident_char) {
        return name.to_owned();
    }
    name.chars().map(escape_char).collect()
}

fn ident_char(ch: char) -> bool {
    !ch.is_ascii() || ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_')
}

fn escape_char(ch: char) -> String {
    if ident_char(ch) {
        return ch.to_string();
    }
    if ch.is_ascii_control() {
        return format!("\\{:x} ", u32::from(ch));
    }
    format!("\\{ch}")
}
