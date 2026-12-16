//! Built-in zero-Node ESM dependency tracer and Oxc bundler (`--used` and `--bundle`).

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::{Path, PathBuf},
};

use crate::{
    PackageId, PackageName,
    packages::exports::{ResolverFs, is_relative_or_internal, split_bare},
};
use oxc_allocator::Allocator;
use oxc_ast::AstKind;
use oxc_ast::ast::{
    ExportDefaultDeclarationKind, Expression, ModuleDeclaration, ModuleExportName, Program,
    Statement,
};
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_codegen::{Codegen, CodegenOptions};
use oxc_ecmascript::BoundNames as _;
use oxc_minifier::{Minifier, MinifierOptions};
use oxc_parser::Parser;
use oxc_resolver::{EnforceExtension, ResolveOptions, ResolverGeneric};
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan as _, SourceType, Span};
use sofi_core::exports::{BROWSER, browser_entry, export_target};

/// A resolved ESM package directory (canonicalized when available on disk).
#[derive(Debug, Clone)]
pub(super) struct PackageDir {
    pub(crate) root: PathBuf,
    pub(crate) canonical: PathBuf,
    name: Option<String>,
    entry: String,
    exports: Option<serde_json::Value>,
    native_exports: bool,
}

impl PackageDir {
    pub(super) fn resolved(root: &Path, manifest: &sofi_core::package_json::PackageJson) -> Self {
        Self {
            root: root.into(),
            canonical: canonical_or(root),
            name: manifest.name.as_ref().map(ToString::to_string),
            entry: manifest.browser_entry(),
            native_exports: manifest.exports.as_ref().is_some_and(native_exports),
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
    /// Returns an error for an invalid local package name or a package manifest over 64 MiB.
    pub fn new(cached: &[(PackageId, PathBuf)], libraries: &[PathBuf]) -> Result<Self, String> {
        build_registry(cached, libraries)
    }

    /// Resolves a bare module specifier (e.g. `@shoelace-style/shoelace/dist/components/button/button.js`
    /// or `lit/decorators.js`) using the registered packages and `oxc_resolver`.
    fn resolve_bare(
        &self,
        resolver: &BrowserResolver,
        specifier: &str,
    ) -> Result<Option<PathBuf>, String> {
        resolve_bare_in(&self.by_name, resolver, specifier)
    }

    /// Resolves an import specifier encountered inside `importer_file`.
    fn resolve_from_file(
        &self,
        resolver: &BrowserResolver,
        importer_file: &Path,
        specifier: &str,
    ) -> Result<Option<PathBuf>, String> {
        resolve_from_file_in(&self.by_name, resolver, importer_file, specifier)
    }

    fn package_relative(
        &self,
        route: Option<&PackageName>,
        file: &Path,
    ) -> Option<(PathBuf, PathBuf)> {
        let pkg = route
            .and_then(|name| self.by_name.get(name))
            .or_else(|| owning_package(&self.by_name, file))?;
        let rel = file.strip_prefix(&pkg.canonical).ok()?;
        Some((pkg.root.clone(), rel.to_path_buf()))
    }
}

pub(super) fn preloaded(
    cached: Vec<(PackageId, PathBuf)>,
    mut by_name: BTreeMap<PackageName, PackageDir>,
    entry_files: BTreeMap<String, PathBuf>,
) -> std::io::Result<PackageRegistry> {
    // Pins are unique by name. Never reopen a configured package through the cache.
    for (id, root) in cached {
        load_transitive(by_name.entry(id.name), &root)?;
    }
    Ok(PackageRegistry { by_name, locked_entries: Some(entry_files) })
}

fn load_transitive(
    entry: std::collections::btree_map::Entry<'_, PackageName, PackageDir>,
    root: &Path,
) -> std::io::Result<()> {
    if let std::collections::btree_map::Entry::Vacant(slot) = entry {
        slot.insert(load_package_dir(root)?);
    }
    Ok(())
}

fn build_registry(
    cached: &[(PackageId, PathBuf)],
    libraries: &[PathBuf],
) -> Result<PackageRegistry, String> {
    let cached_entries = cached.iter().filter_map(|(id, root)| {
        read_package_dir(root).map(|dir| dir.map(|dir| (id.name.clone(), dir))).transpose()
    });
    let lib_entries = libraries.iter().filter_map(|root| read_library_entry(root).transpose());
    let by_name = cached_entries.chain(lib_entries).collect::<Result<_, String>>()?;
    Ok(PackageRegistry { by_name, locked_entries: None })
}

fn read_library_entry(root: &Path) -> Result<Option<(PackageName, PackageDir)>, String> {
    let Some(entry) = read_package_dir(root)? else {
        return Ok(None);
    };
    let Some(raw_name) = entry.name.as_deref() else {
        return Ok(None);
    };
    let name: PackageName = raw_name.parse().map_err(|err| {
        let redacted = (raw_name.contains(':') || raw_name.contains("//"))
            .then(|| sofi_core::registry_url::RedactedUrl::from(raw_name));
        let shown =
            redacted.as_ref().map(sofi_core::registry_url::RedactedUrl::as_str).unwrap_or(raw_name);
        format!("invalid package name `{shown}` in {}: {err}", root.display())
    })?;
    Ok(Some((name, entry)))
}

fn resolve_bare_in(
    by_name: &BTreeMap<PackageName, PackageDir>,
    resolver: &BrowserResolver,
    specifier: &str,
) -> Result<Option<PathBuf>, String> {
    let (name, tail) = split_bare(specifier);
    let Some(pkg) = by_name.get(name) else { return Ok(None) };
    // Root entries share sofi's explicit module/main/index fallback with import maps.
    if tail.is_empty() || tail == "/" {
        return resolve_under_package(&resolver.local, pkg, &format!("./{}", pkg.entry)).map(Some);
    }
    // A self-reference uses the pinned package's own exports. An absolute
    // root alias here would make private files directly importable.
    if pkg.native_exports
        && pkg.name.as_deref() == Some(name)
        && tail.strip_prefix('/').is_some_and(sofi_types::exports::safe_url_path)
    {
        return resolve_under_package(&resolver.local, pkg, specifier).map(Some);
    }
    if let Some(aliases) = &resolver.aliases
        && alias_root(name, pkg).is_some()
    {
        return resolve_under_package(aliases, pkg, specifier).map(Some);
    }
    let dotted = format!(".{tail}");
    let target = match &pkg.exports {
        Some(exports) => export_target(exports, &dotted, BROWSER),
        None => Some(dotted),
    }
    .ok_or_else(|| format!("package `{name}` has no browser export matching `{specifier}`"))?;
    resolve_under_package(&resolver.local, pkg, &target).map(Some)
}

fn resolve_from_file_in(
    by_name: &BTreeMap<PackageName, PackageDir>,
    resolver: &BrowserResolver,
    importer_file: &Path,
    specifier: &str,
) -> Result<Option<PathBuf>, String> {
    if specifier.starts_with('/') || is_relative_or_internal(specifier) {
        return resolve_local_file(by_name, &resolver.local, importer_file, specifier).map(Some);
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
    let owner = owning_package(by_name, &canonical_or(importer_file)).ok_or_else(|| {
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
    by_name
        .values()
        .filter(|pkg| file.starts_with(&pkg.canonical))
        .max_by_key(|pkg| pkg.canonical.components().count())
}

type Resolver = ResolverGeneric<ResolverFs>;

struct BrowserResolver {
    oversized: std::sync::mpsc::Receiver<PathBuf>,
    local: Resolver,
    aliases: Option<Resolver>,
}

// Alias values are specifier strings, not OS paths. Keep unusual paths and
// wildcard package names on the relative resolver, without lossy conversion.
fn alias_root<'a>(name: &str, pkg: &'a PackageDir) -> Option<&'a str> {
    let root = pkg.canonical.to_str()?;
    (pkg.exports.is_none()
        && pkg.canonical.is_absolute()
        && !name.contains('*')
        && !root.contains(['?', '#', '*']))
    .then_some(root)
}

fn registry_resolver(registry: &PackageRegistry) -> BrowserResolver {
    let base = browser_resolver();
    let alias = registry
        .by_name
        .iter()
        .filter_map(|(name, pkg)| {
            let root = alias_root(name.as_str(), pkg)?;
            Some((name.to_string(), vec![root.into()]))
        })
        .collect::<Vec<_>>();
    let aliases = (!alias.is_empty()).then(|| {
        base.local.clone_with_options(ResolveOptions { alias, ..base.local.options().clone() })
    });
    BrowserResolver { aliases, ..base }
}

fn browser_resolver() -> BrowserResolver {
    let (fs, oversized) = ResolverFs::reporting();
    let local = Resolver::new_with_file_system(
        fs,
        ResolveOptions {
            condition_names: vec!["browser".to_owned(), "import".to_owned(), "default".to_owned()],
            extensions: vec![".js".to_owned(), ".mjs".to_owned(), ".json".to_owned()],
            main_fields: vec!["browser".to_owned(), "module".to_owned(), "main".to_owned()],
            exports_fields: vec![vec!["exports".to_owned()]],
            imports_fields: vec![vec!["imports".to_owned()]],
            modules: Vec::new(),
            node_path: false,
            enforce_extension: EnforceExtension::Disabled,
            ..ResolveOptions::default()
        },
    );
    BrowserResolver { oversized, local, aliases: None }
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
    let mut tracer = Tracer::new(registry, None);
    tracer.trace_entries(entry_specifiers.iter().map(String::as_str))?;
    let mut files: Vec<_> = tracer
        .ids
        .into_keys()
        .filter_map(|(route, path)| registry.package_relative(route, &path))
        .collect();
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(files
        .chunk_by(|a, b| a.0 == b.0)
        .filter_map(|group| {
            let root = group.first()?.0.clone();
            Some((root, group.iter().map(|(_, rel)| rel.clone()).collect()))
        })
        .collect())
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
    bundle_entries(registry, entry_specifiers.iter().map(String::as_str))
}

pub(super) fn bundle_entries<'s>(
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
    let mut hash = super::digest(code.as_bytes());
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

struct ParsedModule<'a> {
    path: PathBuf,
    source: &'a str,
    analysis: ModuleAnalysis<'a>,
    deps: BTreeMap<String, usize>,
}

struct ModuleGraph<'a> {
    modules: Vec<ParsedModule<'a>>,
    entries: Vec<usize>,
}

fn trace_graph<'a, 's>(
    arena: &'a Allocator,
    registry: &PackageRegistry,
    entry_specifiers: impl Iterator<Item = &'s str>,
) -> Result<ModuleGraph<'a>, String> {
    let mut tracer = Tracer::new(registry, Some(arena));
    let ids = tracer.trace_entries(entry_specifiers)?;
    let mut seen = vec![false; tracer.modules.len()];
    let entries = ids
        .into_iter()
        .filter(|id| seen.get_mut(*id).is_some_and(|visited| !std::mem::replace(visited, true)))
        .collect();
    Ok(ModuleGraph { modules: tracer.modules.into_values().collect(), entries })
}

struct Tracer<'a, 'r> {
    bundle_arena: Option<&'a Allocator>,
    registry: &'r PackageRegistry,
    resolver: BrowserResolver,
    ids: BTreeMap<(Option<&'r PackageName>, PathBuf), usize>,
    modules: BTreeMap<usize, ParsedModule<'a>>,
}

impl<'a, 'r> Tracer<'a, 'r> {
    fn new(registry: &'r PackageRegistry, bundle_arena: Option<&'a Allocator>) -> Self {
        Self {
            bundle_arena,
            registry,
            resolver: registry_resolver(registry),
            ids: BTreeMap::new(),
            modules: BTreeMap::new(),
        }
    }

    fn trace_entries<'s>(
        &mut self,
        specs: impl Iterator<Item = &'s str>,
    ) -> Result<Vec<usize>, String> {
        let entries = specs.filter_map(|spec| visit_entry_spec(self, spec).transpose()).collect();
        match self.resolver.oversized.try_recv() {
            Ok(path) => Err(super::at_path(&path, &crate::files::read::too_large()).to_string()),
            Err(_) => entries,
        }
    }
}

fn visit_entry_spec(tracer: &mut Tracer<'_, '_>, spec: &str) -> Result<Option<usize>, String> {
    if let Some(path) = tracer.registry.locked_entries.as_ref().and_then(|files| files.get(spec)) {
        return visit_module_path(tracer, path, spec, None).map(Some);
    }
    let Some(path) = tracer.registry.resolve_bare(&tracer.resolver, spec)? else {
        return missing_entry(tracer.registry, spec);
    };
    visit_module_path(tracer, &path, spec, None).map(Some)
}

fn missing_entry(registry: &PackageRegistry, spec: &str) -> Result<Option<usize>, String> {
    if registry.locked_entries.is_some() {
        return Err(format!(
            "component module `{spec}` does not resolve in the locked package set"
        ));
    }
    Ok(None)
}

fn visit_module_path<'r>(
    tracer: &mut Tracer<'_, 'r>,
    path: &Path,
    via: &str,
    parent: Option<&'r PackageName>,
) -> Result<usize, String> {
    let canonical = canonical_or(path);
    // A bundle needs one copy per physical module. Unbundled relative imports
    // must keep the importer's URL even when they enter a nested package.
    let route = if tracer.bundle_arena.is_some() {
        None
    } else if via.starts_with('/') || is_relative_or_internal(via) {
        parent
    } else {
        tracer.registry.by_name.get_key_value(split_bare(via).0).map(|(name, _)| name)
    };
    // Reserve the traversal ID before following imports so cycles reuse it.
    let id = tracer.ids.len();
    match tracer.ids.entry((route, canonical.clone())) {
        std::collections::btree_map::Entry::Occupied(slot) => return Ok(*slot.get()),
        std::collections::btree_map::Entry::Vacant(slot) => {
            slot.insert(id);
        }
    }
    let source = crate::files::read::text(&canonical)
        .map_err(|err| format!("cannot read JS module {}: {err}", canonical.display()))?;
    let Some(arena) = tracer.bundle_arena else {
        // Only owned specifiers outlive this module's source and parser arena.
        let specs = module_dependencies(&Allocator::default(), &canonical, &source).0;
        drop(source);
        specs
            .into_iter()
            .try_for_each(|spec| trace_dependency(tracer, &canonical, &spec, route).map(|_| ()))?;
        return Ok(id);
    };
    let text = arena.alloc_str(&source);
    drop(source);
    let (specs, analysis) = module_dependencies(arena, &canonical, text);
    let deps = specs
        .into_iter()
        .filter_map(|spec| {
            trace_dependency(tracer, &canonical, &spec, route)
                .transpose()
                .map(|result| result.map(|target| (spec, target)))
        })
        .collect::<Result<_, _>>()?;
    tracer.modules.entry(id).or_insert(ParsedModule {
        path: canonical,
        source: text,
        analysis,
        deps,
    });
    Ok(id)
}

#[derive(Default)]
struct ModuleAnalysis<'a> {
    syntax: Option<&'a Program<'a>>,
    parse_error: Option<String>,
    wrapper: bool,
    requires: Vec<(Span, String)>,
    imports: Vec<(Option<Span>, String)>,
}

fn analyze_module<'a>(
    program: &'a Program<'a>,
    has_module_syntax: bool,
    file: &Path,
    dynamic_count: usize,
) -> ModuleAnalysis<'a> {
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
        || (!has_module_syntax
            && ["module", "exports", "require"].iter().any(|name| globals.contains_key(*name)));
    let imports = semantic
        .nodes()
        .iter()
        .filter_map(|node| node.kind().as_import_expression())
        .take(dynamic_count)
        .filter_map(literal_import)
        .collect();
    ModuleAnalysis {
        syntax: has_module_syntax.then_some(program),
        parse_error: None,
        wrapper,
        requires,
        imports,
    }
}

fn literal_import(import: &oxc_ast::ast::ImportExpression<'_>) -> Option<(Option<Span>, String)> {
    let Expression::StringLiteral(spec) = import.source.without_parentheses() else { return None };
    // Trace every literal, but let the runtime evaluate options and handle import phases.
    let rewrite_span = (import.options.is_none() && import.phase.is_none()).then_some(import.span);
    Some((rewrite_span, spec.value.to_string()))
}

fn static_require(parent: AstKind<'_>) -> Option<(Span, String)> {
    // With a single literal argument the unresolved reference can only be the callee.
    let AstKind::CallExpression(call) = parent else { return None };
    let [oxc_ast::ast::Argument::StringLiteral(spec)] = call.arguments.as_slice() else {
        return None;
    };
    Some((call.span, spec.value.to_string()))
}

fn trace_dependency<'r>(
    tracer: &mut Tracer<'_, 'r>,
    file: &Path,
    spec: &str,
    route: Option<&'r PackageName>,
) -> Result<Option<usize>, String> {
    tracer
        .registry
        .resolve_from_file(&tracer.resolver, file, spec)?
        .map(|target| visit_module_path(tracer, &target, spec, route))
        .transpose()
}

fn module_dependencies<'a>(
    allocator: &'a Allocator,
    file: &Path,
    source: &'a str,
) -> (BTreeSet<String>, ModuleAnalysis<'a>) {
    if file.extension().and_then(|e| e.to_str()) == Some("json") {
        return (BTreeSet::new(), ModuleAnalysis::default());
    }
    let ret = Parser::new(allocator, source, SourceType::mjs()).parse();
    let static_specs = ret
        .module_record
        .requested_modules
        .iter()
        .filter(|(_, reqs)| reqs.iter().any(|req| !req.is_type))
        .map(|(spec, _)| spec.as_str().to_owned());
    let mut analysis = analyze_module(
        allocator.alloc(ret.program),
        ret.module_record.has_module_syntax,
        file,
        ret.module_record.dynamic_imports.len(),
    );
    // Vendoring tolerates parser recovery; only bundling rejects invalid JS.
    analysis.parse_error = ret.diagnostics.first().map(ToString::to_string);
    let specifiers: BTreeSet<String> = static_specs
        .chain(analysis.imports.iter().map(|(_, spec)| spec.clone()))
        .chain(analysis.requires.iter().map(|(_, spec)| spec.clone()))
        .collect();
    (specifiers, analysis)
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

fn read_package_dir(root: &Path) -> Result<Option<PackageDir>, String> {
    match load_package_dir(root) {
        Err(err) if err.kind() == std::io::ErrorKind::FileTooLarge => Err(err.to_string()),
        result => Ok(result.ok()),
    }
}

fn load_package_dir(root: &Path) -> std::io::Result<PackageDir> {
    let path = root.join("package.json");
    let read = super::text_bytes(&path)?;
    let mut json: serde_json::Value = serde_json::from_slice(&read)
        .map_err(|err| super::invalid(format!("{}: {err}", path.display())))?;
    Ok(PackageDir {
        root: root.into(),
        canonical: canonical_or(root),
        name: json.get("name").and_then(serde_json::Value::as_str).map(str::to_owned),
        entry: browser_entry(&json),
        native_exports: json.get("exports").is_some_and(native_exports),
        exports: json.get_mut("exports").map(serde_json::Value::take),
    })
}

// Keep legacy folder mappings, arrays and encoded targets on sofi's rules.
// Oxc 11.25 also continues to the next condition after a nested null.
fn native_exports(value: &serde_json::Value) -> bool {
    let Some(map) = value.as_object() else { return false };
    map.iter().all(|(key, target)| {
        (key == "." || key.starts_with("./"))
            && !key.ends_with('/')
            // Oxc skips suffix patterns with empty captures, possibly falling
            // through a more specific null mapping to a broader public one.
            && !key.trim_end_matches('*').contains('*')
            && (target.is_null() || native_target(target))
    })
}

fn native_target(value: &serde_json::Value) -> bool {
    use serde_json::Value;
    match value {
        Value::String(path) => {
            sofi_types::exports::is_package_target(path) && !path.contains(['%', '?', '#', '\\'])
        }
        Value::Object(map) => map.values().all(native_target),
        Value::Null | Value::Array(_) | Value::Bool(_) | Value::Number(_) => false,
    }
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

fn is_external_url(specifier: &str) -> bool {
    specifier.starts_with("http://")
        || specifier.starts_with("https://")
        || specifier.starts_with("data:")
}

/// Returns the canonical path if present, or the supplied path otherwise.
#[must_use]
pub fn canonical_or(path: &Path) -> PathBuf {
    sofi_io::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest as _, Sha256};

    #[rstest::rstest]
    #[case::conditional_remap("@ui/kit/button", Some("browser.js"))]
    #[case::private_file("@ui/kit/private.js", None)]
    #[case::blocked_exact("@ui/kit/public/blocked", None)]
    #[case::pattern("@ui/kit/public/icon", Some("icon.js"))]
    #[case::root_module_fallback("@ui/kit", Some("module.js"))]
    fn registered_exports_control_browser_access(
        #[case] spec: &str,
        #[case] expected: Option<&str>,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        sofi_io::fixtures::write(
            root.join("package.json"),
            r#"{
            "name":"@ui/kit", "module":"module.js", "browser":"browser.js",
            "exports": {
                "./button":{"browser":"./browser.js", "default":"./button.js"},
                "./public/blocked":null, "./public/*":"./*.js"
            }
        }"#,
        )
        .unwrap();
        for file in ["module.js", "browser.js", "button.js", "private.js", "blocked.js", "icon.js"]
        {
            sofi_io::fixtures::write(root.join(file), "export {};").unwrap();
        }
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&root)).unwrap();
        let result = reachable_package_files(&registry, &[spec.to_owned()]);
        if let Some(file) = expected {
            assert_eq!(result.unwrap()[&root], BTreeSet::from([PathBuf::from(file)]));
        } else {
            assert!(result.unwrap_err().contains(spec));
        }
    }

    #[rstest::rstest]
    #[case::blocked_condition(
        r#"{"./private":{"browser":null,"default":"./private.js"}}"#,
        "kit/private"
    )]
    #[case::blocked_empty_capture(r#"{"./priv*ate":null,"./*":"./*.js"}"#, "kit/private")]
    #[case::deprecated_folder(r#"{"./folder/":"./"}"#, "kit/folder/private.js")]
    fn browser_fallback_does_not_expose_private_files(#[case] exports: &str, #[case] spec: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        sofi_io::fixtures::write(
            root.join("package.json"),
            format!(r#"{{"name":"kit","exports":{exports}}}"#),
        )
        .unwrap();
        sofi_io::fixtures::write(root.join("private.js"), "export {};").unwrap();
        let registry = PackageRegistry::new(&[], &[root]).unwrap();
        let error = reachable_package_files(&registry, &[spec.to_owned()]).unwrap_err();
        assert!(error.contains(spec), "{error}");
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::legacy_alias(r#"{"name":"kit"}"#)]
    #[case::exported_alias(r#"{"name":"kit","exports":{"./link":"./link.js"}}"#)]
    fn bare_links_cannot_escape_their_registered_root(#[case] manifest: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("pkg");
        sofi_io::fixtures::create_dir(&root).unwrap();
        sofi_io::fixtures::write(root.join("package.json"), manifest).unwrap();
        sofi_io::fixtures::write(tmp.path().join("outside.js"), "export {};").unwrap();
        sofi_io::fixtures::symlink("../outside.js", root.join("link.js")).unwrap();
        let registry = PackageRegistry::new(&[], &[root]).unwrap();
        let err = reachable_package_files(&registry, &["kit/link".to_owned()]).unwrap_err();
        assert!(err.contains("escapes package directory"), "{err}");
    }

    #[test]
    fn bundles_and_minifies_reachable_esm_and_prunes_unused() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg_a = tmp.path().join("kit");
        let pkg_b = tmp.path().join("lit");
        sofi_io::create_dir_all(pkg_a.join("dist")).unwrap();
        sofi_io::create_dir_all(pkg_b.join("sub")).unwrap();

        sofi_io::fixtures::write(
            pkg_a.join("package.json"),
            r#"{"name":"@ui/kit","version":"1.0.0","exports":{"./dist/*":"./dist/*"}}"#,
        )
        .unwrap();
        sofi_io::fixtures::write(
            pkg_a.join("dist/button.js"),
            "
            import { html } from 'lit';
            import def, * as utils from './shared.js';
            export class UiButton { render() { return html(def + utils.ok); } }
            ",
        )
        .unwrap();
        sofi_io::fixtures::write(
            pkg_a.join("dist/shared.js"),
            r#"
            export * from 'lit/sub';
            export default "hi:";
            "#,
        )
        .unwrap();
        sofi_io::fixtures::write(
            pkg_a.join("dist/unused.js"),
            r#"export const UNUSED_MARKER = "should_never_appear";"#,
        )
        .unwrap();
        sofi_io::fixtures::write(
            pkg_b.join("package.json"),
            r#"{"name":"lit","version":"3.0.0","exports":{".":"./index.js","./sub":"./sub/ok.js"}}"#,
        )
        .unwrap();
        sofi_io::fixtures::write(pkg_b.join("index.js"), "export function html(s) { return s; }")
            .unwrap();
        sofi_io::fixtures::write(pkg_b.join("sub/ok.js"), r#"export const ok = "ok";"#).unwrap();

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
        let full = format!("{:x}", Sha256::digest(&bundled.code));
        assert_eq!(Some(bundled.hash.as_str()), full.get(..12));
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
        sofi_io::fixtures::write(
            tmp.path().join("package.json"),
            r#"{"name":"mode-check","main":"index.js"}"#,
        )
        .unwrap();
        sofi_io::fixtures::write(tmp.path().join("index.js"), "import './dep.js';").unwrap();
        sofi_io::fixtures::write(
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
    fn dynamic_imports_decode_literals_and_leave_expressions_at_runtime() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonical_or(tmp.path());
        sofi_io::fixtures::write(pkg.join("package.json"), r#"{"name":"ui","version":"1.0.0"}"#)
            .unwrap();
        sofi_io::fixtures::write(
            pkg.join("index.js"),
            r"
            export const load = () => import('./\x6cazy.js');
            export const computed = name => import('./' + name + '.js');
        ",
        )
        .unwrap();
        sofi_io::fixtures::write(pkg.join("lazy.js"), "export const value = 'LAZY_MARKER';")
            .unwrap();
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let entries = ["ui/index.js".to_owned()];
        let files = reachable_package_files(&registry, &entries).unwrap();
        assert!(files[&pkg].contains(&PathBuf::from("lazy.js")));
        let bundle = bundle_esm(&registry, &entries).unwrap();
        assert!(bundle.code.contains("LAZY_MARKER"));
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &bundle.code, SourceType::mjs()).parse();
        assert_eq!(parsed.module_record.dynamic_imports.len(), 1);
    }

    #[rstest::rstest]
    #[case::options("import('./data.json', getOptions());", "data.json", "getOptions()")]
    #[case::parenthesized("import(('./lazy.js'), getOptions());", "lazy.js", "getOptions()")]
    #[case::phase("import.defer('./lazy.js');", "lazy.js", "import.defer(")]
    fn traces_dynamic_imports_but_preserves_options_and_phase_at_runtime(
        #[case] source: &str,
        #[case] dependency: &str,
        #[case] retained: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonical_or(tmp.path());
        sofi_io::fixtures::write(pkg.join("package.json"), r#"{"name":"ui"}"#).unwrap();
        sofi_io::fixtures::write(pkg.join("index.js"), source).unwrap();
        sofi_io::fixtures::write(pkg.join(dependency), "{}").unwrap();
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let entries = ["ui/index.js".to_owned()];
        let files = reachable_package_files(&registry, &entries).unwrap();
        assert!(files[&pkg].contains(Path::new(dependency)));
        let js = bundle_esm(&registry, &entries).unwrap().code;
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &js, SourceType::mjs()).parse();
        assert_eq!(parsed.module_record.dynamic_imports.len(), 1);
        assert!(js.contains(retained), "{js}");
    }

    #[rstest::rstest]
    #[case::entry("index.js")]
    #[case::manifest("package.json")]
    #[case::resolver_probe("sub/package.json")]
    fn oversized_text_in_bundle_reports_path(#[case] input: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let root = canonical_or(tmp.path());
        sofi_io::fixtures::create_dir(root.join("sub")).unwrap();
        sofi_io::fixtures::write(root.join("package.json"), r#"{"name":"ui"}"#).unwrap();
        sofi_io::fixtures::write(root.join("index.js"), "import './sub';").unwrap();
        sofi_io::fixtures::write(root.join("sub/index.js"), "").unwrap();
        let oversized = root.join(input);
        sofi_io::fixtures::sparse(&oversized, 64 * 1024 * 1024 + 1).unwrap();
        let err = PackageRegistry::new(&[], &[root])
            .and_then(|registry| bundle_esm(&registry, &["ui/index.js".into()]))
            .unwrap_err();
        assert!(err.contains(&oversized.display().to_string()), "{err}");
        assert!(err.contains("64 MiB"), "{err}");
    }

    fn bundle_json_module(pkg: &Path, source: &str) -> Result<BundledJs, String> {
        sofi_io::fixtures::write(pkg.join("package.json"), r#"{"name":"ui"}"#).unwrap();
        sofi_io::fixtures::write(
            pkg.join("index.js"),
            "import data from './data.json'; globalThis.data = data;",
        )
        .unwrap();
        sofi_io::fixtures::write(pkg.join("data.json"), source).unwrap();
        let registry = PackageRegistry::new(&[], &[pkg.to_owned()]).unwrap();
        bundle_esm(&registry, &["ui/index.js".to_owned()])
    }

    #[rstest::rstest]
    #[case::expression(r#"(1, {"ok": true})"#)]
    #[case::comment("{} // comment")]
    #[case::empty("")]
    #[case::trailing_value("{} []")]
    #[case::trailing_comma("[1,]")]
    #[case::bad_escape(r#"{"key":"\u12x4"}"#)]
    #[case::control("\"a\nb\"")]
    #[case::leading_zero("[01]")]
    #[case::missing_exponent("[1e+]")]
    fn invalid_json_module_reports_dependency_path(#[case] source: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonical_or(tmp.path());
        let err = bundle_json_module(&pkg, source).unwrap_err();
        assert!(err.contains("JSON"), "{err}");
        assert!(err.contains(&pkg.join("data.json").display().to_string()), "{err}");
    }

    #[test]
    fn json_module_limits_nesting_but_not_brackets_in_strings() {
        let tmp = tempfile::tempdir().unwrap();
        let quoted = r#""\"[{""#;
        let nested = format!("{}{quoted}{}", "[".repeat(127), "]".repeat(127));
        bundle_json_module(tmp.path(), &nested).unwrap();
        let err = bundle_json_module(tmp.path(), &format!("[{nested}]")).unwrap_err();
        assert!(err.contains("data.json") && err.contains("recursion limit"), "{err}");
    }

    #[test]
    fn json_module_leaves_large_exponents_to_json_parse() {
        let tmp = tempfile::tempdir().unwrap();
        let code = bundle_json_module(tmp.path(), "[1e400,-1e400]").unwrap().code;
        assert!(code.contains("JSON.parse(") && code.contains("[1e400,-1e400]"), "{code}");
    }

    #[test]
    fn json_module_preserves_data_through_minification() {
        let tmp = tempfile::tempdir().unwrap();
        let source = "\u{feff}{\"__proto__\": [true, null, 2], \"text\": \"a\u{2028}b\u{2029}c\"}";
        let code = bundle_json_module(tmp.path(), source).unwrap().code;
        assert!(!code.contains(['\u{feff}', '\u{2028}', '\u{2029}']), "{code}");
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &code, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        assert!(code.contains("JSON.parse(") && code.contains("__proto__"), "{code}");
        assert!(code.contains(r"\\u2028") && code.contains(r"\\u2029"), "{code}");
    }

    #[test]
    fn reachable_files_belong_to_the_innermost_registered_package() {
        let tmp = tempfile::tempdir().unwrap();
        let outer = canonical_or(tmp.path());
        let inner = outer.join("child");
        sofi_io::fixtures::create_dir(&inner).unwrap();
        sofi_io::fixtures::write(outer.join("package.json"), r#"{"name":"app"}"#).unwrap();
        sofi_io::fixtures::write(outer.join("index.js"), "import 'ui/button.js';").unwrap();
        sofi_io::fixtures::write(inner.join("package.json"), r#"{"name":"ui"}"#).unwrap();
        sofi_io::fixtures::write(inner.join("button.js"), "export const button = 1;").unwrap();
        let registry = PackageRegistry::new(&[], &[outer.clone(), inner.clone()]).unwrap();
        assert_eq!(
            reachable_package_files(&registry, &["app/index.js".to_owned()]).unwrap(),
            BTreeMap::from([
                (outer, BTreeSet::from([PathBuf::from("index.js")])),
                (inner, BTreeSet::from([PathBuf::from("button.js")])),
            ])
        );
    }

    #[test]
    fn wide_graph_shares_one_cyclic_dependency_across_import_kinds() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonical_or(tmp.path());
        sofi_io::fixtures::write(pkg.join("package.json"), r#"{"name":"ui"}"#).unwrap();
        sofi_io::fixtures::write(
            pkg.join("shared.js"),
            "import './index.js'; globalThis.sharedMarker();",
        )
        .unwrap();
        let branches = (0..64).map(|id| format!("branch{id}.js"));
        let mut index = String::new();
        branches.clone().for_each(|name| writeln!(index, "import './{name}';").unwrap());
        sofi_io::fixtures::write(pkg.join("index.js"), index).unwrap();
        branches
            .clone()
            .zip(
                ["import './shared.js';", "import('./shared.js');", "require('./shared.js');"]
                    .into_iter()
                    .cycle(),
            )
            .for_each(|(name, source)| sofi_io::fixtures::write(pkg.join(name), source).unwrap());
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let entries = ["ui/index.js".to_owned(), "ui/branch0.js".to_owned()];
        let expected =
            branches.map(PathBuf::from).chain(["index.js".into(), "shared.js".into()]).collect();
        assert_eq!(
            reachable_package_files(&registry, &entries).unwrap(),
            BTreeMap::from([(pkg, expected)])
        );
        let code = bundle_esm(&registry, &entries).unwrap().code;
        assert_eq!(code.matches("sharedMarker").count(), 1, "{code}");
    }

    #[test]
    fn missing_entries_are_skipped_only_by_the_public_registry() {
        let entries = ["missing/button.js".to_owned()];
        let public = PackageRegistry::new(&[], &[]).unwrap();
        assert!(reachable_package_files(&public, &entries).unwrap().is_empty());
        assert_eq!(bundle_esm(&public, &entries).unwrap().code, "");

        let locked = preloaded(Vec::new(), BTreeMap::new(), BTreeMap::new()).unwrap();
        let expected =
            "component module `missing/button.js` does not resolve in the locked package set";
        assert_eq!(reachable_package_files(&locked, &entries).unwrap_err(), expected);
        assert_eq!(bundle_esm(&locked, &entries).unwrap_err(), expected);
    }

    #[test]
    fn explicit_entries_are_read_only_when_selected_and_can_be_retried() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("browser.js");
        let files = BTreeMap::from([("kit".to_owned(), path.clone())]);
        let registry = preloaded(Vec::new(), BTreeMap::new(), files).unwrap();
        assert_eq!(bundle_esm(&registry, &[]).unwrap().code, "");
        let entries = ["kit".to_owned()];
        let error = bundle_esm(&registry, &entries).unwrap_err();
        assert!(error.contains("browser.js"), "{error}");
        sofi_io::fixtures::write(path, "globalThis.loaded();").unwrap();
        assert!(bundle_esm(&registry, &entries).unwrap().code.contains("loaded"));
    }

    #[test]
    fn invalid_script_is_traceable_but_fails_bundling_with_its_path() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonical_or(tmp.path());
        sofi_io::fixtures::write(pkg.join("package.json"), r#"{"name":"ui"}"#).unwrap();
        sofi_io::fixtures::write(pkg.join("broken.js"), "const x = ;").unwrap();
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let entries = ["ui/broken.js".to_owned()];
        let files = reachable_package_files(&registry, &entries).unwrap();
        assert!(files[&pkg].contains(Path::new("broken.js")));
        let err = bundle_esm(&registry, &entries).unwrap_err();
        assert!(err.contains("failed to parse") && err.contains("broken.js"), "{err}");
    }

    #[rstest::rstest]
    #[case::current(".", true)]
    #[case::parent("..", true)]
    #[case::absolute("/entry.js", true)]
    #[case::internal("#alias", true)]
    #[case::dot_name(".hidden/entry.js", false)]
    #[case::backslash(r"..\entry.js", false)]
    fn local_imports_require_a_registered_owner(#[case] specifier: &str, #[case] local: bool) {
        let registry = PackageRegistry::new(&[], &[]).unwrap();
        let result =
            registry.resolve_from_file(&browser_resolver(), Path::new("entry.js"), specifier);
        if local {
            assert!(result.unwrap_err().contains("outside registered packages"));
        } else {
            assert_eq!(result, Ok(None));
        }
    }

    #[test]
    fn rejects_relative_traversal_and_unresolved_static_specifiers() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside.js");
        sofi_io::fixtures::write(&outside, "export const SECRET = 1;").unwrap();
        let pkg = tmp.path().join("pkg");
        sofi_io::create_dir_all(&pkg).unwrap();
        sofi_io::fixtures::write(
            pkg.join("package.json"),
            r#"{"name":"ui","version":"1.0.0","exports":{"./index.js":"./index.js"}}"#,
        )
        .unwrap();
        sofi_io::fixtures::write(
            pkg.join("index.js"),
            "import '../outside.js'; export const ok = 1;",
        )
        .unwrap();

        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let escape_err = bundle_esm(&registry, &["ui/index.js".to_owned()]).unwrap_err();
        assert!(escape_err.contains("escapes package directory"), "{escape_err}");

        sofi_io::fixtures::write(pkg.join("index.js"), "import 'https://cdn.example/x.js';")
            .unwrap();
        let ext_err = bundle_esm(&registry, &["ui/index.js".to_owned()]).unwrap_err();
        assert!(ext_err.contains("unresolved or external module specifier"), "{ext_err}");
    }

    #[test]
    fn anonymous_default_export_asi_and_cyclic_function_exports_bundle_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("pkg");
        sofi_io::create_dir_all(&pkg).unwrap();
        sofi_io::fixtures::write(
            pkg.join("package.json"),
            r#"{"name":"ui","version":"1.0.0","exports":{"./a.js":"./a.js","./b.js":"./b.js"}}"#,
        )
        .unwrap();
        sofi_io::fixtures::write(
            pkg.join("a.js"),
            "import { useA } from './b.js';\n\
             export function ping() { return 'pong'; }\n\
             export default class {}\n\
             [useA()].join(',');\n",
        )
        .unwrap();
        sofi_io::fixtures::write(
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
