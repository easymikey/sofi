//! Read declarations and theme selectors from CSS Syntax tokens; values are opaque.
use crate::engine::{Seen, record};
use css_tokenize::Token;

const MAX_DEPTH: usize = 64;

#[derive(Default)]
pub(in crate::engine::css) struct Vocabulary {
    pub(in crate::engine::css) tokens: Seen<String>,
    pub(in crate::engine::css) themes: Seen<(String, String)>,
}

pub(in crate::engine::css) fn parse(sheets: &[String]) -> Vocabulary {
    sheets.iter().map(String::as_str).fold(Vocabulary::default(), read_sheet)
}

fn property(tokens: &[Token]) -> Option<&str> {
    let mut significant = tokens.iter().filter(|t| !matches!(t, Token::Whitespace));
    let Token::Ident(name) = significant.next()? else { return None };
    (name.starts_with("--") && name.len() > 2 && matches!(significant.next(), Some(Token::Colon)))
        .then_some(name)
}

fn opening(t: &Token) -> bool {
    matches!(t, Token::Function(_) | Token::OpenParen | Token::OpenSquare | Token::OpenCurly)
}

fn group_depth(depth: usize, token: &Token) -> usize {
    if opening(token) {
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
    rules: usize,
    group: usize,
}

fn read_sheet(result: Vocabulary, css: &str) -> Vocabulary {
    let tokens = css_tokenize::tokenize(css);
    let (_, result) = tokens.iter().enumerate().fold(
        (Cursor::default(), result),
        |(mut cursor, mut result), (index, token)| {
            let statement = tokens.get(cursor.start..index).unwrap_or_default();
            advance(&mut cursor, &mut result, token, statement);
            (cursor, result)
        },
    );
    result
}

fn advance(cursor: &mut Cursor, result: &mut Vocabulary, token: &Token, statement: &[Token]) {
    match (token, cursor.group) {
        (Token::OpenCurly, 0) if property(statement).is_none() => {
            selector(result, statement, cursor.rules);
            cursor.rules += 1;
            cursor.start += statement.len() + 1;
        }
        (Token::CloseCurly | Token::Semicolon | Token::Eof, 0) => {
            declaration(result, statement, cursor.rules);
            cursor.rules =
                cursor.rules.saturating_sub(usize::from(matches!(token, Token::CloseCurly)));
            cursor.start += statement.len() + 1;
        }
        _ => cursor.group = group_depth(cursor.group, token),
    }
}

fn declaration(result: &mut Vocabulary, statement: &[Token], depth: usize) {
    if (1..=MAX_DEPTH).contains(&depth)
        && let Some(name) = property(statement)
    {
        record(&mut result.tokens, name.to_owned());
    }
}

fn selector(result: &mut Vocabulary, statement: &[Token], depth: usize) {
    let first = statement.iter().find(|t| !matches!(t, Token::Whitespace));
    if depth >= MAX_DEPTH || matches!(first, Some(Token::AtKeyword(_))) {
        return;
    }
    statement.iter().fold((0, 0, false), |(ignored, parens, dot), token| {
        let ignored = ignored_depth(ignored, token, parens);
        remember_class(result, token, dot && ignored == 0);
        let next_dot = ignored == 0 && matches!(token, Token::Delim('.'));
        (ignored, group_depth(parens, token), next_dot)
    });
}

fn remember_class(result: &mut Vocabulary, token: &Token, dot: bool) {
    if dot
        && let Token::Ident(class) = token
        && let Some(name) = theme_name(class)
    {
        record(&mut result.themes, (name.to_owned(), class.clone()));
    }
}

fn ignored_depth(previous: usize, token: &Token, depth: usize) -> usize {
    if previous > 0 || ignore_group(token, depth) { group_depth(previous, token) } else { 0 }
}

fn ignore_group(t: &Token, depth: usize) -> bool {
    let Token::Function(name) = t else {
        return matches!(t, Token::OpenSquare | Token::OpenParen);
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
