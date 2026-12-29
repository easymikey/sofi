//! Fold numeric and string side-effect-free declaration expressions.

use std::{borrow::Cow, fmt::Write as _};

use oxc_allocator::{Allocator, GetAllocator};
use oxc_ast::{
    ast::{
        BinaryOperator, Expression, IdentifierReference, TemplateLiteral, UnaryExpression,
        UnaryOperator,
    },
    builder::{AstBuilder, GetAstBuilder},
};
use oxc_ecmascript::{
    ConstantValue, GlobalContext, ToBoolean as _, ToInt32 as _, ToJsString as _, ToNumber as _,
    ToUint32 as _,
    constant_evaluation::{ConstantEvaluation, ConstantEvaluationCtx},
    side_effects::{MayHaveSideEffectsContext, PropertyReadSideEffects},
};

struct FoldContext<'a>(AstBuilder<'a>);

impl<'a> GetAllocator<'a> for FoldContext<'a> {
    fn allocator(&self) -> &'a Allocator {
        self.0.allocator()
    }
}

impl<'a> GetAstBuilder<'a> for FoldContext<'a> {
    type Builder = AstBuilder<'a>;

    fn builder(&self) -> &Self::Builder {
        &self.0
    }
}

impl<'a> GlobalContext<'a> for FoldContext<'a> {
    fn is_global_reference(&self, _: &IdentifierReference<'a>) -> bool {
        false
    }
}

impl<'a> MayHaveSideEffectsContext<'a> for FoldContext<'a> {
    fn annotations(&self) -> bool {
        false
    }

    fn manual_pure_functions(&self, _: &Expression<'_>) -> bool {
        false
    }

    fn property_read_side_effects(&self) -> PropertyReadSideEffects {
        PropertyReadSideEffects::All
    }

    fn unknown_global_side_effects(&self) -> bool {
        true
    }
}

impl<'a> ConstantEvaluationCtx<'a> for FoldContext<'a> {}

pub(crate) fn unary_literal(
    allocator: &Allocator,
    expression: &UnaryExpression<'_>,
) -> Option<f64> {
    let Expression::NumericLiteral(_) = &expression.argument else { return None };
    expression.evaluate_value(&FoldContext(AstBuilder::new(allocator)))?.into_number()
}

const MAX_FOLD_DEPTH: u8 = 48;

pub(crate) fn evaluate(
    allocator: &Allocator,
    expression: &Expression<'_>,
    resolve_reference: impl Fn(&Expression<'_>) -> Option<f64>,
) -> Option<f64> {
    fold_numeric(
        &FoldContext(AstBuilder::new(allocator)),
        expression,
        &resolve_reference,
        MAX_FOLD_DEPTH,
    )
}

/// Folds pure string literals, template literals, and `+` concatenations of pure
/// literals via Oxc constant evaluation, returning `None` for non-string or
/// potentially side-effectful expressions.
pub(crate) fn evaluate_string(
    allocator: &Allocator,
    expression: &Expression<'_>,
) -> Option<String> {
    let context = FoldContext(AstBuilder::new(allocator));
    let folded = fold_constant(&context, expression, MAX_FOLD_DEPTH)?;
    folded.into_string().map(Cow::into_owned)
}

// Parsed declarations have no semantic reference IDs. Resolve earlier members before
// passing operands to Oxc, which can otherwise fold even effectful sequences.
fn fold_numeric(
    context: &FoldContext<'_>,
    expression: &Expression<'_>,
    resolve_reference: &impl Fn(&Expression<'_>) -> Option<f64>,
    budget: u8,
) -> Option<f64> {
    let remaining_depth = budget.checked_sub(1)?;
    let operand =
        |child: &Expression<'_>| fold_numeric(context, child, resolve_reference, remaining_depth);
    let expression = expression.without_parentheses();
    let value = if let Expression::NumericLiteral(number) = expression {
        number.value
    } else if let Expression::UnaryExpression(unary) = expression {
        unary_value(context, unary.operator, &ConstantValue::Number(operand(&unary.argument)?))?
            .into_number()?
    } else if let Expression::BinaryExpression(binary) = expression {
        arithmetic(binary.operator, operand(&binary.left)?, operand(&binary.right)?)?
    } else {
        resolve_reference(expression)?
    };
    value.is_finite().then_some(value)
}

fn arithmetic(op: BinaryOperator, left: f64, right: f64) -> Option<f64> {
    let value = match op {
        BinaryOperator::Addition => left + right,
        BinaryOperator::Subtraction => left - right,
        BinaryOperator::Multiplication => left * right,
        BinaryOperator::Division => left / right,
        BinaryOperator::Remainder => left % right,
        BinaryOperator::Exponential => left.powf(right),
        BinaryOperator::ShiftLeft => f64::from(left.to_int_32().wrapping_shl(right.to_uint_32())),
        BinaryOperator::ShiftRight => f64::from(left.to_int_32().wrapping_shr(right.to_uint_32())),
        BinaryOperator::ShiftRightZeroFill => {
            f64::from(left.to_uint_32().wrapping_shr(right.to_uint_32()))
        }
        BinaryOperator::BitwiseOR => f64::from(left.to_int_32() | right.to_int_32()),
        BinaryOperator::BitwiseAnd => f64::from(left.to_int_32() & right.to_int_32()),
        BinaryOperator::BitwiseXOR => f64::from(left.to_int_32() ^ right.to_int_32()),
        BinaryOperator::Equality
        | BinaryOperator::Inequality
        | BinaryOperator::StrictEquality
        | BinaryOperator::StrictInequality
        | BinaryOperator::LessThan
        | BinaryOperator::LessEqualThan
        | BinaryOperator::GreaterThan
        | BinaryOperator::GreaterEqualThan
        | BinaryOperator::In
        | BinaryOperator::Instanceof => return None,
    };
    Some(value)
}

fn unary_value<'a>(
    ctx: &FoldContext<'a>,
    op: UnaryOperator,
    value: &ConstantValue<'a>,
) -> Option<ConstantValue<'a>> {
    Some(match op {
        UnaryOperator::UnaryPlus => ConstantValue::Number(value.to_number(ctx)?),
        UnaryOperator::UnaryNegation => ConstantValue::Number(-value.to_number(ctx)?),
        UnaryOperator::LogicalNot => ConstantValue::Boolean(!value.to_boolean(ctx)?),
        UnaryOperator::BitwiseNot => {
            ConstantValue::Number(f64::from(!value.to_number(ctx)?.to_int_32()))
        }
        UnaryOperator::Void => ConstantValue::Undefined,
        UnaryOperator::Typeof | UnaryOperator::Delete => return None,
    })
}

fn fold_constant<'a>(
    ctx: &FoldContext<'a>,
    expression: &'a Expression<'a>,
    budget: u8,
) -> Option<ConstantValue<'a>> {
    let depth = budget.checked_sub(1)?;
    let expression = expression.without_parentheses();
    if let Expression::StringLiteral(lit) = expression {
        return (!lit.lone_surrogates)
            .then(|| ConstantValue::String(Cow::Borrowed(lit.value.as_str())));
    }
    if let Expression::NumericLiteral(lit) = expression {
        return Some(ConstantValue::Number(lit.value));
    }
    if let Expression::BooleanLiteral(lit) = expression {
        return Some(ConstantValue::Boolean(lit.value));
    }
    if let Expression::NullLiteral(_) = expression {
        return Some(ConstantValue::Null);
    }
    if let Expression::UnaryExpression(unary) = expression {
        return unary_value(ctx, unary.operator, &fold_constant(ctx, &unary.argument, depth)?);
    }
    if let Expression::BinaryExpression(binary) = expression {
        let left = fold_constant(ctx, &binary.left, depth)?;
        let right = fold_constant(ctx, &binary.right, depth)?;
        return binary_value(ctx, binary.operator, &left, &right);
    }
    if let Expression::TemplateLiteral(template) = expression {
        return fold_template(ctx, template, depth);
    }
    None
}

fn binary_value<'a>(
    ctx: &FoldContext<'a>,
    op: BinaryOperator,
    left: &ConstantValue<'a>,
    right: &ConstantValue<'a>,
) -> Option<ConstantValue<'a>> {
    if op == BinaryOperator::Addition && (left.is_string() || right.is_string()) {
        let mut text = left.to_js_string(ctx)?.into_owned();
        text.write_str(&right.to_js_string(ctx)?).ok()?;
        return Some(ConstantValue::String(Cow::Owned(text)));
    }
    arithmetic(op, left.to_number(ctx)?, right.to_number(ctx)?).map(ConstantValue::Number)
}

fn fold_template<'a>(
    ctx: &FoldContext<'a>,
    template: &'a TemplateLiteral<'a>,
    depth: u8,
) -> Option<ConstantValue<'a>> {
    let mut quasis =
        template.quasis.iter().map(|q| (!q.lone_surrogates).then_some(q.value.cooked).flatten());
    let mut text = quasis.next()??.as_str().to_owned();
    for (expr, tail) in template.expressions.iter().zip(quasis) {
        let value = fold_constant(ctx, expr, depth)?;
        text.write_str(&value.to_js_string(ctx)?).ok()?;
        text.write_str(tail?.as_str()).ok()?;
    }
    Some(ConstantValue::String(Cow::Owned(text)))
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    use crate::numbers::{evaluate, evaluate_string};

    // Compile the actual emitted routine with only the core prelude. Even an
    // intermediate format! or String would fail this consumer at compile time.
    #[cfg(feature = "build")]
    #[test]
    fn generated_numbers_round_trip_without_an_allocator() {
        use proc_macro2::{Delimiter, TokenStream, TokenTree};
        use proptest::{
            prelude::any,
            strategy::{Strategy as _, ValueTree as _},
            test_runner::TestRunner,
        };
        use sofi_test_common::fixture;

        let module = crate::maud::Elements::from_manifest_json(
            r#"{"modules":[{"path":"n.js","declarations":[{
            "name":"NumberBox","customElement":true,"tagName":"x-number",
            "attributes":[{"name":"amount","type":{"text":"number"}}]
        }]}]}"#,
        )
        .generate()
        .unwrap()
        .to_string();
        let tokens = module
            .parse::<TokenStream>()
            .unwrap()
            .into_iter()
            .skip_while(|t| !matches!(t, TokenTree::Ident(id) if id == "write_js_number"));
        let end = tokens
            .clone()
            .position(|t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace))
            .unwrap();
        let writer: TokenStream = tokens.take(end + 1).collect();
        let mut runner = TestRunner::deterministic();
        let bits =
            proptest::collection::vec(any::<u64>(), 2048).new_tree(&mut runner).unwrap().current();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("numbers.rs");
        let bin = dir.path().join("numbers");
        let source = format!(
            "#![no_std]
            fn {writer}
            const BITS: &[u64] = &{bits:?};
        "
        );
        fixture::write(&file, format!("{source}{NUMBER_CONSUMER}")).unwrap();
        let build = fixture::rustc().arg("--test").arg(file).arg("-o").arg(&bin).output().unwrap();
        assert!(build.status.success(), "{}", String::from_utf8(build.stderr).unwrap());
        let result = fixture::run_binary(&bin).unwrap();
        assert!(result.status.success(), "{}", String::from_utf8(result.stdout).unwrap());
    }

    #[cfg(feature = "build")]
    const NUMBER_CONSUMER: &str = r#"
        struct Buffer([u8; 32], usize);
        impl core::fmt::Write for Buffer {
            fn write_str(&mut self, text: &str) -> core::fmt::Result {
                let end = self.1 + text.len();
                self.0[self.1..end].copy_from_slice(text.as_bytes());
                self.1 = end;
                Ok(())
            }
        }
        #[test]
        fn round_trip() {
            let edges = [-0.0, 0.0, 1e-6, 1e21, f64::MAX, f64::MIN_POSITIVE,
                f64::from_bits(1), f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
            for value in edges.into_iter().chain(BITS.iter().copied().map(f64::from_bits)) {
                let mut out = Buffer([0; 32], 0);
                write_js_number(&mut out, value).unwrap();
                let text = core::str::from_utf8(&out.0[..out.1]).unwrap();
                if value.is_nan() { assert_eq!(text, "NaN"); }
                else if value == 0.0 { assert_eq!(text, "0"); }
                else if value.is_infinite() { assert_eq!(text, if value > 0.0 { "Infinity" } else { "-Infinity" }); }
                else {
                    assert_eq!(text.parse::<f64>().unwrap().to_bits(), value.to_bits());
                    assert_eq!(text.contains("e+"), value.abs() >= 1e21);
                    assert_eq!(text.contains("e-"), value.abs() < 1e-6);
                }
            }
        }
    "#;

    #[rstest::rstest]
    #[case::string_concat("'tui-' + 'button'", Some("tui-button"))]
    #[case::string_plus_number("'v' + 2", Some("v2"))]
    #[case::number_plus_string("1 + 2 + 'px'", Some("3px"))]
    #[case::string_plus_bool("'flag-' + true", Some("flag-true"))]
    #[case::string_plus_neg("'n' + -1", Some("n-1"))]
    #[case::template_expr("`tui-${1 + 1}`", Some("tui-2"))]
    #[case::template_nested("`a-${`b-${1 + 2}`}-${!false}`", Some("a-b-3-true"))]
    #[case::pure_numeric("1 + 2", None)]
    #[case::pure_boolean("!false", None)]
    #[case::identifier("foo + 'bar'", None)]
    #[case::template_identifier("`tui-${foo}`", None)]
    #[case::call("foo() + 'bar'", None)]
    #[case::member("obj.prop + 'bar'", None)]
    #[case::array("['a'] + 'b'", None)]
    #[case::object("{} + 'b'", None)]
    #[case::sequence("('a', 'b')", None)]
    fn folds_only_side_effect_free_string_expressions(
        #[case] source: &str,
        #[case] expected: Option<&str>,
    ) {
        let allocator = Allocator::default();
        let expr = Parser::new(&allocator, source, SourceType::ts()).parse_expression().unwrap();
        assert_eq!(evaluate_string(&allocator, &expr).as_deref(), expected);
    }

    #[test]
    fn numeric_evaluation_reuses_caller_allocator() {
        let allocator = Allocator::default();
        let expr = Parser::new(&allocator, "(1 << 4) + 2 ** 3", SourceType::ts())
            .parse_expression()
            .unwrap();
        assert_eq!(evaluate(&allocator, &expr, |_| None), Some(24.0));
    }
}
