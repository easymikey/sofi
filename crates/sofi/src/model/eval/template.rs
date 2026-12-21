//! Template literal expansion, coarse patterns and concrete string matching.

use crate::model::eval::expression::eval_ts_type;
use crate::model::eval::ir::{EvalType, finite_number, make_union};
use crate::model::eval::{EvalScope, EvalState};
use oxc_ast::ast::{TSTemplateLiteralType, TemplateElement};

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

pub(in crate::model::eval) fn eval_tpl_lit<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    tpl: &'a TSTemplateLiteralType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    // Evaluate every slot before applying precedence: each one charges the budget.
    let slots: Vec<EvalType<'a>> =
        tpl.types.iter().map(|t| eval_ts_type(scope, t, state)).collect();
    if slots.iter().any(|s| matches!(s, EvalType::Never)) {
        return EvalType::Never;
    }
    if slots.iter().any(|s| matches!(s, EvalType::Cutoff)) {
        return EvalType::Cutoff;
    }
    if slots.iter().any(|s| matches!(s, EvalType::Unresolved)) {
        return EvalType::Unresolved;
    }
    fold_tpl_patterns(&tpl.quasis, &slots)
        .unwrap_or_else(|| coarse_tpl_pattern(&tpl.quasis, &slots))
}

fn coarse_tpl_pattern<'a>(quasis: &[TemplateElement<'_>], slots: &[EvalType<'a>]) -> EvalType<'a> {
    let quasis = quasis.iter().map(|elem| tpl_quasi_str(elem).to_owned()).collect();
    let holes = slots.iter().map(HoleKind::from).collect();
    EvalType::TemplatePattern(TemplatePattern { quasis, holes })
}

fn fold_tpl_patterns<'a>(
    quasis: &[TemplateElement<'_>],
    slots: &[EvalType<'a>],
) -> Option<EvalType<'a>> {
    let initial = TemplatePattern {
        quasis: vec![tpl_quasi_str(quasis.first()?).to_owned()],
        holes: Vec::new(),
    };
    let patterns = slots.iter().enumerate().try_fold(vec![initial], |acc, (i, slot)| {
        step_tpl_patterns(acc, slot, tpl_quasi_str(quasis.get(i + 1)?))
    })?;
    Some(make_union(patterns.into_iter().map(EvalType::from)))
}

fn step_tpl_patterns(
    acc: Vec<TemplatePattern>,
    slot: &EvalType<'_>,
    suffix: &str,
) -> Option<Vec<TemplatePattern>> {
    if let Some(strings) = tpl_slot_strings(slot) {
        return combine_tpl_strings(acc, &strings, suffix);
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
        remaining.checked_sub(acc.len().saturating_mul(count))
    })?;
    Some(arms.iter().flat_map(|arm| append_slot_arm(&acc, arm, suffix)).collect())
}

fn combine_tpl_strings(
    mut acc: Vec<TemplatePattern>,
    strings: &[&str],
    suffix: &str,
) -> Option<Vec<TemplatePattern>> {
    if acc.len().saturating_mul(strings.len()) > MAX_UNION_VARIANTS {
        return None;
    }
    // With no fan-out, keep the prefix buffers across consecutive literal slots.
    if let [mid] = strings {
        acc.iter_mut().try_for_each(|pat| extend_literal(pat, mid, suffix))?;
        return Some(acc);
    }
    Some(
        acc.iter()
            .flat_map(|pat| strings.iter().map(move |s| append_tpl_str(pat, s, suffix)))
            .collect(),
    )
}

fn extend_literal(pat: &mut TemplatePattern, mid: &str, suffix: &str) -> Option<()> {
    let last = pat.quasis.last_mut()?;
    *last += mid;
    *last += suffix;
    Some(())
}

fn append_slot_arm(
    acc: &[TemplatePattern],
    arm: &EvalType<'_>,
    suffix: &str,
) -> Vec<TemplatePattern> {
    if let Some(strings) = tpl_slot_strings(arm) {
        return acc
            .iter()
            .flat_map(|pat| strings.iter().map(move |s| append_tpl_str(pat, s, suffix)))
            .collect();
    }
    if let EvalType::TemplatePattern(inner) = arm {
        return acc.iter().map(|pat| splice_tpl_pattern(pat, inner, suffix)).collect();
    }
    let hole = HoleKind::from(arm);
    acc.iter().map(|pat| append_tpl_hole(pat, hole, suffix)).collect()
}

fn append_tpl_str(pat: &TemplatePattern, mid: &str, suffix: &str) -> TemplatePattern {
    let Some((last, head)) = pat.quasis.split_last() else {
        return TemplatePattern {
            quasis: vec![format!("{mid}{suffix}")],
            holes: pat.holes.clone(),
        };
    };
    TemplatePattern {
        quasis: head
            .iter()
            .cloned()
            .chain(core::iter::once(format!("{last}{mid}{suffix}")))
            .collect(),
        holes: pat.holes.clone(),
    }
}

fn append_tpl_hole(pat: &TemplatePattern, hole: HoleKind, suffix: &str) -> TemplatePattern {
    TemplatePattern {
        quasis: pat.quasis.iter().cloned().chain(core::iter::once(suffix.to_owned())).collect(),
        holes: pat.holes.iter().copied().chain(core::iter::once(hole)).collect(),
    }
}

fn splice_tpl_pattern(
    pat: &TemplatePattern,
    inner: &TemplatePattern,
    suffix: &str,
) -> TemplatePattern {
    let Some((inner_first, inner_rest)) = inner.quasis.split_first() else {
        return append_tpl_str(pat, "", suffix);
    };
    let merged_prefix = append_tpl_str(pat, inner_first, "");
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
    fn from(pat: TemplatePattern) -> Self {
        match pat.holes.as_slice() {
            [] => Self::StringLit {
                value: pat.quasis.into_iter().next().unwrap_or_default(),
                label: None,
            },
            _ => Self::TemplatePattern(pat),
        }
    }
}

pub(in crate::model::eval) fn tpl_quasi_str<'a>(elem: &TemplateElement<'a>) -> &'a str {
    elem.value.cooked.as_ref().unwrap_or(&elem.value.raw).as_str()
}

impl From<&EvalType<'_>> for HoleKind {
    fn from(ty: &EvalType<'_>) -> Self {
        use EvalType::{String, StringLit, TemplatePattern};

        match ty {
            String | StringLit { .. } | TemplatePattern(_) => Self::String,
            EvalType::Number | EvalType::NumberLit { .. } => HoleKind::Number,
            EvalType::Boolean | EvalType::BooleanLit(_) => HoleKind::Boolean,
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
            | EvalType::Object(_) => HoleKind::Unknown,
        }
    }
}

fn tpl_slot_strings<'s>(ty: &'s EvalType<'_>) -> Option<Vec<&'s str>> {
    match ty {
        EvalType::StringLit { value, .. } => Some(vec![value]),
        EvalType::NumberLit { text, .. } => Some(vec![text]),
        EvalType::Boolean => Some(vec!["true", "false"]),
        EvalType::BooleanLit(true) => Some(vec!["true"]),
        EvalType::BooleanLit(false) => Some(vec!["false"]),
        EvalType::Null => Some(vec!["null"]),
        EvalType::Undefined => Some(vec!["undefined"]),
        EvalType::Union(u) => {
            let expanded = u.items.iter().map(tpl_slot_strings).collect::<Option<Vec<_>>>()?;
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

pub(in crate::model::eval) fn matches_concrete_pattern(text: &str, pat: &TemplatePattern) -> bool {
    let Some((first, rest_quasis)) = pat.quasis.split_first() else {
        return false;
    };
    let Some(cur) = text.strip_prefix(first) else {
        return false;
    };
    pat.holes
        .iter()
        .zip(rest_quasis)
        .try_fold(cur, |rest, (hole, sep)| match_pattern_step(rest, *hole, sep))
        .is_some_and(str::is_empty)
}

fn match_pattern_step<'s>(rest: &'s str, hole: HoleKind, sep: &str) -> Option<&'s str> {
    let end = if sep.is_empty() { rest.len() } else { find_sep_end(rest, sep)? };
    let chunk = rest.get(..end)?;
    hole_matches_str(hole, chunk).then(|| rest.get(end + sep.len()..)).flatten()
}

fn find_sep_end(rest: &str, sep: &str) -> Option<usize> {
    rest.find(sep)
}

fn hole_matches_str(hole: HoleKind, chunk: &str) -> bool {
    match hole {
        HoleKind::String | HoleKind::Unknown => true,
        HoleKind::Number => finite_number(chunk).is_some(),
        HoleKind::Boolean => matches!(chunk, "true" | "false"),
    }
}
