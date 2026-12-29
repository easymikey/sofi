//! ESM dependency graph tracing and module analysis for `--used` and bundling.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{Expression, Program},
};
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::{SourceType, Span};

use crate::build::bundle::{
    error::BundleError,
    registry::{
        BrowserResolver, Importer, PackageRegistry, canonicalize_or_keep, registry_resolver,
        resolve_import,
    },
};

pub(in crate::build::bundle) struct ParsedModule<'a> {
    pub(in crate::build::bundle) path: PathBuf,
    pub(in crate::build::bundle) source: &'a str,
    pub(in crate::build::bundle) analysis: ModuleAnalysis<'a>,
    pub(in crate::build::bundle) deps: BTreeMap<String, usize>,
}

pub(in crate::build::bundle) struct ModuleGraph<'a> {
    pub(in crate::build::bundle) modules: Vec<ParsedModule<'a>>,
    pub(in crate::build::bundle) entries: Vec<usize>,
    // Dependencies precede their importers except on back edges. IDs stay in discovery order.
    pub(in crate::build::bundle) postorder: Vec<usize>,
}

pub(in crate::build::bundle) fn trace_graph<'a, 's>(
    arena: &'a Allocator,
    registry: &PackageRegistry,
    entry_specifiers: impl Iterator<Item = &'s str>,
) -> Result<ModuleGraph<'a>, BundleError> {
    let mut tracer = Tracer::new(registry, arena);
    let ids = tracer.trace_entries(entry_specifiers)?;
    let modules = tracer.modules;
    let mut postorder = vec![0; modules.len()];
    for (&id, (rank, _)) in &modules {
        record_finish(&mut postorder, *rank, id);
    }
    let modules = modules.into_values().map(|(_, module)| module).collect();
    let mut seen = crate::Seen::default();
    let entries = ids.into_iter().filter(|id| crate::record(&mut seen, *id)).collect();
    Ok(ModuleGraph { modules, entries, postorder })
}

fn record_finish(postorder: &mut [usize], rank: usize, id: usize) {
    if let Some(slot) = postorder.get_mut(rank) {
        *slot = id;
    }
}

struct Tracer<'a, 'r> {
    arena: &'a Allocator,
    modules: BTreeMap<usize, (usize, ParsedModule<'a>)>,
    registry: &'r PackageRegistry,
    resolver: BrowserResolver,
    ids: BTreeMap<PathBuf, usize>,
}

impl<'a, 'r> Tracer<'a, 'r> {
    fn new(registry: &'r PackageRegistry, arena: &'a Allocator) -> Self {
        Self {
            arena,
            modules: BTreeMap::new(),
            registry,
            resolver: registry_resolver(registry),
            ids: BTreeMap::new(),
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
    Err(BundleError::Io { path: path.into(), source: crate::files::bounded::text_file_too_large() })
}

fn visit_entry_spec(tracer: &mut Tracer<'_, '_>, spec: &str) -> Result<Option<usize>, BundleError> {
    if let Some(path) = tracer.registry.locked_entries.as_ref().and_then(|files| files.get(spec)) {
        return visit_module_path(tracer, canonicalize_or_keep(path)).map(Some);
    }
    let Some(path) = tracer.registry.resolve_bare(&tracer.resolver, spec)? else {
        return missing_entry(tracer.registry, spec);
    };
    visit_module_path(tracer, path).map(Some)
}

fn missing_entry(registry: &PackageRegistry, spec: &str) -> Result<Option<usize>, BundleError> {
    if registry.locked_entries.is_some() {
        return Err(BundleError::Resolve(format!(
            "component module `{spec}` does not resolve in the locked package set"
        )));
    }
    Ok(None)
}

struct TraceFrame<'a, 'r> {
    id: usize,
    via_spec: Option<String>,
    importer: Importer<'r>,
    source: &'a str,
    analysis: ModuleAnalysis<'a>,
    deps: BTreeMap<String, usize>,
    specs: std::collections::btree_set::IntoIter<String>,
}

enum EnterOutcome {
    Cached(usize, Option<String>),
    Pushed(usize),
}

fn visit_module_path(
    tracer: &mut Tracer<'_, '_>,
    canonical: PathBuf,
) -> Result<usize, BundleError> {
    let mut stack = Vec::new();
    let root_id = match enter_module(tracer, &mut stack, canonical, None)? {
        EnterOutcome::Cached(id, _) => return Ok(id),
        EnterOutcome::Pushed(id) => id,
    };
    while !stack.is_empty() {
        step_stack(tracer, &mut stack)?;
    }
    Ok(root_id)
}

fn enter_module<'a, 'r>(
    tracer: &mut Tracer<'a, 'r>,
    stack: &mut Vec<TraceFrame<'a, 'r>>,
    canonical: PathBuf,
    via_spec: Option<String>,
) -> Result<EnterOutcome, BundleError> {
    // Reserve the traversal ID before following imports so cycles reuse it.
    let id = tracer.ids.len();
    match tracer.ids.entry(canonical.clone()) {
        std::collections::btree_map::Entry::Occupied(slot) => {
            return Ok(EnterOutcome::Cached(*slot.get(), via_spec));
        }
        std::collections::btree_map::Entry::Vacant(slot) => {
            slot.insert(id);
        }
    }
    let source = crate::files::read::text(&canonical)
        .map_err(|source| BundleError::Io { path: canonical.clone(), source })?;
    let text = tracer.arena.alloc_str(&source);
    drop(source);
    let (specs, analysis) = module_dependencies(tracer.arena, &canonical, text);
    let frame = TraceFrame {
        id,
        via_spec,
        importer: tracer.registry.importer(canonical),
        source: text,
        analysis,
        deps: BTreeMap::new(),
        specs: specs.into_iter(),
    };
    *stack = core::mem::take(stack).into_iter().chain(core::iter::once(frame)).collect();
    Ok(EnterOutcome::Pushed(id))
}

fn step_stack<'a, 'r>(
    tracer: &mut Tracer<'a, 'r>,
    stack: &mut Vec<TraceFrame<'a, 'r>>,
) -> Result<(), BundleError> {
    let Some(frame) = stack.last_mut() else {
        return Ok(());
    };
    let Some(spec) = frame.specs.next() else {
        pop_finished_frame(tracer, stack);
        return Ok(());
    };
    let Some(path) = resolve_import(&frame.importer, &tracer.resolver, &spec)? else {
        return Ok(());
    };
    if let EnterOutcome::Cached(target_id, Some(dep_spec)) =
        enter_module(tracer, stack, path, Some(spec))?
        && let Some(top) = stack.last_mut()
    {
        top.deps.entry(dep_spec).or_insert(target_id);
    }
    Ok(())
}

fn pop_finished_frame<'a>(tracer: &mut Tracer<'a, '_>, stack: &mut Vec<TraceFrame<'a, '_>>) {
    let Some(finished) = stack.pop() else { return };
    let rank = tracer.modules.len();
    let module = ParsedModule {
        path: finished.importer.into_path(),
        source: finished.source,
        analysis: finished.analysis,
        deps: finished.deps,
    };
    tracer.modules.entry(finished.id).or_insert((rank, module));
    if let (Some(spec), Some(parent)) = (finished.via_spec, stack.last_mut()) {
        parent.deps.entry(spec).or_insert(finished.id);
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::build::bundle) enum ModuleWrapping {
    #[default]
    Direct,
    CommonJs,
}

#[derive(Clone, Copy)]
enum ModuleSyntax {
    Module,
    Script,
}

#[derive(Default)]
pub(in crate::build::bundle) struct ModuleAnalysis<'a> {
    pub(in crate::build::bundle) syntax: Option<&'a Program<'a>>,
    pub(in crate::build::bundle) parse_error: Option<String>,
    pub(in crate::build::bundle) wrapping: ModuleWrapping,
    pub(in crate::build::bundle) requires: Vec<(Span, String)>,
    pub(in crate::build::bundle) imports: Vec<(Option<Span>, String)>,
}

fn analyze_module<'a>(
    program: &'a Program<'a>,
    module_syntax: ModuleSyntax,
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
    let is_cjs = file.extension().is_some_and(|ext| ext == "cjs")
        || (matches!(module_syntax, ModuleSyntax::Script)
            && ["module", "exports", "require"].iter().any(|name| globals.contains_key(*name)));
    let wrapping = if is_cjs { ModuleWrapping::CommonJs } else { ModuleWrapping::Direct };
    let imports = semantic
        .nodes()
        .iter()
        .filter_map(|node| node.kind().as_import_expression())
        .take(dynamic_count)
        .filter_map(literal_import)
        .collect();
    ModuleAnalysis {
        syntax: matches!(module_syntax, ModuleSyntax::Module).then_some(program),
        parse_error: None,
        wrapping,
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
    let program = allocator.alloc(ret.program);
    let module_syntax = if ret.module_record.has_module_syntax {
        ModuleSyntax::Module
    } else {
        ModuleSyntax::Script
    };
    let dynamic_count = ret.module_record.dynamic_imports.len();
    // Static ESM requests are already in the parser's module record. Any escape
    // could spell an identifier such as `require`; let Oxc resolve those scopes.
    let mut analysis = if matches!(module_syntax, ModuleSyntax::Module)
        && dynamic_count == 0
        && ret.diagnostics.is_empty()
        && file.extension().is_none_or(|ext| ext != "cjs")
        && !source.contains('\\')
        && !source.contains("require")
    {
        ModuleAnalysis { syntax: Some(program), ..ModuleAnalysis::default() }
    } else {
        analyze_module(program, module_syntax, file, dynamic_count)
    };
    // Vendoring tolerates parser recovery; only bundling rejects invalid JS.
    analysis.parse_error = ret.diagnostics.first().map(ToString::to_string);
    let specifiers: BTreeSet<String> = static_specs
        .chain(analysis.imports.iter().map(|(_, spec)| spec.clone()))
        .chain(analysis.requires.iter().map(|(_, spec)| spec.clone()))
        .collect();
    (specifiers, analysis)
}

#[cfg(test)]
mod tests {

    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_semantic::SemanticBuilder;
    use oxc_span::SourceType;
    use sofi_test_common::fixture;

    use crate::build::bundle::{PackageRegistry, bundle_esm};

    #[test]
    fn star_cycle_forwards_a_name_discovered_after_the_back_edge() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture::write(root.join("package.json"), r#"{"name":"kit"}"#).unwrap();
        fixture::write(
            root.join("index.js"),
            "import './a.js'; import { live } from './b.js'; globalThis.show(live);",
        )
        .unwrap();
        fixture::write(root.join("a.js"), "export * from './b.js'; export * from './leaf.js';")
            .unwrap();
        fixture::write(root.join("b.js"), "export * from './a.js';").unwrap();
        fixture::write(
            root.join("leaf.js"),
            "export const live = 'LIVE_LEAF'; export const dead = 'DEAD_LEAF';",
        )
        .unwrap();
        let registry = PackageRegistry::new(&[], &[root.to_owned()]).unwrap();
        let code = bundle_esm(&registry, &["kit/index.js".to_owned()]).unwrap().code;
        assert!(code.contains("LIVE_LEAF"), "{code}");
        assert!(!code.contains("DEAD_LEAF"), "{code}");
    }

    #[rstest::rstest]
    #[case::global("export const dep = require('./dep.js');", true)]
    #[case::escaped(r"export const dep = requ\u0069re('./dep.js');", true)]
    #[case::shadowed(r"export function f(requ\u{69}re) { return require('./dep.js'); }", false)]
    fn esm_follows_only_unbound_require_calls(#[case] source: &str, #[case] follows: bool) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        fixture::write(root.join("package.json"), r#"{"name":"kit"}"#).unwrap();
        fixture::write(root.join("index.js"), source).unwrap();
        fixture::write(root.join("dep.js"), "globalThis.dependencyMarker();").unwrap();
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&root)).unwrap();
        let entries = ["kit/index.js".to_owned()];
        let code = bundle_esm(&registry, &entries).unwrap().code;
        assert_eq!(code.contains("dependencyMarker"), follows, "{code}");
    }

    #[test]
    fn esm_traces_and_bundles_a_plain_literal_dynamic_import() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        fixture::write(root.join("package.json"), r#"{"name":"kit"}"#).unwrap();
        fixture::write(root.join("index.js"), "export const load = () => import('./lazy.js');")
            .unwrap();
        fixture::write(root.join("lazy.js"), "globalThis.lazyMarker();").unwrap();
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&root)).unwrap();
        let entries = ["kit/index.js".to_owned()];
        let code = bundle_esm(&registry, &entries).unwrap().code;
        let arena = Allocator::default();
        let parsed = Parser::new(&arena, &code, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "{code}");
        assert!(parsed.module_record.dynamic_imports.is_empty(), "{code}");
        assert!(code.contains("lazyMarker"), "{code}");
    }

    #[test]
    fn cjs_with_module_syntax_keeps_module_and_exports_local() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        fixture::write(root.join("package.json"), r#"{"name":"kit"}"#).unwrap();
        fixture::write(
            root.join("index.js"),
            "import widget from './widget.cjs'; receive(widget);",
        )
        .unwrap();
        fixture::write(
            root.join("widget.cjs"),
            "export {}; exports.widget = makeWidget(); module.exports.ready = true;",
        )
        .unwrap();
        let registry = PackageRegistry::new(&[], &[root]).unwrap();
        let code = bundle_esm(&registry, &["kit/index.js".to_owned()]).unwrap().code;
        let arena = Allocator::default();
        let parsed = Parser::new(&arena, &code, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "{code}");
        let semantic = SemanticBuilder::new().build(&parsed.program).semantic;
        let globals = semantic.scoping().root_unresolved_references();
        assert!(globals.contains_key("makeWidget") && globals.contains_key("receive"), "{code}");
        assert!(!globals.contains_key("module") && !globals.contains_key("exports"), "{code}");
    }
}
