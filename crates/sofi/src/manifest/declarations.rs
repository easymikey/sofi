//! Named types (`type X = …`, `enum X { … }`) from a package's `.d.ts` files,
//! parsed into an Oxc bump arena during import discovery with zero `unsafe` and zero string splicing.

pub(crate) mod synthesis;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    BindingPattern, Class, ExportDefaultDeclarationKind, Expression, ImportDeclarationSpecifier,
    Program, Statement, TSEnumDeclaration, TSEnumMember, TSEnumMemberName, TSImportType,
    TSImportTypeQualifier, TSInterfaceDeclaration, TSInterfaceHeritage, TSSignature, TSType,
    TSTypeAliasDeclaration, TSTypeParameter, TSTypeParameterDeclaration, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::SourceType;
use oxc_syntax::number::ToJsString as _;
use sofi_codegen::ir::UnionMember;
#[cfg(test)]
use sofi_codegen::ir::ValueType;

use crate::manifest::cem::{self, Manifest, Reference};
#[cfg(test)]
use crate::model::{
    eval::references,
    typescript::{TypeAnalysis, TypeLookup},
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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
    /// Type alias, interface, or constant declared in this file.
    Local,
    Enum,
    /// Classes, global interfaces and enums with unsupported initializers.
    Opaque,
    /// Imported or re-exported name; `from: None` means same-file alias export.
    Import {
        from: Option<String>,
        name: String,
    },
}

/// One lookup step shared by type, value and existence queries.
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

    fn key(&self) -> (&Path, &str, Namespace) {
        (self.file, self.name, self.namespace)
    }

    fn repeats(&self) -> bool {
        let same = Self::steps(self.parent).filter(|step| step.key() == self.key());
        same.enumerate()
            .any(|(depth, step)| depth >= MAX_SELF_RECURSION || step.arguments == self.arguments)
    }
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
    values: BTreeSet<String>,
    /// Public re-exports / renamed exports.
    exports: BTreeMap<String, BindingKind>,
    /// Specifiers of `export * from`.
    stars: Vec<String>,
    /// Where each specifier of `import`, `export from` and `export *` leads.
    imports: BTreeMap<String, Resolution>,
}

impl DeclarationFile {
    fn resolve(&self, specifier: &str) -> Option<&PathBuf> {
        self.imports.get(specifier)?.file()
    }

    fn absent(&self) -> impl Iterator<Item = &PathBuf> {
        self.imports.values().filter_map(|res| match res {
            Resolution::NotCached(pkg) => pkg.dir.as_ref(),
            Resolution::Nowhere(wanted) => wanted.as_ref(),
            Resolution::Found(_) => None,
        })
    }

    pub(crate) fn links(&self) -> impl Iterator<Item = &PathBuf> {
        self.imports.values().filter_map(Resolution::file)
    }

    pub(crate) fn missing(&self) -> impl Iterator<Item = &UncachedPackage> {
        self.imports.values().filter_map(|res| match res {
            Resolution::NotCached(pkg) => Some(pkg),
            Resolution::Found(_) | Resolution::Nowhere(_) => None,
        })
    }
}

impl Resolution {
    fn file(&self) -> Option<&PathBuf> {
        match self {
            Self::Found(path) => Some(path),
            Self::NotCached(_) | Self::Nowhere(_) => None,
        }
    }
}

/// Where a specifier leads.
#[derive(Debug)]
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
enum ArenaTypeDef<'a> {
    Alias(&'a TSTypeAliasDeclaration<'a>),
    Interface(&'a TSInterfaceDeclaration<'a>),
    Enum(Vec<UnionMember>),
    Import { from: &'a str, name: &'a str },
}

/// Arena-allocated value binding (`declare const`, `const = ... as const`).
enum ArenaValueDef<'a> {
    Type(&'a TSType<'a>),
    Expr(&'a Expression<'a>),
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
        references::lookup_resolved(
            &allocator,
            &arena,
            &Chain { file, name, arguments: &[], parent: None, namespace: Namespace::Lexical },
            &TypeLookup::new(arena.declarations(), file, &[]),
        )
    }
}

impl DeclarationSource for LoadedDeclarations<'_> {
    fn arena<'a>(&'a self, allocator: &'a Allocator) -> ArenaDeclarations<'a> {
        ArenaDeclarations {
            allocator,
            declarations: &self.graph,
            modules: ModuleIndex::Loaded(&self.modules),
        }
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
            .map(|(path, program)| (path, build_arena_module(allocator, program)))
            .collect();
        ArenaDeclarations { allocator, declarations: self, modules: ModuleIndex::Fixture(modules) }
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
    program: &'a Program<'a>,
    pub(crate) source: &'a str,
    types: BTreeMap<&'a str, ArenaTypeDef<'a>>,
    values: BTreeMap<&'a str, ArenaValueDef<'a>>,
    class_params: BTreeMap<&'a str, &'a [TSTypeParameter<'a>]>,
}

/// All `.d.ts` files of a [`Declarations`] parsed once into a single stack-scoped
/// [`oxc_allocator::Allocator`] with zero `unsafe`.
pub(crate) struct ArenaDeclarations<'a> {
    allocator: &'a Allocator,
    declarations: &'a Declarations,
    modules: ModuleIndex<'a>,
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
    let local = manifest.local_packages();
    manifest
        .modules
        .iter()
        .flat_map(|module| {
            let referenced = module
                .declarations
                .iter()
                .flat_map(type_references)
                .filter(|reference| local.is_local(reference))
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
    attributes.chain(members).chain(events).flatten().flat_map(|ty| {
        ty.references.iter().chain(ty.fallback.iter().flat_map(|fb| fb.references.iter()))
    })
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
        self.modules.get(file)?.resolve(specifier).map(PathBuf::as_path)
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
        self.dependency_root(file)
            .is_some_and(|package| package_over_limit(package, packages.iter().copied()))
    }

    /// The declaration file where `name` is declared when `file` imports or
    /// re-exports it from another module, or `None` when `name` is declared in
    /// `file` itself or not found.
    pub(crate) fn declaration_file(&self, file: &Path, name: &str) -> Option<PathBuf> {
        let found = opaque_path(self, file, name)?;
        (found != file).then(|| found.to_path_buf())
    }

    /// Looks the name of `link` up in its file, returning full analysis.
    #[cfg(test)]
    pub(crate) fn lookup_analysis(
        &self,
        link: &Chain<'_>,
        caller: &TypeLookup<'_>,
    ) -> LookupOutcome {
        let allocator = Allocator::default();
        let arena = self.arena(&allocator);
        references::lookup_analysis_in(&allocator, &arena, link, caller)
    }

    /// Whether `name` is declared in `file` or what it imports and re-exports.
    pub(crate) fn declares(&self, file: &Path, name: &str, chain: Option<&Chain<'_>>) -> bool {
        let link =
            Chain { file, name, arguments: &[], parent: chain, namespace: Namespace::Lexical };
        matches!(
            lookup_binding(self, &link, &[]),
            Some(BindingTarget::Local { .. } | BindingTarget::Opaque(..))
        )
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
        matches!(
            lookup_binding(self, &link, &[]),
            Some(BindingTarget::Local { .. } | BindingTarget::Opaque(..))
        )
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
    pub(crate) const fn allocator(&self) -> &'a Allocator {
        self.allocator
    }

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
        let path = opaque_path(self.declarations, file, class)?;
        let module = self.modules.get(path)?;
        Some((path, module.class_params.get(class)?, module.source))
    }

    pub(crate) fn resolve_declared_target(
        &self,
        name: &str,
        namespace: Namespace,
        packages: &[&'a Path],
    ) -> Option<ArenaTarget<'a>> {
        let file = single_owner(self.declarations, name, namespace)?;
        self.resolve_target(TargetQuery { file, name, namespace }, packages)
    }

    pub(crate) fn resolve_target(
        &self,
        query: TargetQuery<'a, '_>,
        packages: &[&'a Path],
    ) -> Option<ArenaTarget<'a>> {
        let link = Chain {
            file: query.file,
            name: query.name,
            namespace: query.namespace,
            parent: None,
            arguments: &[],
        };
        let binding = lookup_binding(self.declarations, &link, packages)?;
        arena_target(&self.modules, binding)
    }
}

fn single_owner<'a>(
    declarations: &'a Declarations,
    name: &str,
    namespace: Namespace,
) -> Option<&'a Path> {
    let mut owners = declarations.modules.iter().filter(|(file, module)| {
        declarations.is_package_own(file)
            && matches!(
                binding(module, name, lexical_for(namespace)),
                Some((_, BindingKind::Local | BindingKind::Enum))
            )
    });
    let (file, _) = owners.next()?;
    owners.next().is_none().then_some(file)
}

fn opaque_path<'a>(declarations: &'a Declarations, file: &Path, name: &str) -> Option<&'a Path> {
    let link = Chain { file, name, arguments: &[], parent: None, namespace: Namespace::Lexical };
    match lookup_binding(declarations, &link, &[])? {
        BindingTarget::Opaque(path, _) => Some(path),
        BindingTarget::Local { .. } | BindingTarget::CutOff => None,
    }
}

fn arena_target<'a>(
    modules: &ModuleIndex<'a>,
    binding: BindingTarget<'a>,
) -> Option<ArenaTarget<'a>> {
    let (query, packages) = match binding {
        BindingTarget::CutOff => return Some(ArenaTarget::Cutoff),
        BindingTarget::Opaque(..) => return Some(ArenaTarget::Opaque),
        BindingTarget::Local { target, visited } => (target, visited),
    };
    let TargetQuery { file, name: resolved_name, namespace } = query;
    let module = modules.get(file)?;
    let source = module.source;
    let def = module.types.get(resolved_name);
    if let Some(ArenaTypeDef::Enum(members)) = def {
        return Some(ArenaTarget::Enum { resolved_name, members: members.clone() });
    }
    if lexical_for(namespace) == Namespace::ValueLexical {
        return Some(value_target(module.values.get(resolved_name)?, file, source, packages));
    }
    match def? {
        ArenaTypeDef::Alias(alias) => Some(ArenaTarget::Alias {
            file,
            resolved_name,
            params: type_parameters(alias.type_parameters.as_deref()),
            body: &alias.type_annotation,
            source,
            packages,
        }),
        ArenaTypeDef::Interface(iface) => Some(ArenaTarget::Interface {
            file,
            resolved_name,
            params: type_parameters(iface.type_parameters.as_deref()),
            extends: &iface.extends,
            members: &iface.body.body,
            source,
            packages,
        }),
        ArenaTypeDef::Import { .. } | ArenaTypeDef::Enum(_) => None,
    }
}

fn value_target<'a>(
    def: &ArenaValueDef<'a>,
    file: &'a Path,
    source: &'a str,
    packages: Vec<&'a Path>,
) -> ArenaTarget<'a> {
    match def {
        ArenaValueDef::Type(body) => ArenaTarget::ValueType { file, body, source, packages },
        ArenaValueDef::Expr(expr) => ArenaTarget::ValueExpr { file, expr, source, packages },
    }
}

fn binding<'a>(
    module: &'a DeclarationFile,
    name: &str,
    namespace: Namespace,
) -> Option<(&'a str, &'a BindingKind)> {
    if namespace == Namespace::ValueLexical
        && let Some(key) = module.values.get(name)
    {
        return Some((key, &BindingKind::Local));
    }
    let (key, kind) = match namespace {
        Namespace::Exported | Namespace::ValueExported => module.exports.get_key_value(name)?,
        Namespace::Lexical => module.names.get_key_value(name)?,
        Namespace::ValueLexical => module
            .names
            .get_key_value(name)
            .filter(|(_, kind)| matches!(kind, BindingKind::Import { .. } | BindingKind::Enum))?,
    };
    Some((key, kind))
}

enum BindingTarget<'a> {
    Local { target: TargetQuery<'a, 'a>, visited: Vec<&'a Path> },
    Opaque(&'a Path, &'a str),
    CutOff,
}

fn package_over_limit<'a>(package: &Path, packages: impl IntoIterator<Item = &'a Path>) -> bool {
    let distinct: BTreeSet<_> = packages.into_iter().collect();
    !distinct.contains(package) && distinct.len() >= MAX_PACKAGE_DEPTH
}

// Existence checks and AST lookup must follow exactly the same edges and cutoffs.
fn lookup_binding<'a>(
    declarations: &'a Declarations,
    link: &Chain<'_>,
    extra: &[&Path],
) -> Option<BindingTarget<'a>> {
    search_binding(declarations, link, extra, &mut crate::Seen::default())
}

// A shorter path or a different package history can still reach a binding.
type StarVisits<'a> = crate::Seen<(&'a Path, String, Namespace, usize, BTreeSet<&'a Path>)>;

fn search_binding<'a>(
    declarations: &'a Declarations,
    link: &Chain<'_>,
    extra: &[&Path],
    visits: &mut StarVisits<'a>,
) -> Option<BindingTarget<'a>> {
    let depth = Chain::steps(link.parent).take(MAX_CHAIN_DEPTH).count();
    if depth >= MAX_CHAIN_DEPTH
        || link.repeats()
        || declarations.dependency_root(link.file).is_some_and(|package| {
            let visited = Chain::steps(link.parent)
                .filter_map(|step| declarations.dependency_root(step.file));
            package_over_limit(package, visited.chain(extra.iter().copied()))
        })
    {
        return Some(BindingTarget::CutOff);
    }
    let (file, module) = declarations.modules.get_key_value(link.file)?;
    let lexical = lexical_for(link.namespace);
    let exported = exported_for(link.namespace);
    let packages = || {
        Chain::steps(Some(link))
            .filter_map(|step| declarations.dependency_package(step.file))
            .collect::<BTreeSet<_>>()
    };
    if module.stars.len() > 1
        && !crate::record(visits, (file, link.name.to_owned(), link.namespace, depth, packages()))
    {
        return None;
    }
    let mut follow = |path, name, namespace| {
        let next =
            Chain { file: path, name, namespace, parent: Some(link), arguments: link.arguments };
        search_binding(declarations, &next, extra, visits)
    };
    let name = link.name;
    match binding(module, name, link.namespace) {
        Some((name, BindingKind::Local | BindingKind::Enum)) => {
            let target = TargetQuery { file, name, namespace: link.namespace };
            Some(BindingTarget::Local { target, visited: packages().into_iter().collect() })
        }
        Some((_, BindingKind::Import { from: Some(from), name })) => {
            follow(module.resolve(from)?, name, exported)
        }
        Some((_, BindingKind::Import { from: None, name })) => follow(file, name, lexical),
        Some((name, BindingKind::Opaque)) => Some(BindingTarget::Opaque(file, name)),
        None if link.namespace == exported && binding(module, name, lexical).is_some() => {
            follow(file, name, lexical)
        }
        None if link.namespace == lexical && link.parent.is_none() => follow(file, name, exported),
        None => {
            // A cycle in one branch must not hide a sibling's concrete export.
            let mut candidates = module
                .stars
                .iter()
                .filter_map(|from| follow(module.resolve(from)?, name, exported));
            match candidates.next()? {
                BindingTarget::CutOff => candidates
                    .find(|item| !matches!(item, BindingTarget::CutOff))
                    .or(Some(BindingTarget::CutOff)),
                found @ (BindingTarget::Local { .. } | BindingTarget::Opaque(..)) => Some(found),
            }
        }
    }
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
    let module = build_arena_module(allocator, program);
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
    let statements = program.body.iter().map(module_statement);
    let types = arena_mod.types.iter().map(|(&name, def)| (name.to_owned(), type_def_kind(def)));
    let values = arena_mod.values.keys().map(|name| (*name).to_owned()).collect();
    let exports: BTreeMap<_, _> = statements.clone().flat_map(export_bindings).collect();
    let stars: Vec<_> = statements.clone().filter_map(star_export).map(str::to_owned).collect();
    let globals = statements
        .clone()
        .flat_map(global_statements)
        .filter_map(interface_declaration)
        .map(|iface| iface.id.name.as_str());
    let names: BTreeMap<_, _> = statements
        .filter_map(opaque_name)
        .chain(globals)
        .filter(|name| !arena_mod.types.contains_key(name))
        .map(|name| (name.to_owned(), BindingKind::Opaque))
        .chain(types)
        .collect();
    let sources = names.values().chain(exports.values()).filter_map(|binding| match binding {
        BindingKind::Import { from, .. } => from.as_ref(),
        BindingKind::Local | BindingKind::Enum | BindingKind::Opaque => None,
    });
    let mut imports = ImportResolver { resolve, resolutions: BTreeMap::new() };
    sources.chain(&stars).for_each(|specifier| imports.resolve_once(specifier));
    imports.visit_program(program);
    DeclarationFile {
        #[cfg(test)]
        source: None,
        names,
        values,
        exports,
        stars,
        imports: imports.resolutions,
    }
}

fn type_def_kind(def: &ArenaTypeDef<'_>) -> BindingKind {
    match def {
        ArenaTypeDef::Alias(_) | ArenaTypeDef::Interface(_) => BindingKind::Local,
        ArenaTypeDef::Enum(_) => BindingKind::Enum,
        ArenaTypeDef::Import { from, name } => {
            BindingKind::Import { from: Some((*from).to_owned()), name: (*name).to_owned() }
        }
    }
}

struct ImportResolver<F> {
    resolve: F,
    resolutions: BTreeMap<String, Resolution>,
}

impl<F: FnMut(&str) -> Resolution> ImportResolver<F> {
    fn resolve_once(&mut self, specifier: &str) {
        self.resolutions.entry(specifier.to_owned()).or_insert_with(|| (self.resolve)(specifier));
    }
}

impl<'a, F: FnMut(&str) -> Resolution> Visit<'a> for ImportResolver<F> {
    fn visit_import_declaration(&mut self, it: &oxc_ast::ast::ImportDeclaration<'a>) {
        self.resolve_once(it.source.value.as_str());
    }

    fn visit_ts_import_type(&mut self, it: &TSImportType<'a>) {
        self.resolve_once(it.source.value.as_str());
        walk::walk_ts_import_type(self, it);
    }

    fn visit_import_expression(&mut self, it: &oxc_ast::ast::ImportExpression<'a>) {
        resolve_expression(self, it);
    }
}

fn resolve_expression<F: FnMut(&str) -> Resolution>(
    resolver: &mut ImportResolver<F>,
    import: &oxc_ast::ast::ImportExpression<'_>,
) {
    if let Some(source) = import_source(import) {
        resolver.resolve_once(source);
    }
}

fn import_source<'a>(import: &'a oxc_ast::ast::ImportExpression<'a>) -> Option<&'a str> {
    let Expression::StringLiteral(source) = &import.source else { return None };
    Some(source.value.as_str())
}

fn parse_program<'a>(allocator: &'a Allocator, source: &'a str) -> Option<&'a Program<'a>> {
    let ret = Parser::new(allocator, source, SourceType::d_ts()).parse();
    if ret.fatal_error {
        return None;
    }
    Some(allocator.alloc(ret.program))
}

// Unlike import edges, bindings belong only to the outer module, not nested scopes.
fn build_arena_module<'a>(allocator: &'a Allocator, program: &'a Program<'a>) -> ArenaModule<'a> {
    let statements = program.body.iter().map(module_statement);
    let types: BTreeMap<_, _> =
        statements.clone().flat_map(|stmt| type_bindings(allocator, stmt)).collect();
    let values = statements.clone().flat_map(variables).filter_map(value_binding).collect();
    let class_params = statements
        .filter_map(class_declaration)
        .filter_map(|(name, class)| {
            let params = class.type_parameters.as_deref()?.params.as_slice();
            (!params.is_empty()).then_some((name, params))
        })
        .collect();
    ArenaModule { program, source: program.source_text, types, values, class_params }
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

fn opaque_name<'a>(stmt: &'a Statement<'a>) -> Option<&'a str> {
    if let Statement::TSEnumDeclaration(en) = stmt {
        return Some(en.id.name.as_str());
    }
    class_declaration(stmt).map(|(name, _)| name)
}

fn star_export<'a>(stmt: &Statement<'a>) -> Option<&'a str> {
    let Statement::ExportAllDeclaration(export) = stmt else { return None };
    export.exported.is_none().then(|| export.source.value.as_str())
}

fn export_bindings(stmt: &Statement<'_>) -> impl Iterator<Item = (String, BindingKind)> {
    let (from, specs): (_, &[oxc_ast::ast::ExportSpecifier<'_>]) =
        if let Statement::ExportNamedDeclaration(export) = stmt {
            (None, export.specifiers.as_slice())
        } else if let Statement::ExportFromDeclaration(export) = stmt {
            (Some(export.source.value.as_str()), export.specifiers.as_slice())
        } else {
            (None, &[])
        };
    let default = default_export(stmt).map(|name| {
        ("default".to_owned(), BindingKind::Import { from: None, name: name.to_owned() })
    });
    specs
        .iter()
        .filter(move |spec| from.is_some() || spec.local.name() != spec.exported.name())
        .map(move |spec| {
            let name = spec.local.name().as_str().to_owned();
            let exported = spec.exported.name().as_str().to_owned();
            (exported, BindingKind::Import { from: from.map(str::to_owned), name })
        })
        .chain(default)
}

fn default_export<'a>(stmt: &'a Statement<'a>) -> Option<&'a str> {
    let Statement::ExportDefaultDeclaration(_) = stmt else { return None };
    class_declaration(stmt)
        .map(|(name, _)| name)
        .or_else(|| interface_declaration(stmt).map(|iface| iface.id.name.as_str()))
}

fn class_declaration<'a>(stmt: &'a Statement<'a>) -> Option<(&'a str, &'a Class<'a>)> {
    if let Statement::ClassDeclaration(class) = stmt {
        return Some((class.name()?.as_str(), class));
    }
    let Statement::ExportDefaultDeclaration(export) = stmt else { return None };
    let ExportDefaultDeclarationKind::ClassDeclaration(class) = &export.declaration else {
        return None;
    };
    Some((class.name()?.as_str(), class))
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

fn type_bindings<'a>(
    allocator: &'a Allocator,
    stmt: &'a Statement<'a>,
) -> impl Iterator<Item = (&'a str, ArenaTypeDef<'a>)> {
    let import = if let Statement::ImportDeclaration(import) = stmt { Some(import) } else { None };
    import
        .into_iter()
        .flat_map(|import| {
            let from = import.source.value.as_str();
            import
                .specifiers
                .iter()
                .flatten()
                .filter_map(import_names)
                .map(move |(local, name)| (local, ArenaTypeDef::Import { from, name }))
        })
        .chain(local_type(allocator, stmt))
}

fn import_names<'a>(spec: &ImportDeclarationSpecifier<'a>) -> Option<(&'a str, &'a str)> {
    let name = match spec {
        ImportDeclarationSpecifier::ImportSpecifier(named) => named.imported.name().as_str(),
        ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => "default",
        ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => return None,
    };
    Some((spec.name().as_str(), name))
}

fn local_type<'a>(
    allocator: &'a Allocator,
    stmt: &'a Statement<'a>,
) -> Option<(&'a str, ArenaTypeDef<'a>)> {
    if let Statement::TSTypeAliasDeclaration(alias) = stmt {
        return Some((alias.id.name.as_str(), alias_def(alias)));
    }
    if let Statement::TSEnumDeclaration(en) = stmt {
        return Some((en.id.name.as_str(), ArenaTypeDef::Enum(enum_members(allocator, en)?)));
    }
    let iface = interface_declaration(stmt)?;
    Some((iface.id.name.as_str(), ArenaTypeDef::Interface(iface)))
}

fn type_parameters<'a>(
    declaration: Option<&'a TSTypeParameterDeclaration<'a>>,
) -> &'a [TSTypeParameter<'a>] {
    declaration.map(|tp| tp.params.as_slice()).unwrap_or_default()
}

fn alias_def<'a>(alias: &'a TSTypeAliasDeclaration<'a>) -> ArenaTypeDef<'a> {
    if let TSType::TSImportType(imp) = &alias.type_annotation
        && let Some(TSImportTypeQualifier::Identifier(id)) = &imp.qualifier
        && imp.type_arguments.is_none()
        && type_parameters(alias.type_parameters.as_deref()).is_empty()
    {
        return ArenaTypeDef::Import { from: imp.source.value.as_str(), name: id.name.as_str() };
    }
    ArenaTypeDef::Alias(alias)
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

fn enum_members(allocator: &Allocator, en: &TSEnumDeclaration<'_>) -> Option<Vec<UnionMember>> {
    let name = en.id.name.as_str();
    en.body
        .members
        .iter()
        .scan((Some(0.0), BTreeMap::new()), |(next, prior), member| {
            Some(enum_member(allocator, member, name, (next, prior)))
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
    allocator: &Allocator,
    member: &TSEnumMember<'a>,
    name: &str,
    (next, prior): (&mut Option<f64>, &mut BTreeMap<&'a str, f64>),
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
        Some(expr) => crate::numbers::evaluate(allocator, expr, |reference| {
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
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
    };

    #[cfg(feature = "build")]
    use oxc_allocator::Allocator;
    use sofi_codegen::ir::{Field, JsonShape, Presence, UnionMember, ValueKind};
    #[cfg(feature = "build")]
    use sofi_types::{
        package_name::PackageName,
        pin::{Pin, Pins},
    };

    #[cfg(feature = "build")]
    use crate::manifest::declarations::LoadedDeclarations;
    #[cfg(feature = "build")]
    use crate::packages::exports::{PackageRoots, VirtualPackageFs, declarations_with_fs};
    #[cfg(feature = "build")]
    use crate::packages::{Cache, exports::DeclarationSources};
    use crate::{
        manifest::declarations::{
            Chain, DeclarationFile, DeclarationSource, Declarations, LookupOutcome, Namespace,
            Resolution, parse, preferred_entry,
        },
        model::typescript::{TypeLookup, parse_in},
    };

    #[rstest::rstest]
    #[case("dist/icon.d.ts")]
    #[case("dist/icon.d.mts")]
    #[case("dist/icon.d.cts")]
    fn declaration_entry_is_idempotent(#[case] module: &str) {
        assert_eq!(preferred_entry(Path::new("kit"), module), Path::new("kit").join(module));
    }

    #[cfg(feature = "build")]
    fn load<'a>(allocator: &'a Allocator, root: &str, modules: &[&str]) -> LoadedDeclarations<'a> {
        let root = Path::new(root);
        let (pins, cache) = (lion_pins(), Cache::new("../../tests/fixtures/cache"));
        crate::packages::exports::declarations(
            allocator,
            PackageRoots { types: root, manifest: root },
            modules.iter().map(|module| preferred_entry(root, module)),
            &fixture_scope(&pins, &cache),
        )
        .unwrap()
        .0
    }

    #[cfg(feature = "build")]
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

    #[cfg(feature = "build")]
    fn pin(name: &str, version: &str, integrity: &str) -> (PackageName, Pin) {
        let pin = Pin { version: version.parse().unwrap(), integrity: integrity.parse().unwrap() };
        (name.parse().unwrap(), pin)
    }

    #[cfg(feature = "build")]
    fn fixture_scope<'a>(pins: &'a Pins, cache: &'a Cache) -> DeclarationSources<'a> {
        DeclarationSources { pins: Some(pins), cache: Some(cache), ..DeclarationSources::default() }
    }

    #[cfg(feature = "build")]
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

    #[cfg(feature = "build")]
    fn reaches(declarations: &LoadedDeclarations<'_>, suffix: &str) -> bool {
        let files = declarations.graph.read_files();
        let file = files.iter().find(|file| file.ends_with(suffix));
        let resolves = |name| file.and_then(|file| declarations.lookup(file, name));
        resolves("Deeper").or_else(|| resolves("RegionCode")).is_some()
    }

    #[cfg(feature = "build")]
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
            PackageRoots { types: root, manifest: root },
            [cycle.to_path_buf()],
            &fixture_scope(&pins, &cache),
        )
        .unwrap()
        .0;
        assert!(declarations.lookup(cycle, "Missing").is_none());
        assert!(declarations.lookup(cycle, "Found").is_some());
    }

    #[cfg(feature = "build")]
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
        let scope = TypeLookup::new(&declarations, Path::new("caller"), &[]);
        let read = |text| parse_in(text, Some(&scope));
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
        assert!(read("MaybeMany<number | undefined>[]").kind.unmodelled().is_some());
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
        assert!(read("Id<Missing>").kind.unmodelled().is_some());
        assert!(read("Loop<Local>").kind.unmodelled().is_some());
    }

    #[cfg(feature = "build")]
    fn union_of(values: &[&str]) -> ValueKind {
        ValueKind::Union(
            values
                .iter()
                .map(|value| UnionMember::StringLiteral { value: (*value).to_owned(), label: None })
                .collect(),
        )
    }

    #[cfg(feature = "build")]
    fn load_virtual<'a>(allocator: &'a Allocator, source: &str) -> LoadedDeclarations<'a> {
        let pins = lion_pins();
        let cache = Cache::new("/cache");
        let package = cache.package(&pins.get("awesome-phonenumber").unwrap().integrity);
        let root = Path::new("/lib");
        let fs = VirtualPackageFs::from_files([
            ("/lib/index.d.ts", source),
            (
                "/lib/defs.d.ts",
                "export type Mode = 'remote'; export type Pair<T> = Mode | T; export declare const mode: Mode;",
            ),
            ("/lib/extra.d.ts", "export type Local = 'auto';"),
            ("/lib/cycle.d.ts", "export * from './index.js';"),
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
            (&fixture_scope(&pins, &cache), &fs),
        )
        .0
    }

    #[cfg(feature = "build")]
    #[rstest::rstest]
    #[case::cycle_first("export * from './cycle.js'; export * from './defs.js';")]
    #[case::cycle_last("export * from './defs.js'; export * from './cycle.js';")]
    fn star_export_skips_cycles(#[case] source: &str) {
        let allocator = Allocator::default();
        let declarations = load_virtual(&allocator, source);
        assert!(declarations.lookup(Path::new("/lib/index.d.ts"), "Mode").is_some());
    }

    #[cfg(feature = "build")]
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

    #[cfg(feature = "build")]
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

    #[cfg(feature = "build")]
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

    #[cfg(feature = "build")]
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

    fn star_cycle_file(i: usize) -> (PathBuf, DeclarationFile) {
        let next = PathBuf::from(format!("f{}.d.ts", (i + 1) % 32));
        let module =
            parse("export * from './a'; export * from './b';", |_| Resolution::Found(next.clone()));
        (PathBuf::from(format!("f{i}.d.ts")), module)
    }

    #[test]
    fn converging_star_exports_do_not_retrace_a_cycle_for_every_path() {
        let modules = (0..32).map(star_cycle_file).collect();
        let declarations = Declarations::new(PathBuf::new(), modules, None, None);
        assert!(!declarations.declares_exported(Path::new("f0.d.ts"), "Missing", None));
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
                &TypeLookup::new(&declarations, local, &[]),
            ),
            LookupOutcome::OpaqueOrCutoff
        ));
    }

    #[test]
    fn entries_discovers_modules_referenced_only_by_expanded_type_fallback() {
        let json = r#"{"modules": [{"path": "root.js", "declarations": [
            {"name": "El", "customElement": true, "tagName": "x-el", "attributes": [
                {"name": "kind", "type": {"text": "PrimaryOpaque"},
                 "expandedType": {"text": "FallbackAlias", "references": [{"name": "FallbackAlias", "module": "fallback.js"}]}}
            ]}
        ]}]}"#;
        let manifest: crate::manifest::cem::Manifest = serde_json::from_str(json).unwrap();
        let discovered = crate::manifest::declarations::entries(Path::new(""), &manifest);
        assert!(discovered.contains(Path::new("root.d.ts")));
        assert!(discovered.contains(Path::new("fallback.d.ts")));
    }
}
