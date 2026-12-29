//! Native stylesheet minification and import-aware Lit template edits.

use cssparser::{ParseError, Parser, ParserInput, SourcePosition, Token};
use lightningcss::{
    error::{Error, MinifyErrorKind, ParserError, PrinterError},
    rules::{CssRule, CssRuleList},
    stylesheet::{MinifyOptions, ParserOptions, PrinterOptions, StyleSheet},
};
use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        Argument, CallExpression, Expression, ImportDeclaration, MemberExpression, TemplateElement,
        TemplateElementValue, TemplateLiteral,
    },
    builder::AstBuilder,
};
use oxc_semantic::Semantic;
use oxc_span::{SPAN, Span};

use crate::build::bundle::BundleError;

#[doc(hidden)]
#[derive(Debug, thiserror::Error)]
pub enum CssError {
    #[error("expected UTF-8: {0}")]
    Encoding(#[from] std::str::Utf8Error),
    #[error("{0}")]
    Syntax(String),
    #[error(transparent)]
    Minify(#[from] Error<MinifyErrorKind>),
    #[error(transparent)]
    Print(#[from] PrinterError),
}

impl CssError {
    pub(in crate::build::bundle) const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::Encoding(_) | Self::Syntax(_) | Self::Minify(_) | Self::Print(_) => "SOFI0003",
        }
    }
}

/// Minifies one UTF-8 stylesheet without resolving imports or rebasing URLs.
///
/// # Errors
///
/// Returns [`BundleError`] if decoding, parsing, minifying or printing fails.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), sofi::build::bundle::BundleError> {
/// let bytes = sofi::build::bundle::minify_css(b"body { margin: 0px; }")?;
/// assert_eq!(bytes, b"body{margin:0}");
/// # Ok(())
/// # }
/// ```
#[doc(hidden)]
pub fn minify_css(input: &[u8]) -> Result<Vec<u8>, BundleError> {
    let source = str::from_utf8(input).map_err(CssError::Encoding)?;
    Ok(minify_stylesheet(parse_stylesheet(source)?)?.into_bytes())
}

fn minify_stylesheet(mut sheet: StyleSheet<'_>) -> Result<String, CssError> {
    sheet.minify(MinifyOptions::default())?;
    print_stylesheet(&sheet)
}

fn print_stylesheet(sheet: &StyleSheet<'_>) -> Result<String, CssError> {
    Ok(sheet.to_css(PrinterOptions { minify: true, ..PrinterOptions::default() })?.code)
}

fn parse_stylesheet(source: &str) -> Result<StyleSheet<'_>, CssError> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut input = ParserInput::new(source);
    check_blocks(&mut Parser::new(&mut input), 0)
        .map_err(|e| syntax_error(e.kind, e.location.line, e.location.column))?;
    StyleSheet::parse(source, ParserOptions::default()).map_err(parse_error)
}

fn parse_error(err: Error<ParserError<'_>>) -> CssError {
    let Some(loc) = err.loc else { return CssError::Syntax(err.kind.to_string()) };
    syntax_error(err.kind, loc.line, loc.column)
}

fn syntax_error(message: impl std::fmt::Display, line: u32, column: u32) -> CssError {
    CssError::Syntax(format!("{message} at {}:{column}", u64::from(line) + 1))
}

// CSS normally closes open constructs at EOF; optimizing truncated input would silently repair it.
fn check_blocks<'i>(
    input: &mut Parser<'i, '_>,
    depth: u8,
) -> Result<SourcePosition, ParseError<'i, &'static str>> {
    if depth > 64 {
        return Err(input.new_custom_error("stylesheet nesting limit exceeded"));
    }
    while check_next_token(input, depth)? {}
    Ok(input.position())
}

fn check_next_token<'i>(
    input: &mut Parser<'i, '_>,
    depth: u8,
) -> Result<bool, ParseError<'i, &'static str>> {
    let start = input.position();
    let Ok(token) = input.next_including_whitespace_and_comments() else { return Ok(false) };
    if token.is_parse_error() {
        return Err(input.new_custom_error("invalid CSS token"));
    }
    let literal = matches!(token, Token::QuotedString(_) | Token::UnquotedUrl(_));
    if matches!(
        token,
        Token::Function(_)
            | Token::ParenthesisBlock
            | Token::CurlyBracketBlock
            | Token::SquareBracketBlock
    ) {
        check_nested_block(input, depth)?;
    } else if matches!(token, Token::Comment(_))
        && !input.slice_from(start).strip_prefix("/*").is_some_and(|s| s.ends_with("*/"))
    {
        return Err(input.new_custom_error("unterminated CSS comment"));
    } else if literal && !closed_literal(input.slice_from(start)) {
        return Err(input.new_custom_error("unterminated CSS string or URL"));
    }
    Ok(true)
}

fn closed_literal(raw: &str) -> bool {
    let end = raw.chars().next().filter(|ch| matches!(ch, '\'' | '"')).unwrap_or(')');
    let Some(body) = raw.strip_suffix(end) else { return false };
    !body.is_empty() && body.bytes().rev().take_while(|&b| b == b'\\').count().is_multiple_of(2)
}

fn check_nested_block<'i>(
    input: &mut Parser<'i, '_>,
    depth: u8,
) -> Result<(), ParseError<'i, &'static str>> {
    let end = input.parse_nested_block(|block| check_blocks(block, depth + 1))?;
    if end == input.position() {
        return Err(input.new_custom_error("unterminated CSS block"));
    }
    Ok(())
}

pub(in crate::build::bundle) fn is_lit_import(import: &ImportDeclaration<'_>) -> bool {
    !import.import_kind.is_type()
        && matches!(
            import.source.value.as_str(),
            "lit"
                | "lit/index.js"
                | "lit-element"
                | "lit-element/lit-element.js"
                | "lit-element/lib/css-tag.js"
                | "@lit/reactive-element"
                | "@lit/reactive-element/reactive-element.js"
                | "@lit/reactive-element/css-tag.js"
        )
}

fn lit_helper<'a>(semantic: &Semantic<'a>, expr: &Expression<'a>) -> Option<&'a str> {
    let mut tag = expr.get_inner_expression();
    while let Expression::SequenceExpression(sequence) = tag {
        tag = sequence.expressions.last()?.get_inner_expression();
    }
    let member = tag.get_member_expr();
    let ident = member.map(MemberExpression::object).unwrap_or(tag).get_identifier_reference()?;
    let symbol = semantic.scoping().get_reference(ident.reference_id.get()?).symbol_id()?;
    let binding = semantic.symbol_declaration(symbol);
    let import = semantic.nodes().parent_kind(binding.id()).as_import_declaration()?;
    if !is_lit_import(import) {
        return None;
    }
    if let Some(member) = member {
        binding.kind().as_import_namespace_specifier()?;
        return member.static_property_name();
    }
    let named = binding.kind().as_import_specifier()?;
    (!named.import_kind.is_type()).then_some(named.imported.name().as_str())
}

pub(in crate::build::bundle) fn minify_lit_css(
    semantic: &Semantic<'_>,
    mut edit: impl FnMut(Span, String),
) {
    for node in semantic.nodes().iter() {
        minify_node(semantic, node.kind(), &mut edit);
    }
}

fn minify_node(semantic: &Semantic<'_>, node: AstKind<'_>, edit: &mut impl FnMut(Span, String)) {
    if let Some(tagged) = node.as_tagged_template_expression()
        && let Some(helper) = lit_helper(semantic, &tagged.tag)
        && (helper == "css" || (helper == "unsafeCSS" && tagged.quasi.expressions.is_empty()))
    {
        minify_template(&tagged.quasi, edit);
    } else if let Some(call) = node.as_call_expression()
        && lit_helper(semantic, &call.callee) == Some("unsafeCSS")
    {
        minify_unsafe_css(call, edit);
    }
}

fn minify_unsafe_css(call: &CallExpression<'_>, edit: &mut impl FnMut(Span, String)) {
    if let [Argument::StringLiteral(literal)] = call.arguments.as_slice()
        && !literal.lone_surrogates
        && let Some(css) = minify_lit_stylesheet(literal.value.as_str())
        && let Ok(quoted) = serde_json::to_string(&css)
    {
        edit(literal.span, quoted);
    } else if let [Argument::TemplateLiteral(template)] = call.arguments.as_slice()
        && template.expressions.is_empty()
    {
        minify_template(template, edit);
    }
}

fn minify_lit_stylesheet(source: &str) -> Option<String> {
    // Whitespace and comments can be intentional fragments in unsafeCSS.
    let sheet = parse_stylesheet(source).ok()?;
    if sheet.rules.0.is_empty() {
        return None;
    }
    minify_stylesheet(sheet).ok().filter(|css| css != source)
}

fn minify_template(template: &TemplateLiteral<'_>, edit: &mut impl FnMut(Span, String)) {
    if template.quasis.iter().any(|q| q.lone_surrogates)
        || !template.expressions.iter().all(|expr| expr.get_identifier_reference().is_some())
    {
        return;
    }
    if let [only] = template.quasis.as_slice()
        && let Some(css) = only.value.cooked.as_deref().and_then(minify_lit_stylesheet)
    {
        edit(only.span, template_raw(&css));
    }
    if template.expressions.is_empty() {
        return;
    }
    let Some(parts) =
        template.quasis.iter().map(|q| q.value.cooked.as_deref()).collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let Some(css) = minify_blocks(&parts) else { return };
    let minified: Vec<_> = css.split(SLOT).collect();
    if minified.len() != template.quasis.len() {
        return;
    }
    // Editing only the quasis leaves expression evaluation and Oxc's live binding edits intact.
    for (quasi, replacement) in template.quasis.iter().zip(minified) {
        edit(quasi.span, template_raw(replacement));
    }
}

fn template_raw(css: &str) -> String {
    let arena = Allocator::default();
    let value = TemplateElementValue { raw: css.into(), cooked: None };
    let element = TemplateElement::new_escape_raw(SPAN, value, true, &AstBuilder::new(&arena));
    element.value.raw.as_str().to_owned()
}

const SLOT: &str = "@--sofi-lit-slot;";

fn minify_blocks(parts: &[&str]) -> Option<String> {
    if parts.iter().any(|part| part.contains("--sofi-lit-slot") || part.contains('\\')) {
        return None;
    }
    let input = parts.join(SLOT);
    let sheet = parse_stylesheet(&input).ok()?;
    if standalone_slots(&sheet.rules) != parts.len().checked_sub(1)? {
        return None;
    }
    // Only compact the printed syntax: merging layers or rules could move a runtime insertion.
    print_stylesheet(&sheet).ok()
}

fn standalone_slots(rules: &CssRuleList<'_>) -> usize {
    if let [CssRule::Unknown(rule)] = rules.0.as_slice()
        && rule.name == "--sofi-lit-slot"
        && rule.prelude.0.is_empty()
        && rule.block.is_none()
    {
        return 1;
    }
    rules.0.iter().map(nested_slots).sum()
}

fn nested_slots(rule: &CssRule<'_>) -> usize {
    if let CssRule::LayerBlock(group) = rule {
        return standalone_slots(&group.rules);
    }
    if let CssRule::Media(group) = rule {
        return standalone_slots(&group.rules);
    }
    if let CssRule::Supports(group) = rule {
        return standalone_slots(&group.rules);
    }
    if let CssRule::Container(group) = rule {
        return standalone_slots(&group.rules);
    }
    0
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;
    use rstest::rstest;
    use sofi_test_common::fixture;

    use crate::build::bundle::{BundleError, PackageRegistry, bundle_esm, minify_css};

    proptest::proptest! {
        #[test]
        fn minification_is_idempotent(
            rules in proptest::collection::vec(("[a-z]{1,6}", 0..500_u16, 0..=0x00ff_ffff_u32), 1..8)
        ) {
            use std::fmt::Write as _;
            let source = rules.iter().fold(String::new(), |mut css, (selector, size, color)| {
                writeln!(css, ".{selector} {{ margin: {size}px; color: #{color:06x}; }}").unwrap();
                css
            });
            let minified = minify_css(source.as_bytes()).unwrap();
            proptest::prop_assert!(!minified.is_empty());
            proptest::prop_assert_eq!(minify_css(&minified).unwrap(), minified);
        }
    }

    fn bundle(source: &str) -> String {
        let directory = tempfile::tempdir().unwrap();
        let app = directory.path().join("app");
        let lit = directory.path().join("lit");
        let exports = "export const css = globalThis.tag, unsafeCSS = globalThis.unsafeTag;";
        fixture::create_dir(&app).unwrap();
        fixture::create_dir(&lit).unwrap();
        fixture::write(app.join("package.json"), r#"{"name":"app","main":"index.js"}"#).unwrap();
        fixture::write(app.join("index.js"), source).unwrap();
        fixture::write(app.join("other.js"), exports).unwrap();
        fixture::write(lit.join("package.json"), r#"{"name":"lit","main":"index.js"}"#).unwrap();
        fixture::write(lit.join("index.js"), exports).unwrap();
        let registry = PackageRegistry::new(&[], &[app, lit]).unwrap();
        let code = bundle_esm(&registry, &["app".to_owned()]).unwrap().code;
        let arena = Allocator::default();
        let parsed = Parser::new(&arena, &code, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "{:?}\n{code}", parsed.diagnostics);
        code
    }

    #[test]
    fn native_minification_optimizes_complete_rules_without_resolving_assets() {
        let input = br#"@import "./theme.css";
            :host { margin: 0px 0px; color: #ff0000; background-image: url(../img/check.svg); }
            :host :hover { width: calc(100% - 8px); }"#;
        let css = String::from_utf8(minify_css(input).unwrap()).unwrap();
        assert!(css.contains("./theme.css") && css.contains("../img/check.svg"), "{css}");
        assert!(css.contains("margin:0") && css.contains("color:red"), "{css}");
        assert!(css.contains(":host :hover{width:calc(100% - 8px)}"), "{css}");
        assert_eq!(minify_css(css.as_bytes()).unwrap(), css.as_bytes());
    }

    #[test]
    fn rejects_non_utf8_and_excessive_nesting() {
        let deep = format!("{}body {{ color: red; }}{}", "@layer {".repeat(256), "}".repeat(256));
        assert!(matches!(minify_css(&[0xff]), Err(BundleError::Css(_))));
        assert!(matches!(minify_css(deep.as_bytes()), Err(BundleError::Css(_))));
    }

    #[rstest]
    #[case::invalid_rule("  :host { display: block; } broken ")]
    #[case::unclosed_comment("  :host { color: red; } /* unfinished")]
    #[case::unclosed_block("  @media screen { :host { color: red; }")]
    #[case::unclosed_string("  @import 'unfinished.css")]
    #[case::unclosed_url("  @import url(unfinished.css")]
    #[case::bad_url("  :host { background: url(image name.png); }")]
    fn malformed_stylesheets_fail_explicit_minification_but_keep_lit_source(#[case] input: &str) {
        assert!(matches!(minify_css(input.as_bytes()), Err(BundleError::Css(_))));
        let js = bundle(&format!("import {{css}} from 'lit'; globalThis.sheet = css`{input}`;"));
        assert!(js.contains(input), "{js}");
    }

    #[test]
    fn minifies_aliased_lit_templates_and_whole_unsafe_css_strings() {
        let js = bundle(
            r#"import { css as sheet, unsafeCSS as trusted } from 'lit';
               globalThis.first = sheet` /* header */ :host { color: #ff0000; } `;
               globalThis.second = trusted("  :host { margin: 0px 0px; }  ");
               globalThis.fragment = trusted("  red  ");"#,
        );
        assert!(js.contains("`:host{color:red}`"), "{js}");
        assert!(js.contains(":host{margin:0}"), "{js}");
        assert!(js.contains("  red  "), "{js}");
    }

    #[test]
    fn escapes_css_strings_when_writing_javascript_template_source() {
        let js = bundle(
            r#"import * as lit from 'lit';
               globalThis.sheet = lit.css` :host::before { content: "\` \${literal} \\\\x"; } `;"#,
        );
        assert!(js.contains(r#":host:before{content:"\` \${literal} \\\\x"}"#), "{js}");
    }

    #[test]
    fn preserves_dynamic_block_order_and_links_imports_inside_expressions() {
        let js = bundle(
            "import { css } from 'lit'; import { css as styles } from './other.js';\n\
             globalThis.sheet = css`\n\
               @layer { ${styles} }\n\
               @layer theme { @media screen { ${second} } }\n\
               @layer theme { ${third} }\n\
             `;",
        );
        assert!(js.contains("`@layer{${"), "{js}");
        assert!(
            js.contains("}@layer theme{@media screen{${second}}}@layer theme{${third}}`"),
            "{js}"
        );
        assert!(!js.contains("${styles}") && !js.contains("sofi-lit-slot"), "{js}");
    }

    #[rstest]
    #[case::value(" :host { padding: ${gap} 8px; } ")]
    #[case::selector(" ${prefix} :hover { color: blue; } ")]
    #[case::custom_property(" :host { --value: ${value}; } ")]
    #[case::declarations(" :host { ${styles} } ")]
    #[case::string(" :host { content: '${text}'; } ")]
    #[case::comment(" @layer { /* ${ignored} */ } ")]
    #[case::call(" @layer { ${compute()} } ")]
    #[case::adjacent(" ${a}   ${b} ")]
    #[case::collision(" @--sofi-lit-slot; @layer { ${styles} } ")]
    #[case::mixed(" @layer { ${styles} } :host { padding: ${gap}; } ")]
    fn leaves_uncertain_interpolation_intact(#[case] source: &str) {
        let js = bundle(&format!("import {{css}} from 'lit'; globalThis.sheet = css`{source}`;"));
        assert!(js.contains(&format!("`{source}`")), "{js}");
    }

    #[test]
    fn does_not_optimize_unrelated_imports_members_or_shadowed_names() {
        let js = bundle(
            r#"import { css } from 'lit';
               import { css as other, unsafeCSS } from './other.js';
               globalThis.first = other`  body { color: red; }  `;
               globalThis.second = util.css`  body { color: blue; }  `;
               globalThis.third = unsafeCSS("  body { color: green; }  ");
               globalThis.shadow = css => css`  body { color: pink; }  `;
               globalThis.control = css` body { color: black; } `;"#,
        );
        assert!(
            ["red", "blue", "green", "pink"]
                .iter()
                .all(|color| js.contains(&format!("  body {{ color: {color}; }}  "))),
            "{js}"
        );
        assert!(js.contains("`body{color:#000}`"), "{js}");
    }
}
