//! Unified Oxc arena TypeScript type-level evaluator for `typeof`, indexed access,
//! `keyof`, template literals, conditional `infer`, mapped types, utility aliases,
//! host-type classification, and JSON shape lowering.

mod assign;
mod builtin;
mod conditional;
mod expression;
mod index;
mod ir;
mod lower;
mod object;
mod printer;
mod references;
mod template;

use crate::manifest::declarations::{ArenaDeclarations, Declarations};
use crate::model::TypeAnalysis;
use crate::model::typescript::{TypeLookup, parse_type_in_arena, unparen, unparsed_analysis};
use expression::eval_ts_type;
use ir::{EvalType, make_union};
use lower::to_type_analysis;
use oxc_allocator::Allocator;
use oxc_ast::ast::TSType;
use oxc_span::Span;
use printer::{format_ts_type, format_union_arms};
use references::{
    AliasCacheKey, EvalChain, package_fallback, single_named_ref_hint, single_nested_ref_hint,
};
#[cfg(test)]
pub(crate) use references::{lookup_analysis_in, lookup_resolved};
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

const MAX_EVAL_STEPS: usize = 32_768;
const MAX_EVAL_DEPTH: usize = 48;

#[derive(Clone, Debug)]
struct BoundParam<'a> {
    val: EvalType<'a>,
    text: String,
}

#[derive(Debug)]
struct EnvFrame<'a> {
    bindings: Vec<(String, BoundParam<'a>)>,
    parent: Option<Rc<EnvFrame<'a>>>,
}

fn env_lookup<'e, 'a>(env: Option<&'e Rc<EnvFrame<'a>>>, name: &str) -> Option<&'e BoundParam<'a>> {
    core::iter::successors(env, |frame| frame.parent.as_ref())
        .find_map(|frame| frame.bindings.iter().rfind(|(n, _)| n == name))
        .map(|(_, bound)| bound)
}

fn push_frame<'a>(
    parent: Option<&Rc<EnvFrame<'a>>>,
    bindings: Vec<(String, BoundParam<'a>)>,
) -> Rc<EnvFrame<'a>> {
    Rc::new(EnvFrame { bindings, parent: parent.cloned() })
}

#[derive(Default)]
struct EvalCtx<'ar, 'a> {
    arena: Option<&'ar ArenaDeclarations<'a>>,
    declarations: Option<&'a Declarations>,
    references: &'ar [crate::manifest::cem::Reference],
    declaration_file: Option<&'ar Path>,
    source: &'a str,
    file: Option<&'a Path>,
    package_range: bool,
    packages: Vec<&'a Path>,
}

#[derive(Clone, Copy)]
struct EvalScope<'r, 'ar, 'a> {
    ctx: &'r EvalCtx<'ar, 'a>,
    env: Option<&'r Rc<EnvFrame<'a>>>,
    chain: Option<&'r Rc<EvalChain<'a>>>,
}

#[derive(Default)]
struct EvalState<'ar, 'a> {
    steps: usize,
    shape_depth: usize,
    cutoff_hits: usize,
    arena: Option<&'ar ArenaDeclarations<'a>>,
    declarations: Option<&'a Declarations>,
    alias_cache: BTreeMap<AliasCacheKey<'a>, EvalType<'a>>,
}

fn tick_state(state: &mut EvalState<'_, '_>) -> bool {
    state.steps += 1;
    state.steps <= MAX_EVAL_STEPS
}

const fn record_cutoff<'a>(state: &mut EvalState<'_, '_>) -> EvalType<'a> {
    state.cutoff_hits += 1;
    EvalType::Cutoff
}

/// Evaluates an arbitrary TypeScript type text string inside `allocator`.
pub(crate) fn analyze_type_in_arena<'a>(
    allocator: &'a Allocator,
    arena: Option<&ArenaDeclarations<'a>>,
    text: &str,
    scope: Option<&TypeLookup<'_>>,
) -> TypeAnalysis {
    let Some((ast, source)) = parse_type_in_arena(allocator, text) else {
        return unparsed_analysis(text);
    };
    analyze_ast_in_arena(arena, ast, source, scope)
}

/// Evaluates an Oxc `&'a TSType<'a>` inside `allocator` to [`TypeAnalysis`].
pub(crate) fn analyze_ast_in_arena<'a>(
    arena: Option<&ArenaDeclarations<'a>>,
    ty: &'a TSType<'a>,
    source: &'a str,
    scope: Option<&TypeLookup<'_>>,
) -> TypeAnalysis {
    run_eval_single(arena, ty, source, scope)
}

/// Evaluates already-split union arm `&'a TSType<'a>` slices to [`TypeAnalysis`].
pub(crate) fn analyze_arms_in_arena<'a>(
    arena: Option<&ArenaDeclarations<'a>>,
    arms: &[&'a TSType<'a>],
    source: &'a str,
    scope: Option<&TypeLookup<'_>>,
) -> TypeAnalysis {
    let (ctx, env, mut state) = make_root_eval(arena, source, scope);
    let eval_scope = EvalScope { ctx: &ctx, env: env.as_ref(), chain: None };
    let values = arms.iter().map(|member| eval_ts_type(eval_scope, member, &mut state));
    let combined = make_union(values);
    let fallback = || {
        let non_nullish: Vec<_> = arms.iter().copied().filter(|arm| !is_ast_nullish(arm)).collect();
        format_union_arms(&non_nullish, eval_scope)
    };
    let alias_hint = || single_named_ref_hint(eval_scope, arms);
    to_type_analysis(combined, fallback, alias_hint, &mut state)
}

fn make_root_eval<'ar, 'a>(
    arena: Option<&'ar ArenaDeclarations<'a>>,
    source: &'a str,
    scope: Option<&'ar TypeLookup<'_>>,
) -> (EvalCtx<'ar, 'a>, Option<Rc<EnvFrame<'a>>>, EvalState<'ar, 'a>) {
    let declarations = arena.map(ArenaDeclarations::declarations);
    let mut state = EvalState { arena, declarations, ..EvalState::default() };
    let (ctx, env) = match (arena, scope) {
        (Some(arena), Some(lookup)) => {
            let ctx = root_eval_ctx(Some(arena), source, lookup.file(), lookup);
            let env = bind_class_defaults(arena, &ctx, lookup.class_name(), &mut state);
            (ctx, env)
        }
        _ => (EvalCtx { arena, declarations, source, ..EvalCtx::default() }, None),
    };
    (ctx, env, state)
}

fn root_eval_ctx<'ar, 'a>(
    arena: Option<&'ar ArenaDeclarations<'a>>,
    source: &'a str,
    file: &Path,
    lookup: &'ar TypeLookup<'_>,
) -> EvalCtx<'ar, 'a> {
    let declarations = arena.map(ArenaDeclarations::declarations);
    let resolved_file = arena.and_then(|a| a.path_key(file));
    let packages = declarations.and_then(|d| d.dependency_package(file)).into_iter().collect();
    EvalCtx {
        arena,
        declarations,
        references: lookup.references(),
        declaration_file: lookup.declaration_file(),
        source,
        file: resolved_file,
        package_range: lookup.is_package_range(),
        packages,
    }
}

fn bind_class_defaults<'ar, 'a>(
    arena: &'ar ArenaDeclarations<'a>,
    base_ctx: &EvalCtx<'ar, 'a>,
    class: Option<&str>,
    state: &mut EvalState<'ar, 'a>,
) -> Option<Rc<EnvFrame<'a>>> {
    let class = class?;
    let (decl_file, params, decl_source) = base_ctx
        .file
        .and_then(|file| arena.class_type_scope(file, class))
        .or_else(|| {
            base_ctx
                .declaration_file
                .and_then(|f| arena.path_key(f))
                .and_then(|f| arena.class_type_scope(f, class))
        })
        .or_else(|| {
            package_fallback(base_ctx)
                .and_then(|entry| arena.path_key(entry))
                .and_then(|entry| arena.class_type_scope(entry, class))
        })?;
    let decl_ctx = EvalCtx {
        arena: Some(arena),
        declarations: Some(arena.declarations()),
        source: decl_source,
        file: Some(decl_file),
        ..EvalCtx::default()
    };
    params.iter().fold(None, |env, param| {
        let name = param.name.name.as_str().to_owned();
        let scope = EvalScope { ctx: &decl_ctx, env: env.as_ref(), chain: None };
        let bound = match param.default.as_ref() {
            Some(default) => BoundParam {
                val: eval_ts_type(scope, default, state),
                text: format_ts_type(default, scope),
            },
            None => BoundParam { val: EvalType::Unknown, text: "unknown".to_owned() },
        };
        Some(push_frame(env.as_ref(), vec![(name, bound)]))
    })
}

fn run_eval_single<'ar, 'a>(
    arena: Option<&'ar ArenaDeclarations<'a>>,
    ty: &'a TSType<'a>,
    source: &'a str,
    scope: Option<&'ar TypeLookup<'_>>,
) -> TypeAnalysis {
    let (ctx, env, mut state) = make_root_eval(arena, source, scope);
    let eval_scope = EvalScope { ctx: &ctx, env: env.as_ref(), chain: None };
    let value = eval_ts_type(eval_scope, ty, &mut state);
    let alias_hint = || single_nested_ref_hint(eval_scope, ty);
    to_type_analysis(value, || format_fallback(ty, eval_scope), alias_hint, &mut state)
}

fn format_fallback<'a>(ty: &'a TSType<'a>, scope: EvalScope<'_, '_, 'a>) -> String {
    let top_arms = crate::model::typescript::union_members(ty);
    let non_nullish: Vec<_> = top_arms.iter().copied().filter(|arm| !is_ast_nullish(arm)).collect();
    if non_nullish.len() == top_arms.len() {
        format_ts_type(ty, scope)
    } else {
        format_union_arms(&non_nullish, scope)
    }
}

fn is_ast_nullish(ty: &TSType<'_>) -> bool {
    matches!(unparen(ty), TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_))
}

const fn span_pair(span: Span) -> (u32, u32) {
    (span.start, span.end)
}

#[cfg(test)]
mod tests {
    use crate::model::{ValueKind, typescript::parse_type};

    #[test]
    fn cutoff_in_deep_default_does_not_poison_shallow_alias() {
        use crate::manifest::declarations::{self, Declarations};
        use crate::model::typescript::{TypeLookup, parse_in};
        use core::fmt::Write as _;
        use std::path::Path;

        let mut links = String::new();
        (1..crate::model::eval::MAX_EVAL_DEPTH)
            .try_for_each(|i| write!(links, "type Link{i} = Link{};", i + 1))
            .unwrap();
        let source = format!(
            "{links} type Link{}<T = Leaf> = T; type Leaf = string;",
            crate::model::eval::MAX_EVAL_DEPTH
        );
        let defs = declarations::parse(&source, |_| declarations::Resolution::Nowhere(None));
        let package =
            Declarations::new(Path::new("").into(), [("a.d.ts".into(), defs)].into(), None, None);
        let scope = TypeLookup::new(&package, Path::new("a.d.ts"), &[]);
        let expr = format!("[Link1, Link{}][1]", crate::model::eval::MAX_EVAL_DEPTH);
        assert_eq!(parse_in(&expr, Some(&scope)).kind, ValueKind::String);
    }

    #[rstest::rstest]
    #[case::at_limit(10, "boolean | number | string", 4096)]
    #[case::over_limit(11, "boolean | number", 1)]
    fn mixed_boolean_arm_obeys_template_expansion_limit(
        #[case] slots: usize,
        #[case] tail: &str,
        #[case] expected: usize,
    ) {
        let allocator = crate::model::eval::Allocator::default();
        let expr = format!("`{}${{{tail}}}`", "${boolean}".repeat(slots));
        let (ast, source) = crate::model::eval::parse_type_in_arena(&allocator, &expr).unwrap();
        let (ctx, env, mut state) = crate::model::eval::make_root_eval(None, source, None);
        let scope = crate::model::eval::EvalScope { ctx: &ctx, env: env.as_ref(), chain: None };
        let result = crate::model::eval::eval_ts_type(scope, ast, &mut state);
        if expected == 1 {
            assert!(matches!(result, crate::model::eval::EvalType::TemplatePattern(_)));
        } else {
            assert!(
                matches!(result, crate::model::eval::EvalType::Union(union) if union.items.len() == expected)
            );
        }
    }

    #[rstest::rstest]
    #[case::single("ReferrerPolicy", Some("ReferrerPolicy"))]
    #[case::early_exit("string", None)]
    fn deep_union_hint(#[case] text: &str, #[case] expected: Option<&str>) {
        use oxc_allocator::CloneIn;
        let allocator = crate::model::eval::Allocator::default();
        let (leaf, source) = crate::model::eval::parse_type_in_arena(&allocator, text).unwrap();
        let (pair, _) =
            crate::model::eval::parse_type_in_arena(&allocator, "never | null").unwrap();
        // Construct the tree iteratively to exercise the hint walk independently of parser limits.
        let tree = (0..16_384).fold(leaf.clone_in(&allocator), |inner, _| {
            let crate::model::eval::TSType::TSUnionType(mut union) = pair.clone_in(&allocator)
            else {
                panic!()
            };
            union.types[0] = inner;
            crate::model::eval::TSType::TSUnionType(union)
        });
        let (ctx, env, _) = crate::model::eval::make_root_eval(None, source, None);
        let scope = crate::model::eval::EvalScope { ctx: &ctx, env: env.as_ref(), chain: None };
        assert_eq!(crate::model::eval::single_nested_ref_hint(scope, &tree).as_deref(), expected);
    }

    #[test]
    fn template_backtracking_stops_at_the_evaluation_budget() {
        let allocator = crate::model::eval::Allocator::default();
        let expr = "'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaab' extends \
            `${infer A}a${infer B}a${infer C}a${infer D}a${infer E}a${infer F}c` ? 'yes' : 'no'";
        let (ast, source) = crate::model::eval::parse_type_in_arena(&allocator, expr).unwrap();
        let (ctx, env, mut state) = crate::model::eval::make_root_eval(None, source, None);
        let scope = crate::model::eval::EvalScope { ctx: &ctx, env: env.as_ref(), chain: None };
        let result = crate::model::eval::eval_ts_type(scope, ast, &mut state);
        assert!(matches!(result, crate::model::eval::EvalType::Cutoff));
        // At most one rejected match tick and one rejected branch tick.
        assert!(state.steps <= crate::model::eval::MAX_EVAL_STEPS + 2);
    }

    #[rstest::rstest]
    #[case::negative("-1")]
    #[case::fractional("0.5")]
    #[case::overflow("18446744073709551616")]
    fn invalid_tuple_indices_do_not_select_the_rest(#[case] index: &str) {
        let ty = parse_type(&format!("[string, ...number[]][{index}]"));
        assert!(matches!(ty.kind, ValueKind::Unknown(_)));
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn wide_tuple_index_does_not_wrap_to_zero() {
        assert_eq!(parse_type("[string, ...number[]][4294967296]").kind, ValueKind::Number);
    }

    #[test]
    fn long_literal_run_preserves_both_prefixes() {
        let slots = "${'x'}".repeat(256);
        let suffix = "x".repeat(256);
        assert_eq!(
            parse_type(&format!("`${{'z' | 'a'}}{slots}`")),
            parse_type(&format!("'z{suffix}' | 'a{suffix}'"))
        );
    }

    #[rstest::rstest]
    #[case::nested_alias(
        "(never | (ReferrerPolicy | null)) | undefined",
        "ReferrerPolicy | null | undefined"
    )]
    #[case::literal_suffix_after_branch(
        "`${'z' | 'a'}-${42}${true}${'!'}-${boolean}`",
        "'z-42true!-true' | 'z-42true!-false' | 'a-42true!-true' | 'a-42true!-false'"
    )]
    #[case::nested_pattern(
        "'id:12-x!' extends `id:${`${number}-${'x'}`}${'!'}` ? 'yes' : 'no'",
        "'yes'"
    )]
    #[case::never_beats_unresolved("`${Missing}${never}`", "never")]
    #[case::never_object("never[any]", "never")]
    #[case::never_index("any[never]", "never")]
    #[case::optional_source("[string?] extends [string] ? 'yes' : 'no'", "'no'")]
    #[case::optional_target("[string] extends [string?] ? 'yes' : 'no'", "'yes'")]
    #[case::rest_target("[string] extends [...string[]] ? 'yes' : 'no'", "'no'")]
    #[case::template_mismatch("'ab' extends `${infer A}a${infer B}c` ? 'yes' : 'no'", "'no'")]
    #[case::template_backtracking(
        "'a-b-2' extends `${infer S}-${infer N extends number}` ? S | N : never",
        "'a-b' | 2"
    )]
    #[case::shared_keys(
        "keyof ({ z: string; only: string; a: number } | { a: string; z: number; only: string } | { z: string; a: string })",
        "'z' | 'a'"
    )]
    #[case::no_shared_keys("keyof ({ a: number } | { b: string })", "never")]
    #[case::tuple_length("[string, boolean]['length']", "2")]
    #[case::optional_length("[string, boolean?]['length']", "number")]
    #[case::key_order("keyof { [K in 'z' | 'a' | 'Z' as Lowercase<K>]: K }", "'z' | 'a'")]
    #[case::merged_inputs("{ [K in 'z' | 'a' | 'Z' as Lowercase<K>]: K }['z']", "'z' | 'Z'")]
    #[case::definite_failure_after_unknown(
        "[any, number] extends [string, string] ? boolean : string",
        "string"
    )]
    fn evaluated_types_preserve_order_and_verdicts(#[case] expr: &str, #[case] expected: &str) {
        assert_eq!(parse_type(expr), parse_type(expected));
    }
}
