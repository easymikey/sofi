//! Built-in zero-Node ESM dependency tracer and Oxc bundler (`--used` and `--bundle`).

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::{Path, PathBuf},
};

use crate::{PackageId, PackageName};
use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::{
    BindingPattern, Declaration, ExportDefaultDeclarationKind, Expression, ModuleDeclaration,
    ModuleExportName, Statement,
};
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_codegen::{Codegen, CodegenOptions};
use oxc_minifier::{Minifier, MinifierOptions};
use oxc_parser::Parser;
use oxc_resolver::{EnforceExtension, ResolveOptions, Resolver};
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan as _, SourceType, Span};
use sha2::{Digest as _, Sha256};
use sofi_core::{
    exports::{BROWSER, browser_entry, export_target},
    file,
};

/// A resolved ESM package directory (canonicalized when available on disk).
#[derive(Debug, Clone)]
pub(super) struct PackageDir {
    pub(crate) root: PathBuf,
    pub(crate) canonical: PathBuf,
    name: Option<String>,
    entry: String,
    exports: Option<serde_json::Value>,
}

impl PackageDir {
    pub(super) fn resolved(root: &Path, manifest: &sofi_core::package_json::PackageJson) -> Self {
        Self {
            root: root.into(),
            canonical: canonical_or(root),
            name: manifest.name.as_ref().map(ToString::to_string),
            entry: manifest.browser_entry(),
            exports: manifest.exports.clone(),
        }
    }
}

/// Maps package names (`@scope/pkg` or `pkg`) to their package directories on disk.
#[derive(Debug, Clone)]
pub struct PackageRegistry {
    by_name: BTreeMap<PackageName, PackageDir>,
    locked_entries: Option<BTreeMap<String, PathBuf>>,
}

impl PackageRegistry {
    /// Builds a package registry from cached packages and local path library roots.
    ///
    /// # Errors
    /// Returns an error for an invalid local package name.
    pub fn new(cached: &[(PackageId, PathBuf)], libraries: &[PathBuf]) -> Result<Self, String> {
        build_registry(cached, libraries)
    }

    pub(super) fn locked(mut self, files: BTreeMap<String, PathBuf>) -> Self {
        self.locked_entries = Some(files);
        self
    }

    /// Resolves a bare module specifier (e.g. `@shoelace-style/shoelace/dist/components/button/button.js`
    /// or `lit/decorators.js`) using the registered packages and `oxc_resolver`.
    pub(crate) fn resolve_bare(
        &self,
        resolver: &Resolver,
        specifier: &str,
    ) -> Result<Option<PathBuf>, String> {
        resolve_bare_in(&self.by_name, resolver, specifier)
    }

    /// Resolves an import specifier encountered inside `importer_file`.
    pub(crate) fn resolve_from_file(
        &self,
        resolver: &Resolver,
        importer_file: &Path,
        specifier: &str,
    ) -> Result<Option<PathBuf>, String> {
        resolve_from_file_in(&self.by_name, resolver, importer_file, specifier)
    }

    /// Finds which registered package owns `file` and returns `(package_root, relative_path)`.
    pub(crate) fn package_relative(&self, file: &Path) -> Option<(PathBuf, PathBuf)> {
        package_relative_in(&self.by_name, file)
    }
}

pub(super) fn preloaded(
    cached: &[(PackageId, PathBuf)],
    mut by_name: BTreeMap<PackageName, PackageDir>,
) -> std::io::Result<PackageRegistry> {
    let transitive = cached
        .iter()
        .filter(|(id, _)| !by_name.contains_key(&id.name))
        .map(|(id, root)| Ok((id.name.clone(), load_package_dir(root)?)))
        .collect::<std::io::Result<Vec<_>>>()?;
    by_name.extend(transitive);
    Ok(PackageRegistry { by_name, locked_entries: None })
}

fn build_registry(
    cached: &[(PackageId, PathBuf)],
    libraries: &[PathBuf],
) -> Result<PackageRegistry, String> {
    let cached_entries = cached
        .iter()
        .filter_map(|(id, root)| read_package_dir(root).map(|dir| (id.name.clone(), dir)));
    let lib_entries = libraries
        .iter()
        .filter_map(|root| read_library_entry(root).transpose())
        .collect::<Result<Vec<_>, String>>()?;
    Ok(PackageRegistry {
        by_name: cached_entries.chain(lib_entries).collect(),
        locked_entries: None,
    })
}

fn read_library_entry(root: &Path) -> Result<Option<(PackageName, PackageDir)>, String> {
    let Some(entry) = read_package_dir(root) else {
        return Ok(None);
    };
    let Some(raw_name) = entry.name.as_deref() else {
        return Ok(None);
    };
    let name: PackageName = raw_name
        .parse()
        .map_err(|err| format!("invalid package name `{raw_name}` in {}: {err}", root.display()))?;
    Ok(Some((name, entry)))
}

fn resolve_bare_in(
    by_name: &BTreeMap<PackageName, PackageDir>,
    resolver: &Resolver,
    specifier: &str,
) -> Result<Option<PathBuf>, String> {
    let Some((pkg_name, subpath)) = split_package_specifier(specifier) else {
        return Ok(None);
    };
    let Some(pkg) = by_name.get(&pkg_name) else {
        return Ok(None);
    };
    let target = resolve_package_subpath(pkg, subpath).ok_or_else(|| {
        format!("package `{pkg_name}` has no browser export matching `{specifier}`")
    })?;
    resolve_under_package(resolver, pkg, &target).map(Some)
}

fn resolve_from_file_in(
    by_name: &BTreeMap<PackageName, PackageDir>,
    resolver: &Resolver,
    importer_file: &Path,
    specifier: &str,
) -> Result<Option<PathBuf>, String> {
    if is_relative_or_internal(specifier) {
        return resolve_local_file(by_name, resolver, importer_file, specifier).map(Some);
    }
    if is_external_url(specifier) {
        return Ok(None);
    }
    resolve_bare_in(by_name, resolver, specifier)
}

fn resolve_local_file(
    by_name: &BTreeMap<PackageName, PackageDir>,
    resolver: &Resolver,
    importer_file: &Path,
    specifier: &str,
) -> Result<PathBuf, String> {
    let owner = owning_package(by_name, importer_file).ok_or_else(|| {
        format!(
            "cannot resolve `{specifier}` from {} outside registered packages",
            importer_file.display()
        )
    })?;
    let resolution = resolver.resolve_file(importer_file, specifier).map_err(|err| {
        format!("cannot resolve `{specifier}` from {}: {err}", importer_file.display())
    })?;
    let full_path = canonical_or(&resolution.full_path());
    if !full_path.starts_with(&owner.canonical) {
        return Err(format!(
            "resolved path {} escapes package directory {}",
            full_path.display(),
            owner.root.display()
        ));
    }
    Ok(full_path)
}

fn owning_package<'a>(
    by_name: &'a BTreeMap<PackageName, PackageDir>,
    file: &Path,
) -> Option<&'a PackageDir> {
    let canonical = canonical_or(file);
    by_name
        .values()
        .filter(|pkg| canonical.starts_with(&pkg.canonical))
        .max_by_key(|pkg| pkg.canonical.components().count())
}

fn package_relative_in(
    by_name: &BTreeMap<PackageName, PackageDir>,
    file: &Path,
) -> Option<(PathBuf, PathBuf)> {
    let canonical = canonical_or(file);
    by_name.values().find_map(|pkg| {
        canonical.strip_prefix(&pkg.canonical).ok().map(|rel| (pkg.root.clone(), rel.to_path_buf()))
    })
}

/// Builds a browser-configured `oxc_resolver::Resolver`.
pub(crate) fn browser_resolver() -> Resolver {
    Resolver::new(ResolveOptions {
        condition_names: vec!["browser".to_owned(), "import".to_owned(), "default".to_owned()],
        extensions: vec![".js".to_owned(), ".mjs".to_owned(), ".json".to_owned()],
        main_fields: vec!["browser".to_owned(), "module".to_owned(), "main".to_owned()],
        exports_fields: vec![vec!["exports".to_owned()]],
        imports_fields: vec![vec!["imports".to_owned()]],
        modules: Vec::new(),
        node_path: false,
        enforce_extension: EnforceExtension::Disabled,
        ..ResolveOptions::default()
    })
}

/// Traces all files reachable from `entry_specifiers` across `registry`, returning
/// `(package_root -> BTreeSet<relative_file_path>)` for `--used` vendoring.
///
/// # Errors
/// Returns an error if tracing an import fails.
pub fn reachable_package_files(
    registry: &PackageRegistry,
    entry_specifiers: &[String],
) -> Result<BTreeMap<PathBuf, BTreeSet<PathBuf>>, String> {
    let graph = ModuleGraph::trace(registry, entry_specifiers)?;
    Ok(graph
        .modules
        .iter()
        .filter_map(|module| registry.package_relative(&module.path))
        .fold(BTreeMap::new(), insert_package_file))
}

fn insert_package_file(
    mut per_pkg: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    (pkg_root, rel): (PathBuf, PathBuf),
) -> BTreeMap<PathBuf, BTreeSet<PathBuf>> {
    per_pkg.entry(pkg_root).or_default().insert(rel);
    per_pkg
}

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
    let graph = ModuleGraph::trace(registry, entry_specifiers)?;
    let unminified =
        if graph.modules.is_empty() { String::new() } else { assemble_bundle(&graph)? };
    let code = if unminified.is_empty() { String::new() } else { minify_esm(&unminified)? };
    let hex = short_sha256_hex(code.as_bytes());
    Ok(BundledJs { hash: hex, code })
}

fn short_sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().take(6).fold(String::with_capacity(12), |mut out, byte| {
        let () = write!(out, "{byte:02x}").unwrap_or(());
        out
    })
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

fn minify_esm(source: &str) -> Result<String, String> {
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

struct ParsedModule {
    path: PathBuf,
    source: String,
    commonjs: CommonJs,
    deps: BTreeMap<String, usize>,
}

struct ModuleGraph {
    modules: Vec<ParsedModule>,
    entries: Vec<usize>,
}

impl ModuleGraph {
    fn trace(registry: &PackageRegistry, entry_specifiers: &[String]) -> Result<Self, String> {
        trace_graph(registry, entry_specifiers)
    }
}

fn trace_graph(
    registry: &PackageRegistry,
    entry_specifiers: &[String],
) -> Result<ModuleGraph, String> {
    let resolver = browser_resolver();
    let mut tracer =
        Tracer { registry, resolver: &resolver, ids: BTreeMap::new(), modules: Vec::new() };
    let entries = entry_specifiers
        .iter()
        .try_fold(Vec::new(), |entries, spec| push_entry(&mut tracer, entries, spec))?;
    Ok(ModuleGraph { modules: tracer.modules, entries })
}

fn push_entry(
    tracer: &mut Tracer<'_>,
    mut entries: Vec<usize>,
    spec: &str,
) -> Result<Vec<usize>, String> {
    if let Some(id) = visit_entry_spec(tracer, spec)?
        && !entries.contains(&id)
    {
        entries.push(id);
    }
    Ok(entries)
}

struct Tracer<'a> {
    registry: &'a PackageRegistry,
    resolver: &'a Resolver,
    ids: BTreeMap<PathBuf, usize>,
    modules: Vec<ParsedModule>,
}

fn visit_entry_spec(tracer: &mut Tracer<'_>, spec: &str) -> Result<Option<usize>, String> {
    if let Some(path) = tracer.registry.locked_entries.as_ref().and_then(|files| files.get(spec)) {
        return visit_module_path(tracer, path).map(Some);
    }
    let Some(path) = tracer.registry.resolve_bare(tracer.resolver, spec)? else {
        return missing_entry(tracer.registry, spec);
    };
    visit_module_path(tracer, &path).map(Some)
}

fn missing_entry(registry: &PackageRegistry, spec: &str) -> Result<Option<usize>, String> {
    if registry.locked_entries.is_some() {
        return Err(format!(
            "component module `{spec}` does not resolve in the locked package set"
        ));
    }
    Ok(None)
}

fn visit_module_path(tracer: &mut Tracer<'_>, path: &Path) -> Result<usize, String> {
    let canonical = canonical_or(path);
    if let Some(&id) = tracer.ids.get(&canonical) {
        return Ok(id);
    }
    let id = tracer.modules.len();
    let _: Option<usize> = tracer.ids.insert(canonical.clone(), id);
    let source = std::fs::read_to_string(&canonical).map_err(|err| {
        let cause = file::Cause::from(&err);
        format!("cannot read JS module {}: {cause}", canonical.display())
    })?;
    tracer.modules.push(ParsedModule {
        path: canonical.clone(),
        source: source.clone(),
        commonjs: CommonJs::default(),
        deps: BTreeMap::new(),
    });
    let (deps, commonjs) = trace_module_dependencies(tracer, &canonical, &source)?;
    if let Some(module) = tracer.modules.get_mut(id) {
        module.deps = deps;
        module.commonjs = commonjs;
    }
    Ok(id)
}

#[derive(Default)]
struct CommonJs {
    wrapper: bool,
    requires: Vec<(Span, String)>,
}

fn analyze_commonjs<'a>(
    program: &'a oxc_ast::ast::Program<'a>,
    esm: bool,
    file: &Path,
) -> CommonJs {
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
    let scoping = semantic.scoping();
    let globals = scoping.root_unresolved_references();
    let requires = globals
        .get("require")
        .into_iter()
        .flatten()
        .filter_map(|id| {
            static_require(semantic.nodes().parent_kind(scoping.get_reference(*id).node_id()))
        })
        .collect();
    let wrapper = file.extension().is_some_and(|ext| ext == "cjs")
        || (!esm
            && ["module", "exports", "require"].iter().any(|name| globals.contains_key(*name)));
    CommonJs { wrapper, requires }
}

fn static_require(parent: AstKind<'_>) -> Option<(Span, String)> {
    // With a single literal argument the unresolved reference can only be the callee.
    let AstKind::CallExpression(call) = parent else { return None };
    let [oxc_ast::ast::Argument::StringLiteral(spec)] = call.arguments.as_slice() else {
        return None;
    };
    Some((call.span, spec.value.to_string()))
}

fn trace_module_dependencies(
    tracer: &mut Tracer<'_>,
    file: &Path,
    source: &str,
) -> Result<(BTreeMap<String, usize>, CommonJs), String> {
    if file.extension().and_then(|e| e.to_str()) == Some("json") {
        return Ok((BTreeMap::new(), CommonJs::default()));
    }
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, source, SourceType::mjs()).parse();
    let static_specs = ret
        .module_record
        .requested_modules
        .iter()
        .filter(|(_, reqs)| reqs.iter().any(|req| !req.is_type))
        .map(|(spec, _)| spec.as_str().to_owned());
    let dynamic_specs = ret
        .module_record
        .dynamic_imports
        .iter()
        .filter_map(|dyn_import| extract_string_literal(source, dyn_import.module_request));
    let commonjs =
        analyze_commonjs(allocator.alloc(ret.program), ret.module_record.has_module_syntax, file);
    let specifiers: BTreeSet<String> = static_specs
        .chain(dynamic_specs)
        .chain(commonjs.requires.iter().map(|(_, spec)| spec.clone()))
        .collect();
    let deps = specifiers
        .into_iter()
        .filter_map(|spec| {
            tracer
                .registry
                .resolve_from_file(tracer.resolver, file, &spec)
                .map(|opt| opt.map(|target| (spec, target)))
                .transpose()
        })
        .map(|res| {
            let (spec, target) = res?;
            Ok((spec, visit_module_path(tracer, &target)?))
        })
        .collect::<Result<_, String>>()?;
    Ok((deps, commonjs))
}

fn assemble_bundle(graph: &ModuleGraph) -> Result<String, String> {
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
    for module in &graph.modules {
        let rewritten = rewrite_module(module, graph)?;
        let () = writeln!(out, "function(__ex) {{\n{rewritten}\n}},").unwrap_or(());
    }
    out.push_str("];\n");
    for &entry_id in &graph.entries {
        let () = writeln!(out, "__e({entry_id});").unwrap_or(());
    }
    Ok(out)
}

struct ModuleRewrite {
    hoisted_imports: Vec<String>,
    hoisted_exports: Vec<String>,
    edits: Vec<(usize, usize, String)>,
}

fn rewrite_module(module: &ParsedModule, graph: &ModuleGraph) -> Result<String, String> {
    if module.path.extension().and_then(|e| e.to_str()) == Some("json") {
        return Ok(format!("__ex.default = {};", module.source));
    }
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, &module.source, SourceType::mjs()).parse();
    if let Some(err) = ret.diagnostics.first() {
        return Err(format!("failed to parse {}: {err}", module.path.display()));
    }
    let mut ctx = RewriteCtx {
        path: &module.path,
        source: &module.source,
        deps: &module.deps,
        rewrite: ModuleRewrite {
            hoisted_imports: Vec::new(),
            hoisted_exports: Vec::new(),
            edits: Vec::new(),
        },
        next_tmp: 0,
    };
    for stmt in &ret.program.body {
        visit_top_statement(&mut ctx, stmt)?;
    }
    for dyn_import in &ret.module_record.dynamic_imports {
        visit_dynamic_import(&mut ctx, dyn_import.span, dyn_import.module_request);
    }
    for (span, spec) in &module.commonjs.requires {
        rewrite_require(&mut ctx, graph, *span, spec)?;
    }
    let body = apply_edits(&module.source, ctx.rewrite);
    if module.commonjs.wrapper {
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
    graph: &ModuleGraph,
    span: Span,
    spec: &str,
) -> Result<(), String> {
    let &id = ctx.deps.get(spec).ok_or_else(|| unresolved_spec_error(ctx.path, spec))?;
    let raw = graph.modules.get(id).is_some_and(|target| {
        target.commonjs.wrapper || target.path.extension().is_some_and(|ext| ext == "json")
    });
    let expr = if raw { format!("(0,__e({id}).default)") } else { format!("__e({id})") };
    let (start, end) = span_range(ctx.source, span);
    ctx.rewrite.edits.push((start, end, expr));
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

fn visit_dynamic_import(ctx: &mut RewriteCtx<'_>, full_span: Span, module_request: Span) {
    let Some(spec) = extract_string_literal(ctx.source, module_request) else {
        return;
    };
    let Some(&dep_id) = ctx.deps.get(&spec) else {
        return;
    };
    let (start, end) = span_range(ctx.source, full_span);
    ctx.rewrite.edits.push((start, end, format!("Promise.resolve(__e({dep_id}))")));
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
        ctx.rewrite.edits.push((start, end, String::new()));
        return Ok(());
    }
    let source_spec = decl.source.value.as_str();
    let Some(&dep_id) = ctx.deps.get(source_spec) else {
        return Err(unresolved_spec_error(ctx.path, source_spec));
    };
    let (start, end) = span_range(ctx.source, decl.span);
    ctx.rewrite.edits.push((start, end, String::new()));
    let Some(specifiers) = &decl.specifiers else {
        ctx.rewrite.hoisted_imports.push(format!("__e({dep_id});"));
        return Ok(());
    };
    let tmp = fresh_tmp(ctx, "imp");
    ctx.rewrite.hoisted_imports.push(format!("const {tmp} = __e({dep_id});"));
    for specifier in specifiers {
        push_import_binding(&mut ctx.rewrite.hoisted_imports, &tmp, specifier);
    }
    Ok(())
}

fn push_import_binding(
    hoisted: &mut Vec<String>,
    mod_var: &str,
    specifier: &oxc_ast::ast::ImportDeclarationSpecifier<'_>,
) {
    use oxc_ast::ast::ImportDeclarationSpecifier::{
        ImportDefaultSpecifier, ImportNamespaceSpecifier, ImportSpecifier,
    };
    match specifier {
        ImportDefaultSpecifier(s) => {
            let local = s.local.name.as_str();
            hoisted.push(format!("const {local} = {mod_var}.default;"));
        }
        ImportNamespaceSpecifier(s) => {
            let local = s.local.name.as_str();
            hoisted.push(format!("const {local} = {mod_var};"));
        }
        ImportSpecifier(s) if !s.import_kind.is_type() => {
            let key = js_string_literal(module_export_name(&s.imported));
            hoisted.push(format!("const {} = {mod_var}[{key}];", s.local.name.as_str()));
        }
        ImportSpecifier(_) => {}
    }
}

fn rewrite_export_decl(ctx: &mut RewriteCtx<'_>, decl: &oxc_ast::ast::ExportDeclaration<'_>) {
    let (outer_start, _) = span_range(ctx.source, decl.span);
    let (inner_start, _) = span_range(ctx.source, decl.declaration.span());
    if inner_start > outer_start {
        ctx.rewrite.edits.push((outer_start, inner_start, String::new()));
    }
    let mut names = Vec::new();
    collect_declaration_names(&decl.declaration, &mut names);
    for name in names {
        ctx.rewrite.hoisted_exports.push(export_getter(&name, &name));
    }
}

fn rewrite_export_named(ctx: &mut RewriteCtx<'_>, decl: &oxc_ast::ast::ExportNamedDeclaration<'_>) {
    let (start, end) = span_range(ctx.source, decl.span);
    ctx.rewrite.edits.push((start, end, String::new()));
    if decl.export_kind.is_type() {
        return;
    }
    ctx.rewrite.hoisted_exports.extend(
        decl.specifiers.iter().filter(|spec| !spec.export_kind.is_type()).map(|spec| {
            export_getter(module_export_name(&spec.exported), module_export_name(&spec.local))
        }),
    );
}

fn rewrite_export_from(
    ctx: &mut RewriteCtx<'_>,
    decl: &oxc_ast::ast::ExportFromDeclaration<'_>,
) -> Result<(), String> {
    let only_types = decl.export_kind.is_type()
        || (!decl.specifiers.is_empty() && decl.specifiers.iter().all(|s| s.export_kind.is_type()));
    if only_types {
        let (start, end) = span_range(ctx.source, decl.span);
        ctx.rewrite.edits.push((start, end, String::new()));
        return Ok(());
    }
    let source_spec = decl.source.value.as_str();
    let Some(&dep_id) = ctx.deps.get(source_spec) else {
        return Err(unresolved_spec_error(ctx.path, source_spec));
    };
    let (start, end) = span_range(ctx.source, decl.span);
    if decl.specifiers.is_empty() {
        ctx.rewrite.edits.push((start, end, format!("__e({dep_id});")));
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
    ctx.rewrite.edits.push((start, end, replacement));
    Ok(())
}

fn reexport_prop(tmp: &str, spec: &oxc_ast::ast::ExportSpecifier<'_>) -> String {
    let exported = js_string_literal(module_export_name(&spec.exported));
    let local = js_string_literal(module_export_name(&spec.local));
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
    ctx.rewrite.edits.push((outer_start, inner_start, "__ex.default = ".to_owned()));
    if !ctx.source.get(inner_end..outer_end).is_some_and(|tail| tail.contains(';')) {
        ctx.rewrite.edits.push((inner_end, inner_end, ";".to_owned()));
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
        ctx.rewrite.edits.push((outer_start, inner_start, String::new()));
    }
    ctx.rewrite.hoisted_exports.push(export_getter("default", name));
}

fn rewrite_export_all(
    ctx: &mut RewriteCtx<'_>,
    decl: &oxc_ast::ast::ExportAllDeclaration<'_>,
) -> Result<(), String> {
    if decl.export_kind.is_type() {
        let (start, end) = span_range(ctx.source, decl.span);
        ctx.rewrite.edits.push((start, end, String::new()));
        return Ok(());
    }
    let source_spec = decl.source.value.as_str();
    let Some(&dep_id) = ctx.deps.get(source_spec) else {
        return Err(unresolved_spec_error(ctx.path, source_spec));
    };
    let replacement = export_all_replacement(ctx, dep_id, decl.exported.as_ref());
    let (start, end) = span_range(ctx.source, decl.span);
    ctx.rewrite.edits.push((start, end, replacement));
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
    let key = js_string_literal(module_export_name(name));
    format!(
        "const {tmp} = __e({dep_id}); \
         Object.defineProperty(__ex, {key}, {{ enumerable: true, get: () => {tmp} }});"
    )
}

fn export_getter(exported: &str, local: &str) -> String {
    let key = js_string_literal(exported);
    format!("Object.defineProperty(__ex, {key}, {{ enumerable: true, get: () => {local} }});")
}

fn collect_declaration_names(decl: &Declaration<'_>, out: &mut Vec<String>) {
    match decl {
        Declaration::VariableDeclaration(var_decl) => {
            var_decl.declarations.iter().for_each(|d| collect_pattern_names(&d.id, out));
        }
        Declaration::FunctionDeclaration(func) => {
            out.extend(func.id.as_ref().map(|id| id.name.as_str().to_owned()));
        }
        Declaration::ClassDeclaration(cls) => {
            out.extend(cls.id.as_ref().map(|id| id.name.as_str().to_owned()));
        }
        Declaration::TSTypeAliasDeclaration(_)
        | Declaration::TSInterfaceDeclaration(_)
        | Declaration::TSEnumDeclaration(_)
        | Declaration::TSExternalModuleDeclaration(_)
        | Declaration::TSNamespaceDeclaration(_)
        | Declaration::TSImportEqualsDeclaration(_)
        | Declaration::TSGlobalDeclaration(_) => {}
    }
}

fn collect_pattern_names(pattern: &BindingPattern<'_>, out: &mut Vec<String>) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => out.push(id.name.as_str().to_owned()),
        BindingPattern::ObjectPattern(obj) => collect_object_pattern_names(obj, out),
        BindingPattern::ArrayPattern(arr) => collect_array_pattern_names(arr, out),
        BindingPattern::AssignmentPattern(assign) => collect_pattern_names(&assign.left, out),
    }
}

fn collect_object_pattern_names(obj: &oxc_ast::ast::ObjectPattern<'_>, out: &mut Vec<String>) {
    for prop in &obj.properties {
        collect_pattern_names(&prop.value, out);
    }
    if let Some(rest) = &obj.rest {
        collect_pattern_names(&rest.argument, out);
    }
}

fn collect_array_pattern_names(arr: &oxc_ast::ast::ArrayPattern<'_>, out: &mut Vec<String>) {
    for elem in arr.elements.iter().flatten() {
        collect_pattern_names(elem, out);
    }
    if let Some(rest) = &arr.rest {
        collect_pattern_names(&rest.argument, out);
    }
}

fn apply_edits(source: &str, mut rewrite: ModuleRewrite) -> String {
    rewrite.edits.sort_by_key(|(start, end, _)| (*start, *end));
    let (mut body, cursor) = rewrite
        .edits
        .into_iter()
        .fold((String::with_capacity(source.len()), 0_usize), |state, edit| {
            apply_one_edit(source, state, edit)
        });
    body.push_str(source.get(cursor..).unwrap_or_default());

    let mut out = rewrite.hoisted_exports.into_iter().chain(rewrite.hoisted_imports).fold(
        String::new(),
        |mut out, line| {
            let () = writeln!(out, "{line}").unwrap_or(());
            out
        },
    );
    out.push_str(&body);
    out
}

fn apply_one_edit(
    source: &str,
    (mut body, cursor): (String, usize),
    (start, end, replacement): (usize, usize, String),
) -> (String, usize) {
    if start < cursor || end > source.len() {
        return (body, cursor);
    }
    body.push_str(source.get(cursor..start).unwrap_or_default());
    body.push_str(&replacement);
    (body, end)
}

fn span_range(source: &str, span: Span) -> (usize, usize) {
    let start = usize::try_from(span.start).unwrap_or(source.len()).min(source.len());
    let end = usize::try_from(span.end).unwrap_or(source.len()).min(source.len());
    (start, end.max(start))
}

fn module_export_name<'a>(name: &'a ModuleExportName<'a>) -> &'a str {
    match name {
        ModuleExportName::IdentifierName(id) => id.name.as_str(),
        ModuleExportName::IdentifierReference(id) => id.name.as_str(),
        ModuleExportName::StringLiteral(s) => s.value.as_str(),
    }
}

fn js_string_literal(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
}

fn extract_string_literal(source: &str, span: Span) -> Option<String> {
    let (start, end) = span_range(source, span);
    let raw = source.get(start..end)?.trim();
    let quote = raw.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    let inner = raw.strip_prefix(quote)?.strip_suffix(quote)?;
    (!inner.contains(['\\', '\n', '\r'])).then(|| inner.to_owned())
}

fn read_package_dir(root: &Path) -> Option<PackageDir> {
    load_package_dir(root).ok()
}

fn load_package_dir(root: &Path) -> std::io::Result<PackageDir> {
    let path = root.join("package.json");
    let read = std::fs::read(&path)
        .map_err(|err| std::io::Error::new(err.kind(), format!("{}: {err}", path.display())))?;
    let mut json: serde_json::Value = serde_json::from_slice(&read)
        .map_err(|err| super::invalid(format!("{}: {err}", path.display())))?;
    Ok(PackageDir {
        root: root.into(),
        canonical: canonical_or(root),
        name: json.get("name").and_then(serde_json::Value::as_str).map(str::to_owned),
        entry: browser_entry(&json),
        exports: json.get_mut("exports").map(serde_json::Value::take),
    })
}

fn split_package_specifier(specifier: &str) -> Option<(PackageName, &str)> {
    let mut parts = specifier.split('/');
    let first = parts.next()?;
    if first.is_empty() {
        return None;
    }
    let (raw_name, rest) = if first.starts_with('@') {
        let second = parts.next()?;
        let name_len = first.len() + 1 + second.len();
        (specifier.get(..name_len)?, specifier.get(name_len..).unwrap_or_default())
    } else {
        (first, specifier.get(first.len()..).unwrap_or_default())
    };
    let name: PackageName = raw_name.parse().ok()?;
    let subpath = rest.strip_prefix('/').unwrap_or_default();
    Some((name, subpath))
}

fn resolve_package_subpath(pkg: &PackageDir, subpath: &str) -> Option<String> {
    if subpath.is_empty() {
        return Some(normalize_dot_relative(&pkg.entry));
    }
    let dotted = format!("./{subpath}");
    match &pkg.exports {
        Some(exports) => {
            export_target(exports, &dotted, BROWSER).map(|target| normalize_dot_relative(&target))
        }
        None => Some(dotted),
    }
}

fn normalize_dot_relative(path: &str) -> String {
    if path.starts_with("./") { path.to_owned() } else { format!("./{path}") }
}

fn resolve_under_package(
    resolver: &Resolver,
    pkg: &PackageDir,
    target: &str,
) -> Result<PathBuf, String> {
    let resolution = resolver
        .resolve(&pkg.root, target)
        .map_err(|err| format!("cannot resolve `{target}` inside {}: {err}", pkg.root.display()))?;
    let full_path = canonical_or(&resolution.full_path());
    if !full_path.starts_with(&pkg.canonical) {
        return Err(format!(
            "resolved path {} escapes package directory {}",
            full_path.display(),
            pkg.root.display()
        ));
    }
    Ok(full_path)
}

fn is_relative_or_internal(specifier: &str) -> bool {
    specifier == "."
        || specifier == ".."
        || specifier.starts_with("./")
        || specifier.starts_with("../")
        || specifier.starts_with('/')
        || specifier.starts_with('#')
}

fn is_external_url(specifier: &str) -> bool {
    specifier.starts_with("http://")
        || specifier.starts_with("https://")
        || specifier.starts_with("data:")
}

/// Returns the canonical path if present, or the supplied path otherwise.
#[must_use]
pub fn canonical_or(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundles_and_minifies_reachable_esm_and_prunes_unused() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg_a = tmp.path().join("kit");
        let pkg_b = tmp.path().join("lit");
        std::fs::create_dir_all(pkg_a.join("dist")).unwrap();
        std::fs::create_dir_all(pkg_b.join("sub")).unwrap();

        std::fs::write(
            pkg_a.join("package.json"),
            r#"{"name":"@ui/kit","version":"1.0.0","exports":{"./dist/*":"./dist/*"}}"#,
        )
        .unwrap();
        std::fs::write(
            pkg_a.join("dist/button.js"),
            "
            import { html } from 'lit';
            import def, * as utils from './shared.js';
            export class UiButton { render() { return html(def + utils.ok); } }
            ",
        )
        .unwrap();
        std::fs::write(
            pkg_a.join("dist/shared.js"),
            r#"
            export * from 'lit/sub';
            export default "hi:";
            "#,
        )
        .unwrap();
        std::fs::write(
            pkg_a.join("dist/unused.js"),
            r#"export const UNUSED_MARKER = "should_never_appear";"#,
        )
        .unwrap();
        std::fs::write(
            pkg_b.join("package.json"),
            r#"{"name":"lit","version":"3.0.0","exports":{".":"./index.js","./sub":"./sub/ok.js"}}"#,
        )
        .unwrap();
        std::fs::write(pkg_b.join("index.js"), "export function html(s) { return s; }").unwrap();
        std::fs::write(pkg_b.join("sub/ok.js"), r#"export const ok = "ok";"#).unwrap();

        let lit_id = PackageId { name: "lit".parse().unwrap(), version: "3.0.0".parse().unwrap() };
        let registry =
            PackageRegistry::new(&[(lit_id, pkg_b.clone())], std::slice::from_ref(&pkg_a)).unwrap();
        let entries = vec!["@ui/kit/dist/button.js".to_owned()];

        let files = reachable_package_files(&registry, &entries).unwrap();
        assert!(files[&pkg_a].contains(&PathBuf::from("dist/button.js")));
        assert!(files[&pkg_a].contains(&PathBuf::from("dist/shared.js")));
        assert!(!files[&pkg_a].contains(&PathBuf::from("dist/unused.js")));
        assert!(files[&pkg_b].contains(&PathBuf::from("index.js")));
        assert!(files[&pkg_b].contains(&PathBuf::from("sub/ok.js")));

        let bundled = bundle_esm(&registry, &entries).unwrap();
        assert_eq!(bundled.hash.len(), 12);
        assert!(bundled.code.contains("UiButton"));
        assert!(!bundled.code.contains("UNUSED_MARKER"));

        // Verify minified bundle is valid ES module syntax.
        let alloc = Allocator::default();
        let parsed = Parser::new(&alloc, &bundled.code, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    }

    #[test]
    fn browser_bundle_defines_only_global_node_env() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("package.json"),
            r#"{"name":"mode-check","main":"index.js"}"#,
        )
        .unwrap();
        std::fs::write(tmp.path().join("index.js"), "import './dep.js';").unwrap();
        std::fs::write(
            tmp.path().join("dep.js"),
            "
            if (process.env.NODE_ENV !== 'production') globalThis.devOnly();
            globalThis.mode = process['env'].NODE_ENV;
            globalThis.modeOf = process => process.env.NODE_ENV;
            globalThis.other = () => process.env.OTHER;
            globalThis.literal = 'process.env.NODE_ENV';
        ",
        )
        .unwrap();
        let registry = PackageRegistry::new(&[], &[tmp.path().into()]).unwrap();
        let js = bundle_esm(&registry, &["mode-check".into()]).unwrap().code;
        assert!(!js.contains("devOnly"), "{js}");
        assert!(js.contains("production"));
        assert_eq!(js.matches(".env.NODE_ENV").count(), 2, "shadowed read and string");
        assert!(js.contains("process.env.OTHER"));
        assert!(js.contains("process.env.NODE_ENV"));
    }

    #[test]
    fn browser_define_leaves_mutation_targets_alone() {
        let js = minify_esm(
            "process.env.NODE_ENV = next(); observe(process.env.NODE_ENV);
            process.env.NODE_ENV++; delete process.env.NODE_ENV; observe(process.env[key()]);",
        )
        .unwrap();
        assert_eq!(js.matches("process.env.NODE_ENV").count(), 3, "{js}");
        assert!(js.contains("production"), "{js}");
        assert!(js.contains("process.env[key()]"), "{js}");
    }

    #[test]
    fn rejects_relative_traversal_and_unresolved_static_specifiers() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside.js");
        std::fs::write(&outside, "export const SECRET = 1;").unwrap();
        let pkg = tmp.path().join("pkg");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("package.json"),
            r#"{"name":"ui","version":"1.0.0","exports":{"./index.js":"./index.js"}}"#,
        )
        .unwrap();
        std::fs::write(pkg.join("index.js"), "import '../outside.js'; export const ok = 1;")
            .unwrap();

        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let escape_err = bundle_esm(&registry, &["ui/index.js".to_owned()]).unwrap_err();
        assert!(escape_err.contains("escapes package directory"), "{escape_err}");

        std::fs::write(pkg.join("index.js"), "import 'https://cdn.example/x.js';").unwrap();
        let ext_err = bundle_esm(&registry, &["ui/index.js".to_owned()]).unwrap_err();
        assert!(ext_err.contains("unresolved or external module specifier"), "{ext_err}");
    }

    #[test]
    fn anonymous_default_export_asi_and_cyclic_function_exports_bundle_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("pkg");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("package.json"),
            r#"{"name":"ui","version":"1.0.0","exports":{"./a.js":"./a.js","./b.js":"./b.js"}}"#,
        )
        .unwrap();
        std::fs::write(
            pkg.join("a.js"),
            "import { useA } from './b.js';\n\
             export function ping() { return 'pong'; }\n\
             export default class {}\n\
             [useA()].join(',');\n",
        )
        .unwrap();
        std::fs::write(
            pkg.join("b.js"),
            "import { ping } from './a.js';\n\
             export function useA() { return ping(); }\n",
        )
        .unwrap();

        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let bundled = bundle_esm(&registry, &["ui/a.js".to_owned()]).unwrap();
        assert!(bundled.code.contains("pong"), "{}", bundled.code);

        let alloc = Allocator::default();
        let parsed = Parser::new(&alloc, &bundled.code, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    }
}
