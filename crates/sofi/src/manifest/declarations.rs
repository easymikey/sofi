//! Named types (`type X = …`, `enum X { … }`) from a package's `.d.ts` files,
//! parsed into an Oxc bump arena during import discovery with zero `unsafe` and zero string splicing.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    BindingPattern, Class, ExportDefaultDeclarationKind, Expression, ImportDeclarationSpecifier,
    Program, Statement, TSEnumDeclaration, TSEnumMember, TSEnumMemberName, TSImportType,
    TSImportTypeQualifier, TSInterfaceDeclaration, TSInterfaceHeritage, TSSignature, TSType,
    TSTypeAliasDeclaration, TSTypeParameter, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::SourceType;
use oxc_syntax::number::ToJsString as _;

#[cfg(test)]
use crate::model::{self, TypeAnalysis, ValueType};
use crate::{
    manifest::cem::{self, Manifest, Reference},
    model::UnionMember,
};

/// The `.d.ts` files of one package, indexed by module graph; every lookup is
/// a pure function of this value. `packages::exports::declarations` reads them.
#[derive(Debug)]
pub(crate) struct Declarations {
    /// The directory the manifest's module paths are relative to.
    types_dir: PathBuf,
    /// Package root entry (`exports["."]` / `types` / `typings`) for renamed barrel re-exports.
    package_entry: Option<PathBuf>,
    /// Missing format-specific entries and the generic paths tried in their place.
    entry_fallbacks: BTreeMap<PathBuf, PathBuf>,
    /// Every file that could be read.
    modules: BTreeMap<PathBuf, DeclarationFile>,
    /// The canonical `npm` directory of the package cache; a file under it is
    /// a dependency's.
    cache_dir: Option<PathBuf>,
    /// The canonical types directory of the library being generated: its
    /// files are not a dependency's even when the library sits in the cache.
    canonical_types_dir: Option<PathBuf>,
}

/// The namespace a lookup reads; both share the cumulative package history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Namespace {
    /// Local type declarations and imported bindings used by type bodies.
    Lexical,
    /// Public type names reached through imports or explicit manifest references.
    Exported,
    /// Local value bindings (`declare const X`, enums) used by `typeof X`.
    ValueLexical,
    /// Exported value bindings reached through imports or re-exports.
    ValueExported,
}

/// Lightweight binding edge stored on [`DeclarationFile`] for dependency-graph
/// queries without retaining AST nodes across passes.
#[derive(Debug, Clone)]
enum BindingKind {
    /// Type alias, interface, enum, or constant declared in this file.
    Local { is_enum: bool },
    /// Imported or re-exported name; `from: None` means same-file alias export.
    Import { from: Option<String>, name: String },
}

/// One step of a lookup chain for existence / test queries.
#[derive(Debug)]
pub(crate) struct Chain<'a> {
    pub(crate) file: &'a Path,
    pub(crate) name: &'a str,
    pub(crate) arguments: &'a [String],
    pub(crate) parent: Option<&'a Chain<'a>>,
    pub(crate) namespace: Namespace,
}

impl Chain<'_> {
    /// This step and the ones before it, latest first.
    fn steps<'b>(chain: Option<&'b Chain<'b>>) -> impl Iterator<Item = &'b Chain<'b>> {
        std::iter::successors(chain, |step| step.parent)
    }

    fn contains(
        chain: Option<&Chain<'_>>,
        target: (&Path, &str, Namespace),
        arguments: &[String],
    ) -> bool {
        let same = |step: &&Chain<'_>| same_chain_step(step, target);
        let exact = Chain::steps(chain).filter(same).any(|step| step.arguments == arguments);
        let capped = Chain::steps(chain).filter(same).nth(MAX_SELF_RECURSION).is_some();
        exact || capped
    }
}

fn same_chain_step(step: &Chain<'_>, target: (&Path, &str, Namespace)) -> bool {
    step.file == target.0 && step.name == target.1 && step.namespace == target.2
}

/// The names one `.d.ts` file declares or brings in.
#[derive(Debug, Default)]
pub(crate) struct DeclarationFile {
    /// Synthetic test inputs built without a caller-owned arena.
    #[cfg(test)]
    source: Option<String>,
    /// Lexical type bindings, kept separate from exported spellings.
    names: BTreeMap<String, BindingKind>,
    /// Value bindings (`declare const X: ...` or `const X = ... as const`) used by `typeof X`.
    values: BTreeMap<String, BindingKind>,
    /// Public re-exports / renamed exports.
    exports: BTreeMap<String, BindingKind>,
    /// Every type, interface, enum and class name the file declares, modelled or not.
    declared: BTreeSet<String>,
    /// Specifiers of `export * from`.
    stars: Vec<String>,
    /// Where each specifier of `import`, `export from` and `export *` leads.
    resolved: BTreeMap<String, PathBuf>,
    /// The locked packages a specifier led to that the cache lacks.
    missing: BTreeSet<UncachedPackage>,
    /// The paths a build script watches to learn that a specifier leads
    /// somewhere: the cache directory of each missing package, the best
    /// candidate of each specifier that led nowhere.
    absent: BTreeSet<PathBuf>,
}

impl DeclarationFile {
    /// The paths whose appearing may resolve a specifier of this file.
    pub(crate) fn absent(&self) -> impl Iterator<Item = &PathBuf> {
        self.absent.iter()
    }

    /// The files this one imports from.
    pub(crate) fn links(&self) -> impl Iterator<Item = &PathBuf> {
        self.resolved.values()
    }

    /// The locked packages a specifier led to that the cache lacks.
    pub(crate) fn missing(&self) -> impl Iterator<Item = &UncachedPackage> {
        self.missing.iter()
    }
}

/// Where a specifier leads.
pub(crate) enum Resolution {
    /// The declaration file.
    Found(PathBuf),
    /// A locked package the cache lacks.
    NotCached(UncachedPackage),
    /// Nowhere a `.d.ts` can be read; the file that would be first to lead
    /// there, if any.
    Nowhere(Option<PathBuf>),
}

/// A package at the version the lock names, missing from the cache.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct UncachedPackage {
    pub(crate) name: String,
    pub(crate) version: String,
    /// The cache directory the package will be in; none without a cache.
    pub(crate) dir: Option<PathBuf>,
}

/// A named type found in the package: its declared name and lowered type.
#[cfg(test)]
pub(crate) type ResolvedType = (String, ValueType);

/// Single-pass lookup outcome carrying both optional lowered type and expansion lattice.
#[cfg(test)]
#[derive(Debug, Clone)]
pub(crate) enum LookupOutcome {
    Resolved { name: Option<String>, analysis: TypeAnalysis },
    OpaqueOrCutoff,
    Unresolved,
}

/// Arena-allocated type or interface definition in its declaring file.
#[derive(Clone)]
pub(crate) enum ArenaTypeDef<'a> {
    Alias {
        params: &'a [TSTypeParameter<'a>],
        body: &'a TSType<'a>,
    },
    Interface {
        params: &'a [TSTypeParameter<'a>],
        extends: &'a [TSInterfaceHeritage<'a>],
        members: &'a [TSSignature<'a>],
    },
    Enum(Vec<UnionMember>),
    Import {
        from: Option<&'a str>,
        name: &'a str,
    },
}

/// Arena-allocated value binding (`declare const`, `const = ... as const`, enum).
#[derive(Clone)]
pub(crate) enum ArenaValueDef<'a> {
    Type(&'a TSType<'a>),
    Expr(&'a Expression<'a>),
    Enum(Vec<UnionMember>),
}

/// Arena AST target reached after following imports and re-exports.
pub(crate) enum ArenaTarget<'a> {
    Alias {
        file: &'a Path,
        resolved_name: &'a str,
        params: &'a [TSTypeParameter<'a>],
        body: &'a TSType<'a>,
        source: &'a str,
        packages: Vec<&'a Path>,
    },
    Interface {
        file: &'a Path,
        resolved_name: &'a str,
        params: &'a [TSTypeParameter<'a>],
        extends: &'a [TSInterfaceHeritage<'a>],
        members: &'a [TSSignature<'a>],
        source: &'a str,
        packages: Vec<&'a Path>,
    },
    ValueType {
        file: &'a Path,
        body: &'a TSType<'a>,
        source: &'a str,
        packages: Vec<&'a Path>,
    },
    ValueExpr {
        file: &'a Path,
        expr: &'a Expression<'a>,
        source: &'a str,
        packages: Vec<&'a Path>,
    },
    Enum {
        resolved_name: &'a str,
        members: Vec<UnionMember>,
    },
    Opaque,
    Cutoff,
}

/// The package graph and the ASTs used to discover its edges.
pub(crate) struct LoadedDeclarations<'a> {
    pub(crate) graph: Declarations,
    pub(crate) modules: BTreeMap<PathBuf, ArenaModule<'a>>,
}

/// Evaluation borrows the package index; standalone test fixtures can instead
/// supply source text to parse in the evaluation allocator.
pub(crate) trait DeclarationSource {
    fn arena<'a>(&'a self, allocator: &'a Allocator) -> ArenaDeclarations<'a>;

    #[cfg(test)]
    fn lookup(&self, file: &Path, name: &str) -> Option<ResolvedType> {
        let allocator = Allocator::default();
        let arena = self.arena(&allocator);
        model::lookup_resolved(
            &allocator,
            &arena,
            &Chain { file, name, arguments: &[], parent: None, namespace: Namespace::Lexical },
            &model::TypeLookup::new(arena.declarations(), file, &[]),
        )
    }
}

impl DeclarationSource for LoadedDeclarations<'_> {
    fn arena<'a>(&'a self, _allocator: &'a Allocator) -> ArenaDeclarations<'a> {
        ArenaDeclarations { declarations: &self.graph, modules: ModuleIndex::Loaded(&self.modules) }
    }
}

#[cfg(test)]
impl DeclarationSource for Declarations {
    fn arena<'a>(&'a self, allocator: &'a Allocator) -> ArenaDeclarations<'a> {
        let modules = self
            .modules
            .iter()
            .filter_map(|(path, file)| Some((path.as_path(), file.source.as_deref()?)))
            .filter_map(|(path, source)| Some((path, parse_program(allocator, source)?)))
            .map(|(path, program)| (path, build_arena_module(program)))
            .collect();
        ArenaDeclarations { declarations: self, modules: ModuleIndex::Fixture(modules) }
    }
}

enum ModuleIndex<'a> {
    Loaded(&'a BTreeMap<PathBuf, ArenaModule<'a>>),
    #[cfg(test)]
    Fixture(BTreeMap<&'a Path, ArenaModule<'a>>),
}

impl<'a> ModuleIndex<'a> {
    fn get_key_value(&self, path: &Path) -> Option<(&'a Path, &ArenaModule<'a>)> {
        match self {
            Self::Loaded(m) => m.get_key_value(path).map(|(k, v)| (k.as_path(), v)),
            #[cfg(test)]
            Self::Fixture(m) => m.get_key_value(path).map(|(k, v)| (*k, v)),
        }
    }

    fn get(&self, path: &Path) -> Option<&ArenaModule<'a>> {
        self.get_key_value(path).map(|(_, module)| module)
    }
}

/// One parsed `.d.ts` module inside an evaluation pass's Oxc arena.
pub(crate) struct ArenaModule<'a> {
    pub(crate) source: &'a str,
    types: BTreeMap<&'a str, ArenaTypeDef<'a>>,
    values: BTreeMap<&'a str, ArenaValueDef<'a>>,
    exports: BTreeMap<&'a str, ArenaTypeDef<'a>>,
    class_params: BTreeMap<&'a str, &'a [TSTypeParameter<'a>]>,
    declared: BTreeSet<&'a str>,
    stars: Vec<&'a str>,
}

/// All `.d.ts` files of a [`Declarations`] parsed once into a single stack-scoped
/// [`oxc_allocator::Allocator`] with zero `unsafe`.
pub(crate) struct ArenaDeclarations<'a> {
    declarations: &'a Declarations,
    modules: ModuleIndex<'a>,
}

/// One step of an in-arena lookup chain for cycle/package-depth termination.
pub(crate) struct ArenaChain<'a> {
    pub(crate) file: &'a Path,
    pub(crate) name: &'a str,
    pub(crate) namespace: Namespace,
    pub(crate) parent: Option<&'a ArenaChain<'a>>,
}

impl ArenaChain<'_> {
    fn steps<'b>(chain: Option<&'b ArenaChain<'b>>) -> impl Iterator<Item = &'b ArenaChain<'b>> {
        std::iter::successors(chain, |step| step.parent)
    }

    fn contains(chain: Option<&ArenaChain<'_>>, file: &Path, name: &str, ns: Namespace) -> bool {
        Self::steps(chain)
            .any(|step| step.file == file && step.name == name && step.namespace == ns)
    }
}

pub(crate) fn is_declaration_path(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"].iter().any(|suffix| path.ends_with(suffix))
}

/// The preferred declaration file for a manifest module path such as `a/b.js`.
fn preferred_entry(types_dir: &Path, module: &str) -> PathBuf {
    let path = types_dir.join(module.trim_start_matches("./"));
    if is_declaration_path(module) {
        return path;
    }
    let extension = match path.extension().and_then(|ext| ext.to_str()) {
        Some("mjs" | "mts") => "d.mts",
        Some("cjs" | "cts") => "d.cts",
        _ => "d.ts",
    };
    path.with_extension(extension)
}

/// The declaration files that `manifest` names: its modules and the modules
/// its types refer to.
pub(crate) fn entries(types_dir: &Path, manifest: &Manifest) -> BTreeSet<PathBuf> {
    manifest
        .modules
        .iter()
        .flat_map(|module| {
            let referenced = module
                .declarations
                .iter()
                .flat_map(type_references)
                .filter(|reference| reference.package.is_none())
                .filter_map(|reference| reference.module.as_deref());
            std::iter::once(module.path.as_str()).chain(referenced)
        })
        .map(|module| preferred_entry(types_dir, module))
        .collect()
}

/// The references of every attribute, member and event type of `declaration`.
fn type_references(declaration: &cem::Declaration) -> impl Iterator<Item = &Reference> {
    let attributes = declaration.attributes.iter().map(|item| &item.ty);
    let members = declaration.members.iter().map(|item| &item.ty);
    let events = declaration.events.iter().map(|item| &item.ty);
    attributes.chain(members).chain(events).flatten().flat_map(|ty| &ty.references)
}

impl Declarations {
    pub(crate) fn new(
        types_dir: PathBuf,
        modules: BTreeMap<PathBuf, DeclarationFile>,
        cache_dir: Option<PathBuf>,
        canonical_types_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            types_dir,
            package_entry: None,
            entry_fallbacks: BTreeMap::new(),
            modules,
            cache_dir,
            canonical_types_dir,
        }
    }

    pub(crate) fn with_package_entry(self, package_entry: Option<PathBuf>) -> Self {
        Self { package_entry, ..self }
    }

    pub(crate) fn package_entry(&self) -> Option<&Path> {
        self.package_entry.as_deref()
    }

    pub(crate) fn with_entry_fallbacks(self, entry_fallbacks: BTreeMap<PathBuf, PathBuf>) -> Self {
        Self { entry_fallbacks, ..self }
    }

    pub(crate) fn entry(&self, module: &str) -> PathBuf {
        let preferred = preferred_entry(&self.types_dir, module);
        self.entry_fallbacks.get(&preferred).cloned().unwrap_or(preferred)
    }

    /// Resolves `specifier` imported inside `file` to its declaration path, if known.
    pub(crate) fn resolve_import(&self, file: &Path, specifier: &str) -> Option<&Path> {
        self.modules.get(file)?.resolved.get(specifier).map(PathBuf::as_path)
    }

    /// Whether `file` belongs to the target package rather than a dependency in the cache.
    pub(crate) fn is_package_own(&self, file: &Path) -> bool {
        self.dependency_root(file).is_none()
    }

    /// Dependency package root for `file` when it lives under the package cache,
    /// anchored to the lifetime of [`Declarations`].
    pub(crate) fn dependency_package<'a>(&'a self, file: &Path) -> Option<&'a Path> {
        let key = self.modules.get_key_value(file).map(|(p, _)| p.as_path())?;
        self.dependency_root(key)
    }

    /// Whether entering `file` exceeds `MAX_PACKAGE_DEPTH` given already-visited `packages`.
    pub(crate) fn exceeds_package_depth(&self, file: &Path, packages: &[&Path]) -> bool {
        self.dependency_root(file).is_some_and(|package| package_over_limit(package, packages))
    }

    /// The declaration file where `name` is declared when `file` imports or
    /// re-exports it from another module, or `None` when `name` is declared in
    /// `file` itself or not found.
    pub(crate) fn declaration_file(&self, file: &Path, name: &str) -> Option<PathBuf> {
        let link =
            Chain { file, name, arguments: &[], parent: None, namespace: Namespace::Lexical };
        let found = lookup_binding(self, &link, &opaque_path)?;
        found.filter(|resolved| resolved != file)
    }

    /// Looks the name of `link` up in its file, returning full analysis.
    #[cfg(test)]
    pub(crate) fn lookup_analysis(
        &self,
        link: &Chain<'_>,
        caller: &model::TypeLookup<'_>,
    ) -> LookupOutcome {
        let allocator = Allocator::default();
        let arena = self.arena(&allocator);
        model::lookup_analysis_in(&allocator, &arena, link, caller)
    }

    /// Whether `name` is declared in `file` or what it imports and re-exports.
    pub(crate) fn declares(&self, file: &Path, name: &str, chain: Option<&Chain<'_>>) -> bool {
        let link =
            Chain { file, name, arguments: &[], parent: chain, namespace: Namespace::Lexical };
        lookup_binding(self, &link, &|_, target| !matches!(target, BindingTarget::CutOff))
            .unwrap_or(false)
    }

    /// Whether a public name leads to a declaration, modelled or opaque.
    pub(crate) fn declares_exported(
        &self,
        file: &Path,
        name: &str,
        chain: Option<&Chain<'_>>,
    ) -> bool {
        let link =
            Chain { file, name, arguments: &[], parent: chain, namespace: Namespace::Exported };
        lookup_binding(self, &link, &|_, target| !matches!(target, BindingTarget::CutOff))
            .unwrap_or(false)
    }

    /// Whether looking into `file` would exceed [`MAX_CHAIN_DEPTH`] hops or
    /// enter a dependency package beyond [`MAX_PACKAGE_DEPTH`] packages.
    fn too_deep(&self, file: &Path, chain: Option<&Chain<'_>>) -> bool {
        Chain::steps(chain).take(MAX_CHAIN_DEPTH).count() >= MAX_CHAIN_DEPTH
            || self
                .dependency_root(file)
                .is_some_and(|package| one_package_too_many(self, package, chain))
    }

    /// The `<cache>/<algorithm>/<hex>` directory `file` lies in, if any.
    fn dependency_root<'f>(&self, file: &'f Path) -> Option<&'f Path> {
        let cache = self.cache_dir.as_deref()?;
        let foreign = !self.canonical_types_dir.as_deref().is_some_and(|own| file.starts_with(own));
        foreign.then(|| file.ancestors().find(|dir| is_package_dir(dir, cache))).flatten()
    }

    /// Every file that was read, sorted.
    pub(crate) fn read_files(&self) -> Vec<PathBuf> {
        self.modules.keys().cloned().collect()
    }

    /// The paths that were looked for in vain, whose appearing may change the
    /// types.
    pub(crate) fn absent_files(&self) -> impl Iterator<Item = &PathBuf> {
        let preferred = self
            .entry_fallbacks
            .iter()
            .filter(|(_, file)| self.modules.contains_key(*file))
            .map(|(preferred, _)| preferred);
        self.modules.values().flat_map(DeclarationFile::absent).chain(preferred)
    }
}

/// Query identifying a declaration target in [`ArenaDeclarations`].
#[derive(Clone, Copy)]
pub(crate) struct TargetQuery<'a, 'n> {
    pub(crate) file: &'a Path,
    pub(crate) name: &'n str,
    pub(crate) namespace: Namespace,
}

impl<'a> ArenaDeclarations<'a> {
    pub(crate) fn declarations(&self) -> &'a Declarations {
        self.declarations
    }

    pub(crate) fn path_key(&self, path: &Path) -> Option<&'a Path> {
        self.modules.get_key_value(path).map(|(key, _)| key)
    }

    pub(crate) fn class_type_scope(
        &self,
        file: &'a Path,
        class: &str,
    ) -> Option<(&'a Path, &'a [TSTypeParameter<'a>], &'a str)> {
        let link = Chain {
            file,
            name: class,
            arguments: &[],
            parent: None,
            namespace: Namespace::Lexical,
        };
        let resolved_file = lookup_binding(self.declarations, &link, &opaque_path)?;
        let (key_path, module) = self.modules.get_key_value(&resolved_file?)?;
        let params = module.class_params.get(class).copied()?;
        Some((key_path, params, module.source))
    }

    pub(crate) fn resolve_type_target(
        &self,
        query: TargetQuery<'a, '_>,
        packages: &[&'a Path],
    ) -> Option<ArenaTarget<'a>> {
        let link = ArenaChain {
            file: query.file,
            name: query.name,
            namespace: query.namespace,
            parent: None,
        };
        resolve_arena_type(ResolveCtx { arena: self, extra: packages, depth: 0 }, &link)
    }

    pub(crate) fn resolve_value_target(
        &self,
        query: TargetQuery<'a, '_>,
        packages: &[&'a Path],
    ) -> Option<ArenaTarget<'a>> {
        let link = ArenaChain {
            file: query.file,
            name: query.name,
            namespace: query.namespace,
            parent: None,
        };
        resolve_arena_value(ResolveCtx { arena: self, extra: packages, depth: 0 }, &link)
    }

    pub(crate) fn resolve_declared_target(
        &self,
        name: &str,
        namespace: Namespace,
        packages: &[&'a Path],
    ) -> Option<ArenaTarget<'a>> {
        let is_value = matches!(namespace, Namespace::ValueLexical | Namespace::ValueExported);
        let file = find_single_owner(self.declarations, name, is_value)?;
        let query = TargetQuery { file: self.path_key(file)?, name, namespace };
        resolve_target_by_ns(self, query, packages)
    }
}

fn resolve_target_by_ns<'a>(
    arena: &ArenaDeclarations<'a>,
    query: TargetQuery<'a, '_>,
    packages: &[&'a Path],
) -> Option<ArenaTarget<'a>> {
    if matches!(query.namespace, Namespace::ValueLexical | Namespace::ValueExported) {
        arena.resolve_value_target(query, packages)
    } else {
        arena.resolve_type_target(query, packages)
    }
}

fn find_single_owner<'d>(
    declarations: &'d Declarations,
    name: &str,
    is_value: bool,
) -> Option<&'d Path> {
    let mut owners = declarations
        .modules
        .iter()
        .filter(|(file, module)| {
            declarations.dependency_root(file).is_none() && owns_binding(module, name, is_value)
        })
        .map(|(file, _)| file.as_path());
    let first = owners.next()?;
    owners.next().is_none().then_some(first)
}

fn opaque_path(resolved_file: Option<&Path>, target: BindingTarget) -> Option<PathBuf> {
    resolved_file.filter(|_| matches!(target, BindingTarget::Opaque)).map(Path::to_path_buf)
}

fn package_over_limit(package: &Path, packages: &[&Path]) -> bool {
    let distinct: BTreeSet<&Path> = packages.iter().copied().collect();
    !distinct.contains(package) && distinct.len() >= MAX_PACKAGE_DEPTH
}

fn one_package_too_many(
    declarations: &Declarations,
    package: &Path,
    chain: Option<&Chain<'_>>,
) -> bool {
    let packages: BTreeSet<&Path> =
        Chain::steps(chain).filter_map(|step| declarations.dependency_root(step.file)).collect();
    !packages.contains(package) && packages.len() >= MAX_PACKAGE_DEPTH
}

fn chain_dependency_packages<'a>(
    declarations: &'a Declarations,
    chain: Option<&ArenaChain<'_>>,
    file: &'a Path,
) -> Vec<&'a Path> {
    let set: BTreeSet<&'a Path> = ArenaChain::steps(chain)
        .filter_map(|step| declarations.modules.get_key_value(step.file).map(|(p, _)| p.as_path()))
        .chain(std::iter::once(file))
        .filter_map(|path| declarations.dependency_root(path))
        .collect();
    set.into_iter().collect()
}

#[derive(Clone, Copy)]
struct ResolveCtx<'r, 'a> {
    arena: &'r ArenaDeclarations<'a>,
    extra: &'r [&'a Path],
    depth: usize,
}

impl ResolveCtx<'_, '_> {
    const fn deeper(self) -> Self {
        Self { depth: self.depth + 1, ..self }
    }
}

fn arena_too_deep(ctx: ResolveCtx<'_, '_>, link: &ArenaChain<'_>) -> bool {
    if ctx.depth >= MAX_CHAIN_DEPTH {
        return true;
    }
    let Some(package) = ctx.arena.declarations.dependency_root(link.file) else {
        return false;
    };
    let packages: BTreeSet<&Path> = ArenaChain::steps(link.parent)
        .filter_map(|step| ctx.arena.declarations.dependency_root(step.file))
        .chain(ctx.extra.iter().copied())
        .collect();
    !packages.contains(package) && packages.len() >= MAX_PACKAGE_DEPTH
}

fn resolve_arena_type<'a>(
    ctx: ResolveCtx<'_, 'a>,
    link: &ArenaChain<'_>,
) -> Option<ArenaTarget<'a>> {
    if arena_too_deep(ctx, link)
        || ArenaChain::contains(link.parent, link.file, link.name, link.namespace)
    {
        return Some(ArenaTarget::Cutoff);
    }
    let (file, module) = ctx.arena.modules.get_key_value(link.file)?;
    let map = match link.namespace {
        Namespace::Lexical => &module.types,
        Namespace::Exported => &module.exports,
        Namespace::ValueLexical | Namespace::ValueExported => return None,
    };
    if let Some(def) = map.get(link.name) {
        return follow_arena_type_def(ctx, file, def, link);
    }
    resolve_arena_type_fallback(ctx, file, module, link)
}

fn resolve_arena_type_fallback<'a>(
    ctx: ResolveCtx<'_, 'a>,
    file: &'a Path,
    module: &ArenaModule<'a>,
    link: &ArenaChain<'_>,
) -> Option<ArenaTarget<'a>> {
    match link.namespace {
        Namespace::Exported
            if module.types.contains_key(link.name) || module.declared.contains(link.name) =>
        {
            let next = ArenaChain {
                file,
                name: link.name,
                namespace: Namespace::Lexical,
                parent: Some(link),
            };
            resolve_arena_type(ctx.deeper(), &next)
        }
        Namespace::Lexical if module.declared.contains(link.name) => Some(ArenaTarget::Opaque),
        Namespace::Lexical if link.parent.is_none() => {
            let next = ArenaChain {
                file,
                name: link.name,
                namespace: Namespace::Exported,
                parent: Some(link),
            };
            resolve_arena_type(ctx.deeper(), &next)
        }
        Namespace::Exported
        | Namespace::Lexical
        | Namespace::ValueLexical
        | Namespace::ValueExported => follow_arena_stars(ctx, file, module, link),
    }
}

fn follow_arena_type_def<'a>(
    ctx: ResolveCtx<'_, 'a>,
    file: &'a Path,
    def: &ArenaTypeDef<'a>,
    link: &ArenaChain<'_>,
) -> Option<ArenaTarget<'a>> {
    let resolved_name = ctx
        .arena
        .modules
        .get(file)
        .and_then(|m| m.types.get_key_value(link.name).map(|(k, _)| *k))
        .unwrap_or("");
    match def {
        ArenaTypeDef::Alias { params, body } => Some(ArenaTarget::Alias {
            file,
            resolved_name,
            params,
            body,
            source: ctx.arena.modules.get(file)?.source,
            packages: chain_dependency_packages(ctx.arena.declarations, Some(link), file),
        }),
        ArenaTypeDef::Interface { params, extends, members } => Some(ArenaTarget::Interface {
            file,
            resolved_name,
            params,
            extends,
            members,
            source: ctx.arena.modules.get(file)?.source,
            packages: chain_dependency_packages(ctx.arena.declarations, Some(link), file),
        }),
        ArenaTypeDef::Enum(members) => {
            Some(ArenaTarget::Enum { resolved_name, members: members.clone() })
        }
        ArenaTypeDef::Import { from: Some(from), name } => {
            let target_file = ctx.arena.declarations.resolve_import(file, from)?;
            let next = ArenaChain {
                file: target_file,
                name,
                namespace: exported_for(link.namespace),
                parent: Some(link),
            };
            resolve_arena_type(ctx.deeper(), &next)
        }
        ArenaTypeDef::Import { from: None, name } => {
            let next = ArenaChain {
                file,
                name,
                namespace: lexical_for(link.namespace),
                parent: Some(link),
            };
            resolve_arena_type(ctx.deeper(), &next)
        }
    }
}

fn resolve_arena_value<'a>(
    ctx: ResolveCtx<'_, 'a>,
    link: &ArenaChain<'_>,
) -> Option<ArenaTarget<'a>> {
    if arena_too_deep(ctx, link)
        || ArenaChain::contains(link.parent, link.file, link.name, link.namespace)
    {
        return Some(ArenaTarget::Cutoff);
    }
    let (file, module) = ctx.arena.modules.get_key_value(link.file)?;
    if link.namespace == Namespace::ValueExported {
        return resolve_arena_value_exported(ctx, file, module, link);
    }
    if let Some(def) = module.values.get(link.name) {
        return follow_arena_value_def(ctx, file, def, link);
    }
    match module.types.get(link.name) {
        Some(def @ (ArenaTypeDef::Import { .. } | ArenaTypeDef::Enum(_))) => {
            follow_arena_type_for_value(ctx, file, def, link)
        }
        _ if link.parent.is_none() => {
            let next = ArenaChain {
                file,
                name: link.name,
                namespace: Namespace::ValueExported,
                parent: Some(link),
            };
            resolve_arena_value(ctx.deeper(), &next)
        }
        _ => follow_arena_stars(ctx, file, module, link),
    }
}

fn resolve_arena_value_exported<'a>(
    ctx: ResolveCtx<'_, 'a>,
    file: &'a Path,
    module: &ArenaModule<'a>,
    link: &ArenaChain<'_>,
) -> Option<ArenaTarget<'a>> {
    if let Some(def) = module.exports.get(link.name) {
        return follow_arena_type_for_value(ctx, file, def, link);
    }
    if module.values.contains_key(link.name)
        || matches!(
            module.types.get(link.name),
            Some(ArenaTypeDef::Import { .. } | ArenaTypeDef::Enum(_))
        )
    {
        let next = ArenaChain {
            file,
            name: link.name,
            namespace: Namespace::ValueLexical,
            parent: Some(link),
        };
        return resolve_arena_value(ctx.deeper(), &next);
    }
    follow_arena_stars(ctx, file, module, link)
}

fn follow_arena_value_def<'a>(
    ctx: ResolveCtx<'_, 'a>,
    file: &'a Path,
    def: &ArenaValueDef<'a>,
    link: &ArenaChain<'_>,
) -> Option<ArenaTarget<'a>> {
    let module = ctx.arena.modules.get(file)?;
    match def {
        ArenaValueDef::Type(body) => Some(ArenaTarget::ValueType {
            file,
            body,
            source: module.source,
            packages: chain_dependency_packages(ctx.arena.declarations, Some(link), file),
        }),
        ArenaValueDef::Expr(expr) => Some(ArenaTarget::ValueExpr {
            file,
            expr,
            source: module.source,
            packages: chain_dependency_packages(ctx.arena.declarations, Some(link), file),
        }),
        ArenaValueDef::Enum(members) => Some(ArenaTarget::Enum {
            resolved_name: module.values.get_key_value(link.name).map(|(k, _)| *k).unwrap_or(""),
            members: members.clone(),
        }),
    }
}

fn follow_arena_type_for_value<'a>(
    ctx: ResolveCtx<'_, 'a>,
    file: &'a Path,
    def: &ArenaTypeDef<'a>,
    link: &ArenaChain<'_>,
) -> Option<ArenaTarget<'a>> {
    match def {
        ArenaTypeDef::Enum(members) => Some(ArenaTarget::Enum {
            resolved_name: enum_value_name(ctx.arena, file, link)?,
            members: members.clone(),
        }),
        ArenaTypeDef::Import { from: Some(from), name } => {
            let target_file = ctx.arena.declarations.resolve_import(file, from)?;
            let next = ArenaChain {
                file: target_file,
                name,
                namespace: Namespace::ValueExported,
                parent: Some(link),
            };
            resolve_arena_value(ctx.deeper(), &next)
        }
        ArenaTypeDef::Import { from: None, name } => {
            let next =
                ArenaChain { file, name, namespace: Namespace::ValueLexical, parent: Some(link) };
            resolve_arena_value(ctx.deeper(), &next)
        }
        ArenaTypeDef::Alias { .. } | ArenaTypeDef::Interface { .. } => None,
    }
}

fn enum_value_name<'a>(
    arena: &ArenaDeclarations<'a>,
    file: &'a Path,
    link: &ArenaChain<'_>,
) -> Option<&'a str> {
    if link.namespace == Namespace::ValueExported {
        return Some("");
    }
    Some(arena.modules.get(file)?.types.get_key_value(link.name).map(|(k, _)| *k).unwrap_or(""))
}

fn follow_arena_stars<'a>(
    ctx: ResolveCtx<'_, 'a>,
    file: &'a Path,
    module: &ArenaModule<'a>,
    link: &ArenaChain<'_>,
) -> Option<ArenaTarget<'a>> {
    let ns = exported_for(link.namespace);
    module
        .stars
        .iter()
        .filter_map(|from| ctx.arena.declarations.resolve_import(file, from))
        .find_map(|target| {
            let next =
                ArenaChain { file: target, name: link.name, namespace: ns, parent: Some(link) };
            resolve_star_next(ctx.deeper(), &next)
        })
}

fn resolve_star_next<'a>(
    ctx: ResolveCtx<'_, 'a>,
    next: &ArenaChain<'_>,
) -> Option<ArenaTarget<'a>> {
    if matches!(next.namespace, Namespace::ValueLexical | Namespace::ValueExported) {
        resolve_arena_value(ctx, next)
    } else {
        resolve_arena_type(ctx, next)
    }
}

fn owns_binding(module: &DeclarationFile, name: &str, is_value: bool) -> bool {
    if is_value {
        matches!(module.values.get(name), Some(BindingKind::Local { .. }))
            || matches!(module.names.get(name), Some(BindingKind::Local { is_enum: true }))
    } else {
        matches!(module.names.get(name), Some(BindingKind::Local { .. }))
    }
}

#[derive(Clone, Copy)]
enum BindingTarget {
    Modelled,
    Opaque,
    CutOff,
}

fn lookup_binding<'a, T>(
    declarations: &'a Declarations,
    link: &Chain<'_>,
    read: &impl Fn(Option<&'a Path>, BindingTarget) -> T,
) -> Option<T> {
    lookup_binding_inner(LookupEnv { declarations, read }, link)
}

struct LookupEnv<'a, 'f, F> {
    declarations: &'a Declarations,
    read: &'f F,
}

impl<F> Copy for LookupEnv<'_, '_, F> {}

impl<F> Clone for LookupEnv<'_, '_, F> {
    fn clone(&self) -> Self {
        *self
    }
}

fn lookup_binding_inner<'a, T, F: Fn(Option<&'a Path>, BindingTarget) -> T>(
    env: LookupEnv<'a, '_, F>,
    link: &Chain<'_>,
) -> Option<T> {
    if env.declarations.too_deep(link.file, link.parent)
        || Chain::contains(link.parent, (link.file, link.name, link.namespace), link.arguments)
    {
        return Some((env.read)(None, BindingTarget::CutOff));
    }
    let (file, module) = env.declarations.modules.get_key_value(link.file)?;
    let names = match link.namespace {
        Namespace::Lexical => &module.names,
        Namespace::Exported => &module.exports,
        Namespace::ValueLexical | Namespace::ValueExported => return None,
    };
    match names.get(link.name) {
        Some(BindingKind::Local { .. }) => Some((env.read)(Some(file), BindingTarget::Modelled)),
        Some(BindingKind::Import { from: Some(from), name }) => {
            let next = Chain {
                file: module.resolved.get(from)?,
                name,
                arguments: link.arguments,
                parent: Some(link),
                namespace: exported_for(link.namespace),
            };
            lookup_binding_inner(env, &next)
        }
        Some(BindingKind::Import { from: None, name }) => {
            let next = Chain {
                file,
                name,
                arguments: link.arguments,
                parent: Some(link),
                namespace: lexical_for(link.namespace),
            };
            lookup_binding_inner(env, &next)
        }
        None => lookup_binding_fallback(env, file, module, link),
    }
}

fn lookup_binding_fallback<'a, T, F: Fn(Option<&'a Path>, BindingTarget) -> T>(
    env: LookupEnv<'a, '_, F>,
    file: &'a Path,
    module: &'a DeclarationFile,
    link: &Chain<'_>,
) -> Option<T> {
    if link.namespace == Namespace::Exported
        && (module.names.contains_key(link.name) || module.declared.contains(link.name))
    {
        let next = Chain {
            file,
            name: link.name,
            arguments: link.arguments,
            parent: Some(link),
            namespace: Namespace::Lexical,
        };
        return lookup_binding_inner(env, &next);
    }
    if link.namespace == Namespace::Lexical && module.declared.contains(link.name) {
        return Some((env.read)(Some(file), BindingTarget::Opaque));
    }
    if link.namespace == Namespace::Lexical && link.parent.is_none() {
        let next = Chain {
            file,
            name: link.name,
            arguments: link.arguments,
            parent: Some(link),
            namespace: Namespace::Exported,
        };
        return lookup_binding_inner(env, &next);
    }
    let ns = exported_for(link.namespace);
    module.stars.iter().filter_map(|from| module.resolved.get(from)).find_map(|target| {
        let next = Chain {
            file: target,
            name: link.name,
            arguments: link.arguments,
            parent: Some(link),
            namespace: ns,
        };
        lookup_binding_inner(env, &next)
    })
}

const fn exported_for(ns: Namespace) -> Namespace {
    match ns {
        Namespace::Lexical | Namespace::Exported => Namespace::Exported,
        Namespace::ValueLexical | Namespace::ValueExported => Namespace::ValueExported,
    }
}

const fn lexical_for(ns: Namespace) -> Namespace {
    match ns {
        Namespace::Lexical | Namespace::Exported => Namespace::Lexical,
        Namespace::ValueLexical | Namespace::ValueExported => Namespace::ValueLexical,
    }
}

/// Whether `dir` is a package directory of `cache`: `<algorithm>/<hex>` in it.
fn is_package_dir(dir: &Path, cache: &Path) -> bool {
    dir.parent().and_then(Path::parent) == Some(cache)
}

/// How many dependency packages one lookup chain may pass through, so a chain of re-exports ends.
const MAX_PACKAGE_DEPTH: usize = 8;

/// How many lookup hops one chain may follow, so deep intra-package re-export chains cannot overflow the stack.
const MAX_CHAIN_DEPTH: usize = 64;

/// How many distinct instantiations of the same `(file, name, namespace)` may nest before cutting off growth cycles.
const MAX_SELF_RECURSION: usize = 8;

/// Parse and index in the caller's arena before the loader drops its read buffer.
pub(crate) fn parse_in<'a>(
    allocator: &'a Allocator,
    source: &str,
    resolve: impl FnMut(&str) -> Resolution,
) -> (DeclarationFile, Option<ArenaModule<'a>>) {
    let Some(program) = parse_program(allocator, allocator.alloc_str(source)) else {
        return (DeclarationFile::default(), None);
    };
    let module = build_arena_module(program);
    let file = bindings(&module, program, resolve);
    (file, Some(module))
}

#[cfg(test)]
pub(crate) fn parse(source: &str, resolve: impl FnMut(&str) -> Resolution) -> DeclarationFile {
    let allocator = Allocator::default();
    let (file, module) = parse_in(&allocator, source, resolve);
    DeclarationFile { source: module.map(|_| source.to_owned()), ..file }
}

fn bindings<'a>(
    arena_mod: &ArenaModule<'a>,
    program: &'a Program<'a>,
    resolve: impl FnMut(&str) -> Resolution,
) -> DeclarationFile {
    let names: BTreeMap<String, BindingKind> =
        arena_mod.types.iter().map(|(k, v)| ((*k).to_owned(), type_def_kind(v))).collect();
    let values: BTreeMap<String, BindingKind> =
        arena_mod.values.iter().map(|(k, v)| ((*k).to_owned(), value_def_kind(v))).collect();
    let exports: BTreeMap<String, BindingKind> =
        arena_mod.exports.iter().map(|(k, v)| ((*k).to_owned(), type_def_kind(v))).collect();
    let stars: Vec<String> = arena_mod.stars.iter().map(|s| (*s).to_owned()).collect();
    let declared: BTreeSet<String> = arena_mod.declared.iter().map(|s| (*s).to_owned()).collect();
    let (resolved, missing, absent) = resolve_specifiers(arena_mod, program, resolve);
    DeclarationFile {
        #[cfg(test)]
        source: None,
        names,
        values,
        exports,
        declared,
        stars,
        resolved,
        missing,
        absent,
    }
}

fn type_def_kind(def: &ArenaTypeDef<'_>) -> BindingKind {
    match def {
        ArenaTypeDef::Alias { .. } | ArenaTypeDef::Interface { .. } => {
            BindingKind::Local { is_enum: false }
        }
        ArenaTypeDef::Enum(_) => BindingKind::Local { is_enum: true },
        ArenaTypeDef::Import { from, name } => {
            BindingKind::Import { from: from.map(str::to_owned), name: (*name).to_owned() }
        }
    }
}

fn value_def_kind(def: &ArenaValueDef<'_>) -> BindingKind {
    match def {
        ArenaValueDef::Type(_) | ArenaValueDef::Expr(_) => BindingKind::Local { is_enum: false },
        ArenaValueDef::Enum(_) => BindingKind::Local { is_enum: true },
    }
}

type ResolvedSpecifiers = (BTreeMap<String, PathBuf>, BTreeSet<UncachedPackage>, BTreeSet<PathBuf>);

struct ImportResolver<'a, F> {
    resolve: F,
    resolutions: BTreeMap<&'a str, Resolution>,
}

impl<'a, F: FnMut(&str) -> Resolution> ImportResolver<'a, F> {
    fn resolve_once(&mut self, specifier: &'a str) {
        self.resolutions.entry(specifier).or_insert_with(|| (self.resolve)(specifier));
    }
}

impl<'a, F: FnMut(&str) -> Resolution> Visit<'a> for ImportResolver<'a, F> {
    fn visit_ts_import_type(&mut self, it: &TSImportType<'a>) {
        self.resolve_once(it.source.value.as_str());
        walk::walk_ts_import_type(self, it);
    }
}

fn resolve_specifiers<'a>(
    module: &ArenaModule<'a>,
    program: &'a Program<'a>,
    resolve: impl FnMut(&str) -> Resolution,
) -> ResolvedSpecifiers {
    let mut imports = ImportResolver { resolve, resolutions: BTreeMap::new() };
    let bindings = module.types.values().chain(module.exports.values());
    let sources = bindings.filter_map(|binding| match binding {
        ArenaTypeDef::Import { from, .. } => *from,
        ArenaTypeDef::Alias { .. } | ArenaTypeDef::Interface { .. } | ArenaTypeDef::Enum(_) => None,
    });
    for specifier in sources.chain(module.stars.iter().copied()) {
        imports.resolve_once(specifier);
    }
    imports.visit_program(program);
    let absent = imports
        .resolutions
        .values()
        .filter_map(|res| match res {
            Resolution::NotCached(pkg) => pkg.dir.clone(),
            Resolution::Nowhere(wanted) => wanted.clone(),
            Resolution::Found(_) => None,
        })
        .collect();
    let missing = imports
        .resolutions
        .values()
        .filter_map(|res| match res {
            Resolution::NotCached(pkg) => Some(pkg.clone()),
            Resolution::Found(_) | Resolution::Nowhere(_) => None,
        })
        .collect();
    let resolved = imports
        .resolutions
        .into_iter()
        .filter_map(|(spec, res)| match res {
            Resolution::Found(target) => Some((spec.to_owned(), target)),
            Resolution::NotCached(_) | Resolution::Nowhere(_) => None,
        })
        .collect();
    (resolved, missing, absent)
}

fn parse_program<'a>(allocator: &'a Allocator, source: &'a str) -> Option<&'a Program<'a>> {
    let ret = Parser::new(allocator, source, SourceType::d_ts()).parse();
    if ret.fatal_error {
        return None;
    }
    Some(allocator.alloc(ret.program))
}

// Unlike import edges, bindings belong only to the outer module, not nested scopes.
fn build_arena_module<'a>(program: &'a Program<'a>) -> ArenaModule<'a> {
    let statements = program.body.iter().map(module_statement);
    let types: BTreeMap<_, _> = statements.clone().flat_map(type_bindings).collect();
    let enums = types.iter().filter_map(|(&name, def)| match def {
        ArenaTypeDef::Enum(members) => Some((name, ArenaValueDef::Enum(members.clone()))),
        ArenaTypeDef::Alias { .. }
        | ArenaTypeDef::Interface { .. }
        | ArenaTypeDef::Import { .. } => None,
    });
    let values =
        statements.clone().flat_map(variables).filter_map(value_binding).chain(enums).collect();
    let classes = statements.clone().filter_map(class_declaration);
    let class_params = classes
        .clone()
        .filter_map(|(name, class)| {
            let params = class.type_parameters.as_deref()?.params.as_slice();
            (!params.is_empty()).then_some((name, params))
        })
        .collect();
    let globals = statements
        .clone()
        .flat_map(global_statements)
        .filter_map(interface_declaration)
        .map(|iface| iface.id.name.as_str());
    let declared = statements
        .clone()
        .filter_map(declared_type_name)
        .chain(classes.map(|(name, _)| name))
        .chain(globals)
        .collect();
    let exports = statements.clone().flat_map(export_bindings).collect();
    let stars = statements.filter_map(star_export).collect();
    ArenaModule {
        source: program.source_text,
        types,
        values,
        exports,
        class_params,
        declared,
        stars,
    }
}

fn module_statement<'a>(stmt: &'a Statement<'a>) -> &'a Statement<'a> {
    if let Statement::ExportDeclaration(export) = stmt {
        export.declaration.as_statement()
    } else {
        stmt
    }
}

fn variables<'a>(stmt: &'a Statement<'a>) -> &'a [VariableDeclarator<'a>] {
    let Statement::VariableDeclaration(var) = stmt else { return &[] };
    &var.declarations
}

fn global_statements<'a>(stmt: &'a Statement<'a>) -> &'a [Statement<'a>] {
    let Statement::TSGlobalDeclaration(global) = stmt else { return &[] };
    &global.body.body
}

fn declared_type_name<'a>(stmt: &'a Statement<'a>) -> Option<&'a str> {
    if let Statement::TSTypeAliasDeclaration(alias) = stmt {
        return Some(alias.id.name.as_str());
    }
    if let Statement::TSEnumDeclaration(en) = stmt {
        return Some(en.id.name.as_str());
    }
    interface_declaration(stmt).map(|iface| iface.id.name.as_str())
}

fn star_export<'a>(stmt: &Statement<'a>) -> Option<&'a str> {
    let Statement::ExportAllDeclaration(export) = stmt else { return None };
    export.exported.is_none().then(|| export.source.value.as_str())
}

fn export_bindings<'a>(
    stmt: &'a Statement<'a>,
) -> impl Iterator<Item = (&'a str, ArenaTypeDef<'a>)> {
    let (from, specs): (_, &[oxc_ast::ast::ExportSpecifier<'_>]) =
        if let Statement::ExportNamedDeclaration(export) = stmt {
            (None, export.specifiers.as_slice())
        } else if let Statement::ExportFromDeclaration(export) = stmt {
            (Some(export.source.value.as_str()), export.specifiers.as_slice())
        } else {
            (None, &[])
        };
    specs.iter().filter_map(move |spec| {
        let name = spec.local.name().as_str();
        let exported = spec.exported.name().as_str();
        (from.is_some() || name != exported)
            .then_some((exported, ArenaTypeDef::Import { from, name }))
    })
}

fn class_declaration<'a>(stmt: &'a Statement<'a>) -> Option<(&'a str, &'a Class<'a>)> {
    if let Statement::ClassDeclaration(class) = stmt {
        return Some((class.id.as_ref()?.name.as_str(), class));
    }
    let Statement::ExportDefaultDeclaration(export) = stmt else { return None };
    let ExportDefaultDeclarationKind::ClassDeclaration(class) = &export.declaration else {
        return None;
    };
    Some((class.id.as_ref()?.name.as_str(), class))
}

fn interface_declaration<'a>(stmt: &'a Statement<'a>) -> Option<&'a TSInterfaceDeclaration<'a>> {
    if let Statement::TSInterfaceDeclaration(iface) = stmt {
        return Some(iface);
    }
    let Statement::ExportDefaultDeclaration(export) = stmt else { return None };
    let ExportDefaultDeclarationKind::TSInterfaceDeclaration(iface) = &export.declaration else {
        return None;
    };
    Some(iface)
}

fn type_bindings<'a>(stmt: &'a Statement<'a>) -> impl Iterator<Item = (&'a str, ArenaTypeDef<'a>)> {
    let (from, specs): (_, &[ImportDeclarationSpecifier<'_>]) =
        if let Statement::ImportDeclaration(import) = stmt {
            (
                Some(import.source.value.as_str()),
                import.specifiers.as_ref().map(|specs| specs.as_slice()).unwrap_or_default(),
            )
        } else {
            (None, &[])
        };
    specs
        .iter()
        .filter_map(import_names)
        .map(move |(local, name)| (local, ArenaTypeDef::Import { from, name }))
        .chain(local_type(stmt))
}

fn import_names<'a>(spec: &ImportDeclarationSpecifier<'a>) -> Option<(&'a str, &'a str)> {
    match spec {
        ImportDeclarationSpecifier::ImportSpecifier(named) => {
            Some((named.local.name.as_str(), named.imported.name().as_str()))
        }
        ImportDeclarationSpecifier::ImportDefaultSpecifier(def) => {
            Some((def.local.name.as_str(), "default"))
        }
        ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => None,
    }
}

fn local_type<'a>(stmt: &'a Statement<'a>) -> Option<(&'a str, ArenaTypeDef<'a>)> {
    if let Statement::TSTypeAliasDeclaration(alias) = stmt {
        return Some((alias.id.name.as_str(), alias_def(alias)));
    }
    if let Statement::TSEnumDeclaration(en) = stmt {
        return Some((en.id.name.as_str(), ArenaTypeDef::Enum(enum_members(en)?)));
    }
    let iface = interface_declaration(stmt)?;
    let params = iface.type_parameters.as_deref().map(|tp| tp.params.as_slice()).unwrap_or(&[]);
    Some((
        iface.id.name.as_str(),
        ArenaTypeDef::Interface {
            params,
            extends: iface.extends.as_slice(),
            members: iface.body.body.as_slice(),
        },
    ))
}

fn alias_def<'a>(alias: &'a TSTypeAliasDeclaration<'a>) -> ArenaTypeDef<'a> {
    let params = alias.type_parameters.as_deref().map(|tp| tp.params.as_slice()).unwrap_or(&[]);
    if let TSType::TSImportType(imp) = &alias.type_annotation
        && let Some(def) = import_alias_def(imp, params)
    {
        return def;
    }
    ArenaTypeDef::Alias { params, body: &alias.type_annotation }
}

fn import_alias_def<'a>(
    imp: &TSImportType<'a>,
    params: &[TSTypeParameter<'a>],
) -> Option<ArenaTypeDef<'a>> {
    let Some(TSImportTypeQualifier::Identifier(id)) = &imp.qualifier else {
        return None;
    };
    (imp.type_arguments.is_none() && params.is_empty()).then(|| ArenaTypeDef::Import {
        from: Some(imp.source.value.as_str()),
        name: id.name.as_str(),
    })
}

fn value_binding<'a>(decl: &'a VariableDeclarator<'a>) -> Option<(&'a str, ArenaValueDef<'a>)> {
    let BindingPattern::BindingIdentifier(id) = &decl.id else { return None };
    let value = if let Some(ann) = decl.type_annotation.as_deref() {
        ArenaValueDef::Type(&ann.type_annotation)
    } else {
        ArenaValueDef::Expr(decl.init.as_ref()?)
    };
    Some((id.name.as_str(), value))
}

fn enum_members(en: &TSEnumDeclaration<'_>) -> Option<Vec<UnionMember>> {
    let name = en.id.name.as_str();
    en.body
        .members
        .iter()
        .scan((Some(0.0), BTreeMap::new()), |(next, prior), member| {
            Some(enum_member(member, name, next, prior))
        })
        .collect()
}

fn enum_reference<'a>(expr: &Expression<'a>, name: &str) -> Option<&'a str> {
    if let Expression::Identifier(id) = expr {
        return Some(id.name.as_str());
    }
    let Expression::StaticMemberExpression(access) = expr else { return None };
    (!access.optional && access.object.is_specific_id(name)).then(|| access.property.name.as_str())
}

fn enum_member<'a>(
    member: &TSEnumMember<'a>,
    name: &str,
    next: &mut Option<f64>,
    prior: &mut BTreeMap<&'a str, f64>,
) -> Option<UnionMember> {
    if matches!(member.id, TSEnumMemberName::ComputedTemplateString(_)) {
        return None;
    }
    let label = member.id.static_name().as_str();
    let value = match member.initializer.as_ref().map(Expression::without_parentheses) {
        Some(Expression::StringLiteral(s)) => {
            *next = None;
            return Some(UnionMember::StringLiteral {
                value: s.value.as_str().to_owned(),
                label: Some(label.to_owned()),
            });
        }
        Some(expr) => crate::numbers::constant(expr, |reference| {
            prior.get(enum_reference(reference, name)?).copied()
        })?,
        None => (*next)?,
    };
    prior.entry(label).or_insert(value);
    *next = Some(value + 1.0);
    Some(UnionMember::NumberLiteral { text: value.to_js_string(), label: Some(label.to_owned()) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ValueKind;
    #[cfg(feature = "packages")]
    use crate::packages::{Cache, exports::DeclarationSources};
    #[cfg(feature = "packages")]
    use sofi_types::{
        package_name::PackageName,
        pin::{Pin, Pins},
    };

    #[rstest::rstest]
    #[case("dist/icon.d.ts")]
    #[case("dist/icon.d.mts")]
    #[case("dist/icon.d.cts")]
    fn declaration_entry_is_idempotent(#[case] module: &str) {
        assert_eq!(preferred_entry(Path::new("kit"), module), Path::new("kit").join(module));
    }

    #[cfg(feature = "packages")]
    fn load<'a>(allocator: &'a Allocator, root: &str, modules: &[&str]) -> LoadedDeclarations<'a> {
        let root = Path::new(root);
        let (pins, cache) = (lion_pins(), Cache::new("../../tests/fixtures/cache"));
        crate::packages::exports::declarations(
            allocator,
            crate::packages::exports::PackageRoots { types: root, manifest: root },
            modules.iter().map(|module| preferred_entry(root, module)),
            &fixture_scope(&pins, &cache),
        )
        .0
    }

    #[cfg(feature = "packages")]
    fn lion_pins() -> Pins {
        [
            ("awesome-phonenumber", "6.0.0", "sha512-AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="),
            ("cycle-a", "1.0.0", "sha512-AgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="),
            ("cycle-b", "1.0.0", "sha512-AwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="),
            ("deeper-package", "1.0.0", "sha512-BAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="),
        ]
        .into_iter()
        .map(|(name, version, integrity)| pin(name, version, integrity))
        .collect()
    }

    #[cfg(feature = "packages")]
    fn pin(name: &str, version: &str, integrity: &str) -> (PackageName, Pin) {
        let pin = Pin { version: version.parse().unwrap(), integrity: integrity.parse().unwrap() };
        (name.parse().unwrap(), pin)
    }

    #[cfg(feature = "packages")]
    fn fixture_scope<'a>(pins: &'a Pins, cache: &'a Cache) -> DeclarationSources<'a> {
        DeclarationSources { library: None, pins: Some(pins), cache: Some(cache) }
    }

    #[cfg(feature = "packages")]
    #[test]
    fn follows_dependency_packages_recursively() {
        let root = "../../tests/fixtures/lion/dist-types";
        let allocator = Allocator::default();
        let declarations = load(&allocator, root, &["components/input-tel/src/LionInputTel.js"]);
        let tel = preferred_entry(Path::new(root), "components/input-tel/src/LionInputTel.js");
        assert!(declarations.lookup(&tel, "RegionCode").is_some());
        assert!(reaches(
            &declarations,
            "npm/sha512/01000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000/index.d.ts"
        ));
    }

    #[cfg(feature = "packages")]
    fn reaches(declarations: &LoadedDeclarations<'_>, suffix: &str) -> bool {
        let files = declarations.graph.read_files();
        let file = files.iter().find(|file| file.ends_with(suffix));
        let resolves = |name| file.and_then(|file| declarations.lookup(file, name));
        resolves("Deeper").or_else(|| resolves("RegionCode")).is_some()
    }

    #[cfg(feature = "packages")]
    #[test]
    fn package_cycle_terminates() {
        let cycle = Path::new(
            "../../tests/fixtures/cache/npm/sha512/02000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000/index.d.ts",
        );
        let (pins, cache) = (lion_pins(), Cache::new("../../tests/fixtures/cache"));
        let allocator = Allocator::default();
        let root = Path::new("../../tests/fixtures/lion/dist-types");
        let declarations = crate::packages::exports::declarations(
            &allocator,
            crate::packages::exports::PackageRoots { types: root, manifest: root },
            [cycle.to_path_buf()],
            &fixture_scope(&pins, &cache),
        )
        .0;
        assert!(declarations.lookup(cycle, "Missing").is_none());
        assert!(declarations.lookup(cycle, "Found").is_some());
    }

    #[cfg(feature = "packages")]
    #[test]
    fn generic_defaults_fill_missing_arguments() {
        let allocator = Allocator::default();
        let declarations = load(&allocator, "../../tests/fixtures/named", &["components/a.js"]);
        let file = Path::new("../../tests/fixtures/named/components/a.d.ts");
        let found = declarations.lookup(file, "Defaulted");
        assert_eq!(
            found.map(|(name, ty)| (name, ty.kind)),
            Some(("Defaulted".to_owned(), union_of(&["on", "auto"])))
        );
        assert!(declarations.lookup(file, "Choice").is_none());
    }

    #[test]
    fn generic_arguments_keep_their_lexical_scope_across_imports() {
        use crate::model::{Field, JsonShape, Presence};
        let caller = parse(
            "import { Id, Forward, Pair, Labels, Boxed, Loop, OnlyDefault, Callbacks, Wrapped, MaybeMany } from './defs';
             type Local = number; type CallerOnly = boolean; type U = number; type Handler = (value: string) => void;",
            |_| Resolution::Found("defs".into()),
        );
        let defs = parse(
            "type Local = string;
             type Id<T> = T;
             type Forward<T> = Id<T>;
             type Pair<T, U = T[], V = Local> = [T, U, V];
             type Labels<T> = T | 'T';
             interface Boxed<T> { T: T }
             type Missing = boolean;
             type Callbacks<T> = { id: number; listener: T };
             type MaybeMany<T> = T | number[];
             type Wrapped<U> = Boxed<U[]>;
             type Loop<T> = Loop<T[]>;
             type OnlyDefault<T = Local> = T;",
            |_| Resolution::Nowhere(None),
        );
        let modules = [("caller".into(), caller), ("defs".into(), defs)].into_iter().collect();
        let declarations = Declarations::new(PathBuf::new(), modules, None, None);
        let scope = model::TypeLookup::new(&declarations, Path::new("caller"), &[]);
        let read = |text| model::parse_in(text, Some(&scope));
        assert_eq!(read("Id<Id<Local>>"), read("number"));
        assert_eq!(read("Forward<CallerOnly>"), read("boolean"));
        assert_eq!(read("OnlyDefault"), read("string"));
        assert_eq!(read("Pair<Local>"), read("[number, number[], string]"));
        assert_eq!(read("Pair<boolean, Local, CallerOnly>"), read("[boolean, number, boolean]"));
        let labels = read("Labels<'X'>");
        assert_eq!(
            labels.kind,
            ValueKind::Alias {
                name: "LabelsX".into(),
                members: vec![
                    UnionMember::StringLiteral { value: "X".into(), label: None },
                    UnionMember::StringLiteral { value: "T".into(), label: None },
                ],
            }
        );
        assert_eq!(
            read("Boxed<Local | undefined>").kind,
            ValueKind::Json(JsonShape::Object {
                name: Some("BoxedLocalUndefined".into()),
                fields: vec![Field {
                    name: "T".into(),
                    shape: JsonShape::Number,
                    presence: Presence::Optional,
                }],
                dropped: Vec::new(),
            })
        );
        assert_eq!(read("Pair<U, boolean>"), read("[number, boolean, string]"));
        assert_eq!(read("Wrapped<Local>"), read("Boxed<Local[]>"));
        assert_eq!(read("MaybeMany<number | undefined>"), read("number | undefined | number[]"));
        assert!(read("MaybeMany<number | undefined>[]").kind.is_unknown());
        assert_eq!(
            ["Callbacks<(value: string) => void>", "Callbacks<Handler>"]
                .map(|text| read(text).kind),
            ["CallbacksValueStringVoid", "CallbacksHandler"].map(|name| ValueKind::Json(
                JsonShape::Object {
                    name: Some(name.into()),
                    fields: vec![Field {
                        name: "id".into(),
                        shape: JsonShape::Number,
                        presence: Presence::Required
                    }],
                    dropped: vec!["listener".into()],
                }
            ))
        );
        assert!(read("Id<Missing>").kind.is_unknown());
        assert!(read("Loop<Local>").kind.is_unknown());
    }

    #[cfg(feature = "packages")]
    fn union_of(values: &[&str]) -> ValueKind {
        ValueKind::Union(
            values
                .iter()
                .map(|value| UnionMember::StringLiteral { value: (*value).to_owned(), label: None })
                .collect(),
        )
    }

    #[cfg(feature = "packages")]
    fn load_virtual<'a>(allocator: &'a Allocator, source: &str) -> LoadedDeclarations<'a> {
        use crate::packages::exports::{PackageRoots, VirtualPackageFs, declarations_with_fs};
        let pins = lion_pins();
        let cache = Cache::new("/cache");
        let package = cache.package(&pins.get("awesome-phonenumber").unwrap().integrity);
        let root = Path::new("/lib");
        let mut fs = VirtualPackageFs::new([
            ("/lib/index.d.ts", source),
            (
                "/lib/defs.d.ts",
                "export type Mode = 'remote'; export type Pair<T> = Mode | T; export declare const mode: Mode;",
            ),
            ("/lib/extra.d.ts", "export type Local = 'auto';"),
            ("/private.d.ts", "export type Secret = string;"),
            (package.path().join("package.json").to_str().unwrap(), r#"{"types":"index.d.ts"}"#),
            (
                package.path().join("index.d.ts").to_str().unwrap(),
                "export type RegionCode = 'DE' | 'FR';",
            ),
        ]);
        declarations_with_fs(
            allocator,
            PackageRoots { types: root, manifest: root },
            [root.join("index.d.ts")],
            (&fixture_scope(&pins, &cache), &mut fs),
        )
        .0
    }

    #[cfg(feature = "packages")]
    #[rstest::rstest]
    #[case::value_query("type Choice = typeof import('./defs.js').mode | 'auto';")]
    #[case::union("type Choice = import('./defs.js').Mode | 'auto';")]
    #[case::interface(
        "interface Options { mode: import('./defs.js').Mode } type Choice = Options['mode'] | 'auto';"
    )]
    #[case::generic_argument(
        "type Mode = 'auto'; declare namespace N { type Mode = 'inner' } type Choice = import('./defs.js').Pair<Mode>;"
    )]
    #[case::nested_import("type Choice = import('./defs.js').Pair<import('./extra.js').Local>;")]
    fn resolves_nested_imports(#[case] source: &str) {
        let allocator = Allocator::default();
        let declarations = load_virtual(&allocator, source);
        let file = Path::new("/lib/index.d.ts");
        assert_eq!(
            declarations.lookup(file, "Choice").map(|(_, ty)| ty.kind),
            Some(union_of(&["remote", "auto"]))
        );
    }

    #[cfg(feature = "packages")]
    #[test]
    fn class_imports_follow_pins_without_crossing_package_boundaries() {
        let allocator = Allocator::default();
        let declarations = load_virtual(
            &allocator,
            "declare class Widget<T = import('awesome-phonenumber').RegionCode> {
            constructor(value: import('../private.js').Secret);
        }",
        );
        let file = Path::new("/lib/index.d.ts");
        let pinned = declarations.graph.resolve_import(file, "awesome-phonenumber").unwrap();
        assert!(declarations.lookup(pinned, "RegionCode").is_some());
        assert!(declarations.graph.resolve_import(file, "../private.js").is_none());
    }

    #[cfg(feature = "packages")]
    #[test]
    fn nested_unions_flatten() {
        let allocator = Allocator::default();
        let declarations = load(&allocator, "../../tests/fixtures/named", &["components/a.js"]);
        let file = Path::new("../../tests/fixtures/named/components/a.d.ts");
        let kinds = ["Nested", "UnionDefault"]
            .map(|name| declarations.lookup(file, name).map(|(_, ty)| ty.kind));
        assert_eq!(
            kinds,
            [Some(union_of(&["a", "b", "auto"])), Some(union_of(&["a", "b", "auto"]))]
        );
    }

    #[cfg(feature = "packages")]
    #[test]
    fn unloaded_files_declare_nothing() {
        let allocator = Allocator::default();
        let declarations = load(&allocator, "../../tests/fixtures/named", &[]);
        let file = Path::new("../../tests/fixtures/named/components/a.d.ts");
        assert!(declarations.lookup(file, "Defaulted").is_none());
        assert!(!declarations.graph.declares(file, "Defaulted", None));
        assert_eq!(declarations.graph.read_files(), Vec::<PathBuf>::new());
    }

    #[test]
    fn dependency_root_is_the_algorithm_and_hex_directory() {
        let declarations =
            Declarations::new(PathBuf::new(), BTreeMap::new(), Some("/c/npm".into()), None);
        let root =
            |path: &str| declarations.dependency_root(Path::new(path)).map(Path::to_path_buf);
        assert_eq!(root("/c/npm/sha512/0a/c/d.d.ts"), Some("/c/npm/sha512/0a".into()));
        assert_eq!(root("/a/b.d.ts"), None);
    }

    fn chain_file(i: usize) -> (PathBuf, DeclarationFile) {
        let path = PathBuf::from(format!("f{i}.d.ts"));
        let target = PathBuf::from(format!("f{}.d.ts", i + 1));
        let src = match i {
            4999 => "export type Deep = 'ok';\nexport declare class OpaqueClass {}\n".to_owned(),
            n => format!("export {{ Deep, OpaqueClass }} from './f{}';\n", n + 1),
        };
        (path, parse(&src, |_| Resolution::Found(target.clone())))
    }

    #[test]
    fn deep_intra_package_chain_is_bounded_and_distinguishes_opaque_from_cutoff() {
        let modules: BTreeMap<PathBuf, DeclarationFile> = (0..5000)
            .map(chain_file)
            .chain(std::iter::once((
                PathBuf::from("local.d.ts"),
                parse("export declare class LocalOpaque {}\n", |_| Resolution::Nowhere(None)),
            )))
            .collect();
        let declarations = Declarations::new(PathBuf::new(), modules, None, None);
        let entry = Path::new("f0.d.ts");
        assert!(declarations.lookup(entry, "Deep").is_none());
        assert!(!declarations.declares(entry, "Deep", None));
        let local = Path::new("local.d.ts");
        assert!(declarations.lookup(local, "LocalOpaque").is_none());
        assert!(declarations.declares(local, "LocalOpaque", None));
        assert!(matches!(
            declarations.lookup_analysis(
                &Chain {
                    file: local,
                    name: "LocalOpaque",
                    arguments: &[],
                    parent: None,
                    namespace: Namespace::Lexical,
                },
                &model::TypeLookup::new(&declarations, local, &[]),
            ),
            LookupOutcome::OpaqueOrCutoff
        ));
    }
}
