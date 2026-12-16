//! Template literal expansion, coarse patterns and concrete string matching.

use super::expression::eval_ts_type;
use super::ir::{EvalType, finite_number, make_union};
use super::{EvalScope, EvalState};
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
pub(super) struct TemplatePattern {
    quasis: Vec<String>,
    holes: Vec<HoleKind>,
}

pub(super) fn eval_tpl_lit<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    tpl: &'a TSTemplateLiteralType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let quasis: Vec<String> = tpl.quasis.iter().map(tpl_quasi_str).collect();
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
    fold_tpl_patterns(&quasis, &slots).unwrap_or_else(|| coarse_tpl_pattern(quasis, &slots))
}

fn coarse_tpl_pattern<'a>(quasis: Vec<String>, slots: &[EvalType<'a>]) -> EvalType<'a> {
    let holes = slots.iter().map(HoleKind::from).collect();
    EvalType::TemplatePattern(TemplatePattern { quasis, holes })
}

fn fold_tpl_patterns<'a>(quasis: &[String], slots: &[EvalType<'a>]) -> Option<EvalType<'a>> {
    let initial = TemplatePattern { quasis: vec![quasis.first()?.clone()], holes: Vec::new() };
    let patterns = slots.iter().enumerate().try_fold(vec![initial], |acc, (i, slot)| {
        step_tpl_patterns(&acc, slot, quasis.get(i + 1)?)
    })?;
    Some(make_union(patterns.into_iter().map(EvalType::from)))
}

fn step_tpl_patterns(
    acc: &[TemplatePattern],
    slot: &EvalType<'_>,
    suffix: &str,
) -> Option<Vec<TemplatePattern>> {
    if let Some(strings) = tpl_slot_strings(slot) {
        return combine_tpl_strings(acc, &strings, suffix);
    }
    let arms = if let EvalType::Union(union) = slot {
        union.items.as_slice()
    } else if matches!(slot, EvalType::Never) {
        &[]
    } else {
        core::slice::from_ref(slot)
    };
    if acc.len().saturating_mul(arms.len()) > MAX_UNION_VARIANTS {
        return None;
    }
    Some(arms.iter().flat_map(|arm| append_slot_arm(acc, arm, suffix)).collect())
}

fn combine_tpl_strings(
    acc: &[TemplatePattern],
    strings: &[String],
    suffix: &str,
) -> Option<Vec<TemplatePattern>> {
    if acc.len().saturating_mul(strings.len()) > MAX_UNION_VARIANTS {
        return None;
    }
    Some(
        acc.iter()
            .flat_map(|pat| strings.iter().map(move |s| append_tpl_str(pat, s, suffix)))
            .collect(),
    )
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
    let joined = TemplatePattern {
        quasis: merged_prefix.quasis.into_iter().chain(inner_rest.iter().cloned()).collect(),
        holes: merged_prefix.holes.into_iter().chain(inner.holes.iter().copied()).collect(),
    };
    append_tpl_str(&joined, "", suffix)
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

pub(super) fn tpl_quasi_str(elem: &TemplateElement<'_>) -> String {
    elem.value
        .cooked
        .as_ref()
        .map(|w| w.as_str().to_owned())
        .unwrap_or_else(|| elem.value.raw.as_str().to_owned())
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

fn tpl_slot_strings(ty: &EvalType<'_>) -> Option<Vec<String>> {
    match ty {
        EvalType::StringLit { value, .. } => Some(vec![value.clone()]),
        EvalType::NumberLit { text, .. } => Some(vec![text.clone()]),
        EvalType::Boolean => Some(vec!["true".to_owned(), "false".to_owned()]),
        EvalType::BooleanLit(true) => Some(vec!["true".to_owned()]),
        EvalType::BooleanLit(false) => Some(vec!["false".to_owned()]),
        EvalType::Null => Some(vec!["null".to_owned()]),
        EvalType::Undefined => Some(vec!["undefined".to_owned()]),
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

pub(super) fn matches_concrete_pattern(text: &str, pat: &TemplatePattern) -> bool {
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
