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
pub(crate) mod references;
mod template;

use std::{collections::BTreeMap, path::Path, rc::Rc};

use expression::eval_ts_type;
use ir::EvalType;
use lower::to_type_analysis;
use oxc_allocator::Allocator;
use oxc_ast::ast::TSType;
use oxc_span::Span;
use printer::{format_ts_type, format_union_arms};
use references::{AliasCacheKey, EvalChain, Evaluated, package_fallback};

use crate::{
    manifest::declarations::ArenaDeclarations,
    model::typescript::{
        TypeAnalysis, TypeLookup, parse_type_in_arena, unparen, unparsed_analysis,
    },
};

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
    allocator: Option<&'ar Allocator>,
    arena: Option<&'ar ArenaDeclarations<'a>>,
    // Only inline manifest types use CEM references and the wider lookup range.
    lookup: Option<&'a TypeLookup<'a>>,
    source: &'a str,
    file: Option<&'a Path>,
    packages: Vec<&'a Path>,
}

#[derive(Clone, Copy)]
struct EvalScope<'r, 'ar, 'a> {
    ctx: &'r EvalCtx<'ar, 'a>,
    env: Option<&'r Rc<EnvFrame<'a>>>,
    chain: Option<&'r Rc<EvalChain<'a>>>,
}

struct EvalState<'ar, 'a> {
    allocator: &'ar Allocator,
    steps: usize,
    shape_depth: usize,
    cutoff_hits: usize,
    arena: Option<&'ar ArenaDeclarations<'a>>,
    alias_cache: BTreeMap<AliasCacheKey<'a>, Evaluated<'a>>,
}

impl<'ar, 'a> EvalState<'ar, 'a> {
    pub(in crate::model::eval) fn new(
        allocator: &'ar Allocator,
        arena: Option<&'ar ArenaDeclarations<'a>>,
    ) -> Self {
        Self {
            allocator,
            steps: 0,
            shape_depth: 0,
            cutoff_hits: 0,
            arena,
            alias_cache: BTreeMap::new(),
        }
    }
}

fn tick_state(state: &mut EvalState<'_, '_>) -> bool {
    charge_steps(state, 1)
}

fn charge_steps(state: &mut EvalState<'_, '_>, count: usize) -> bool {
    state.steps = state.steps.saturating_add(count);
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
    run_eval_single(allocator, arena, (ast, source), scope)
}

/// Evaluates an Oxc `&'a TSType<'a>` inside `allocator` to [`TypeAnalysis`].
pub(crate) fn analyze_ast_in_arena<'a>(
    arena: Option<&ArenaDeclarations<'a>>,
    ty: &'a TSType<'a>,
    source: &'a str,
    scope: Option<&TypeLookup<'_>>,
) -> TypeAnalysis {
    let fallback;
    let allocator = if let Some(arena) = arena {
        arena.allocator()
    } else {
        fallback = Allocator::default();
        &fallback
    };
    run_eval_single(allocator, arena, (ty, source), scope)
}

/// Evaluates already-split union arm `&'a TSType<'a>` slices to [`TypeAnalysis`].
pub(crate) fn analyze_arms_in_arena<'a>(
    arena: Option<&ArenaDeclarations<'a>>,
    arms: &[&'a TSType<'a>],
    source: &'a str,
    scope: Option<&TypeLookup<'_>>,
) -> TypeAnalysis {
    let fallback_alloc;
    let allocator = if let Some(arena) = arena {
        arena.allocator()
    } else {
        fallback_alloc = Allocator::default();
        &fallback_alloc
    };
    let (ctx, env, mut state) = make_root_eval(allocator, arena, source, scope);
    let eval_scope = EvalScope { ctx: &ctx, env: env.as_ref(), chain: None };
    let (combined, name) = expression::eval_union(eval_scope, arms.iter().copied(), &mut state);
    let fallback = || {
        let non_nullish: Vec<_> = arms.iter().copied().filter(|arm| !is_ast_nullish(arm)).collect();
        format_union_arms(&non_nullish, eval_scope)
    };
    to_type_analysis(combined, fallback, name, &mut state)
}

fn make_root_eval<'ar, 'a>(
    allocator: &'ar Allocator,
    arena: Option<&'ar ArenaDeclarations<'a>>,
    source: &'a str,
    scope: Option<&'a TypeLookup<'a>>,
) -> (EvalCtx<'ar, 'a>, Option<Rc<EnvFrame<'a>>>, EvalState<'ar, 'a>) {
    let mut state = EvalState::new(allocator, arena);
    let (ctx, env) = match (arena, scope) {
        (Some(arena), Some(lookup)) => {
            let ctx = root_eval_ctx(allocator, arena, source, lookup);
            let env = bind_class_defaults(arena, &ctx, lookup.class_name(), &mut state);
            (ctx, env)
        }
        _ => (EvalCtx { allocator: Some(allocator), arena, source, ..EvalCtx::default() }, None),
    };
    (ctx, env, state)
}

fn root_eval_ctx<'ar, 'a>(
    allocator: &'ar Allocator,
    arena: &'ar ArenaDeclarations<'a>,
    source: &'a str,
    lookup: &'a TypeLookup<'a>,
) -> EvalCtx<'ar, 'a> {
    let file = lookup.file();
    let packages = arena.declarations().dependency_package(file).into_iter().collect();
    EvalCtx {
        allocator: Some(allocator),
        arena: Some(arena),
        lookup: Some(lookup),
        source,
        file: arena.path_key(file),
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
                .lookup
                .and_then(TypeLookup::declaration_file)
                .and_then(|f| arena.path_key(f))
                .and_then(|f| arena.class_type_scope(f, class))
        })
        .or_else(|| {
            package_fallback(base_ctx)
                .and_then(|entry| arena.path_key(entry))
                .and_then(|entry| arena.class_type_scope(entry, class))
        })?;
    let decl_ctx = EvalCtx {
        allocator: base_ctx.allocator,
        arena: Some(arena),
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
    allocator: &'ar Allocator,
    arena: Option<&'ar ArenaDeclarations<'a>>,
    (ty, source): (&'a TSType<'a>, &'a str),
    scope: Option<&'ar TypeLookup<'_>>,
) -> TypeAnalysis {
    let (ctx, env, mut state) = make_root_eval(allocator, arena, source, scope);
    let eval_scope = EvalScope { ctx: &ctx, env: env.as_ref(), chain: None };
    let (value, name) = expression::eval_named(eval_scope, ty, &mut state);
    to_type_analysis(value, || format_fallback(ty, eval_scope), name, &mut state)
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
    use core::fmt::Write as _;
    use std::path::Path;

    use oxc_allocator::{Allocator, CloneIn};
    use oxc_ast::ast::TSType;
    use sofi_codegen::ir::{Nullish, UnionMember, ValueKind, ValueType};

    use crate::{
        manifest::declarations::{self, Declarations},
        model::{
            eval::{
                EvalScope, MAX_EVAL_DEPTH, MAX_EVAL_STEPS, expression::eval_named,
                expression::eval_ts_type, ir::EvalType, make_root_eval,
            },
            typescript::{TypeLookup, parse_in, parse_type, parse_type_in_arena},
        },
    };

    fn parse_declared(source: &str, expr: &str) -> ValueType {
        let defs = declarations::parse(source, |_| declarations::Resolution::Nowhere(None));
        let package =
            Declarations::new(Path::new("").into(), [("a.d.ts".into(), defs)].into(), None, None);
        let scope = TypeLookup::new(&package, Path::new("a.d.ts"), &[]);
        parse_in(expr, Some(&scope))
    }

    #[test]
    fn nested_tuple_aliases_allow_projection_but_bound_shape_expansion() {
        let mut source = String::from("type T0 = string; type Id<T> = T;");
        (0..16).try_for_each(|i| write!(source, "type T{} = [T{i}, T{i}];", i + 1)).unwrap();
        assert_eq!(parse_declared(&source, "T16['length']"), parse_type("2"));
        assert_eq!(parse_declared(&source, "Id<T16>['length']"), parse_type("2"));
        assert!(matches!(parse_declared(&source, "T16").kind, ValueKind::Unknown(_)));
    }

    #[test]
    fn tuple_spreads_stop_at_the_evaluation_budget() {
        let mut source = String::from("type T0 = [string];");
        (0..16).try_for_each(|i| write!(source, "type T{} = [...T{i}, ...T{i}];", i + 1)).unwrap();
        assert_eq!(parse_declared(&source, "T5['length']"), parse_type("32"));
        assert!(matches!(parse_declared(&source, "T16['length']").kind, ValueKind::Unknown(_)));
    }

    #[test]
    fn large_literal_filters_keep_source_order_and_non_members() {
        let members = (0..256).rev().map(|i| format!("'s{i}'")).collect::<Vec<_>>().join(" | ");
        let source = format!("type U = {members};");
        assert_eq!(parse_declared(&source, "Extract<U, U>"), parse_type(&members));
        assert_eq!(parse_declared(&source, "Exclude<U | 'keep', U>"), parse_type("'keep'"));
    }

    #[test]
    fn mapped_indexing_preserves_distinct_fields_and_optionality() {
        let mut fields = String::new();
        (0..512).try_for_each(|i| write!(fields, "f{i}: {i};")).unwrap();
        let source =
            format!("type Id<T> = {{ [K in keyof T]: T[K] }}; interface Big {{ {fields} }}");
        assert_eq!(
            parse_declared(&source, "Partial<Id<Big>>['f511' | 'f0']"),
            parse_type("511 | 0 | undefined")
        );
    }

    #[test]
    fn cutoff_in_deep_default_does_not_poison_shallow_alias() {
        let mut links = String::new();
        (1..MAX_EVAL_DEPTH)
            .try_for_each(|i| write!(links, "type Link{i} = Link{};", i + 1))
            .unwrap();
        let source =
            format!("{links} type Link{MAX_EVAL_DEPTH}<T = Leaf> = T; type Leaf = string;");
        let expr = format!("[Link1, Link{MAX_EVAL_DEPTH}][1]");
        assert_eq!(parse_declared(&source, &expr).kind, ValueKind::String);
    }

    #[rstest::rstest]
    #[case::at_limit(10, "boolean | number | string", 4096)]
    #[case::over_limit(11, "boolean | number", 1)]
    fn mixed_boolean_arm_obeys_template_expansion_limit(
        #[case] slots: usize,
        #[case] tail: &str,
        #[case] expected: usize,
    ) {
        let allocator = Allocator::default();
        let expr = format!("`{}${{{tail}}}`", "${boolean}".repeat(slots));
        let (ast, source) = parse_type_in_arena(&allocator, &expr).unwrap();
        let (ctx, env, mut state) = make_root_eval(&allocator, None, source, None);
        let scope = EvalScope { ctx: &ctx, env: env.as_ref(), chain: None };
        let result = eval_ts_type(scope, ast, &mut state);
        if expected == 1 {
            assert!(matches!(result, EvalType::TemplatePattern(_)));
        } else {
            assert!(matches!(result, EvalType::Union(union) if union.items.len() == expected));
        }
    }

    #[rstest::rstest]
    #[case::single("ReferrerPolicy", Some("ReferrerPolicy"))]
    #[case::early_exit("string", None)]
    fn deep_union_hint(#[case] text: &str, #[case] expected: Option<&str>) {
        let allocator = Allocator::default();
        let (leaf, source) = parse_type_in_arena(&allocator, text).unwrap();
        let (pair, _) = parse_type_in_arena(&allocator, "never | null").unwrap();
        // Construct the tree iteratively to exercise union evaluation beyond parser limits.
        let tree = (0..16_384).fold(leaf.clone_in(&allocator), |inner, _| {
            let TSType::TSUnionType(mut union) = pair.clone_in(&allocator) else { panic!() };
            union.types[0] = inner;
            TSType::TSUnionType(union)
        });
        let (ctx, env, mut state) = make_root_eval(&allocator, None, source, None);
        let scope = EvalScope { ctx: &ctx, env: env.as_ref(), chain: None };
        assert_eq!(eval_named(scope, &tree, &mut state).1.as_deref(), expected);
    }

    #[test]
    fn template_backtracking_stops_at_the_evaluation_budget() {
        let allocator = Allocator::default();
        let expr = "'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaab' extends \
            `${infer A}a${infer B}a${infer C}a${infer D}a${infer E}a${infer F}c` ? 'yes' : 'no'";
        let (ast, source) = parse_type_in_arena(&allocator, expr).unwrap();
        let (ctx, env, mut state) = make_root_eval(&allocator, None, source, None);
        let scope = EvalScope { ctx: &ctx, env: env.as_ref(), chain: None };
        let result = eval_ts_type(scope, ast, &mut state);
        assert!(matches!(result, EvalType::Cutoff));
        // At most one rejected match tick and one rejected branch tick.
        assert!(state.steps <= MAX_EVAL_STEPS + 2);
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

    #[test]
    fn union_intersection_stops_at_the_evaluation_budget() {
        let allocator = Allocator::default();
        let expr = (1..=20)
            .map(|i| format!("({{ a{i}: 'x' }} | {{ b{i}: 'y' }})"))
            .collect::<Vec<_>>()
            .join(" & ");
        let (ast, source) = parse_type_in_arena(&allocator, &expr).unwrap();
        let (ctx, env, mut state) = make_root_eval(&allocator, None, source, None);
        let scope = EvalScope { ctx: &ctx, env: env.as_ref(), chain: None };
        let result = eval_ts_type(scope, ast, &mut state);
        assert!(matches!(result, EvalType::Cutoff));
        assert!(state.steps <= MAX_EVAL_STEPS + 1);
    }

    #[test]
    fn keyof_and_indexed_lookup_distinguish_numeric_and_string_keys() {
        assert_eq!(parse_type("keyof { 1: string }"), parse_type("1"));
        assert_eq!(parse_type("keyof { '1': string }"), parse_type("'1'"));
        assert_ne!(parse_type("keyof { 1: string }"), parse_type("keyof { '1': string }"));
        assert_eq!(parse_type("keyof ({ 1: string } | { '1': string })"), parse_type("never"));

        assert_eq!(parse_type("{ [k: number]: 'num' }[1]"), parse_type("'num'"));
        assert_eq!(
            parse_type("{ [k: number]: 'num' }['1']").kind,
            ValueKind::Unknown("{ [k: number]: 'num' }['1']".to_owned())
        );
        assert_eq!(parse_type("{ 1: 'num' }[number]"), parse_type("'num'"));
        assert_eq!(parse_type("{ '1': 'str' }[number]"), parse_type("never"));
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
    #[case::repeated_suffix("'a-b-b' extends `${string}-b` ? 'hit' : 'miss'", "'hit'")]
    #[case::suffix_after_separator("'x:a-b-b' & `${string}:${string}-b`", "'x:a-b-b'")]
    #[case::trailing_text("'a-b-c' extends `${string}-b` ? 'hit' : 'miss'", "'miss'")]
    #[case::numeric_hole("'x-b' extends `${number}-b` ? 'hit' : 'miss'", "'miss'")]
    #[case::mixed_filter("Extract<'a' | 1 | 'b', 'b' | number>", "1 | 'b'")]
    #[case::literal_kinds("Extract<'1' | 1 | true | false, true | 1>", "1 | true")]
    #[case::pattern_filter("Exclude<'x-b-b' | 'y', `${string}-b` | 'z'>", "'y'")]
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

    #[rstest::rstest]
    #[case::concat(
        "const PREFIX = 'tui-' + 'search' as const; type Out = typeof PREFIX;",
        "tui-search"
    )]
    #[case::template("const V = `col-${1 + 2}` as const; type Out = typeof V;", "col-3")]
    #[case::mixed("const V = ('v' + 2 + `-${!false}`) as const; type Out = typeof V;", "v2-true")]
    fn const_string_and_template_expressions_fold(#[case] dts: &str, #[case] expected: &str) {
        assert_eq!(
            parse_declared(dts, "Out"),
            ValueType {
                kind: ValueKind::Alias {
                    name: "Out".to_owned(),
                    members: vec![UnionMember::StringLiteral {
                        value: expected.to_owned(),
                        label: None,
                    }],
                },
                nullish: Nullish::Neither,
            }
        );
    }

    #[rstest::rstest]
    #[case::identifier("const BAD = foo + 'bar' as const; type Out = typeof BAD;")]
    #[case::template_identifier("const BAD = `col-${foo}` as const; type Out = typeof BAD;")]
    #[case::call("const BAD = foo() + 'bar' as const; type Out = typeof BAD;")]
    fn non_constant_string_expressions_stay_unresolved(#[case] dts: &str) {
        assert!(matches!(parse_declared(dts, "Out").kind, ValueKind::Unknown(_)));
    }
}
