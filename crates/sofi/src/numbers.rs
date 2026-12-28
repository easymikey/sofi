//! Fold numeric and string side-effect-free declaration expressions.

use std::borrow::Cow;

use oxc_allocator::{Allocator, CloneIn, GetAllocator, Vec as ArenaVec};
use oxc_ast::{
    ast::{
        BinaryExpression, BinaryOperator, Expression, IdentifierReference, NumberBase,
        TemplateLiteral, UnaryExpression, UnaryOperator,
    },
    builder::{AstBuilder, GetAstBuilder},
};
use oxc_ecmascript::{
    ConstantValue, GlobalContext,
    constant_evaluation::{ConstantEvaluation, ConstantEvaluationCtx},
    side_effects::{MayHaveSideEffectsContext, PropertyReadSideEffects},
};
use oxc_span::{SPAN, Span};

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
    folded.evaluate_value(&context)?.into_string().map(Cow::into_owned)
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
    let literal =
        |value| Expression::new_numeric_literal(SPAN, value, None, NumberBase::Float, context);
    let expression = expression.without_parentheses();
    let value = if let Expression::NumericLiteral(number) = expression {
        number.value
    } else if let Expression::UnaryExpression(unary) = expression {
        let folded = UnaryExpression::new(
            unary.span,
            unary.operator,
            literal(operand(&unary.argument)?),
            context,
        );
        folded.evaluate_value(context)?.into_number()?
    } else if let Expression::BinaryExpression(binary) = expression
        && binary.operator == BinaryOperator::Exponential
    {
        // Oxc skips large or fractional powers to save emitted bytes. Both inputs are finite.
        operand(&binary.left)?.powf(operand(&binary.right)?)
    } else if let Expression::BinaryExpression(binary) = expression
        && binary.operator.is_numeric_or_string_binary_operator()
    {
        let folded = BinaryExpression::new(
            binary.span,
            literal(operand(&binary.left)?),
            binary.operator,
            literal(operand(&binary.right)?),
            context,
        );
        folded.evaluate_value(context)?.into_number()?
    } else {
        resolve_reference(expression)?
    };
    value.is_finite().then_some(value)
}

fn clone_string_literal<'a>(
    context: &FoldContext<'a>,
    lit: &oxc_ast::ast::StringLiteral<'_>,
) -> Option<Expression<'a>> {
    if lit.lone_surrogates {
        return None;
    }
    let value = context.allocator().alloc_str(lit.value.as_str());
    Some(Expression::new_string_literal(lit.span, value, None, context))
}

fn fold_constant<'a>(
    context: &FoldContext<'a>,
    expression: &Expression<'_>,
    budget: u8,
) -> Option<Expression<'a>> {
    let remaining_depth = budget.checked_sub(1)?;
    let expression = expression.without_parentheses();
    if let Expression::StringLiteral(lit) = expression {
        return clone_string_literal(context, lit);
    }
    if let Expression::NumericLiteral(lit) = expression {
        return Some(Expression::new_numeric_literal(
            lit.span,
            lit.value,
            None,
            NumberBase::Float,
            context,
        ));
    }
    if let Expression::BooleanLiteral(lit) = expression {
        return Some(Expression::new_boolean_literal(lit.span, lit.value, context));
    }
    if let Expression::NullLiteral(lit) = expression {
        return Some(Expression::new_null_literal(lit.span, context));
    }
    if let Expression::UnaryExpression(unary) = expression {
        return fold_unary(context, unary, remaining_depth);
    }
    if let Expression::BinaryExpression(binary) = expression {
        return fold_binary(context, binary, remaining_depth);
    }
    if let Expression::TemplateLiteral(template) = expression {
        return fold_template(context, template, remaining_depth);
    }
    None
}

fn fold_unary<'a>(
    context: &FoldContext<'a>,
    unary: &UnaryExpression<'_>,
    budget: u8,
) -> Option<Expression<'a>> {
    if !matches!(
        unary.operator,
        UnaryOperator::UnaryPlus
            | UnaryOperator::UnaryNegation
            | UnaryOperator::LogicalNot
            | UnaryOperator::BitwiseNot
            | UnaryOperator::Void
    ) {
        return None;
    }
    let argument = fold_constant(context, &unary.argument, budget)?;
    let value = UnaryExpression::new(unary.span, unary.operator, argument, context)
        .evaluate_value(context)?;
    constant_to_expr(unary.span, value, context)
}

fn fold_binary<'a>(
    context: &FoldContext<'a>,
    binary: &BinaryExpression<'_>,
    budget: u8,
) -> Option<Expression<'a>> {
    let left = fold_constant(context, &binary.left, budget)?;
    let right = fold_constant(context, &binary.right, budget)?;
    if binary.operator == BinaryOperator::Exponential {
        let base = left.evaluate_value(context)?.into_number()?;
        let exp = right.evaluate_value(context)?.into_number()?;
        return Some(Expression::new_numeric_literal(
            binary.span,
            base.powf(exp),
            None,
            NumberBase::Float,
            context,
        ));
    }
    if !binary.operator.is_numeric_or_string_binary_operator() {
        return None;
    }
    let value = BinaryExpression::new(binary.span, left, binary.operator, right, context)
        .evaluate_value(context)?;
    constant_to_expr(binary.span, value, context)
}

fn fold_template<'a>(
    context: &FoldContext<'a>,
    template: &TemplateLiteral<'_>,
    budget: u8,
) -> Option<Expression<'a>> {
    if template.quasis.iter().any(|q| q.lone_surrogates || q.value.cooked.is_none()) {
        return None;
    }
    let expressions = template
        .expressions
        .iter()
        .map(|expr| fold_constant(context, expr, budget))
        .collect::<Option<Vec<_>>>()?;
    let quasis = ArenaVec::from_iter_in(
        template.quasis.iter().map(|quasi| quasi.clone_in(context.allocator())),
        context,
    );
    let exprs = ArenaVec::from_iter_in(expressions, context);
    let folded = Expression::new_template_literal(template.span, quasis, exprs, context);
    let text = folded.evaluate_value_to_string(context)?;
    let allocated = context.allocator().alloc_str(text.as_ref());
    Some(Expression::new_string_literal(template.span, allocated, None, context))
}

fn constant_to_expr<'a>(
    span: Span,
    value: ConstantValue<'a>,
    context: &FoldContext<'a>,
) -> Option<Expression<'a>> {
    match value {
        ConstantValue::Number(num) => {
            Some(Expression::new_numeric_literal(span, num, None, NumberBase::Float, context))
        }
        ConstantValue::String(text) => {
            let allocated = context.allocator().alloc_str(text.as_ref());
            Some(Expression::new_string_literal(span, allocated, None, context))
        }
        ConstantValue::Boolean(flag) => Some(Expression::new_boolean_literal(span, flag, context)),
        ConstantValue::Null => Some(Expression::new_null_literal(span, context)),
        ConstantValue::Undefined => Some(Expression::new_unary_expression(
            span,
            UnaryOperator::Void,
            Expression::new_numeric_literal(span, 0.0, None, NumberBase::Float, context),
            context,
        )),
        ConstantValue::BigInt(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    use crate::numbers::{evaluate, evaluate_string};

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
