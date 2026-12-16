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

struct Context<'a>(AstBuilder<'a>);

impl<'a> GetAllocator<'a> for Context<'a> {
    fn allocator(&self) -> &'a Allocator {
        self.0.allocator()
    }
}

impl<'a> GetAstBuilder<'a> for Context<'a> {
    type Builder = AstBuilder<'a>;

    fn builder(&self) -> &Self::Builder {
        &self.0
    }
}

impl<'a> GlobalContext<'a> for Context<'a> {
    fn is_global_reference(&self, _: &IdentifierReference<'a>) -> bool {
        false
    }
}

impl<'a> MayHaveSideEffectsContext<'a> for Context<'a> {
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

impl<'a> ConstantEvaluationCtx<'a> for Context<'a> {}

pub(crate) fn unary(unary: &UnaryExpression<'_>) -> Option<f64> {
    let Expression::NumericLiteral(_) = &unary.argument else { return None };
    let arena = Allocator::new();
    unary.evaluate_value(&Context(AstBuilder::new(&arena)))?.into_number()
}

pub(crate) fn constant(
    expr: &Expression<'_>,
    resolve: impl Fn(&Expression<'_>) -> Option<f64>,
) -> Option<f64> {
    let arena = Allocator::new();
    fold(&Context(AstBuilder::new(&arena)), expr, &resolve, 48)
}

// Parsed declarations have no semantic reference IDs. Resolve earlier members before
// passing operands to Oxc, which can otherwise fold even effectful sequences.
fn fold(
    ctx: &Context<'_>,
    expr: &Expression<'_>,
    resolve: &impl Fn(&Expression<'_>) -> Option<f64>,
    depth: u8,
) -> Option<f64> {
    let remaining = depth.checked_sub(1)?;
    let operand = |child: &Expression<'_>| fold(ctx, child, resolve, remaining);
    let literal =
        |value| Expression::new_numeric_literal(SPAN, value, None, NumberBase::Float, ctx);
    let expr = expr.without_parentheses();
    let value = if let Expression::NumericLiteral(n) = expr {
        n.value
    } else if let Expression::UnaryExpression(u) = expr {
        let unary = UnaryExpression::new(u.span, u.operator, literal(operand(&u.argument)?), ctx);
        unary.evaluate_value(ctx)?.into_number()?
    } else if let Expression::BinaryExpression(b) = expr
        && b.operator == BinaryOperator::Exponential
    {
        // Oxc skips large or fractional powers to save emitted bytes. Both inputs are finite.
        operand(&b.left)?.powf(operand(&b.right)?)
    } else if let Expression::BinaryExpression(b) = expr
        && b.operator.is_numeric_or_string_binary_operator()
    {
        let binary = BinaryExpression::new(
            b.span,
            literal(operand(&b.left)?),
            b.operator,
            literal(operand(&b.right)?),
            ctx,
        );
        binary.evaluate_value(ctx)?.into_number()?
    } else {
        resolve(expr)?
    };
    value.is_finite().then_some(value)
}
