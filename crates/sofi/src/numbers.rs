//! Fold only numeric, side-effect-free declaration expressions.

use oxc_allocator::{Allocator, GetAllocator};
use oxc_ast::{
    ast::{
        BinaryExpression, BinaryOperator, Expression, IdentifierReference, NumberBase,
        UnaryExpression,
    },
    builder::{AstBuilder, GetAstBuilder},
};
use oxc_ecmascript::{
    GlobalContext,
    constant_evaluation::{ConstantEvaluation, ConstantEvaluationCtx},
    side_effects::{MayHaveSideEffectsContext, PropertyReadSideEffects},
};
use oxc_span::SPAN;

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

pub(crate) fn unary_literal(expression: &UnaryExpression<'_>) -> Option<f64> {
    let Expression::NumericLiteral(_) = &expression.argument else { return None };
    let arena = Allocator::new();
    expression.evaluate_value(&FoldContext(AstBuilder::new(&arena)))?.into_number()
}

const MAX_FOLD_DEPTH: u8 = 48;

pub(crate) fn evaluate(
    expression: &Expression<'_>,
    resolve_reference: impl Fn(&Expression<'_>) -> Option<f64>,
) -> Option<f64> {
    let arena = Allocator::new();
    fold_numeric(
        &FoldContext(AstBuilder::new(&arena)),
        expression,
        &resolve_reference,
        MAX_FOLD_DEPTH,
    )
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
