//! Collect declarations and class selectors, not references inside property values.
use std::collections::BTreeSet;

use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, ParseError, Parser, ParserInput, ParserState,
    QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, StyleSheetParser, Token,
};

const MAX_NESTING: usize = 64;

#[derive(Default)]
pub(super) struct Vocabulary {
    depth: usize,
    pub(super) tokens: BTreeSet<String>,
    pub(super) themes: BTreeSet<(String, String)>,
}

pub(super) fn parse(sheets: &[String]) -> Vocabulary {
    let mut vocabulary = Vocabulary::default();
    for sheet in sheets {
        let mut input = ParserInput::new(sheet);
        let mut parser = Parser::new(&mut input);
        StyleSheetParser::new(&mut parser, &mut vocabulary).for_each(drop);
    }
    vocabulary
}

fn body(vocabulary: &mut Vocabulary, input: &mut Parser<'_, '_>) {
    // A package asset may contain arbitrarily deep nesting. Let cssparser skip the rest.
    if vocabulary.depth < MAX_NESTING {
        vocabulary.depth += 1;
        RuleBodyParser::new(input, vocabulary).for_each(drop);
        vocabulary.depth -= 1;
    } else {
        skip(input);
    }
}

fn classes<'i>(
    themes: &mut BTreeSet<(String, String)>,
    input: &mut Parser<'i, '_>,
    depth: usize,
) -> Result<'i, ()> {
    let mut dot = false;
    while let Ok(token) = input.next_including_whitespace() {
        remember_class(themes, dot, token);
        dot = matches!(token, Token::Delim('.'));
        let recurse = depth < MAX_NESTING
            && matches!(token, Token::Function(name) if selector_function(name));
        recurse
            .then(|| input.parse_nested_block(|inner| classes(themes, inner, depth + 1)))
            .transpose()?;
    }
    Ok(())
}

fn remember_class(themes: &mut BTreeSet<(String, String)>, dot: bool, token: &Token<'_>) {
    if dot
        && let Token::Ident(class) = token
        && let Some(name) = theme_name(class)
    {
        crate::claim(themes, (name.to_owned(), class.to_string()));
    }
}

fn skip(input: &mut Parser<'_, '_>) {
    while input.next().is_ok() {}
}

fn selector_function(name: &str) -> bool {
    ["is", "where", "has", "not", "host", "host-context", "slotted", "nth-child", "nth-last-child"]
        .iter()
        .any(|f| name.eq_ignore_ascii_case(f))
}

fn theme_name(class: &str) -> Option<&str> {
    class.strip_prefix("theme-").filter(|v| !v.is_empty()).or_else(|| {
        let base = class.strip_suffix("ThemeClass")?;
        ["Day", "Night"].into_iter().find(|mode| base.ends_with(mode))
    })
}

type Result<'i, T> = std::result::Result<T, ParseError<'i, ()>>;

impl<'i> DeclarationParser<'i> for Vocabulary {
    type Declaration = ();
    type Error = ();
    fn parse_value<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
        _: &ParserState,
    ) -> Result<'i, ()> {
        declaration(&mut self.tokens, &name, input)
    }
}

fn declaration<'i>(
    tokens: &mut BTreeSet<String>,
    name: &str,
    input: &mut Parser<'i, '_>,
) -> Result<'i, ()> {
    if name.starts_with("--") && name.len() > 2 {
        skip(input);
        crate::claim(tokens, name.to_owned());
    } else {
        // A nested type selector with a pseudo-class also starts with `ident :`.
        reject_rule_body(input)?;
    }
    Ok(())
}

fn reject_rule_body<'i>(input: &mut Parser<'i, '_>) -> Result<'i, ()> {
    let mut tokens =
        std::iter::from_fn(|| input.next().ok().map(|t| matches!(t, Token::CurlyBracketBlock)));
    if tokens.any(|block| block) { Err(input.new_custom_error(())) } else { Ok(()) }
}

impl RuleBodyItemParser<'_, (), ()> for Vocabulary {
    fn parse_declarations(&self) -> bool {
        true
    }
    fn parse_qualified(&self) -> bool {
        true
    }
}

impl<'i> AtRuleParser<'i> for Vocabulary {
    type Prelude = ();
    type AtRule = ();
    type Error = ();
    fn parse_prelude<'t>(&mut self, _: CowRcStr<'i>, input: &mut Parser<'i, 't>) -> Result<'i, ()> {
        skip(input);
        Ok(())
    }
    fn parse_block<'t>(
        &mut self,
        (): (),
        _: &ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<'i, ()> {
        body(self, input);
        Ok(())
    }
}

impl<'i> QualifiedRuleParser<'i> for Vocabulary {
    type Prelude = &'i str;
    type QualifiedRule = ();
    type Error = ();
    fn parse_prelude<'t>(&mut self, input: &mut Parser<'i, 't>) -> Result<'i, Self::Prelude> {
        let start = input.position();
        skip(input);
        Ok(input.slice_from(start))
    }
    fn parse_block<'t>(
        &mut self,
        prelude: Self::Prelude,
        _: &ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<'i, ()> {
        let mut selector = ParserInput::new(prelude);
        classes(&mut self.themes, &mut Parser::new(&mut selector), 0)?;
        body(self, input);
        Ok(())
    }
}
