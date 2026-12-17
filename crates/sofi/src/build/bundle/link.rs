//! ESM module linking, declaration rewriting, browser define folding, and minification.

use std::{collections::BTreeMap, fmt::Write as _, path::Path};

use super::{
    registry::PackageRegistry,
    trace::{ModuleGraph, ParsedModule, trace_graph},
};
use oxc_allocator::Allocator;
use oxc_ast::{
    ast::{
        ExportDefaultDeclarationKind, Expression, ModuleDeclaration, ModuleExportName, Statement,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_codegen::{Codegen, CodegenOptions};
use oxc_ecmascript::BoundNames as _;
use oxc_minifier::{Minifier, MinifierOptions};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan as _, SourceType, Span};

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
) -> Result<BundledJs, String> {
    bundle_entries(registry, entry_specifiers.iter().map(String::as_str))
}

pub(in crate::build) fn bundle_entries<'s>(
    registry: &PackageRegistry,
    entry_specifiers: impl Iterator<Item = &'s str>,
) -> Result<BundledJs, String> {
    // Keep source and AST together only through linking, not through minification.
    let unminified = {
        let arena = Allocator::default();
        let graph = trace_graph(&arena, registry, entry_specifiers)?;
        assemble_bundle(&graph)?
    };
    let code = if unminified.is_empty() { String::new() } else { minify_esm(&unminified)? };
    let mut hash = crate::build::digest(code.as_bytes());
    hash.truncate(12);
    Ok(BundledJs { hash, code })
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

pub(super) fn minify_esm(source: &str) -> Result<String, String> {
    let allocator = Allocator::default();
    let mut ret = Parser::new(&allocator, source, SourceType::mjs()).parse();
    if let Some(err) = ret.diagnostics.first() {
        return Err(format!("internal bundler generated invalid JS: {err}"));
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

fn assemble_bundle(graph: &ModuleGraph<'_>) -> Result<String, String> {
    if graph.modules.is_empty() {
        return Ok(String::new());
    }
    let mut out = String::from(
        "\"use strict\";\n\
         const __c = Object.create(null);\n\
         function __e(id) {\n\
           if (__c[id]) return __c[id];\n\
           const ex = Object.create(null);\n\
           __c[id] = ex;\n\
           __m[id](ex);\n\
           return ex;\n\
         }\n\
         function __star(dst, src) {\n\
           for (const k of Object.keys(src)) {\n\
             if (k !== \"default\" && !Object.prototype.hasOwnProperty.call(dst, k)) {\n\
               Object.defineProperty(dst, k, { enumerable: true, get: () => src[k] });\n\
             }\n\
           }\n\
         }\n\
         const __m = [\n",
    );
    graph.modules.iter().try_for_each(|module| {
        let rewritten = rewrite_module(module, graph)?;
        let () = writeln!(out, "function(__ex) {{\n{rewritten}\n}},").unwrap_or(());
        Ok::<_, String>(())
    })?;
    out += "];\n";
    graph.entries.iter().for_each(|entry_id| {
        let () = writeln!(out, "__e({entry_id});").unwrap_or(());
    });
    Ok(out)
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

#[derive(Debug, thiserror::Error)]
#[error("invalid JSON module {}: {source}", path.display())]
struct JsonModuleError<'a> {
    path: &'a Path,
    source: serde_json::Error,
}

// IgnoredAny uses a growable stack instead of serde_json's normal recursion limit.
// Bound that stack before validation; the deserializer still checks all syntax.
fn check_json_depth(text: &str) -> Result<(), serde_json::Error> {
    let mut depth = 0_u8;
    let mut quoted = false;
    let mut escaped = false;
    let too_deep = text.bytes().any(|byte| {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b'[' | b'{' if !quoted => depth += 1,
            b']' | b'}' if !quoted => depth = depth.saturating_sub(1),
            _ => (),
        }
        depth == 128
    });
    if too_deep {
        return Err(serde::de::Error::custom("recursion limit exceeded"));
    }
    Ok(())
}

fn rewrite_json_module<'a>(path: &'a Path, source: &str) -> Result<String, JsonModuleError<'a>> {
    let invalid = |err| JsonModuleError { path, source: err };
    let text = source.strip_prefix('\u{feff}').unwrap_or(source);
    check_json_depth(text).map_err(invalid)?;
    // Validate the entire document without rounding numbers or rejecting 1e400.
    serde_json::from_str::<serde::de::IgnoredAny>(text).map_err(invalid)?;
    // Escape separators in the JSON text so they also stay escaped after JS minification.
    let escaped;
    let text = if text.contains(['\u{2028}', '\u{2029}']) {
        escaped = text.replace('\u{2028}', r"\u2028").replace('\u{2029}', r"\u2029");
        &escaped
    } else {
        text
    };
    // JSON.parse keeps __proto__ as an own data property, unlike an object literal.
    let literal = serde_json::to_string(text).map_err(invalid)?;
    Ok(format!("__ex.default = JSON.parse({literal});"))
}

fn rewrite_module(module: &ParsedModule<'_>, graph: &ModuleGraph<'_>) -> Result<String, String> {
    if module.path.extension().and_then(|e| e.to_str()) == Some("json") {
        return rewrite_json_module(&module.path, module.source).map_err(|err| err.to_string());
    }
    if let Some(err) = &module.analysis.parse_error {
        return Err(format!("failed to parse {}: {err}", module.path.display()));
    }
    let mut ctx = RewriteCtx {
        path: &module.path,
        source: module.source,
        deps: &module.deps,
        rewrite: ModuleRewrite {
            hoisted_imports: String::new(),
            hoisted_exports: String::new(),
            edits: BTreeMap::new(),
        },
        next_tmp: 0,
    };
    if let Some(program) = module.analysis.syntax {
        program.body.iter().try_for_each(|stmt| visit_top_statement(&mut ctx, stmt))?;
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
    if module.analysis.wrapper {
        // Install the getter before evaluation: a cyclic require sees the current module.exports.
        Ok(format!(
            "const __module = {{exports: {{}}}}; Object.defineProperty(__ex, 'default', {{enumerable:true,get:()=>__module.exports}}); (function(module,exports){{\n{body}\n}}).call(__module.exports,__module,__module.exports); __star(__ex,__module.exports ?? {{}});"
        ))
    } else {
        Ok(body)
    }
}

fn rewrite_require(
    ctx: &mut RewriteCtx<'_>,
    graph: &ModuleGraph<'_>,
    span: Span,
    spec: &str,
) -> Result<(), String> {
    let &id = ctx.deps.get(spec).ok_or_else(|| unresolved_spec_error(ctx.path, spec))?;
    let raw = graph.modules.get(id).is_some_and(|target| {
        target.analysis.wrapper || target.path.extension().is_some_and(|ext| ext == "json")
    });
    let expr = if raw { format!("(0,__e({id}).default)") } else { format!("__e({id})") };
    let (start, end) = span_range(ctx.source, span);
    ctx.rewrite.edit(start, end, expr);
    Ok(())
}

struct RewriteCtx<'a> {
    path: &'a Path,
    source: &'a str,
    deps: &'a BTreeMap<String, usize>,
    rewrite: ModuleRewrite,
    next_tmp: usize,
}

fn unresolved_spec_error(path: &Path, spec: &str) -> String {
    format!("cannot bundle `{}`: unresolved or external module specifier `{spec}`", path.display())
}

fn fresh_tmp(ctx: &mut RewriteCtx<'_>, prefix: &str) -> String {
    let id = ctx.next_tmp;
    ctx.next_tmp += 1;
    format!("__{prefix}{id}")
}

fn visit_dynamic_import(ctx: &mut RewriteCtx<'_>, span: Option<Span>, spec: &str) {
    let (Some(full_span), Some(&dep_id)) = (span, ctx.deps.get(spec)) else {
        return;
    };
    let (start, end) = span_range(ctx.source, full_span);
    ctx.rewrite.edit(start, end, format!("Promise.resolve(__e({dep_id}))"));
}

fn visit_top_statement(ctx: &mut RewriteCtx<'_>, stmt: &Statement<'_>) -> Result<(), String> {
    let Some(decl) = stmt.as_module_declaration() else {
        return Ok(());
    };
    match decl {
        ModuleDeclaration::ImportDeclaration(d) => rewrite_import(ctx, d),
        ModuleDeclaration::ExportDeclaration(d) => {
            rewrite_export_decl(ctx, d);
            Ok(())
        }
        ModuleDeclaration::ExportNamedDeclaration(d) => {
            rewrite_export_named(ctx, d);
            Ok(())
        }
        ModuleDeclaration::ExportFromDeclaration(d) => rewrite_export_from(ctx, d),
        ModuleDeclaration::ExportDefaultDeclaration(d) => {
            rewrite_export_default(ctx, d);
            Ok(())
        }
        ModuleDeclaration::ExportAllDeclaration(d) => rewrite_export_all(ctx, d),
        ModuleDeclaration::TSExportAssignment(_)
        | ModuleDeclaration::TSNamespaceExportDeclaration(_) => Ok(()),
    }
}

fn is_type_import_spec(specifier: &oxc_ast::ast::ImportDeclarationSpecifier<'_>) -> bool {
    matches!(specifier, oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(s) if s.import_kind.is_type())
}

fn rewrite_import(
    ctx: &mut RewriteCtx<'_>,
    decl: &oxc_ast::ast::ImportDeclaration<'_>,
) -> Result<(), String> {
    let only_types = decl.import_kind.is_type()
        || decl
            .specifiers
            .as_ref()
            .is_some_and(|specs| !specs.is_empty() && specs.iter().all(is_type_import_spec));
    if only_types {
        let (start, end) = span_range(ctx.source, decl.span);
        ctx.rewrite.edit(start, end, String::new());
        return Ok(());
    }
    let source_spec = decl.source.value.as_str();
    let Some(&dep_id) = ctx.deps.get(source_spec) else {
        return Err(unresolved_spec_error(ctx.path, source_spec));
    };
    let (start, end) = span_range(ctx.source, decl.span);
    ctx.rewrite.edit(start, end, String::new());
    let Some(specifiers) = &decl.specifiers else {
        let () = writeln!(ctx.rewrite.hoisted_imports, "__e({dep_id});").unwrap_or(());
        return Ok(());
    };
    let tmp = fresh_tmp(ctx, "imp");
    let () = writeln!(ctx.rewrite.hoisted_imports, "const {tmp} = __e({dep_id});").unwrap_or(());
    specifiers.iter().for_each(|specifier| {
        push_import_binding(&mut ctx.rewrite.hoisted_imports, &tmp, specifier);
    });
    Ok(())
}

fn push_import_binding(
    hoisted: &mut String,
    mod_var: &str,
    specifier: &oxc_ast::ast::ImportDeclarationSpecifier<'_>,
) {
    use oxc_ast::ast::ImportDeclarationSpecifier::{
        ImportDefaultSpecifier, ImportNamespaceSpecifier, ImportSpecifier,
    };
    match specifier {
        ImportDefaultSpecifier(s) => {
            let local = s.local.name.as_str();
            let () = writeln!(hoisted, "const {local} = {mod_var}.default;").unwrap_or(());
        }
        ImportNamespaceSpecifier(s) => {
            let local = s.local.name.as_str();
            let () = writeln!(hoisted, "const {local} = {mod_var};").unwrap_or(());
        }
        ImportSpecifier(s) if !s.import_kind.is_type() => {
            let key = js_string_literal(s.imported.name().as_str());
            let () = writeln!(hoisted, "const {} = {mod_var}[{key}];", s.local.name.as_str())
                .unwrap_or(());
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
    decl.declaration.bound_names(&mut |id| {
        let name = id.name.as_str();
        let () =
            writeln!(ctx.rewrite.hoisted_exports, "{}", export_getter(name, name)).unwrap_or(());
    });
}

fn rewrite_export_named(ctx: &mut RewriteCtx<'_>, decl: &oxc_ast::ast::ExportNamedDeclaration<'_>) {
    let (start, end) = span_range(ctx.source, decl.span);
    ctx.rewrite.edit(start, end, String::new());
    if decl.export_kind.is_type() {
        return;
    }
    decl.specifiers.iter().filter(|spec| !spec.export_kind.is_type()).for_each(|spec| {
        let name = export_getter(spec.exported.name().as_str(), spec.local.name().as_str());
        let () = writeln!(ctx.rewrite.hoisted_exports, "{name}").unwrap_or(());
    });
}

fn rewrite_export_from(
    ctx: &mut RewriteCtx<'_>,
    decl: &oxc_ast::ast::ExportFromDeclaration<'_>,
) -> Result<(), String> {
    let only_types = decl.export_kind.is_type()
        || (!decl.specifiers.is_empty() && decl.specifiers.iter().all(|s| s.export_kind.is_type()));
    if only_types {
        let (start, end) = span_range(ctx.source, decl.span);
        ctx.rewrite.edit(start, end, String::new());
        return Ok(());
    }
    let source_spec = decl.source.value.as_str();
    let Some(&dep_id) = ctx.deps.get(source_spec) else {
        return Err(unresolved_spec_error(ctx.path, source_spec));
    };
    let (start, end) = span_range(ctx.source, decl.span);
    if decl.specifiers.is_empty() {
        ctx.rewrite.edit(start, end, format!("__e({dep_id});"));
        return Ok(());
    }
    let tmp = fresh_tmp(ctx, "re");
    let props: Vec<String> = decl
        .specifiers
        .iter()
        .filter(|spec| !spec.export_kind.is_type())
        .map(|spec| reexport_prop(&tmp, spec))
        .collect();
    let replacement = format!(
        "const {tmp} = __e({dep_id}); Object.defineProperties(__ex, {{ {} }});",
        props.join(", ")
    );
    ctx.rewrite.edit(start, end, replacement);
    Ok(())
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
    if let Some(name) = named_default_export(&decl.declaration) {
        push_named_default_export(ctx, outer_start, inner_start, name);
    } else if inner_start > outer_start {
        push_anonymous_default_export(ctx, outer_start, (inner_start, inner_end), outer_end);
    }
}

fn push_anonymous_default_export(
    ctx: &mut RewriteCtx<'_>,
    outer_start: usize,
    (inner_start, inner_end): (usize, usize),
    outer_end: usize,
) {
    ctx.rewrite.edit(outer_start, inner_start, "__ex.default = ".to_owned());
    if !ctx.source.get(inner_end..outer_end).is_some_and(|tail| tail.contains(';')) {
        ctx.rewrite.edit(inner_end, inner_end, ";".to_owned());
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
    name: &str,
) {
    if inner_start > outer_start {
        ctx.rewrite.edit(outer_start, inner_start, String::new());
    }
    let () =
        writeln!(ctx.rewrite.hoisted_exports, "{}", export_getter("default", name)).unwrap_or(());
}

fn rewrite_export_all(
    ctx: &mut RewriteCtx<'_>,
    decl: &oxc_ast::ast::ExportAllDeclaration<'_>,
) -> Result<(), String> {
    if decl.export_kind.is_type() {
        let (start, end) = span_range(ctx.source, decl.span);
        ctx.rewrite.edit(start, end, String::new());
        return Ok(());
    }
    let source_spec = decl.source.value.as_str();
    let Some(&dep_id) = ctx.deps.get(source_spec) else {
        return Err(unresolved_spec_error(ctx.path, source_spec));
    };
    let replacement = export_all_replacement(ctx, dep_id, decl.exported.as_ref());
    let (start, end) = span_range(ctx.source, decl.span);
    ctx.rewrite.edit(start, end, replacement);
    Ok(())
}

fn export_all_replacement(
    ctx: &mut RewriteCtx<'_>,
    dep_id: usize,
    exported: Option<&ModuleExportName<'_>>,
) -> String {
    let Some(name) = exported else {
        return format!("__star(__ex, __e({dep_id}));");
    };
    let tmp = fresh_tmp(ctx, "ns");
    let key = js_string_literal(name.name().as_str());
    format!(
        "const {tmp} = __e({dep_id}); \
         Object.defineProperty(__ex, {key}, {{ enumerable: true, get: () => {tmp} }});"
    )
}

fn export_getter(exported: &str, local: &str) -> String {
    let key = js_string_literal(exported);
    format!("Object.defineProperty(__ex, {key}, {{ enumerable: true, get: () => {local} }});")
}

fn apply_edits(source: &str, rewrite: ModuleRewrite) -> String {
    let mut out = rewrite.hoisted_exports;
    out.reserve(rewrite.hoisted_imports.len() + source.len());
    out += &rewrite.hoisted_imports;
    let mut cursor = 0;
    for ((start, end, _), replacement) in rewrite.edits {
        cursor = apply_one_edit(source, &mut out, cursor, (start, end, replacement));
    }
    out += source.get(cursor..).unwrap_or_default();
    out
}

fn apply_one_edit(
    source: &str,
    out: &mut String,
    cursor: usize,
    (start, end, replacement): (usize, usize, String),
) -> usize {
    if start < cursor || end > source.len() {
        return cursor;
    }
    *out += source.get(cursor..start).unwrap_or_default();
    *out += &replacement;
    end
}

fn span_range(source: &str, span: Span) -> (usize, usize) {
    let start = usize::try_from(span.start).unwrap_or(source.len()).min(source.len());
    let end = usize::try_from(span.end).unwrap_or(source.len()).min(source.len());
    (start, end.max(start))
}

fn js_string_literal(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
}
