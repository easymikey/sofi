//! ESM dependency graph tracing and module analysis for `--used` and bundling.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use crate::build::bundle::error::BundleError;
use crate::build::bundle::registry::{
    BrowserResolver, PackageRegistry, canonicalize_or_keep, registry_resolver,
};
use crate::packages::exports::{is_relative_or_internal, split_bare};
use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{Expression, Program},
};
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{SourceType, Span};
use sofi_types::package_name::PackageName;

/// Traces all files reachable from `entry_specifiers` across `registry`, returning
/// `(package_root -> BTreeSet<relative_file_path>)` for `--used` vendoring.
///
/// # Errors
/// Returns an error if tracing an import fails.
pub fn reachable_package_files(
    registry: &PackageRegistry,
    entry_specifiers: &[String],
) -> Result<BTreeMap<PathBuf, BTreeSet<PathBuf>>, BundleError> {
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

pub(in crate::build::bundle) struct ParsedModule<'a> {
    pub(in crate::build::bundle) path: PathBuf,
    pub(in crate::build::bundle) source: &'a str,
    pub(in crate::build::bundle) analysis: ModuleAnalysis<'a>,
    pub(in crate::build::bundle) deps: BTreeMap<String, usize>,
}

pub(in crate::build::bundle) struct ModuleGraph<'a> {
    pub(in crate::build::bundle) modules: Vec<ParsedModule<'a>>,
    pub(in crate::build::bundle) entries: Vec<usize>,
}

pub(in crate::build::bundle) fn trace_graph<'a, 's>(
    arena: &'a Allocator,
    registry: &PackageRegistry,
    entry_specifiers: impl Iterator<Item = &'s str>,
) -> Result<ModuleGraph<'a>, BundleError> {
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
    ) -> Result<Vec<usize>, BundleError> {
        let entries = specs.filter_map(|spec| visit_entry_spec(self, spec).transpose()).collect();
        self.resolver.oversized.try_recv().ok().map(|p| oversized_error(&p)).unwrap_or(entries)
    }
}

fn oversized_error(path: &Path) -> Result<Vec<usize>, BundleError> {
    Err(BundleError::Io { path: path.into(), source: sofi_fs::text_file_too_large() })
}

fn visit_entry_spec(tracer: &mut Tracer<'_, '_>, spec: &str) -> Result<Option<usize>, BundleError> {
    if let Some(path) = tracer.registry.locked_entries.as_ref().and_then(|files| files.get(spec)) {
        return visit_module_path(tracer, path, spec, None).map(Some);
    }
    let Some(path) = tracer.registry.resolve_bare(&tracer.resolver, spec)? else {
        return missing_entry(tracer.registry, spec);
    };
    visit_module_path(tracer, &path, spec, None).map(Some)
}

fn missing_entry(registry: &PackageRegistry, spec: &str) -> Result<Option<usize>, BundleError> {
    if registry.locked_entries.is_some() {
        return Err(BundleError::Resolve(format!(
            "component module `{spec}` does not resolve in the locked package set"
        )));
    }
    Ok(None)
}

fn visit_module_path<'r>(
    tracer: &mut Tracer<'_, 'r>,
    path: &Path,
    via: &str,
    parent: Option<&'r PackageName>,
) -> Result<usize, BundleError> {
    let canonical = canonicalize_or_keep(path);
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
        .map_err(|source| BundleError::Io { path: canonical.clone(), source })?;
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
pub(in crate::build::bundle) struct ModuleAnalysis<'a> {
    pub(in crate::build::bundle) syntax: Option<&'a Program<'a>>,
    pub(in crate::build::bundle) parse_error: Option<String>,
    pub(in crate::build::bundle) wrapper: bool,
    pub(in crate::build::bundle) requires: Vec<(Span, String)>,
    pub(in crate::build::bundle) imports: Vec<(Option<Span>, String)>,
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
) -> Result<Option<usize>, BundleError> {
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
