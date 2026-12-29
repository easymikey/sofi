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
    rule_depth: usize,
    group_depth: usize,
    statement: Statement,
}

// The first two significant tokens distinguish a custom property from a selector.
// Keep possible theme names until an opening brace confirms the selector.
#[derive(Default)]
struct Statement {
    head: Head,
    ignored: usize,
    dot: bool,
    themes: Seen<(String, String)>,
}

#[derive(Default)]
enum Head {
    #[default]
    Start,
    Name(String),
    Custom(String),
    Selector,
    Ignored,
}

fn read_sheet(mut vocabulary: Vocabulary, css: &str) -> Vocabulary {
    let mut cursor = Cursor::default();
    for token in css_tokenize::Tokenizer::new(css) {
        advance(&mut cursor, &mut vocabulary, token);
    }
    vocabulary
}

fn advance(cursor: &mut Cursor, vocabulary: &mut Vocabulary, token: Token) {
    match (token, cursor.group_depth) {
        (Token::OpenCurly, 0) if !matches!(cursor.statement.head, Head::Custom(_)) => {
            selector(vocabulary, std::mem::take(&mut cursor.statement));
            cursor.rule_depth += 1;
        }
        (end @ (Token::CloseCurly | Token::Semicolon | Token::Eof), 0) => {
            declaration(vocabulary, std::mem::take(&mut cursor.statement), cursor.rule_depth);
            cursor.rule_depth =
                cursor.rule_depth.saturating_sub(usize::from(matches!(end, Token::CloseCurly)));
        }
        (token, depth) => {
            cursor.group_depth = group_depth(depth, &token);
            read_token(&mut cursor.statement, token, depth, cursor.rule_depth);
        }
    }
}

fn declaration(vocabulary: &mut Vocabulary, statement: Statement, depth: usize) {
    if (1..=MAX_DEPTH).contains(&depth)
        && let Head::Custom(name) = statement.head
    {
        record(&mut vocabulary.tokens, name);
    }
}

fn selector(vocabulary: &mut Vocabulary, statement: Statement) {
    for theme in statement.themes {
        record(&mut vocabulary.themes, theme);
    }
}

fn read_token(statement: &mut Statement, token: Token, depth: usize, rule_depth: usize) {
    match (&mut statement.head, token) {
        (Head::Start | Head::Name(_), Token::Whitespace) | (Head::Ignored | Head::Custom(_), _) => {
        }
        (Head::Start, Token::AtKeyword(_)) => statement.head = Head::Ignored,
        (Head::Start, Token::Ident(name)) if name.starts_with("--") && name.len() > 2 => {
            statement.head = Head::Name(name);
        }
        (Head::Name(name), Token::Colon) => statement.head = Head::Custom(std::mem::take(name)),
        (Head::Start | Head::Name(_) | Head::Selector, token) if rule_depth < MAX_DEPTH => {
            statement.head = Head::Selector;
            read_selector(statement, token, depth);
        }
        (Head::Start | Head::Name(_) | Head::Selector, _) => statement.head = Head::Ignored,
    }
}

fn read_selector(statement: &mut Statement, token: Token, depth: usize) {
    statement.ignored = ignored_depth(statement.ignored, &token, depth);
    let after_dot = statement.dot && statement.ignored == 0;
    statement.dot = statement.ignored == 0 && matches!(token, Token::Delim('.'));
    if after_dot
        && let Token::Ident(class) = token
        && let Some(name) = theme_name(&class)
    {
        record(&mut statement.themes, (name.to_owned(), class));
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
    core::fmt::from_fn(|f| name.chars().try_for_each(|ch| escape_char(f, ch))).to_string()
}

fn escape_char(f: &mut core::fmt::Formatter<'_>, ch: char) -> core::fmt::Result {
    if ident_char(ch) {
        write!(f, "{ch}")
    } else if ch.is_ascii_control() {
        write!(f, "\\{:x} ", u32::from(ch))
    } else {
        write!(f, "\\{ch}")
    }
}

fn ident_char(ch: char) -> bool {
    !ch.is_ascii() || ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_')
}

#[cfg(test)]
mod tests {
    use crate::engine::css::sheet::parse;

    #[test]
    fn grouped_values_do_not_expose_nested_declarations_or_hide_the_next_sheet() {
        let styles = [
            r":root { --outer /**/ : { --inner: bad; }; --valid\2b name: var(--missing); }"
                .to_owned(),
            ":root { --incomplete: fn(".to_owned(),
            "@media screen { :root { --last: 2".to_owned(),
        ];
        assert_eq!(
            parse(&styles).tokens,
            ["--last", "--outer", "--valid+name"].map(str::to_owned).into()
        );
    }
}
