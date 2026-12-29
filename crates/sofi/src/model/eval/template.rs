//! Template literal expansion, coarse patterns and concrete string matching.

use oxc_ast::ast::{TSTemplateLiteralType, TemplateElement};

use crate::model::eval::{
    EvalScope, EvalState,
    expression::eval_ts_type,
    ir::{EvalType, EvalType::StringLit, finite_number, make_union},
};

const MAX_UNION_VARIANTS: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum HoleKind {
    String,
    Number,
    Boolean,
    Unknown,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(in crate::model::eval) struct TemplatePattern {
    quasis: Vec<String>,
    holes: Vec<HoleKind>,
}

pub(in crate::model::eval) fn evaluate<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    literal: &'a TSTemplateLiteralType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    // Evaluate every slot before applying precedence: each one charges the budget.
    let slots: Vec<EvalType<'a>> =
        literal.types.iter().map(|ty| eval_ts_type(scope, ty, state)).collect();
    if slots.iter().any(|slot| matches!(slot, EvalType::Never)) {
        return EvalType::Never;
    }
    if slots.iter().any(|slot| matches!(slot, EvalType::Cutoff)) {
        return EvalType::Cutoff;
    }
    if slots.iter().any(|slot| matches!(slot, EvalType::Unresolved)) {
        return EvalType::Unresolved;
    }
    expand_patterns(&literal.quasis, &slots)
        .unwrap_or_else(|| coarse_pattern(&literal.quasis, &slots))
}

fn coarse_pattern<'a>(quasis: &[TemplateElement<'_>], slots: &[EvalType<'a>]) -> EvalType<'a> {
    let quasis = quasis.iter().map(|elem| quasi_text(elem).to_owned()).collect();
    let holes = slots.iter().map(HoleKind::from).collect();
    EvalType::TemplatePattern(TemplatePattern { quasis, holes })
}

fn expand_patterns<'a>(
    quasis: &[TemplateElement<'_>],
    slots: &[EvalType<'a>],
) -> Option<EvalType<'a>> {
    let initial =
        TemplatePattern { quasis: vec![quasi_text(quasis.first()?).to_owned()], holes: Vec::new() };
    let patterns = slots.iter().enumerate().try_fold(vec![initial], |prefixes, (i, slot)| {
        expand_slot(prefixes, slot, quasi_text(quasis.get(i + 1)?))
    })?;
    Some(make_union(patterns.into_iter().map(EvalType::from)))
}

fn expand_slot(
    prefixes: Vec<TemplatePattern>,
    slot: &EvalType<'_>,
    suffix: &str,
) -> Option<Vec<TemplatePattern>> {
    if let Some(strings) = literal_values(slot) {
        return expand_literals(prefixes, &strings, suffix);
    }
    // Never was handled before folding, and make_union removes Never arms.
    let arms = if let EvalType::Union(union) = slot {
        union.items.as_slice()
    } else {
        core::slice::from_ref(slot)
    };
    // Mixed unions expand each boolean to two literals, not one hole.
    arms.iter().try_fold(MAX_UNION_VARIANTS, |remaining, arm| {
        let count = 1 + usize::from(matches!(arm, EvalType::Boolean));
        remaining.checked_sub(prefixes.len().saturating_mul(count))
    })?;
    Some(arms.iter().flat_map(|arm| append_slot_arm(&prefixes, arm, suffix)).collect())
}

fn expand_literals(
    mut prefixes: Vec<TemplatePattern>,
    strings: &[&str],
    suffix: &str,
) -> Option<Vec<TemplatePattern>> {
    if prefixes.len().saturating_mul(strings.len()) > MAX_UNION_VARIANTS {
        return None;
    }
    // With no fan-out, keep the prefix buffers across consecutive literal slots.
    if let [mid] = strings {
        prefixes.iter_mut().try_for_each(|pattern| extend_literal(pattern, mid, suffix))?;
        return Some(prefixes);
    }
    Some(
        prefixes
            .iter()
            .flat_map(|pattern| strings.iter().map(move |s| append_literal(pattern, s, suffix)))
            .collect(),
    )
}

fn extend_literal(pattern: &mut TemplatePattern, mid: &str, suffix: &str) -> Option<()> {
    let last = pattern.quasis.last_mut()?;
    *last += mid;
    *last += suffix;
    Some(())
}

fn append_slot_arm(
    prefixes: &[TemplatePattern],
    arm: &EvalType<'_>,
    suffix: &str,
) -> Vec<TemplatePattern> {
    if let Some(strings) = literal_values(arm) {
        return prefixes
            .iter()
            .flat_map(|pattern| strings.iter().map(move |s| append_literal(pattern, s, suffix)))
            .collect();
    }
    if let EvalType::TemplatePattern(inner) = arm {
        return prefixes.iter().map(|pattern| splice_pattern(pattern, inner, suffix)).collect();
    }
    let hole = HoleKind::from(arm);
    prefixes.iter().map(|pattern| append_hole(pattern, hole, suffix)).collect()
}

fn append_literal(pattern: &TemplatePattern, mid: &str, suffix: &str) -> TemplatePattern {
    let Some((last, head)) = pattern.quasis.split_last() else {
        return TemplatePattern {
            quasis: vec![format!("{mid}{suffix}")],
            holes: pattern.holes.clone(),
        };
    };
    TemplatePattern {
        quasis: head
            .iter()
            .cloned()
            .chain(core::iter::once(format!("{last}{mid}{suffix}")))
            .collect(),
        holes: pattern.holes.clone(),
    }
}

fn append_hole(pattern: &TemplatePattern, hole: HoleKind, suffix: &str) -> TemplatePattern {
    TemplatePattern {
        quasis: pattern.quasis.iter().cloned().chain(core::iter::once(suffix.to_owned())).collect(),
        holes: pattern.holes.iter().copied().chain(core::iter::once(hole)).collect(),
    }
}

fn splice_pattern(
    pattern: &TemplatePattern,
    inner: &TemplatePattern,
    suffix: &str,
) -> TemplatePattern {
    let Some((inner_first, inner_rest)) = inner.quasis.split_first() else {
        return append_literal(pattern, "", suffix);
    };
    let merged_prefix = append_literal(pattern, inner_first, "");
    let mut joined = TemplatePattern {
        quasis: merged_prefix.quasis.into_iter().chain(inner_rest.iter().cloned()).collect(),
        holes: merged_prefix.holes.into_iter().chain(inner.holes.iter().copied()).collect(),
    };
    if let Some(last) = joined.quasis.last_mut() {
        *last += suffix;
    }
    joined
}

impl From<TemplatePattern> for EvalType<'_> {
    fn from(pattern: TemplatePattern) -> Self {
        match pattern.holes.as_slice() {
            [] => Self::StringLit {
                value: pattern.quasis.into_iter().next().unwrap_or_default(),
                label: None,
            },
            _ => Self::TemplatePattern(pattern),
        }
    }
}

pub(in crate::model::eval) fn quasi_text<'a>(elem: &TemplateElement<'a>) -> &'a str {
    elem.value.cooked.as_ref().unwrap_or(&elem.value.raw).as_str()
}

impl From<&EvalType<'_>> for HoleKind {
    fn from(ty: &EvalType<'_>) -> Self {
        match ty {
            EvalType::String | StringLit { .. } | EvalType::TemplatePattern(_) => Self::String,
            EvalType::Number | EvalType::NumberLit { .. } => Self::Number,
            EvalType::Boolean | EvalType::BooleanLit(_) => Self::Boolean,
            EvalType::Never
            | EvalType::Null
            | EvalType::Undefined
            | EvalType::Any
            | EvalType::Unknown
            | EvalType::Unresolved
            | EvalType::Opaque
            | EvalType::Cutoff
            | EvalType::Symbol
            | EvalType::ObjectKeyword
            | EvalType::Function(_)
            | EvalType::Host(..)
            | EvalType::Union(_)
            | EvalType::Tuple(_)
            | EvalType::Array(_)
            | EvalType::Object(_) => Self::Unknown,
        }
    }
}

fn literal_values<'s>(ty: &'s EvalType<'_>) -> Option<Vec<&'s str>> {
    match ty {
        StringLit { value, .. } => Some(vec![value]),
        EvalType::NumberLit { text, .. } => Some(vec![text]),
        EvalType::Boolean => Some(vec!["true", "false"]),
        EvalType::BooleanLit(true) => Some(vec!["true"]),
        EvalType::BooleanLit(false) => Some(vec!["false"]),
        EvalType::Null => Some(vec!["null"]),
        EvalType::Undefined => Some(vec!["undefined"]),
        EvalType::Union(union) => {
            let expanded = union.items.iter().map(literal_values).collect::<Option<Vec<_>>>()?;
            Some(expanded.into_iter().flatten().collect())
        }
        EvalType::Never
        | EvalType::Any
        | EvalType::Unknown
        | EvalType::Unresolved
        | EvalType::Opaque
        | EvalType::Cutoff
        | EvalType::String
        | EvalType::Number
        | EvalType::Symbol
        | EvalType::ObjectKeyword
        | EvalType::Function(..)
        | EvalType::Host(..)
        | EvalType::TemplatePattern(..)
        | EvalType::Tuple(..)
        | EvalType::Array(..)
        | EvalType::Object(..) => None,
    }
}

pub(in crate::model::eval) fn matches(text: &str, pattern: &TemplatePattern) -> bool {
    let Some((first, rest_quasis)) = pattern.quasis.split_first() else {
        return false;
    };
    let Some(remaining) = text.strip_prefix(first) else {
        return false;
    };
    let Some((last, holes)) = pattern.holes.split_last() else { return remaining.is_empty() };
    let Some((suffix, separators)) = rest_quasis.split_last() else { return false };
    let Some(inner) = remaining.strip_suffix(suffix) else { return false };
    holes
        .iter()
        .zip(separators)
        .try_fold(inner, |rest, (hole, separator)| match_hole(rest, *hole, separator))
        .is_some_and(|tail| accepts(*last, tail))
}

fn match_hole<'s>(rest: &'s str, hole: HoleKind, separator: &str) -> Option<&'s str> {
    let (chunk, tail) = if separator.is_empty() { (rest, "") } else { rest.split_once(separator)? };
    accepts(hole, chunk).then_some(tail)
}

fn accepts(hole: HoleKind, chunk: &str) -> bool {
    match hole {
        HoleKind::String | HoleKind::Unknown => true,
        HoleKind::Number => finite_number(chunk).is_some(),
        HoleKind::Boolean => matches!(chunk, "true" | "false"),
    }
}
