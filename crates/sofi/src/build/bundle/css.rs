//! Conservative, lossless CSS minification for Lit `css` and `unsafeCSS` templates.

use std::{borrow::Cow, fmt::Write as _, ops::Range};

use css_tokenize::Token;
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, CallExpression, Expression, MemberExpression, Program, TaggedTemplateExpression,
    TemplateElement, TemplateLiteral,
};
use oxc_ast_visit::{VisitMut, walk_mut};

#[derive(Clone, Copy, PartialEq, Eq)]
enum LitCssHelper {
    Css,
    UnsafeCss,
}

#[derive(Clone, Copy)]
struct QuasiEdge {
    trim_start: bool,
    trim_end: bool,
}

impl QuasiEdge {
    const FULL: Self = Self { trim_start: true, trim_end: true };
}

struct LitCssMinifier<'a> {
    allocator: &'a Allocator,
}

/// Minifies CSS inside Lit `css` / `unsafeCSS` tagged templates and `unsafeCSS("...")` calls.
pub(in crate::build::bundle) fn minify_lit_css<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
) {
    LitCssMinifier { allocator }.visit_program(program);
}

impl<'a> VisitMut<'a> for LitCssMinifier<'a> {
    fn visit_tagged_template_expression(&mut self, it: &mut TaggedTemplateExpression<'a>) {
        visit_tagged_template(self, it);
    }

    fn visit_call_expression(&mut self, it: &mut CallExpression<'a>) {
        visit_call(self, it);
    }
}

fn visit_tagged_template<'a>(
    visitor: &mut LitCssMinifier<'a>,
    it: &mut TaggedTemplateExpression<'a>,
) {
    walk_mut::walk_tagged_template_expression(visitor, it);
    if lit_css_helper(&it.tag).is_some() {
        minify_template_literal(visitor.allocator, &mut it.quasi);
    }
}

fn visit_call<'a>(visitor: &mut LitCssMinifier<'a>, it: &mut CallExpression<'a>) {
    walk_mut::walk_call_expression(visitor, it);
    if lit_css_helper(&it.callee) == Some(LitCssHelper::UnsafeCss) {
        minify_unsafe_css_call(visitor.allocator, it);
    }
}

fn lit_css_helper(expr: &Expression<'_>) -> Option<LitCssHelper> {
    let inner = unwrap_tag_expr(expr);
    let name = if let Expression::Identifier(id) = inner {
        Some(id.name.as_str())
    } else {
        inner.get_member_expr().and_then(MemberExpression::static_property_name)
    };
    match name {
        Some("css") => Some(LitCssHelper::Css),
        Some("unsafeCSS") => Some(LitCssHelper::UnsafeCss),
        Some(_) | None => None,
    }
}

fn unwrap_tag_expr<'a>(mut expr: &'a Expression<'a>) -> &'a Expression<'a> {
    while let Some(last) = last_sequence_expr(expr.get_inner_expression()) {
        expr = last;
    }
    expr.get_inner_expression()
}

fn last_sequence_expr<'a>(expr: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
    let Expression::SequenceExpression(seq) = expr else {
        return None;
    };
    seq.expressions.last()
}

fn minify_unsafe_css_call<'a>(allocator: &'a Allocator, call: &mut CallExpression<'a>) {
    let [Argument::StringLiteral(lit)] = call.arguments.as_mut_slice() else {
        return;
    };
    let minified = minify_css_quasi(lit.value.as_str(), QuasiEdge::FULL);
    if minified != lit.value.as_str() {
        lit.value = allocator.alloc_str(&minified).into();
        lit.raw = None;
    }
}

fn minify_template_literal<'a>(allocator: &'a Allocator, template: &mut TemplateLiteral<'a>) {
    if template.quasis.iter().any(|quasi| quasi.value.cooked.is_none()) {
        return;
    }
    let total = template.quasis.len();
    for (idx, quasi) in template.quasis.iter_mut().enumerate() {
        let edge = QuasiEdge { trim_start: idx == 0, trim_end: idx + 1 == total };
        minify_one_quasi(allocator, quasi, edge);
    }
}

fn minify_one_quasi<'a>(
    allocator: &'a Allocator,
    quasi: &mut TemplateElement<'a>,
    edge: QuasiEdge,
) {
    let Some(cooked) = quasi.value.cooked.as_deref() else {
        return;
    };
    let minified = minify_css_quasi(cooked, edge);
    if minified == cooked {
        return;
    }
    let encoded = encode_template_raw(&minified);
    quasi.value.raw = allocator.alloc_str(&encoded).into();
    quasi.value.cooked = Some(allocator.alloc_str(&minified).into());
}

fn encode_template_raw(s: &str) -> Cow<'_, str> {
    if !s.contains(['\\', '`', '\r']) && !s.contains("${") {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        write_escaped_template_char(&mut out, ch, chars.peek().copied());
    }
    Cow::Owned(out)
}

fn write_escaped_template_char(out: &mut String, ch: char, next: Option<char>) {
    let escaped = match ch {
        '\\' => r"\\",
        '`' => r"\`",
        '\r' => r"\r",
        '$' if next == Some('{') => r"\$",
        _ => "",
    };
    if escaped.is_empty() {
        let () = write!(out, "{ch}").unwrap_or(());
    } else {
        let () = write!(out, "{escaped}").unwrap_or(());
    }
}

fn minify_css_quasi(input: &str, edge: QuasiEdge) -> String {
    let tokens: Vec<(Token, Range<usize>)> = css_tokenize::tokenize_with_spans(input).collect();
    if has_bailout_token(input, &tokens) {
        return input.to_owned();
    }
    let mut emitter = CssEmit::new(input, edge);
    for (idx, (token, range)) in tokens.iter().enumerate() {
        let after = tokens.get(idx + 1).map(|(next, _)| next);
        step_emit(&mut emitter, token, range, after);
    }
    finish_emit(emitter)
}

fn has_bailout_token(input: &str, tokens: &[(Token, Range<usize>)]) -> bool {
    if tokens.iter().any(|(token, _)| matches!(token, Token::BadString | Token::BadUrl)) {
        return true;
    }
    let last_end = tokens
        .iter()
        .rev()
        .find(|(token, _)| !matches!(token, Token::Eof))
        .map(|(_, range)| range.end)
        .unwrap_or(0);
    input.get(last_end..).is_some_and(has_unclosed_comment)
}

fn has_unclosed_comment(tail: &str) -> bool {
    let Some(open) = tail.rfind("/*") else {
        return false;
    };
    tail.get(open + 2..).is_none_or(|rest| !rest.contains("*/"))
}

struct CssEmit<'a> {
    input: &'a str,
    edge: QuasiEdge,
    out: String,
    prev: Option<(Token, Range<usize>)>,
    pending_ws: bool,
}

impl<'a> CssEmit<'a> {
    fn new(input: &'a str, edge: QuasiEdge) -> Self {
        Self { input, edge, out: String::with_capacity(input.len()), prev: None, pending_ws: false }
    }
}

fn step_emit(
    emitter: &mut CssEmit<'_>,
    token: &Token,
    range: &Range<usize>,
    after: Option<&Token>,
) {
    if matches!(token, Token::Eof) {
        return;
    }
    if matches!(token, Token::Whitespace) {
        emitter.pending_ws = true;
        return;
    }
    let slice = emitter.input.get(range.clone()).unwrap_or_default();
    if needs_separator(emitter, token, range, after) {
        let () = write!(emitter.out, " ").unwrap_or(());
    }
    let () = write!(emitter.out, "{slice}").unwrap_or(());
    emitter.prev = Some((token.clone(), range.clone()));
    emitter.pending_ws = false;
}

fn needs_separator(
    emitter: &CssEmit<'_>,
    curr: &Token,
    range: &Range<usize>,
    after: Option<&Token>,
) -> bool {
    let Some((prev_tok, prev_range)) = &emitter.prev else {
        return !emitter.edge.trim_start
            && needs_leading_space(curr, range.start, emitter.pending_ws);
    };
    if emitter.pending_ws {
        return should_keep_space(prev_tok, curr, after);
    }
    range.start > prev_range.end
        && comment_gap_needs_space(emitter.input, prev_range, range, (prev_tok, curr))
}

fn finish_emit(mut emitter: CssEmit<'_>) -> String {
    let Some((ref prev_tok, ref prev_range)) = emitter.prev else {
        return empty_quasi_gap(emitter.edge, emitter.input);
    };
    if !emitter.edge.trim_end
        && needs_trailing_space(prev_tok, prev_range.end, emitter.input.len(), emitter.pending_ws)
    {
        let () = write!(emitter.out, " ").unwrap_or(());
    }
    emitter.out
}

fn empty_quasi_gap(edge: QuasiEdge, input: &str) -> String {
    if !edge.trim_start && !edge.trim_end && !input.is_empty() {
        return " ".to_owned();
    }
    String::new()
}

fn needs_leading_space(curr: &Token, start: usize, pending_ws: bool) -> bool {
    if pending_ws {
        return !matches!(
            curr,
            Token::OpenCurly | Token::CloseCurly | Token::Semicolon | Token::Comma
        );
    }
    start > 0
        && !matches!(
            curr,
            Token::OpenCurly | Token::CloseCurly | Token::Semicolon | Token::Colon | Token::Comma
        )
}

fn needs_trailing_space(prev: &Token, prev_end: usize, input_len: usize, pending_ws: bool) -> bool {
    if pending_ws {
        return !matches!(
            prev,
            Token::OpenCurly | Token::CloseCurly | Token::Semicolon | Token::Comma
        );
    }
    prev_end < input_len
        && !matches!(
            prev,
            Token::OpenCurly | Token::CloseCurly | Token::Semicolon | Token::Colon | Token::Comma
        )
}

fn should_keep_space(prev: &Token, curr: &Token, after: Option<&Token>) -> bool {
    if matches!(prev, Token::Colon) {
        // Keep `--custom-prop: ;` valid instead of collapsing to `--custom-prop:;`.
        return matches!(curr, Token::Semicolon | Token::CloseCurly);
    }
    if matches!(prev, Token::OpenCurly | Token::CloseCurly | Token::Semicolon | Token::Comma)
        || matches!(curr, Token::OpenCurly | Token::CloseCurly | Token::Semicolon | Token::Comma)
    {
        return false;
    }
    if matches!(curr, Token::Colon) {
        // Preserve descendant combinator before pseudo-classes/elements (`.a :hover`, `.a ::before`).
        return matches!(after, Some(Token::Ident(_) | Token::Function(_) | Token::Colon));
    }
    true
}

fn comment_gap_needs_space(
    input: &str,
    prev_range: &Range<usize>,
    curr_range: &Range<usize>,
    (prev, curr): (&Token, &Token),
) -> bool {
    if is_punct(prev) || is_punct(curr) {
        return false;
    }
    let prev_slice = input.get(prev_range.clone()).unwrap_or_default();
    let curr_slice = input.get(curr_range.clone()).unwrap_or_default();
    let combined = format!("{prev_slice}{curr_slice}");
    let re_tokens = css_tokenize::tokenize(&combined);
    re_tokens.as_slice() != [prev.clone(), curr.clone(), Token::Eof]
}

fn is_punct(token: &Token) -> bool {
    matches!(
        token,
        Token::OpenCurly | Token::CloseCurly | Token::Semicolon | Token::Colon | Token::Comma
    )
}

#[cfg(test)]
mod tests {
    use proptest::{
        prelude::{Just, ProptestConfig, Strategy},
        prop_assert_eq, prop_oneof, proptest,
    };
    use rstest::rstest;
    use sofi_test_common::fixture;

    use crate::build::bundle::css::{QuasiEdge, minify_css_quasi};
    use crate::build::bundle::{
        link::{bundle_esm, minify_esm},
        registry::{PackageRegistry, canonicalize_or_keep},
    };

    fn edge_strategy() -> impl Strategy<Value = (bool, bool)> {
        (proptest::bool::ANY, proptest::bool::ANY)
    }

    fn arbitrary_utf8_strategy() -> impl Strategy<Value = String> {
        proptest::collection::vec(proptest::char::any(), 0..128)
            .prop_map(|chars| chars.into_iter().collect())
    }

    fn css_fragment_strategy() -> impl Strategy<Value = &'static str> {
        prop_oneof![
            Just(":host"),
            Just(".a"),
            Just(".b"),
            Just("#id"),
            Just("div"),
            Just("span"),
            Just(":hover"),
            Just("::before"),
            Just("@media screen and (min-width: 0)"),
            Just("width"),
            Just("color"),
            Just("margin"),
            Just("--empty"),
            Just("10px"),
            Just("0.5rem"),
            Just("calc(100% - 8px)"),
            Just("var(--x, 1px)"),
            Just("red"),
            Just("\"a : b /* keep */\""),
            Just("'quoted'"),
            Just("url(a.png)"),
            Just("/* comment */"),
            Just("/*c*/"),
            Just("/* unclosed"),
            Just(" "),
            Just("   "),
            Just("\n\t"),
            Just("{"),
            Just("}"),
            Just(":"),
            Just(";"),
            Just(","),
            Just(">"),
        ]
    }

    fn css_like_strategy() -> impl Strategy<Value = String> {
        proptest::collection::vec(css_fragment_strategy(), 0..24).prop_map(|parts| parts.concat())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn minify_css_quasi_is_idempotent_on_arbitrary_utf8(
            input in arbitrary_utf8_strategy(),
            (trim_start, trim_end) in edge_strategy(),
        ) {
            let edge = QuasiEdge { trim_start, trim_end };
            let once = minify_css_quasi(&input, edge);
            let twice = minify_css_quasi(&once, edge);
            prop_assert_eq!(twice, once);
        }

        #[test]
        fn minify_css_quasi_is_idempotent_on_css_like_inputs(
            input in css_like_strategy(),
            (trim_start, trim_end) in edge_strategy(),
        ) {
            let edge = QuasiEdge { trim_start, trim_end };
            let once = minify_css_quasi(&input, edge);
            let twice = minify_css_quasi(&once, edge);
            prop_assert_eq!(twice, once);
        }
    }

    #[rstest]
    #[case::host(
        "  :host {\n    display: inline-flex;\n    gap: 0.5rem;\n  }\n",
        ":host{display:inline-flex;gap:0.5rem;}"
    )]
    #[case::calc(
        "div { width: calc(100% - 8px); height: calc(100vh - var(--gap, 8px) * 2); }",
        "div{width:calc(100% - 8px);height:calc(100vh - var(--gap,8px) * 2);}"
    )]
    #[case::var_fallback(
        "output { color: var(--my-counter-color, inherit); padding: var(--x); }",
        "output{color:var(--my-counter-color,inherit);padding:var(--x);}"
    )]
    #[case::descendant_selectors(
        ".a   .b,\n.c > .d { margin: 0   auto; }",
        ".a .b,.c > .d{margin:0 auto;}"
    )]
    #[case::pseudo_descendant_vs_self(
        ".a :hover { color: red; } .a:hover { color: blue; } .a ::before { content: \"\"; }",
        ".a :hover{color:red;}.a:hover{color:blue;}.a ::before{content:\"\";}"
    )]
    #[case::comments_and_strings(
        "/* lead */\n.x /* mid */ .y { /* prop */ content: \"a : b /* keep */\"; color : /* v */ red ; } /* tail */",
        ".x .y{content:\"a : b /* keep */\";color:red;}"
    )]
    #[case::comment_token_boundary(
        "div/*c*/span { margin: 10px/*c*/20px; } .a/*c*/:hover { color: red; } @media screen and/*c*/(min-width: 0) {}",
        "div span{margin:10px 20px;}.a:hover{color:red;}@media screen and (min-width:0){}"
    )]
    #[case::empty_custom_property(
        ":host { --empty: ; --non-empty: 1px; }",
        ":host{--empty: ;--non-empty:1px;}"
    )]
    fn minifies_css_conservatively(#[case] input: &str, #[case] expected: &str) {
        assert_eq!(minify_css_quasi(input, QuasiEdge::FULL), expected);
    }

    #[test]
    fn minifies_lit_tagged_templates_and_unsafe_css_in_minify_esm() {
        let js = minify_esm(
            r#"
            import { css, unsafeCSS } from 'lit';
            export const a = css`
              /* header comment */
              :host {
                width: calc(100% - 8px);
                color: var(--x);
              }
              .a  .b { content: "a : b"; }
            `;
            export const b = css`
              :host {
                --t: ${unsafeCSS(x)};
                padding: ${p} 8px;
                margin: 4px ${m};
              }
            `;
            export const c = unsafeCSS("  :host {\n  display: block;\n}  ");
            export const other = html`  <div>  keep  </div>  `;
            "#,
        )
        .unwrap();
        assert!(
            js.contains(
                r#"`:host{width:calc(100% - 8px);color:var(--x);}.a .b{content:"a : b";}`"#
            ),
            "{js}"
        );
        assert!(!js.contains("header comment"), "{js}");
        assert!(js.contains("padding: ${p} 8px;") || js.contains("padding:${p} 8px;"), "{js}");
        assert!(js.contains("margin:4px ${m};"), "{js}");
        assert!(js.contains(":host{display:block;}"), "{js}");
        assert!(js.contains("<div>  keep  </div>"), "{js}");
    }

    #[test]
    fn minifies_aliased_lit_css_through_bundle_esm() {
        let tmp = tempfile::tempdir().unwrap();
        let root = canonicalize_or_keep(tmp.path());
        fixture::write(root.join("package.json"), r#"{"name":"lit-app","main":"index.js"}"#)
            .unwrap();
        fixture::write(
            root.join("lit.js"),
            "export const css = (s, ...v) => s.join(''); export const unsafeCSS = s => s;",
        )
        .unwrap();
        fixture::write(
            root.join("index.js"),
            "import { css as r, unsafeCSS } from './lit.js';\n\
             export const s1 = r`\n  /* note */\n  :host { width: calc(100% - 8px); color: var(--x); }\n  .a  .b { content: \"a : b\"; }\n`;\n\
             export const s2 = unsafeCSS(\"  :host { color: red; }  \");\n",
        )
        .unwrap();
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&root)).unwrap();
        let bundled = bundle_esm(&registry, &["lit-app".to_owned()]).unwrap().code;
        assert!(
            bundled.contains(
                r#":host{width:calc(100% - 8px);color:var(--x);}.a .b{content:"a : b";}"#
            ),
            "{bundled}"
        );
        assert!(bundled.contains(":host{color:red;}"), "{bundled}");
        assert!(!bundled.contains("note"), "{bundled}");
    }
    #[test]
    fn preserves_escapes_middle_quasi_gaps_and_bails_out_on_unclosed_comment() {
        let js = minify_esm(
            r#"
            export const escaped = css`
              .icon::before { content: "\\e001"; }
            `;
            export const spaced = css`${a}   ${b}`;
            export const taggedUnsafe = unsafeCSS`  :host { gap: 4px; }  `;
            export const unclosed = css`  :host { color: red; } /* unclosed`;
            "#,
        )
        .unwrap();
        assert!(js.contains(r#".icon::before{content:"\\e001";}"#), "{js}");
        assert!(js.contains("${a} ${b}"), "{js}");
        assert!(js.contains(":host{gap:4px;}"), "{js}");
        assert!(js.contains("/* unclosed"), "{js}");
    }
}
