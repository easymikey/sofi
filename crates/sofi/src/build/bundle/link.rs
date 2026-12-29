//! ESM module linking, live-binding rewriting, browser define folding, and minification.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    fmt::Write as _,
    path::{Path, PathBuf},
};

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        BindingIdentifier, ExportDefaultDeclarationKind, Expression,
        ImportDeclarationSpecifier::{
            ImportDefaultSpecifier, ImportNamespaceSpecifier, ImportSpecifier,
        },
        ModuleDeclaration, ModuleExportName, Program, Statement,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_codegen::{Codegen, CodegenOptions};
use oxc_minifier::{Minifier, MinifierOptions};
use oxc_parser::Parser;
use oxc_semantic::{AstNodes, Reference, Scoping, Semantic, SemanticBuilder, SymbolId};
use oxc_span::{GetSpan as _, SourceType, Span};

use crate::build::bundle::{
    CssMode,
    error::BundleError,
    prune::{
        BundlePlan, ExportDemand, ModulePurity, as_import_declaration, bound_decl_names,
        is_json_module, is_type_only_export_from, is_type_only_import,
    },
    registry::PackageRegistry,
    trace::{ModuleGraph, ModuleWrapping, ParsedModule, trace_graph},
};

/// Result of bundling and minifying the reachable ESM graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundledJs {
    /// First 12 lowercase hex characters of the SHA-256 digest of `code`.
    pub hash: String,
    /// Minified ES module JavaScript bytes.
    pub code: String,
}

/// Bundles `entry_specifiers` and all reachable static/literal-dynamic ESM dependencies
/// into one self-contained minified ES module. Reads of the global `process.env.NODE_ENV`
/// are defined as `"production"` at build time. This does not install a runtime `process`
/// polyfill: writes still require a runtime target and do not change subsequent folded reads.
///
/// # Errors
/// Returns an error if resolving, reading, parsing or linking fails.
pub fn bundle_esm(
    registry: &PackageRegistry,
    entry_specifiers: &[String],
) -> Result<BundledJs, BundleError> {
    bundle_entries_with_inputs(
        registry,
        entry_specifiers.iter().map(String::as_str),
        Delivery::Standalone,
    )
    .map(|(js, _)| js)
}

#[derive(Clone, Copy)]
pub(in crate::build) enum Delivery {
    Standalone,
    Components(CssMode),
}

// HTMX normally collects only native form controls. Install once across bundles.
const VALUE_BRIDGE: &str = r#"
if (!globalThis.__sofiHtmxValues) {
  document.addEventListener("htmx:configRequest", ({detail:{elt,parameters}}) => {
    if (!elt?.localName?.includes("-") || elt.disabled || elt.hasAttribute("disabled") || elt.matches?.(":disabled")) return;
    const name = elt.getAttribute("name");
    if (name && name !== "__proto__" && !Object.hasOwn(parameters, name) && elt.value != null) {
      parameters[name] = Array.isArray(elt.value) ? elt.value.map(String) : String(elt.value);
    }
  });
  globalThis.__sofiHtmxValues = true;
}"#;

pub(in crate::build) fn bundle_entries_with_inputs<'s>(
    registry: &PackageRegistry,
    entry_specifiers: impl Iterator<Item = &'s str>,
    delivery: Delivery,
) -> Result<(BundledJs, BTreeMap<PathBuf, String>), BundleError> {
    // Keep source and AST together only through linking, not through minification.
    let (unminified, inputs) = {
        let arena = Allocator::default();
        let graph = trace_graph(&arena, registry, entry_specifiers)?;
        let inputs = graph
            .modules
            .iter()
            .map(|module| (module.path.clone(), crate::build::digest(module.source.as_bytes())))
            .collect();
        (assemble_bundle(&graph, registry, delivery)?, inputs)
    };
    let code = if unminified.is_empty() { String::new() } else { minify_esm(&unminified)? };
    let full_hash = crate::build::digest(code.as_bytes());
    let hash = format!("{full_hash:.12}");
    Ok((BundledJs { hash, code }, inputs))
}

// Native bundles are always minified browser assets; their mode does not depend on
// the Cargo profile or the environment of the machine doing the bundling.
struct BrowserDefines<'a> {
    scoping: Scoping,
    ast: AstBuilder<'a>,
}

fn is_node_env(scoping: &Scoping, expr: &Expression<'_>) -> bool {
    let Some(mode) = expr.get_member_expr() else { return false };
    let Some(env) = mode.object().get_member_expr() else { return false };
    let Expression::Identifier(process) = env.object().get_inner_expression() else {
        return false;
    };
    mode.static_property_name() == Some("NODE_ENV")
        && env.static_property_name() == Some("env")
        && process.name == "process"
        && process
            .reference_id
            .get()
            .is_some_and(|id| scoping.get_reference(id).symbol_id().is_none())
}

impl<'a> VisitMut<'a> for BrowserDefines<'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        fold_browser_define(self, it);
    }
}

fn fold_browser_define<'a>(visitor: &mut BrowserDefines<'a>, expr: &mut Expression<'a>) {
    // Unlike assignment targets, delete operands are represented as expressions.
    if let Expression::UnaryExpression(unary) = expr
        && unary.operator.is_delete()
        && is_node_env(&visitor.scoping, &unary.argument)
    {
        return;
    }
    if is_node_env(&visitor.scoping, expr) {
        *expr = Expression::new_string_literal(expr.span(), "production", None, &visitor.ast);
    } else {
        walk_mut::walk_expression(visitor, expr);
    }
}

pub(in crate::build::bundle) fn minify_esm(source: &str) -> Result<String, BundleError> {
    let allocator = Allocator::default();
    let mut ret = Parser::new(&allocator, source, SourceType::mjs()).parse();
    if let Some(err) = ret.diagnostics.first() {
        return Err(BundleError::Link(format!("internal bundler generated invalid JS: {err}")));
    }
    let scoping = SemanticBuilder::new().build(&ret.program).semantic.into_scoping();
    if scoping.root_unresolved_references().contains_key("process") {
        BrowserDefines { scoping, ast: AstBuilder::new(&allocator) }
            .visit_program(&mut ret.program);
    }
    let min = Minifier::new(MinifierOptions::default()).minify(&allocator, &mut ret.program);
    Ok(Codegen::new()
        .with_options(CodegenOptions::minify())
        .with_scoping(min.scoping)
        .with_private_member_mappings(min.class_private_mappings)
        .build(&ret.program)
        .code)
}

fn assemble_bundle(
    graph: &ModuleGraph<'_>,
    registry: &PackageRegistry,
    delivery: Delivery,
) -> Result<String, BundleError> {
    if graph.modules.is_empty() {
        return Ok(String::new());
    }
    let css = match delivery {
        Delivery::Standalone => CssMode::Minify,
        Delivery::Components(mode) => mode,
    };
    let plan = BundlePlan::build(graph, registry, css);
    if plan.kept().is_empty() {
        return Ok(String::new());
    }
    let mut out = String::from(
        "\"use strict\";\n\
         const __c = new Map();\n\
         function __e(fn) {\n\
           let ex = __c.get(fn);\n\
           if (ex) return ex;\n\
           ex = Object.create(null);\n\
           __c.set(fn, ex);\n\
           fn(ex);\n\
           return ex;\n\
         }\n\
         function __d(fn) {\n\
           return Promise.resolve().then(() => __e(fn));\n\
         }\n\
         function __star(dst, src) {\n\
           for (const k of Object.keys(src)) {\n\
             if (k !== \"default\" && !Object.prototype.hasOwnProperty.call(dst, k)) {\n\
               Object.defineProperty(dst, k, { enumerable: true, get: () => src[k] });\n\
             }\n\
           }\n\
         }\n",
    );
    plan.kept()
        .iter()
        .try_for_each(|&old_id| append_rewritten_module(&mut out, old_id, graph, &plan))?;
    graph.entries.iter().filter_map(|&entry_id| plan.new_id(entry_id)).for_each(|new_id| {
        let () = writeln!(out, "__e(__m{new_id});").unwrap_or(());
    });
    if matches!(delivery, Delivery::Components(_)) {
        let () = out.write_str(VALUE_BRIDGE).unwrap_or(());
    }
    Ok(out)
}

fn append_rewritten_module(
    out: &mut String,
    old_id: usize,
    graph: &ModuleGraph<'_>,
    plan: &BundlePlan<'_>,
) -> Result<(), BundleError> {
    let (Some(module), Some(new_id)) = (graph.modules.get(old_id), plan.new_id(old_id)) else {
        return Ok(());
    };
    let rewritten = rewrite_module(old_id, module, graph, plan)?;
    let () = writeln!(out, "function __m{new_id}(__ex) {{\n{rewritten}\n}}").unwrap_or(());
    Ok(())
}

struct ModuleRewrite {
    hoisted_imports: String,
    hoisted_exports: String,
    // Final key component keeps source order for edits with equal spans.
    edits: BTreeMap<(usize, usize, usize), String>,
}

impl ModuleRewrite {
    fn edit(&mut self, start: usize, end: usize, replacement: String) {
        self.edits.entry((start, end, self.edits.len())).or_insert(replacement);
    }
}

#[derive(Clone, Copy)]
enum JsonQuote {
    Outside,
    Inside,
    Escaped,
}

fn step_json_depth(
    (quote, depth): (JsonQuote, u8),
    byte: u8,
) -> core::ops::ControlFlow<(), (JsonQuote, u8)> {
    let next = match quote {
        JsonQuote::Inside if byte == b'\\' => (JsonQuote::Escaped, depth),
        JsonQuote::Inside if byte == b'"' => (JsonQuote::Outside, depth),
        JsonQuote::Escaped | JsonQuote::Inside => (JsonQuote::Inside, depth),
        JsonQuote::Outside if byte == b'"' => (JsonQuote::Inside, depth),
        JsonQuote::Outside if matches!(byte, b'[' | b'{') => (JsonQuote::Outside, depth + 1),
        JsonQuote::Outside if matches!(byte, b']' | b'}') => {
            (JsonQuote::Outside, depth.saturating_sub(1))
        }
        JsonQuote::Outside => (JsonQuote::Outside, depth),
    };
    if next.1 == 128 {
        core::ops::ControlFlow::Break(())
    } else {
        core::ops::ControlFlow::Continue(next)
    }
}

// IgnoredAny uses a growable stack instead of serde_json's normal recursion limit.
// Bound that stack before validation; the deserializer still checks all syntax.
fn check_json_depth(text: &str) -> Result<(), serde_json::Error> {
    if text.bytes().try_fold((JsonQuote::Outside, 0_u8), step_json_depth).is_break() {
        return Err(serde::de::Error::custom("recursion limit exceeded"));
    }
    Ok(())
}

fn rewrite_json_module(path: &Path, source: &str) -> Result<String, BundleError> {
    let invalid = |err| BundleError::JsonModule { path: path.into(), source: err };
    let text = source.strip_prefix('\u{feff}').unwrap_or(source);
    check_json_depth(text).map_err(invalid)?;
    // Validate the entire document without rounding numbers or rejecting 1e400.
    serde_json::from_str::<serde::de::IgnoredAny>(text).map_err(invalid)?;
    // Escape separators in the JSON text so they also stay escaped after JS minification.
    let text: Cow<'_, str> = if text.contains(['\u{2028}', '\u{2029}']) {
        Cow::Owned(text.replace('\u{2028}', r"\u2028").replace('\u{2029}', r"\u2029"))
    } else {
        Cow::Borrowed(text)
    };
    // JSON.parse keeps __proto__ as an own data property, unlike an object literal.
    let literal = serde_json::to_string(text.as_ref()).map_err(invalid)?;
    Ok(format!("__ex.default = JSON.parse({literal});"))
}

fn rewrite_module(
    old_id: usize,
    module: &ParsedModule<'_>,
    graph: &ModuleGraph<'_>,
    plan: &BundlePlan<'_>,
) -> Result<String, BundleError> {
    if is_json_module(&module.path) {
        return rewrite_json_module(&module.path, module.source);
    }
    if let Some(err) = &module.analysis.parse_error {
        return Err(BundleError::Parse { path: module.path.clone(), message: err.clone() });
    }
    let mut ctx = RewriteCtx {
        old_id,
        path: &module.path,
        source: module.source,
        deps: &module.deps,
        plan,
        rewrite: ModuleRewrite {
            hoisted_imports: String::new(),
            hoisted_exports: String::new(),
            edits: BTreeMap::new(),
        },
        next_tmp: 0,
    };
    if let Some(program) = module.analysis.syntax {
        rewrite_esm_program(&mut ctx, program)?;
    }
    module
        .analysis
        .imports
        .iter()
        .for_each(|(span, spec)| visit_dynamic_import(&mut ctx, *span, spec));
    module
        .analysis
        .requires
        .iter()
        .try_for_each(|(span, spec)| rewrite_require(&mut ctx, graph, *span, spec))?;
    let body = apply_edits(module.source, ctx.rewrite);
    match module.analysis.wrapping {
        ModuleWrapping::CommonJs => {
            // Install the getter before evaluation: a cyclic require sees the current module.exports.
            Ok(format!(
                "const __module = {{exports: {{}}}}; Object.defineProperty(__ex, 'default', {{enumerable:true,get:()=>__module.exports}}); (function(module,exports){{\n{body}\n}}).call(__module.exports,__module,__module.exports); __star(__ex,__module.exports ?? {{}});"
            ))
        }
        ModuleWrapping::Direct => Ok(body),
    }
}

fn rewrite_require(
    ctx: &mut RewriteCtx<'_>,
    graph: &ModuleGraph<'_>,
    span: Span,
    spec: &str,
) -> Result<(), BundleError> {
    let &old_dep_id = ctx.deps.get(spec).ok_or_else(|| unresolved_spec_error(ctx.path, spec))?;
    let new_dep_id = ctx.plan.new_id(old_dep_id).unwrap_or(old_dep_id);
    let raw = graph.modules.get(old_dep_id).is_some_and(|target| {
        target.analysis.wrapping == ModuleWrapping::CommonJs || is_json_module(&target.path)
    });
    let expr = if raw {
        format!("(0,__e(__m{new_dep_id}).default)")
    } else {
        format!("__e(__m{new_dep_id})")
    };
    let (start, end) = span_range(ctx.source, span);
    ctx.rewrite.edit(start, end, expr);
    Ok(())
}

struct RewriteCtx<'a> {
    old_id: usize,
    path: &'a Path,
    source: &'a str,
    deps: &'a BTreeMap<String, usize>,
    plan: &'a BundlePlan<'a>,
    rewrite: ModuleRewrite,
    next_tmp: usize,
}

fn unresolved_spec_error(path: &Path, spec: &str) -> BundleError {
    BundleError::Link(format!(
        "cannot bundle `{}`: unresolved or external module specifier `{spec}`",
        path.display()
    ))
}

fn fresh_tmp(ctx: &mut RewriteCtx<'_>, prefix: &str) -> String {
    let id = ctx.next_tmp;
    ctx.next_tmp += 1;
    format!("__{prefix}{id}")
}

fn visit_dynamic_import(ctx: &mut RewriteCtx<'_>, span: Option<Span>, spec: &str) {
    let (Some(full_span), Some(&old_dep_id)) = (span, ctx.deps.get(spec)) else {
        return;
    };
    let Some(new_dep_id) = ctx.plan.new_id(old_dep_id) else {
        return;
    };
    let (start, end) = span_range(ctx.source, full_span);
    ctx.rewrite.edit(start, end, format!("__d(__m{new_dep_id})"));
}

fn rewrite_esm_program<'a>(
    ctx: &mut RewriteCtx<'_>,
    program: &'a Program<'a>,
) -> Result<(), BundleError> {
    let mut imported = BTreeMap::new();
    program
        .body
        .iter()
        .filter_map(Statement::as_module_declaration)
        .filter_map(as_import_declaration)
        .try_for_each(|decl| rewrite_import(ctx, &mut imported, decl))?;
    program
        .body
        .iter()
        .filter_map(Statement::as_module_declaration)
        .try_for_each(|decl| visit_export_declaration(ctx, &imported, decl))?;
    rewrite_live_bindings(ctx, &imported, program);
    Ok(())
}

fn visit_export_declaration(
    ctx: &mut RewriteCtx<'_>,
    imported: &BTreeMap<&str, (&BindingIdentifier<'_>, String)>,
    decl: &ModuleDeclaration<'_>,
) -> Result<(), BundleError> {
    match decl {
        ModuleDeclaration::ImportDeclaration(_)
        | ModuleDeclaration::TSExportAssignment(_)
        | ModuleDeclaration::TSNamespaceExportDeclaration(_) => Ok(()),
        ModuleDeclaration::ExportDeclaration(d) => {
            rewrite_export_decl(ctx, d);
            Ok(())
        }
        ModuleDeclaration::ExportNamedDeclaration(d) => {
            rewrite_export_named(ctx, imported, d);
            Ok(())
        }
        ModuleDeclaration::ExportFromDeclaration(d) => rewrite_export_from(ctx, d),
        ModuleDeclaration::ExportDefaultDeclaration(d) => {
            rewrite_export_default(ctx, d);
            Ok(())
        }
        ModuleDeclaration::ExportAllDeclaration(d) => rewrite_export_all(ctx, d),
    }
}

fn rewrite_live_bindings<'a>(
    ctx: &mut RewriteCtx<'_>,
    imported: &BTreeMap<&'a str, (&'a BindingIdentifier<'a>, String)>,
    program: &'a Program<'a>,
) {
    #[cfg(feature = "minify-css")]
    use crate::build::bundle::css;
    #[cfg(not(feature = "minify-css"))]
    let has_lit = false;
    #[cfg(feature = "minify-css")]
    let has_lit = ctx.plan.css == CssMode::Minify
        && program
            .body
            .iter()
            .filter_map(Statement::as_module_declaration)
            .filter_map(as_import_declaration)
            .any(css::is_lit_import);
    if imported.is_empty() && !has_lit {
        return;
    }
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    // The linked bundle no longer distinguishes Lit imports from unrelated helpers.
    #[cfg(feature = "minify-css")]
    let edit_css = |span, replacement| {
        let (start, end) = span_range(ctx.source, span);
        ctx.rewrite.edit(start, end, replacement);
    };
    #[cfg(feature = "minify-css")]
    if has_lit {
        css::minify_lit_css(&semantic, edit_css);
    }
    for (&local, (ident, target_expr)) in imported {
        rewrite_binding_refs(ctx, &semantic, (local, target_expr), ident.symbol_id.get());
    }
}

fn rewrite_binding_refs(
    ctx: &mut RewriteCtx<'_>,
    semantic: &Semantic<'_>,
    names: (&str, &str),
    sym_id: Option<SymbolId>,
) {
    let Some(sym_id) = sym_id else {
        return;
    };
    let nodes = semantic.nodes();
    for reference in semantic.scoping().get_resolved_references(sym_id) {
        edit_binding_ref(ctx, nodes, reference, names);
    }
}

fn edit_binding_ref(
    ctx: &mut RewriteCtx<'_>,
    nodes: &AstNodes<'_>,
    reference: &Reference,
    (local, target_expr): (&str, &str),
) {
    let node_id = reference.node_id();
    let Some(replacement) =
        live_binding_replacement(nodes.parent_kind(node_id), reference, local, target_expr)
    else {
        return;
    };
    let (start, end) = span_range(ctx.source, nodes.get_node(node_id).span());
    ctx.rewrite.edit(start, end, replacement);
}

fn live_binding_replacement(
    parent: AstKind<'_>,
    reference: &Reference,
    local: &str,
    target_expr: &str,
) -> Option<String> {
    if matches!(parent, AstKind::ExportSpecifier(_)) {
        return None;
    }
    if let AstKind::ObjectProperty(prop) = parent
        && prop.shorthand
    {
        return Some(format!("{local}: (0, {target_expr})"));
    }
    if matches!(parent, AstKind::AssignmentTargetPropertyIdentifier(_)) && reference.is_write() {
        return Some(format!("{local}: {target_expr}"));
    }
    if reference.is_write() {
        return Some(target_expr.to_owned());
    }
    Some(format!("(0, {target_expr})"))
}

fn module_eval_expr(new_dep_id: usize, purity: ModulePurity) -> String {
    match purity {
        ModulePurity::Pure => format!("/* @__PURE__ */ __e(__m{new_dep_id})"),
        ModulePurity::Impure => format!("__e(__m{new_dep_id})"),
    }
}

fn rewrite_import<'a>(
    ctx: &mut RewriteCtx<'_>,
    imported: &mut BTreeMap<&'a str, (&'a BindingIdentifier<'a>, String)>,
    decl: &'a oxc_ast::ast::ImportDeclaration<'a>,
) -> Result<(), BundleError> {
    let (start, end) = span_range(ctx.source, decl.span);
    ctx.rewrite.edit(start, end, String::new());
    if is_type_only_import(decl) {
        return Ok(());
    }
    let source_spec = decl.source.value.as_str();
    let Some(&old_dep_id) = ctx.deps.get(source_spec) else {
        return Err(unresolved_spec_error(ctx.path, source_spec));
    };
    let Some(new_dep_id) = ctx.plan.new_id(old_dep_id) else {
        return Ok(());
    };
    let purity = ctx.plan.module_purity(old_dep_id);
    let Some(specifiers) = decl.specifiers.as_deref().filter(|specs| !specs.is_empty()) else {
        let stmt = side_effect_only_stmt(new_dep_id, purity);
        let () = write!(ctx.rewrite.hoisted_imports, "{stmt}").unwrap_or(());
        return Ok(());
    };
    let tmp = fresh_tmp(ctx, "imp");
    let call = module_eval_expr(new_dep_id, purity);
    let () = writeln!(ctx.rewrite.hoisted_imports, "const {tmp} = {call};").unwrap_or(());
    specifiers.iter().for_each(|specifier| {
        record_import_specifier(&mut ctx.rewrite.hoisted_imports, imported, &tmp, specifier);
    });
    Ok(())
}

fn record_import_specifier<'a>(
    hoisted: &mut String,
    imported: &mut BTreeMap<&'a str, (&'a BindingIdentifier<'a>, String)>,
    mod_var: &str,
    specifier: &'a oxc_ast::ast::ImportDeclarationSpecifier<'a>,
) {
    match specifier {
        ImportDefaultSpecifier(s) => {
            let local = s.local.name.as_str();
            imported.entry(local).or_insert((&s.local, format!("{mod_var}[\"default\"]")));
        }
        ImportNamespaceSpecifier(s) => {
            let local = s.local.name.as_str();
            let () = writeln!(hoisted, "const {local} = {mod_var};").unwrap_or(());
        }
        ImportSpecifier(s) if !s.import_kind.is_type() => {
            let local = s.local.name.as_str();
            let key = js_string_literal(s.imported.name().as_str());
            imported.entry(local).or_insert((&s.local, format!("{mod_var}[{key}]")));
        }
        ImportSpecifier(_) => {}
    }
}

fn rewrite_export_decl(ctx: &mut RewriteCtx<'_>, decl: &oxc_ast::ast::ExportDeclaration<'_>) {
    let (outer_start, _) = span_range(ctx.source, decl.span);
    let (inner_start, _) = span_range(ctx.source, decl.declaration.span());
    if inner_start > outer_start {
        ctx.rewrite.edit(outer_start, inner_start, String::new());
    }
    for name in bound_decl_names(&decl.declaration)
        .into_iter()
        .filter(|name| ctx.plan.needs_export(ctx.old_id, name))
    {
        let () =
            writeln!(ctx.rewrite.hoisted_exports, "{}", export_getter(name, name)).unwrap_or(());
    }
}

fn rewrite_export_named(
    ctx: &mut RewriteCtx<'_>,
    imported: &BTreeMap<&str, (&BindingIdentifier<'_>, String)>,
    decl: &oxc_ast::ast::ExportNamedDeclaration<'_>,
) {
    let (start, end) = span_range(ctx.source, decl.span);
    ctx.rewrite.edit(start, end, String::new());
    if decl.export_kind.is_type() {
        return;
    }
    let old_id = ctx.old_id;
    let plan = ctx.plan;
    decl.specifiers
        .iter()
        .filter(|spec| {
            !spec.export_kind.is_type() && plan.needs_export(old_id, spec.exported.name().as_str())
        })
        .for_each(|spec| {
            let local = spec.local.name().as_str();
            let target = imported.get(local).map(|(_, expr)| expr.as_str()).unwrap_or(local);
            let line = export_getter(spec.exported.name().as_str(), target);
            let () = writeln!(ctx.rewrite.hoisted_exports, "{line}").unwrap_or(());
        });
}

fn rewrite_export_from(
    ctx: &mut RewriteCtx<'_>,
    decl: &oxc_ast::ast::ExportFromDeclaration<'_>,
) -> Result<(), BundleError> {
    let (start, end) = span_range(ctx.source, decl.span);
    if is_type_only_export_from(decl) {
        ctx.rewrite.edit(start, end, String::new());
        return Ok(());
    }
    let source_spec = decl.source.value.as_str();
    let Some(&old_dep_id) = ctx.deps.get(source_spec) else {
        return Err(unresolved_spec_error(ctx.path, source_spec));
    };
    let Some(new_dep_id) = ctx.plan.new_id(old_dep_id) else {
        ctx.rewrite.edit(start, end, String::new());
        return Ok(());
    };
    let replacement = export_from_replacement(ctx, decl, old_dep_id, new_dep_id);
    ctx.rewrite.edit(start, end, replacement);
    Ok(())
}

fn side_effect_only_stmt(new_dep_id: usize, purity: ModulePurity) -> String {
    match purity {
        ModulePurity::Pure => String::new(),
        ModulePurity::Impure => format!("__e(__m{new_dep_id});"),
    }
}

fn export_from_replacement(
    ctx: &mut RewriteCtx<'_>,
    decl: &oxc_ast::ast::ExportFromDeclaration<'_>,
    old_dep_id: usize,
    new_dep_id: usize,
) -> String {
    let old_id = ctx.old_id;
    let plan = ctx.plan;
    let purity = plan.module_purity(old_dep_id);
    let needed: Vec<_> = decl
        .specifiers
        .iter()
        .filter(|spec| {
            !spec.export_kind.is_type() && plan.needs_export(old_id, spec.exported.name().as_str())
        })
        .collect();
    if needed.is_empty() {
        return side_effect_only_stmt(new_dep_id, purity);
    }
    let tmp = fresh_tmp(ctx, "re");
    let props: Vec<String> = needed.into_iter().map(|spec| reexport_prop(&tmp, spec)).collect();
    let call = module_eval_expr(new_dep_id, purity);
    format!("const {tmp} = {call}; Object.defineProperties(__ex, {{ {} }});", props.join(", "))
}

fn reexport_prop(tmp: &str, spec: &oxc_ast::ast::ExportSpecifier<'_>) -> String {
    let exported = js_string_literal(spec.exported.name().as_str());
    let local = js_string_literal(spec.local.name().as_str());
    format!("{exported}: {{ enumerable: true, get: () => {tmp}[{local}] }}")
}

fn rewrite_export_default(
    ctx: &mut RewriteCtx<'_>,
    decl: &oxc_ast::ast::ExportDefaultDeclaration<'_>,
) {
    let (outer_start, outer_end) = span_range(ctx.source, decl.span);
    let (inner_start, inner_end) = span_range(ctx.source, decl.declaration.span());
    let demand = if ctx.plan.needs_export(ctx.old_id, "default") {
        ExportDemand::Needed
    } else {
        ExportDemand::Unused
    };
    if let Some(name) = named_default_export(&decl.declaration) {
        push_named_default_export(ctx, outer_start, inner_start, (name, demand));
    } else if inner_start > outer_start {
        push_anonymous_default_export(
            ctx,
            (outer_start, outer_end),
            (inner_start, inner_end),
            demand,
        );
    }
}

fn push_anonymous_default_export(
    ctx: &mut RewriteCtx<'_>,
    (outer_start, outer_end): (usize, usize),
    (inner_start, inner_end): (usize, usize),
    demand: ExportDemand,
) {
    let has_semi = ctx.source.get(inner_end..outer_end).is_some_and(|tail| tail.contains(';'));
    let (prefix, suffix) = match (demand, has_semi) {
        (ExportDemand::Needed, true) => ("__ex.default = ", ""),
        (ExportDemand::Needed, false) => ("__ex.default = ", ";"),
        (ExportDemand::Unused, true) => (";(", ")"),
        (ExportDemand::Unused, false) => (";(", ");"),
    };
    ctx.rewrite.edit(outer_start, inner_start, prefix.to_owned());
    if !suffix.is_empty() {
        ctx.rewrite.edit(inner_end, inner_end, suffix.to_owned());
    }
}

fn named_default_export<'a>(decl: &'a ExportDefaultDeclarationKind<'a>) -> Option<&'a str> {
    if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = decl {
        return f.id.as_ref().map(|id| id.name.as_str());
    }
    if let ExportDefaultDeclarationKind::ClassDeclaration(c) = decl {
        return c.id.as_ref().map(|id| id.name.as_str());
    }
    None
}

fn push_named_default_export(
    ctx: &mut RewriteCtx<'_>,
    outer_start: usize,
    inner_start: usize,
    (name, demand): (&str, ExportDemand),
) {
    if inner_start > outer_start {
        ctx.rewrite.edit(outer_start, inner_start, String::new());
    }
    if matches!(demand, ExportDemand::Needed) {
        let () = writeln!(ctx.rewrite.hoisted_exports, "{}", export_getter("default", name))
            .unwrap_or(());
    }
}

fn rewrite_export_all(
    ctx: &mut RewriteCtx<'_>,
    decl: &oxc_ast::ast::ExportAllDeclaration<'_>,
) -> Result<(), BundleError> {
    let (start, end) = span_range(ctx.source, decl.span);
    if decl.export_kind.is_type() {
        ctx.rewrite.edit(start, end, String::new());
        return Ok(());
    }
    let source_spec = decl.source.value.as_str();
    let Some(&old_dep_id) = ctx.deps.get(source_spec) else {
        return Err(unresolved_spec_error(ctx.path, source_spec));
    };
    let Some(new_dep_id) = ctx.plan.new_id(old_dep_id) else {
        ctx.rewrite.edit(start, end, String::new());
        return Ok(());
    };
    let replacement = export_all_replacement(ctx, (old_dep_id, new_dep_id), decl.exported.as_ref());
    ctx.rewrite.edit(start, end, replacement);
    Ok(())
}

fn export_all_replacement(
    ctx: &mut RewriteCtx<'_>,
    (old_dep_id, new_dep_id): (usize, usize),
    exported: Option<&ModuleExportName<'_>>,
) -> String {
    let purity = ctx.plan.module_purity(old_dep_id);
    if exported.is_none() && ctx.plan.needs_star_forward(ctx.old_id, old_dep_id) {
        return format!("__star(__ex, __e(__m{new_dep_id}));");
    }
    let Some(name) = exported.filter(|n| ctx.plan.needs_export(ctx.old_id, n.name().as_str()))
    else {
        return side_effect_only_stmt(new_dep_id, purity);
    };
    let tmp = fresh_tmp(ctx, "ns");
    let key = js_string_literal(name.name().as_str());
    let call = module_eval_expr(new_dep_id, purity);
    format!(
        "const {tmp} = {call}; \
         Object.defineProperty(__ex, {key}, {{ enumerable: true, get: () => {tmp} }});"
    )
}

fn export_getter(exported: &str, local: &str) -> String {
    let key = js_string_literal(exported);
    format!("Object.defineProperty(__ex, {key}, {{ enumerable: true, get: () => {local} }});")
}

fn apply_edits(source: &str, rewrite: ModuleRewrite) -> String {
    let body = rewrite
        .edits
        .into_iter()
        .map(Some)
        .chain(std::iter::once(None))
        .scan(0_usize, |cursor, item| Some(apply_one_edit(source, cursor, item)))
        .flatten();
    [Cow::Owned(rewrite.hoisted_exports), Cow::Owned(rewrite.hoisted_imports)]
        .into_iter()
        .chain(body)
        .collect()
}

fn apply_one_edit<'a>(
    source: &'a str,
    cursor: &mut usize,
    item: Option<((usize, usize, usize), String)>,
) -> [Cow<'a, str>; 2] {
    let Some(((start, end, _), replacement)) = item else {
        return [Cow::Borrowed(source.get(*cursor..).unwrap_or_default()), Cow::Borrowed("")];
    };
    if start < *cursor || end > source.len() {
        return [Cow::Borrowed(""), Cow::Borrowed("")];
    }
    let unchanged = source.get(*cursor..start).unwrap_or_default();
    *cursor = end;
    [Cow::Borrowed(unchanged), Cow::Owned(replacement)]
}

fn span_range(source: &str, span: Span) -> (usize, usize) {
    let start = usize::try_from(span.start).unwrap_or(source.len()).min(source.len());
    let end = usize::try_from(span.end).unwrap_or(source.len()).min(source.len());
    (start, end.max(start))
}

fn js_string_literal(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
}
