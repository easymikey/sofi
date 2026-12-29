//! Whole-graph ESM side-effect analysis, fixed-point export demand solving,
//! and dead-module compaction before JS linking.

use std::{collections::BTreeMap, path::Path};

use oxc_ast::{
    AstKind,
    ast::{
        Declaration, ExportDefaultDeclarationKind, Expression, IdentifierReference,
        ImportDeclarationSpecifier::{
            ImportDefaultSpecifier, ImportNamespaceSpecifier, ImportSpecifier,
        },
        ModuleDeclaration, Statement,
    },
};
use oxc_ecmascript::{
    BoundNames as _, GlobalContext,
    side_effects::{MayHaveSideEffects, MayHaveSideEffectsContext, PropertyReadSideEffects},
};
use oxc_semantic::{AstNodes, NodeId, Semantic, SemanticBuilder, SymbolId};

use crate::build::bundle::{
    CssMode,
    registry::PackageRegistry,
    trace::{ModuleGraph, ModuleWrapping, ParsedModule},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::build::bundle) enum ModulePurity {
    Pure,
    #[default]
    Impure,
}

#[derive(Clone, Copy, Default)]
pub(in crate::build::bundle) enum ExportDemand {
    Needed,
    #[default]
    Unused,
}

pub(in crate::build::bundle) struct BundlePlan<'a> {
    #[cfg(feature = "minify-css")]
    pub(in crate::build::bundle) css: CssMode,
    meta: GraphMeta<'a>,
    usages: Vec<ExportUsage>,
    remap: BTreeMap<usize, usize>,
    kept: Vec<usize>,
}

impl BundlePlan<'_> {
    pub(in crate::build::bundle) fn build<'a>(
        graph: &ModuleGraph<'a>,
        registry: &PackageRegistry,
        css: CssMode,
    ) -> BundlePlan<'a> {
        plan_bundle(graph, registry, css)
    }

    pub(in crate::build::bundle) fn kept(&self) -> &[usize] {
        &self.kept
    }

    pub(in crate::build::bundle) fn new_id(&self, old_id: usize) -> Option<usize> {
        self.remap.get(&old_id).copied()
    }

    pub(in crate::build::bundle) fn needs_export(&self, old_id: usize, name: &str) -> bool {
        self.usage(old_id).needs(name)
    }

    pub(in crate::build::bundle) fn module_purity(&self, old_id: usize) -> ModulePurity {
        self.meta.purities.get(old_id).copied().unwrap_or_default()
    }

    pub(in crate::build::bundle) fn needs_star_forward(
        &self,
        old_id: usize,
        dep_id: usize,
    ) -> bool {
        let own = self.meta.summaries.get(old_id).map(|s| &s.explicit_exports);
        let pos = &self.meta.possible_exports;
        match self.usage(old_id) {
            ExportUsage::None => false,
            ExportUsage::All => true,
            ExportUsage::Named(ns) => ns.iter().any(|n| can_forward_star_name(n, own, pos, dep_id)),
        }
    }

    fn usage(&self, old_id: usize) -> &ExportUsage {
        self.usages.get(old_id).unwrap_or(&ExportUsage::All)
    }
}

#[derive(Clone, Default)]
enum ExportUsage {
    #[default]
    None,
    All,
    Named(crate::Seen<String>),
}

impl ExportUsage {
    fn needs(&self, name: &str) -> bool {
        match self {
            Self::None => false,
            Self::All => true,
            Self::Named(names) => names.contains(name),
        }
    }

    fn mark_all(&mut self) -> bool {
        let changed = !matches!(self, Self::All);
        *self = Self::All;
        changed
    }

    fn mark_name(&mut self, name: &str) -> bool {
        mark_usage_name(self, name)
    }
}

fn mark_usage_name(usage: &mut ExportUsage, name: &str) -> bool {
    match usage {
        ExportUsage::All => false,
        ExportUsage::None => {
            *usage = ExportUsage::Named([name.to_owned()].into_iter().collect());
            true
        }
        ExportUsage::Named(names) if names.contains(name) => false,
        ExportUsage::Named(names) => crate::record(names, name.to_owned()),
    }
}

#[derive(Clone)]
enum PossibleExports {
    All,
    Known(crate::Seen<String>),
}

#[derive(Clone, Copy)]
enum ImportSpecKind<'a> {
    Namespace,
    Default,
    Named(&'a str),
}

enum BindingDemand<'a> {
    ValueRef,
    ReexportOnly(Vec<&'a str>),
}

struct ImportSpecSummary<'a> {
    kind: ImportSpecKind<'a>,
    demand: BindingDemand<'a>,
}

enum ImportForm<'a> {
    SideEffectOnly,
    Bindings(Vec<ImportSpecSummary<'a>>),
}

struct ImportDeclSummary<'a> {
    dep_id: Option<usize>,
    form: ImportForm<'a>,
}

struct ModuleSummary<'a> {
    explicit_exports: crate::Seen<String>,
    imports: Vec<ImportDeclSummary<'a>>,
}

struct GraphMeta<'a> {
    summaries: Vec<ModuleSummary<'a>>,
    purities: Vec<ModulePurity>,
    possible_exports: Vec<PossibleExports>,
}

struct UsageState {
    executed: Vec<bool>,
    usages: Vec<ExportUsage>,
}

struct BundleSideEffectCtx;

impl<'a> GlobalContext<'a> for BundleSideEffectCtx {
    fn is_global_reference(&self, _: &IdentifierReference<'a>) -> bool {
        false
    }
}

impl MayHaveSideEffectsContext<'_> for BundleSideEffectCtx {
    fn annotations(&self) -> bool {
        true
    }

    fn manual_pure_functions(&self, _: &Expression<'_>) -> bool {
        false
    }

    fn property_read_side_effects(&self) -> PropertyReadSideEffects {
        PropertyReadSideEffects::All
    }

    fn unknown_global_side_effects(&self) -> bool {
        true
    }
}

pub(in crate::build::bundle) fn bound_decl_names<'a>(
    decl: &'a Declaration<'a>,
) -> crate::Seen<&'a str> {
    let mut bound = crate::Seen::default();
    decl.bound_names(&mut |id| {
        crate::record(&mut bound, id.name.as_str());
    });
    bound
}

pub(in crate::build::bundle) fn is_json_module(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()) == Some("json")
}

pub(in crate::build::bundle) fn as_import_declaration<'a>(
    decl: &'a ModuleDeclaration<'a>,
) -> Option<&'a oxc_ast::ast::ImportDeclaration<'a>> {
    let ModuleDeclaration::ImportDeclaration(import_decl) = decl else {
        return None;
    };
    Some(import_decl)
}

pub(in crate::build::bundle) fn is_type_import_spec(
    specifier: &oxc_ast::ast::ImportDeclarationSpecifier<'_>,
) -> bool {
    matches!(specifier, ImportSpecifier(s) if s.import_kind.is_type())
}

pub(in crate::build::bundle) fn is_type_only_import(
    decl: &oxc_ast::ast::ImportDeclaration<'_>,
) -> bool {
    decl.import_kind.is_type()
        || decl
            .specifiers
            .as_deref()
            .is_some_and(|specs| !specs.is_empty() && specs.iter().all(is_type_import_spec))
}

pub(in crate::build::bundle) fn is_type_only_export_from(
    decl: &oxc_ast::ast::ExportFromDeclaration<'_>,
) -> bool {
    decl.export_kind.is_type()
        || (!decl.specifiers.is_empty() && decl.specifiers.iter().all(|s| s.export_kind.is_type()))
}

fn own_body_is_side_effect_free(module: &ParsedModule<'_>) -> bool {
    if is_json_module(&module.path) {
        return true;
    }
    if module.analysis.wrapping == ModuleWrapping::CommonJs || module.analysis.parse_error.is_some()
    {
        return false;
    }
    let Some(program) = module.analysis.syntax else {
        return false;
    };
    let ctx = BundleSideEffectCtx;
    program.body.iter().all(|stmt| stmt_is_pure(stmt, &ctx))
}

fn stmt_is_pure(stmt: &Statement<'_>, ctx: &BundleSideEffectCtx) -> bool {
    if let Some(decl) = stmt.as_module_declaration() {
        return module_decl_is_pure(decl, ctx);
    }
    if let Some(decl) = stmt.as_declaration() {
        return declaration_is_pure(decl, ctx);
    }
    !stmt.may_have_side_effects(ctx)
}

fn module_decl_is_pure(decl: &ModuleDeclaration<'_>, ctx: &BundleSideEffectCtx) -> bool {
    match decl {
        ModuleDeclaration::ImportDeclaration(_)
        | ModuleDeclaration::ExportNamedDeclaration(_)
        | ModuleDeclaration::ExportFromDeclaration(_)
        | ModuleDeclaration::ExportAllDeclaration(_)
        | ModuleDeclaration::TSExportAssignment(_)
        | ModuleDeclaration::TSNamespaceExportDeclaration(_) => true,
        ModuleDeclaration::ExportDeclaration(d) => declaration_is_pure(&d.declaration, ctx),
        ModuleDeclaration::ExportDefaultDeclaration(d) => {
            export_default_is_pure(&d.declaration, ctx)
        }
    }
}

fn declaration_is_pure(decl: &Declaration<'_>, ctx: &BundleSideEffectCtx) -> bool {
    match decl {
        Declaration::FunctionDeclaration(_)
        | Declaration::TSEnumDeclaration(_)
        | Declaration::TSImportEqualsDeclaration(_)
        | Declaration::TSExternalModuleDeclaration(_)
        | Declaration::TSNamespaceDeclaration(_)
        | Declaration::TSGlobalDeclaration(_)
        | Declaration::TSInterfaceDeclaration(_)
        | Declaration::TSTypeAliasDeclaration(_) => true,
        Declaration::VariableDeclaration(var_decl) => !var_decl.may_have_side_effects(ctx),
        Declaration::ClassDeclaration(cls) => !cls.may_have_side_effects(ctx),
    }
}

fn export_default_is_pure(
    decl: &ExportDefaultDeclarationKind<'_>,
    ctx: &BundleSideEffectCtx,
) -> bool {
    if let Some(expr) = decl.as_expression() {
        return !expr.may_have_side_effects(ctx);
    }
    if let ExportDefaultDeclarationKind::ClassDeclaration(cls) = decl {
        return !cls.may_have_side_effects(ctx);
    }
    matches!(
        decl,
        ExportDefaultDeclarationKind::FunctionDeclaration(_)
            | ExportDefaultDeclarationKind::TSInterfaceDeclaration(_)
    )
}

fn static_decl_source<'a>(decl: &'a ModuleDeclaration<'a>) -> Option<&'a str> {
    match decl {
        ModuleDeclaration::ImportDeclaration(d) if !is_type_only_import(d) => {
            Some(d.source.value.as_str())
        }
        ModuleDeclaration::ExportFromDeclaration(d) if !is_type_only_export_from(d) => {
            Some(d.source.value.as_str())
        }
        ModuleDeclaration::ExportAllDeclaration(d) if !d.export_kind.is_type() => {
            Some(d.source.value.as_str())
        }
        ModuleDeclaration::ImportDeclaration(_)
        | ModuleDeclaration::ExportFromDeclaration(_)
        | ModuleDeclaration::ExportAllDeclaration(_)
        | ModuleDeclaration::ExportDeclaration(_)
        | ModuleDeclaration::ExportNamedDeclaration(_)
        | ModuleDeclaration::ExportDefaultDeclaration(_)
        | ModuleDeclaration::TSExportAssignment(_)
        | ModuleDeclaration::TSNamespaceExportDeclaration(_) => None,
    }
}

fn static_dep_ids(module: &ParsedModule<'_>) -> Option<Vec<usize>> {
    let program = module.analysis.syntax?;
    program
        .body
        .iter()
        .filter_map(Statement::as_module_declaration)
        .filter_map(static_decl_source)
        .map(|spec| module.deps.get(spec).copied())
        .collect()
}

fn compute_purities(graph: &ModuleGraph<'_>, registry: &PackageRegistry) -> Vec<ModulePurity> {
    let pkg_pure: Vec<bool> = graph
        .modules
        .iter()
        .map(|module| {
            module.analysis.wrapping == ModuleWrapping::Direct
                && module.analysis.parse_error.is_none()
                && (is_json_module(&module.path)
                    || registry.is_package_side_effect_free(&module.path))
        })
        .collect();
    let static_deps: Vec<Option<Vec<usize>>> = graph.modules.iter().map(static_dep_ids).collect();
    let mut purities: Vec<ModulePurity> = graph
        .modules
        .iter()
        .zip(&pkg_pure)
        .map(|(module, &pkg)| module_initial_purity(module, pkg))
        .collect();
    while graph.postorder.iter().fold(false, |acc, &id| {
        acc | clear_impure_module(id, &pkg_pure, &static_deps, &mut purities)
    }) {}
    purities
}

fn module_initial_purity(module: &ParsedModule<'_>, pkg_pure: bool) -> ModulePurity {
    if pkg_pure || own_body_is_side_effect_free(module) {
        ModulePurity::Pure
    } else {
        ModulePurity::Impure
    }
}

fn clear_impure_module(
    id: usize,
    pkg_pure: &[bool],
    static_deps: &[Option<Vec<usize>>],
    purities: &mut [ModulePurity],
) -> bool {
    if !is_pure(purities, id) || is_flag(pkg_pure, id) {
        return false;
    }
    let deps_pure = static_deps
        .get(id)
        .and_then(Option::as_ref)
        .is_some_and(|deps| deps.iter().all(|&dep_id| is_pure(purities, dep_id)));
    if deps_pure {
        return false;
    }
    if let Some(slot) = purities.get_mut(id) {
        *slot = ModulePurity::Impure;
    }
    true
}

fn is_pure(purities: &[ModulePurity], id: usize) -> bool {
    purities.get(id).copied() == Some(ModulePurity::Pure)
}

fn is_flag(flags: &[bool], id: usize) -> bool {
    flags.get(id).copied().unwrap_or(false)
}

fn build_module_summary<'a>(module: &ParsedModule<'a>) -> ModuleSummary<'a> {
    let explicit_exports = module
        .analysis
        .syntax
        .into_iter()
        .flat_map(|program| &program.body)
        .filter_map(Statement::as_module_declaration)
        .flat_map(explicit_decl_exports)
        .map(str::to_owned)
        .collect();
    let imports = build_import_summary(module);
    ModuleSummary { explicit_exports, imports }
}

fn explicit_decl_exports<'a>(decl: &'a ModuleDeclaration<'a>) -> Vec<&'a str> {
    match decl {
        ModuleDeclaration::ExportDeclaration(d) => {
            bound_decl_names(&d.declaration).into_iter().collect()
        }
        ModuleDeclaration::ExportNamedDeclaration(d) if !d.export_kind.is_type() => d
            .specifiers
            .iter()
            .filter(|s| !s.export_kind.is_type())
            .map(|s| s.exported.name().as_str())
            .collect(),
        ModuleDeclaration::ExportFromDeclaration(d) if !is_type_only_export_from(d) => d
            .specifiers
            .iter()
            .filter(|s| !s.export_kind.is_type())
            .map(|s| s.exported.name().as_str())
            .collect(),
        ModuleDeclaration::ExportDefaultDeclaration(_) => vec!["default"],
        ModuleDeclaration::ExportAllDeclaration(d) if !d.export_kind.is_type() => {
            d.exported.iter().map(|ns| ns.name().as_str()).collect()
        }
        ModuleDeclaration::ImportDeclaration(_)
        | ModuleDeclaration::ExportNamedDeclaration(_)
        | ModuleDeclaration::ExportFromDeclaration(_)
        | ModuleDeclaration::ExportAllDeclaration(_)
        | ModuleDeclaration::TSExportAssignment(_)
        | ModuleDeclaration::TSNamespaceExportDeclaration(_) => Vec::new(),
    }
}

fn build_import_summary<'a>(module: &ParsedModule<'a>) -> Vec<ImportDeclSummary<'a>> {
    let Some(program) = module.analysis.syntax else {
        return Vec::new();
    };
    let has_value_imports = program
        .body
        .iter()
        .filter_map(Statement::as_module_declaration)
        .filter_map(as_import_declaration)
        .any(|decl| !is_type_only_import(decl));
    if !has_value_imports {
        return Vec::new();
    }
    let has_spec_imports = program
        .body
        .iter()
        .filter_map(Statement::as_module_declaration)
        .filter_map(as_import_declaration)
        .any(|decl| {
            !is_type_only_import(decl)
                && decl.specifiers.as_deref().is_some_and(|specs| !specs.is_empty())
        });
    let semantic = has_spec_imports
        .then(|| SemanticBuilder::new().with_build_nodes(true).build(program).semantic);
    program
        .body
        .iter()
        .filter_map(Statement::as_module_declaration)
        .filter_map(as_import_declaration)
        .filter(|decl| !is_type_only_import(decl))
        .map(|decl| summarize_import_decl(module, decl, semantic.as_ref()))
        .collect()
}

fn summarize_import_decl<'a>(
    module: &ParsedModule<'a>,
    decl: &'a oxc_ast::ast::ImportDeclaration<'a>,
    semantic: Option<&Semantic<'a>>,
) -> ImportDeclSummary<'a> {
    let dep_id = module.deps.get(decl.source.value.as_str()).copied();
    let Some(specifiers) = decl.specifiers.as_deref().filter(|specs| !specs.is_empty()) else {
        return ImportDeclSummary { dep_id, form: ImportForm::SideEffectOnly };
    };
    let specs = specifiers
        .iter()
        .filter(|spec| !is_type_import_spec(spec))
        .map(|spec| summarize_import_spec(spec, semantic))
        .collect();
    ImportDeclSummary { dep_id, form: ImportForm::Bindings(specs) }
}

fn summarize_import_spec<'a>(
    spec: &'a oxc_ast::ast::ImportDeclarationSpecifier<'a>,
    semantic: Option<&Semantic<'a>>,
) -> ImportSpecSummary<'a> {
    match spec {
        ImportDefaultSpecifier(s) => ImportSpecSummary {
            kind: ImportSpecKind::Default,
            demand: analyze_binding_demand(semantic, s.local.symbol_id.get()),
        },
        ImportNamespaceSpecifier(s) => ImportSpecSummary {
            kind: ImportSpecKind::Namespace,
            demand: analyze_binding_demand(semantic, s.local.symbol_id.get()),
        },
        ImportSpecifier(s) => ImportSpecSummary {
            kind: ImportSpecKind::Named(s.imported.name().as_str()),
            demand: analyze_binding_demand(semantic, s.local.symbol_id.get()),
        },
    }
}

enum ImportRefKind<'a> {
    Value,
    TypeExport,
    ValueExport(&'a str),
}

fn analyze_binding_demand<'a>(
    semantic: Option<&Semantic<'a>>,
    sym_id: Option<SymbolId>,
) -> BindingDemand<'a> {
    let (Some(semantic), Some(sym_id)) = (semantic, sym_id) else {
        return BindingDemand::ValueRef;
    };
    let nodes = semantic.nodes();
    let scoping = semantic.scoping();
    if scoping
        .get_resolved_references(sym_id)
        .any(|r| matches!(classify_import_ref(nodes, r.node_id()), ImportRefKind::Value))
    {
        return BindingDemand::ValueRef;
    }
    let reexports = scoping
        .get_resolved_references(sym_id)
        .filter_map(|reference| match classify_import_ref(nodes, reference.node_id()) {
            ImportRefKind::ValueExport(name) => Some(name),
            ImportRefKind::Value | ImportRefKind::TypeExport => None,
        })
        .collect();
    BindingDemand::ReexportOnly(reexports)
}

fn classify_import_ref<'a>(nodes: &AstNodes<'a>, node_id: NodeId) -> ImportRefKind<'a> {
    let AstKind::ExportSpecifier(spec) = nodes.parent_kind(node_id) else {
        return ImportRefKind::Value;
    };
    let is_type_decl = matches!(
        nodes.parent_kind(nodes.parent_id(node_id)),
        AstKind::ExportNamedDeclaration(decl) if decl.export_kind.is_type()
    );
    if spec.export_kind.is_type() || is_type_decl {
        return ImportRefKind::TypeExport;
    }
    ImportRefKind::ValueExport(spec.exported.name().as_str())
}

fn module_star_deps(module: &ParsedModule<'_>) -> Vec<Option<usize>> {
    let Some(program) = module.analysis.syntax else {
        return Vec::new();
    };
    program
        .body
        .iter()
        .filter_map(Statement::as_module_declaration)
        .filter_map(|decl| match decl {
            ModuleDeclaration::ExportAllDeclaration(d)
                if !d.export_kind.is_type() && d.exported.is_none() =>
            {
                Some(module.deps.get(d.source.value.as_str()).copied())
            }
            ModuleDeclaration::ImportDeclaration(_)
            | ModuleDeclaration::ExportAllDeclaration(_)
            | ModuleDeclaration::ExportDefaultDeclaration(_)
            | ModuleDeclaration::ExportDeclaration(_)
            | ModuleDeclaration::ExportNamedDeclaration(_)
            | ModuleDeclaration::ExportFromDeclaration(_)
            | ModuleDeclaration::TSExportAssignment(_)
            | ModuleDeclaration::TSNamespaceExportDeclaration(_) => None,
        })
        .collect()
}

fn initial_possible_exports(
    module: &ParsedModule<'_>,
    explicit: &crate::Seen<String>,
) -> PossibleExports {
    if is_json_module(&module.path) {
        return PossibleExports::Known(["default".to_owned()].into_iter().collect());
    }
    if module.analysis.wrapping == ModuleWrapping::CommonJs || module.analysis.parse_error.is_some()
    {
        return PossibleExports::All;
    }
    if module.analysis.syntax.is_some() {
        return PossibleExports::Known(explicit.clone());
    }
    PossibleExports::Known(crate::Seen::default())
}

fn compute_possible_exports(
    graph: &ModuleGraph<'_>,
    summaries: &[ModuleSummary<'_>],
) -> Vec<PossibleExports> {
    let star_deps: Vec<Vec<Option<usize>>> = graph.modules.iter().map(module_star_deps).collect();
    let mut possible: Vec<PossibleExports> = graph
        .modules
        .iter()
        .zip(summaries)
        .map(|(module, summary)| initial_possible_exports(module, &summary.explicit_exports))
        .collect();
    while graph
        .postorder
        .iter()
        .fold(false, |changed, &id| changed | expand_star_exports(id, &mut possible, &star_deps))
    {
    }
    possible
}

fn expand_star_exports(
    id: usize,
    possible: &mut [PossibleExports],
    star_deps: &[Vec<Option<usize>>],
) -> bool {
    if matches!(possible.get(id), Some(PossibleExports::All) | None) {
        return false;
    }
    let Some(deps) = star_deps.get(id) else {
        return false;
    };
    if deps.iter().any(|opt| {
        matches!(opt.and_then(|dep_id| possible.get(dep_id)), Some(PossibleExports::All) | None)
    }) {
        return set_possible_all(possible, id);
    }
    let extra: Vec<String> = deps
        .iter()
        .filter_map(|opt| match opt.and_then(|dep_id| possible.get(dep_id)) {
            Some(PossibleExports::Known(seen)) => Some(seen),
            Some(PossibleExports::All) | None => None,
        })
        .flat_map(std::collections::BTreeSet::iter)
        .filter(|name| name.as_str() != "default")
        .cloned()
        .collect();
    add_possible_keys(possible, id, extra)
}

fn set_possible_all(possible: &mut [PossibleExports], id: usize) -> bool {
    if let Some(slot) = possible.get_mut(id) {
        *slot = PossibleExports::All;
        return true;
    }
    false
}

fn add_possible_keys(possible: &mut [PossibleExports], id: usize, extra: Vec<String>) -> bool {
    let Some(PossibleExports::Known(target)) = possible.get_mut(id) else {
        return false;
    };
    extra.into_iter().fold(false, |changed, key| changed | crate::record(target, key))
}

fn can_export_in(possible: &[PossibleExports], id: usize, name: &str) -> bool {
    match possible.get(id) {
        Some(PossibleExports::All) | None => true,
        Some(PossibleExports::Known(seen)) => seen.contains(name),
    }
}

fn plan_bundle<'a>(
    graph: &ModuleGraph<'a>,
    registry: &PackageRegistry,
    css: CssMode,
) -> BundlePlan<'a> {
    #[cfg(not(feature = "minify-css"))]
    let _: CssMode = css;
    let summaries: Vec<ModuleSummary<'a>> =
        graph.modules.iter().map(build_module_summary).collect();
    let purities = compute_purities(graph, registry);
    let possible_exports = compute_possible_exports(graph, &summaries);
    let meta = GraphMeta { summaries, purities, possible_exports };
    let mut state = UsageState {
        executed: vec![false; graph.modules.len()],
        usages: vec![ExportUsage::None; graph.modules.len()],
    };
    for &entry_id in &graph.entries {
        let _: bool = mark_executed(&mut state, entry_id);
        let _: bool = mark_usage_all_at(&mut state.usages, entry_id);
    }
    // Demand flows from importers to dependencies. Cycles can still require another pass.
    while graph
        .postorder
        .iter()
        .rev()
        .fold(false, |changed, &m| changed | propagate_one_module(m, graph, &meta, &mut state))
    {
    }
    let kept: Vec<usize> = (0..graph.modules.len())
        .filter(|&id| state.executed.get(id).copied().unwrap_or(false))
        .collect();
    let remap = kept.iter().enumerate().map(|(new_id, &old_id)| (old_id, new_id)).collect();
    BundlePlan {
        #[cfg(feature = "minify-css")]
        css,
        meta,
        usages: state.usages,
        remap,
        kept,
    }
}

fn mark_executed(state: &mut UsageState, id: usize) -> bool {
    let Some(slot) = state.executed.get_mut(id) else {
        return false;
    };
    if *slot {
        return false;
    }
    *slot = true;
    true
}

fn mark_usage_all_at(usages: &mut [ExportUsage], id: usize) -> bool {
    usages.get_mut(id).is_some_and(ExportUsage::mark_all)
}

fn mark_usage_name_at(usages: &mut [ExportUsage], id: usize, name: &str) -> bool {
    usages.get_mut(id).is_some_and(|usage| usage.mark_name(name))
}

fn propagate_one_module(
    m: usize,
    graph: &ModuleGraph<'_>,
    meta: &GraphMeta<'_>,
    state: &mut UsageState,
) -> bool {
    if !is_flag(&state.executed, m) {
        return false;
    }
    let Some(module) = graph.modules.get(m) else {
        return false;
    };
    let self_changed = (is_json_module(&module.path)
        || module.analysis.wrapping == ModuleWrapping::CommonJs)
        && mark_usage_all_at(&mut state.usages, m);
    self_changed | mark_dynamic_deps(module, state) | propagate_esm_decls(m, module, meta, state)
}

fn mark_dynamic_deps(module: &ParsedModule<'_>, state: &mut UsageState) -> bool {
    let specs = module
        .analysis
        .imports
        .iter()
        .map(|(_, spec)| spec.as_str())
        .chain(module.analysis.requires.iter().map(|(_, spec)| spec.as_str()));
    specs.filter_map(|spec| module.deps.get(spec).copied()).fold(false, |changed, dep_id| {
        changed | mark_executed(state, dep_id) | mark_usage_all_at(&mut state.usages, dep_id)
    })
}

fn propagate_esm_decls(
    m: usize,
    module: &ParsedModule<'_>,
    meta: &GraphMeta<'_>,
    state: &mut UsageState,
) -> bool {
    let (Some(program), Some(summary)) = (module.analysis.syntax, meta.summaries.get(m)) else {
        return false;
    };
    let usage_m = state.usages.get(m).cloned().unwrap_or_default();
    let imports_changed = summary.imports.iter().fold(false, |changed, imp| {
        changed | propagate_one_import_decl(imp, &usage_m, &meta.purities, state)
    });
    program.body.iter().filter_map(Statement::as_module_declaration).fold(
        imports_changed,
        |changed, decl| {
            changed | propagate_one_export_decl(m, module, decl, (&usage_m, meta, state))
        },
    )
}

fn propagate_one_export_decl(
    m: usize,
    module: &ParsedModule<'_>,
    decl: &ModuleDeclaration<'_>,
    (usage_m, meta, state): (&ExportUsage, &GraphMeta<'_>, &mut UsageState),
) -> bool {
    match decl {
        ModuleDeclaration::ExportFromDeclaration(d) if !is_type_only_export_from(d) => {
            propagate_export_from(module, d, usage_m, (&meta.purities, state))
        }
        ModuleDeclaration::ExportAllDeclaration(d) if !d.export_kind.is_type() => {
            propagate_export_all(m, module, d, (usage_m, meta, state))
        }
        ModuleDeclaration::ImportDeclaration(_)
        | ModuleDeclaration::ExportFromDeclaration(_)
        | ModuleDeclaration::ExportAllDeclaration(_)
        | ModuleDeclaration::ExportDeclaration(_)
        | ModuleDeclaration::ExportNamedDeclaration(_)
        | ModuleDeclaration::ExportDefaultDeclaration(_)
        | ModuleDeclaration::TSExportAssignment(_)
        | ModuleDeclaration::TSNamespaceExportDeclaration(_) => false,
    }
}

fn propagate_one_import_decl(
    imp: &ImportDeclSummary<'_>,
    usage_m: &ExportUsage,
    purities: &[ModulePurity],
    state: &mut UsageState,
) -> bool {
    let Some(dep_id) = imp.dep_id else { return false };
    let initial = !is_pure(purities, dep_id) && mark_executed(state, dep_id);
    let ImportForm::Bindings(specs) = &imp.form else {
        return initial;
    };
    specs
        .iter()
        .filter(|spec| match &spec.demand {
            BindingDemand::ValueRef => true,
            BindingDemand::ReexportOnly(names) => names.iter().any(|name| usage_m.needs(name)),
        })
        .fold(initial, |acc, spec| {
            let usage_changed = match spec.kind {
                ImportSpecKind::Namespace => mark_usage_all_at(&mut state.usages, dep_id),
                ImportSpecKind::Default => mark_usage_name_at(&mut state.usages, dep_id, "default"),
                ImportSpecKind::Named(name) => mark_usage_name_at(&mut state.usages, dep_id, name),
            };
            acc | mark_executed(state, dep_id) | usage_changed
        })
}

fn propagate_export_from(
    module: &ParsedModule<'_>,
    decl: &oxc_ast::ast::ExportFromDeclaration<'_>,
    usage_m: &ExportUsage,
    (purities, state): (&[ModulePurity], &mut UsageState),
) -> bool {
    let Some(&dep_id) = module.deps.get(decl.source.value.as_str()) else {
        return false;
    };
    let initial = !is_pure(purities, dep_id) && mark_executed(state, dep_id);
    decl.specifiers
        .iter()
        .filter(|spec| !spec.export_kind.is_type() && usage_m.needs(spec.exported.name().as_str()))
        .fold(initial, |acc, spec| {
            acc | mark_executed(state, dep_id)
                | mark_usage_name_at(&mut state.usages, dep_id, spec.local.name().as_str())
        })
}

fn propagate_export_all(
    m: usize,
    module: &ParsedModule<'_>,
    decl: &oxc_ast::ast::ExportAllDeclaration<'_>,
    (usage_m, meta, state): (&ExportUsage, &GraphMeta<'_>, &mut UsageState),
) -> bool {
    let Some(&dep_id) = module.deps.get(decl.source.value.as_str()) else {
        return false;
    };
    let initial = !is_pure(&meta.purities, dep_id) && mark_executed(state, dep_id);
    if let Some(ns) = &decl.exported {
        return initial | forward_namespace_star(ns.name().as_str(), dep_id, usage_m, state);
    }
    initial | forward_star_usage((m, dep_id), usage_m, meta, state)
}

fn forward_namespace_star(
    ns_name: &str,
    dep_id: usize,
    usage_m: &ExportUsage,
    state: &mut UsageState,
) -> bool {
    if !usage_m.needs(ns_name) {
        return false;
    }
    mark_executed(state, dep_id) | mark_usage_all_at(&mut state.usages, dep_id)
}

fn forward_star_usage(
    (m, dep_id): (usize, usize),
    usage_m: &ExportUsage,
    meta: &GraphMeta<'_>,
    state: &mut UsageState,
) -> bool {
    match usage_m {
        ExportUsage::None => false,
        ExportUsage::All => {
            mark_executed(state, dep_id) | mark_usage_all_at(&mut state.usages, dep_id)
        }
        ExportUsage::Named(names) => forward_named_star((m, dep_id), names, meta, state),
    }
}

fn forward_named_star(
    (m, dep_id): (usize, usize),
    names: &crate::Seen<String>,
    meta: &GraphMeta<'_>,
    state: &mut UsageState,
) -> bool {
    let explicit = meta.summaries.get(m).map(|s| &s.explicit_exports);
    names
        .iter()
        .filter(|name| can_forward_star_name(name, explicit, &meta.possible_exports, dep_id))
        .fold(false, |changed, name| {
            changed
                | mark_executed(state, dep_id)
                | mark_usage_name_at(&mut state.usages, dep_id, name)
        })
}

fn can_forward_star_name(
    name: &str,
    explicit: Option<&crate::Seen<String>>,
    possible: &[PossibleExports],
    dep_id: usize,
) -> bool {
    name != "default"
        && !explicit.is_some_and(|seen| seen.contains(name))
        && can_export_in(possible, dep_id, name)
}
