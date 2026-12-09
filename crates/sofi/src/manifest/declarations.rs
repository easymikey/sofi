//! Named types (`type X = …`, `enum X { … }`) from a package's `.d.ts` files.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use swc_common::Spanned as _;
use swc_ecma_ast::{
    Decl, ExportSpecifier, Expr, Ident, ImportDecl, ImportSpecifier, Lit, MemberProp, ModuleDecl,
    ModuleItem, NamedExport, Number, Pat, Prop, PropName, PropOrSpread, Stmt, TsEntityName,
    TsEnumDecl, TsEnumMember, TsEnumMemberId, TsExprWithTypeArgs, TsImportType, TsInterfaceDecl,
    TsIntersectionType, TsKeywordType, TsKeywordTypeKind, TsLit, TsLitType, TsPropertySignature,
    TsQualifiedName, TsTupleElement, TsTupleType, TsType, TsTypeAliasDecl, TsTypeAnn,
    TsTypeElement, TsTypeLit, TsTypeParamDecl, TsTypeRef, TsUnionOrIntersectionType, UnaryOp,
};

use crate::{
    manifest::cem::{Declaration, Manifest, Reference},
    model::{
        self, JsonShape, Nullish, TypeAnalysis, TypeCertainty, UnionMember, ValueKind, ValueType,
    },
};

/// The `.d.ts` files of one package, parsed and linked; every lookup is a
/// pure function of this value. `packages::exports::declarations` reads them.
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

/// One step of a lookup chain: the `(file, name, namespace)` being resolved, the
/// type arguments it is instantiated with, and the pair that asked for it.
/// Seeing a key again stops alias cycles.
#[derive(Debug)]
pub(crate) struct Chain<'a> {
    pub(crate) file: &'a Path,
    pub(crate) name: &'a str,
    pub(crate) arguments: &'a [Argument],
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
        arguments: &[Argument],
    ) -> bool {
        chain_contains(chain, target, arguments)
    }
}

fn chain_contains(
    chain: Option<&Chain<'_>>,
    (file, name, namespace): (&Path, &str, Namespace),
    arguments: &[Argument],
) -> bool {
    let exact = Chain::steps(chain)
        .filter(|step| step.file == file && step.name == name && step.namespace == namespace)
        .any(|step| args_equal(step.arguments, arguments));
    let capped = Chain::steps(chain)
        .filter(|step| step.file == file && step.name == name && step.namespace == namespace)
        .nth(MAX_SELF_RECURSION)
        .is_some();
    exact || capped
}

/// The names one file declares or brings in.
#[derive(Debug, Default)]
pub(crate) struct DeclarationFile {
    /// Lexical type bindings, kept separate from exported spellings.
    names: BTreeMap<String, Definition>,
    /// Value bindings (`declare const X: ...`) used by `typeof X`.
    values: BTreeMap<String, Definition>,
    exports: BTreeMap<String, Definition>,
    /// Class generic type parameters keyed by class name.
    class_params: BTreeMap<String, Vec<Param>>,
    /// Shared file source for class parameter default evaluation.
    source: Option<Arc<str>>,
    /// Every type, interface, enum and class name the file declares, modelled
    /// or not.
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

#[derive(Debug)]
enum Definition {
    /// Alias or interface body: its type parameters, AST body, and shared file source.
    Alias {
        params: Vec<Param>,
        body: Arc<TsType>,
        source: Arc<str>,
    },
    Enum(Vec<UnionMember>),
    /// An imported or exported name; no `from` means the same file.
    Import {
        from: Option<String>,
        name: String,
    },
}

/// A type parameter and its default AST node, if any.
#[derive(Debug)]
pub(crate) struct Param {
    pub(crate) name: String,
    pub(crate) default: Option<Arc<TsType>>,
}

/// AST target reached after following imports and re-exports in [`Declarations`].
#[derive(Clone)]
pub(crate) enum ResolvedAstTarget<'a> {
    /// Alias, interface, or value type AST node in its declaring file.
    Alias {
        /// File declaring the alias or constant.
        file: &'a Path,
        /// Type parameters on the alias (empty for values).
        params: &'a [Param],
        /// Type AST body.
        body: &'a TsType,
        /// Source text that spans inside `body` index into.
        source: &'a str,
        /// Dependency package roots visited along the import chain to `file`.
        packages: Vec<&'a Path>,
    },
    /// Enum literal union.
    Enum(&'a [UnionMember]),
    /// Opaque class/declared binding (unknown shape, not a depth/cycle cutoff).
    Opaque,
    /// Chain cutoff from recursion or package-depth limits.
    Cutoff,
}

/// Precedence of a rendered type argument for minimal parenthesization during AST span substitution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TypePrecedence {
    Atomic,
    Union,
    Intersection,
    Low,
}

/// A type argument lowered where it was written with its canonical substituted text.
#[derive(Debug, Clone)]
pub(crate) struct Argument {
    pub(crate) text: String,
    pub(crate) ty: ValueType,
    pub(crate) lattice: TypeCertainty,
    pub(crate) is_fn_type: bool,
    pub(crate) is_never: bool,
    pub(crate) prec: TypePrecedence,
}

/// A named type found in the package: its declared name and lowered type.
pub(crate) type ResolvedType = (String, ValueType);

/// Single-pass lookup outcome carrying both optional lowered type and expansion lattice.
#[derive(Debug, Clone)]
pub(crate) enum LookupOutcome {
    Resolved { name: Option<String>, analysis: TypeAnalysis },
    OpaqueOrCutoff,
    Unresolved,
}

struct Alias<'a> {
    params: &'a [Param],
    body: &'a TsType,
    source: &'a str,
}

struct BindCtx<'a> {
    params: &'a [Param],
    arguments: &'a [Argument],
    source: &'a str,
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Opaque,
    CutOff,
    Alias { params: &'a [Param], body: &'a TsType, source: &'a str },
    Enum(&'a [UnionMember]),
}

/// The preferred declaration file for a manifest module path such as `a/b.js`.
fn preferred_entry(types_dir: &Path, module: &str) -> PathBuf {
    let path = types_dir.join(module.trim_start_matches("./"));
    let extension = match path.extension().and_then(|ext| ext.to_str()) {
        Some("mjs") => "d.mts",
        Some("cjs") => "d.cts",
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
fn type_references(declaration: &Declaration) -> impl Iterator<Item = &Reference> {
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
        declaration_file_of(self, file, name)
    }

    /// The class generic parameters declared on `class` reachable from `file`,
    /// returning `(declaring_file, params, declaring_source)`.
    pub(crate) fn class_type_scope<'a>(
        &'a self,
        file: &'a Path,
        class: &str,
    ) -> Option<(&'a Path, &'a [Param], &'a str)> {
        class_type_scope_of(self, file, class)
    }

    /// Follows imports/re-exports for `link` and returns the AST target without lowering.
    pub(crate) fn resolve_ast_with_packages<'a>(
        &'a self,
        link: &Chain<'_>,
        packages: &[&Path],
    ) -> Option<ResolvedAstTarget<'a>> {
        resolve_ast_of(self, link, packages)
    }

    /// Looks `name` up in the package's own files when the file that names it does
    /// not import it, returning its AST target without eagerly lowering.
    pub(crate) fn resolve_declared_ast_with_packages<'a>(
        &'a self,
        name: &str,
        context: (Namespace, Option<&Chain<'_>>),
        packages: &[&Path],
    ) -> Option<ResolvedAstTarget<'a>> {
        resolve_declared_ast_of(self, name, context, packages)
    }

    /// Looks the name of `link` instantiated with its arguments up in its file,
    /// returning both lowered value type and expansion lattice in a single pass.
    pub(crate) fn lookup_analysis(
        &self,
        link: &Chain<'_>,
        caller: &model::TypeLookup<'_>,
    ) -> LookupOutcome {
        lookup_with(self, link, &[], &|_, instance, at| read_target(instance, at, caller))
            .unwrap_or(LookupOutcome::Unresolved)
    }

    /// Looks up a public name before reading its underlying lexical binding, returning full analysis.
    pub(crate) fn lookup_exported_analysis(
        &self,
        link: &Chain<'_>,
        caller: &model::TypeLookup<'_>,
    ) -> LookupOutcome {
        self.lookup_analysis(&Chain { namespace: Namespace::Exported, ..*link }, caller)
    }

    /// Looks the name of `link` instantiated with its arguments up in its file,
    /// following imports and re-exports.
    #[cfg(test)]
    pub(crate) fn lookup(
        &self,
        link: &Chain<'_>,
        caller: &model::TypeLookup<'_>,
    ) -> Option<ResolvedType> {
        outcome_to_resolved(self.lookup_analysis(link, caller))
    }

    /// Looks `name` up in the package's own files when the file that names it
    /// does not import it (a `@fires` type is not in the `.d.ts`). A name
    /// two files declare is ambiguous and stays unresolved.
    pub(crate) fn lookup_declared_analysis(
        &self,
        link: &Chain<'_>,
        caller: &model::TypeLookup<'_>,
    ) -> LookupOutcome {
        let owners: Vec<_> = self
            .modules
            .iter()
            .filter(|(file, module)| self.owns_type_in(file, module, link.name))
            .take(2)
            .collect();
        match owners.as_slice() {
            [(file, _)] => self.lookup_analysis(&Chain { file, ..*link }, caller),
            _ => LookupOutcome::Unresolved,
        }
    }

    /// Whether `module`, read from `file`, is the package's own and declares
    /// the type `name`.
    fn owns_type_in(&self, file: &Path, module: &DeclarationFile, name: &str) -> bool {
        self.dependency_root(file).is_none() && owns_type(module, name)
    }

    /// Whether `name` is declared in `file` or what it imports and re-exports.
    pub(crate) fn declares(&self, file: &Path, name: &str, chain: Option<&Chain<'_>>) -> bool {
        let link =
            Chain { file, name, arguments: &[], parent: chain, namespace: Namespace::Lexical };
        declaration_exists(self, &link)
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
        declaration_exists(self, &link)
    }

    /// Whether looking into `file` would exceed [`MAX_CHAIN_DEPTH`] hops or
    /// enter a dependency package beyond [`MAX_PACKAGE_DEPTH`] packages.
    fn too_deep_with(&self, file: &Path, chain: Option<&Chain<'_>>, extra: &[&Path]) -> bool {
        Chain::steps(chain).take(MAX_CHAIN_DEPTH).count() >= MAX_CHAIN_DEPTH
            || self
                .dependency_root(file)
                .is_some_and(|package| self.one_package_too_many(package, chain, extra))
    }

    /// Whether entering `package` would make the packages on `chain` (plus `extra`) more
    /// than [`MAX_PACKAGE_DEPTH`].
    fn one_package_too_many(
        &self,
        package: &Path,
        chain: Option<&Chain<'_>>,
        extra: &[&Path],
    ) -> bool {
        let packages: BTreeSet<&Path> = Chain::steps(chain)
            .filter_map(|step| self.dependency_root(step.file))
            .chain(extra.iter().copied())
            .collect();
        !packages.contains(package) && packages.len() >= MAX_PACKAGE_DEPTH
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

fn package_over_limit(package: &Path, packages: &[&Path]) -> bool {
    let distinct: BTreeSet<&Path> = packages.iter().copied().collect();
    !distinct.contains(package) && distinct.len() >= MAX_PACKAGE_DEPTH
}

fn declaration_file_of(declarations: &Declarations, file: &Path, name: &str) -> Option<PathBuf> {
    let link = Chain { file, name, arguments: &[], parent: None, namespace: Namespace::Lexical };
    let found = lookup_with(declarations, &link, &[], &|resolved_file, target, _| {
        resolved_file.filter(|_| matches!(target, Target::Opaque)).map(Path::to_path_buf)
    })?;
    found.filter(|resolved| resolved != file)
}

fn class_type_scope_of<'a>(
    declarations: &'a Declarations,
    file: &'a Path,
    class: &str,
) -> Option<(&'a Path, &'a [Param], &'a str)> {
    let link =
        Chain { file, name: class, arguments: &[], parent: None, namespace: Namespace::Lexical };
    let found = lookup_with(declarations, &link, &[], &|resolved_file, target, at| {
        matches!(target, Target::Opaque)
            .then(|| class_params_in(declarations, resolved_file?, at.name))
    })?;
    found.flatten()
}

fn resolve_ast_of<'a>(
    declarations: &'a Declarations,
    link: &Chain<'_>,
    extra: &[&Path],
) -> Option<ResolvedAstTarget<'a>> {
    lookup_with(declarations, link, extra, &|resolved_file, target, at| {
        ast_target_from(declarations, resolved_file, target, at)
    })
}

fn ast_target_from<'a>(
    declarations: &'a Declarations,
    resolved_file: Option<&'a Path>,
    target: Target<'a>,
    at: &Chain<'_>,
) -> ResolvedAstTarget<'a> {
    match (resolved_file, target) {
        (Some(file), Target::Alias { params, body, source }) => ResolvedAstTarget::Alias {
            file,
            params,
            body,
            source,
            packages: chain_dependency_packages(declarations, Some(at)),
        },
        (_, Target::Alias { .. } | Target::CutOff) => ResolvedAstTarget::Cutoff,
        (_, Target::Enum(members)) => ResolvedAstTarget::Enum(members),
        (_, Target::Opaque) => ResolvedAstTarget::Opaque,
    }
}

fn chain_dependency_packages<'a>(
    declarations: &'a Declarations,
    chain: Option<&Chain<'_>>,
) -> Vec<&'a Path> {
    let set: BTreeSet<&'a Path> = Chain::steps(chain)
        .filter_map(|step| declarations.modules.get_key_value(step.file).map(|(p, _)| p.as_path()))
        .filter_map(|path| declarations.dependency_root(path))
        .collect();
    set.into_iter().collect()
}

fn resolve_declared_ast_of<'a>(
    declarations: &'a Declarations,
    name: &str,
    (namespace, chain): (Namespace, Option<&Chain<'_>>),
    extra: &[&Path],
) -> Option<ResolvedAstTarget<'a>> {
    let is_value = matches!(namespace, Namespace::ValueLexical | Namespace::ValueExported);
    let owns = |file: &PathBuf, module: &DeclarationFile| {
        declarations.dependency_root(file).is_none() && owns_binding(module, name, is_value)
    };
    let owners: Vec<_> =
        declarations.modules.iter().filter(|(file, module)| owns(file, module)).take(2).collect();
    match owners.as_slice() {
        [(file, _)] => declarations.resolve_ast_with_packages(
            &Chain { file, name, arguments: &[], parent: chain, namespace },
            extra,
        ),
        _ => None,
    }
}

fn owns_binding(module: &DeclarationFile, name: &str, is_value: bool) -> bool {
    if is_value { owns_value(module, name) } else { owns_type(module, name) }
}

fn class_params_in<'a>(
    declarations: &'a Declarations,
    file: &'a Path,
    name: &str,
) -> Option<(&'a Path, &'a [Param], &'a str)> {
    let module = declarations.modules.get(file)?;
    let params = module.class_params.get(name)?.as_slice();
    let source = module.source.as_deref()?;
    Some((file, params, source))
}

fn owns_type(module: &DeclarationFile, name: &str) -> bool {
    matches!(module.names.get(name), Some(Definition::Alias { .. } | Definition::Enum(_)))
}

fn owns_value(module: &DeclarationFile, name: &str) -> bool {
    matches!(module.values.get(name), Some(Definition::Alias { .. }))
        || matches!(module.names.get(name), Some(Definition::Enum(_)))
}

fn args_equal(left: &[Argument], right: &[Argument]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(a, b)| a.text == b.text && a.ty == b.ty)
}

fn lookup_with<'a, T>(
    declarations: &'a Declarations,
    link: &Chain<'_>,
    extra: &[&Path],
    read: &impl Fn(Option<&'a Path>, Target<'a>, &Chain<'_>) -> T,
) -> Option<T> {
    if declarations.too_deep_with(link.file, link.parent, extra)
        || Chain::contains(link.parent, (link.file, link.name, link.namespace), link.arguments)
    {
        return Some(read(None, Target::CutOff, link));
    }
    let (file, module) = declarations.modules.get_key_value(link.file)?;
    match link.namespace {
        Namespace::Lexical | Namespace::Exported => {
            lookup_type_entry(declarations, (file, module), (link, extra), read)
        }
        Namespace::ValueLexical | Namespace::ValueExported => {
            lookup_value_entry(declarations, (file, module), (link, extra), read)
        }
    }
}

fn follow_lookup<'a, T>(
    declarations: &'a Declarations,
    (target, name, namespace): (&Path, &str, Namespace),
    (parent, extra, read): (
        &Chain<'_>,
        &[&Path],
        &impl Fn(Option<&'a Path>, Target<'a>, &Chain<'_>) -> T,
    ),
) -> Option<T> {
    let next =
        Chain { file: target, name, arguments: parent.arguments, parent: Some(parent), namespace };
    lookup_with(declarations, &next, extra, read)
}

fn follow_definition<'a, T>(
    declarations: &'a Declarations,
    (file, module): (&'a Path, &'a DeclarationFile),
    def: &'a Definition,
    (link, extra, read): (
        &Chain<'_>,
        &[&Path],
        &impl Fn(Option<&'a Path>, Target<'a>, &Chain<'_>) -> T,
    ),
) -> Option<T> {
    match def {
        Definition::Alias { params, body, source } => {
            Some(read(Some(file), Target::Alias { params, body, source }, link))
        }
        Definition::Enum(members) => Some(read(Some(file), Target::Enum(members), link)),
        Definition::Import { from: Some(from), name } => {
            let ns = exported_for(link.namespace);
            follow_lookup(declarations, (module.resolved.get(from)?, name, ns), (link, extra, read))
        }
        Definition::Import { from: None, name } => {
            let ns = lexical_for(link.namespace);
            follow_lookup(declarations, (file, name, ns), (link, extra, read))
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

fn follow_stars<'a, T>(
    declarations: &'a Declarations,
    module: &'a DeclarationFile,
    (link, extra): (&Chain<'_>, &[&Path]),
    read: &impl Fn(Option<&'a Path>, Target<'a>, &Chain<'_>) -> T,
) -> Option<T> {
    let ns = exported_for(link.namespace);
    module.stars.iter().filter_map(|from| module.resolved.get(from)).find_map(|target| {
        follow_lookup(declarations, (target, link.name, ns), (link, extra, read))
    })
}

fn lookup_type_entry<'a, T>(
    declarations: &'a Declarations,
    (file, module): (&'a Path, &'a DeclarationFile),
    (link, extra): (&Chain<'_>, &[&Path]),
    read: &impl Fn(Option<&'a Path>, Target<'a>, &Chain<'_>) -> T,
) -> Option<T> {
    let names = match link.namespace {
        Namespace::Lexical => &module.names,
        Namespace::Exported => &module.exports,
        Namespace::ValueLexical | Namespace::ValueExported => return None,
    };
    match names.get(link.name) {
        Some(def) => follow_definition(declarations, (file, module), def, (link, extra, read)),
        None if link.namespace == Namespace::Exported
            && (module.names.contains_key(link.name) || module.declared.contains(link.name)) =>
        {
            follow_lookup(declarations, (file, link.name, Namespace::Lexical), (link, extra, read))
        }
        None if link.namespace == Namespace::Lexical && module.declared.contains(link.name) => {
            Some(read(Some(file), Target::Opaque, link))
        }
        None if link.namespace == Namespace::Lexical && link.parent.is_none() => {
            follow_lookup(declarations, (file, link.name, Namespace::Exported), (link, extra, read))
        }
        None => follow_stars(declarations, module, (link, extra), read),
    }
}

fn lookup_value_exported<'a, T>(
    declarations: &'a Declarations,
    (file, module): (&'a Path, &'a DeclarationFile),
    (link, extra): (&Chain<'_>, &[&Path]),
    read: &impl Fn(Option<&'a Path>, Target<'a>, &Chain<'_>) -> T,
) -> Option<T> {
    if let Some(def) = module.exports.get(link.name) {
        return follow_definition(declarations, (file, module), def, (link, extra, read));
    }
    if owns_value(module, link.name)
        || matches!(module.names.get(link.name), Some(Definition::Import { .. }))
    {
        return follow_lookup(
            declarations,
            (file, link.name, Namespace::ValueLexical),
            (link, extra, read),
        );
    }
    follow_stars(declarations, module, (link, extra), read)
}

fn lookup_value_entry<'a, T>(
    declarations: &'a Declarations,
    (file, module): (&'a Path, &'a DeclarationFile),
    (link, extra): (&Chain<'_>, &[&Path]),
    read: &impl Fn(Option<&'a Path>, Target<'a>, &Chain<'_>) -> T,
) -> Option<T> {
    if link.namespace == Namespace::ValueExported {
        return lookup_value_exported(declarations, (file, module), (link, extra), read);
    }
    if let Some(def) = module.values.get(link.name) {
        return follow_definition(declarations, (file, module), def, (link, extra, read));
    }
    match module.names.get(link.name) {
        Some(def @ (Definition::Import { .. } | Definition::Enum(_))) => {
            follow_definition(declarations, (file, module), def, (link, extra, read))
        }
        _ if link.parent.is_none() => follow_lookup(
            declarations,
            (file, link.name, Namespace::ValueExported),
            (link, extra, read),
        ),
        _ => follow_stars(declarations, module, (link, extra), read),
    }
}

/// Declaration existence with the same namespace and package guards as lookup.
fn declaration_exists(declarations: &Declarations, link: &Chain<'_>) -> bool {
    lookup_with(declarations, link, &[], &|_, target, _| !matches!(target, Target::CutOff))
        .unwrap_or(false)
}

/// Whether `dir` is a package directory of `cache`: `<algorithm>/<hex>` in it.
fn is_package_dir(dir: &Path, cache: &Path) -> bool {
    dir.parent().and_then(Path::parent) == Some(cache)
}

fn read_target(
    instance: Target<'_>,
    at: &Chain<'_>,
    caller: &model::TypeLookup<'_>,
) -> LookupOutcome {
    match instance {
        Target::Alias { params, body, source } => {
            alias_analysis(&Alias { params, body, source }, at, caller)
        }
        Target::Enum(members) => enum_analysis(members, at),
        Target::Opaque | Target::CutOff => LookupOutcome::OpaqueOrCutoff,
    }
}

#[cfg(test)]
fn outcome_to_resolved(outcome: LookupOutcome) -> Option<ResolvedType> {
    let LookupOutcome::Resolved { name: Some(name), analysis } = outcome else {
        return None;
    };
    (!analysis.ty.kind.is_unknown() || analysis.ty.nullish != Nullish::Neither)
        .then_some((name, analysis.ty))
}

fn unparen_ts(mut ty: &TsType) -> &TsType {
    while let TsType::TsParenthesizedType(paren) = ty {
        ty = &paren.type_ann;
    }
    ty
}

fn unwrap_computed_alias_kind(body: &TsType, kind: ValueKind) -> ValueKind {
    match (unparen_ts(body), kind) {
        (TsType::TsTypeRef(reference), ValueKind::Alias { members, .. })
            if reference.type_params.is_some() =>
        {
            ValueKind::Union(members)
        }
        (_, other) => other,
    }
}

fn with_object_name(kind: ValueKind, name: &str) -> ValueKind {
    match kind {
        ValueKind::Json(JsonShape::Object { name: None, fields, dropped }) => {
            ValueKind::Json(JsonShape::Object { name: Some(name.to_owned()), fields, dropped })
        }
        other @ (ValueKind::String
        | ValueKind::Number
        | ValueKind::Boolean
        | ValueKind::Union(_)
        | ValueKind::Alias { .. }
        | ValueKind::Json(_)
        | ValueKind::JsOnly(_)
        | ValueKind::Unknown(_)) => other,
    }
}

fn alias_analysis(
    alias: &Alias<'_>,
    link: &Chain<'_>,
    caller: &model::TypeLookup<'_>,
) -> LookupOutcome {
    if link.arguments.len() > alias.params.len() {
        return LookupOutcome::OpaqueOrCutoff;
    }
    let scope = caller.definition_scope(link);
    let name = instance_name(link.name, link.arguments);
    let ctx = BindCtx { params: alias.params, arguments: link.arguments, source: alias.source };
    bind_params(&ctx, 0, &scope, &|bound_scope| {
        let analysis = model::analyze_ast(alias.body, alias.source, Some(bound_scope));
        let unwrapped = unwrap_computed_alias_kind(alias.body, analysis.ty.kind);
        let kind = with_object_name(unwrapped, &name);
        let ty = ValueType { kind, ..analysis.ty };
        let resolved_name =
            (!ty.kind.is_unknown() || ty.nullish != Nullish::Neither).then(|| name.clone());
        LookupOutcome::Resolved { name: resolved_name, analysis: TypeAnalysis { ty, ..analysis } }
    })
    .unwrap_or(LookupOutcome::OpaqueOrCutoff)
}

fn bind_params<R>(
    ctx: &BindCtx<'_>,
    index: usize,
    scope: &model::TypeLookup<'_>,
    finish: &impl Fn(&model::TypeLookup<'_>) -> R,
) -> Option<R> {
    let Some(param) = ctx.params.get(index) else {
        return Some(finish(scope));
    };
    let argument = ctx.arguments.get(index).cloned().or_else(|| {
        param.default.as_deref().map(|default| scope.argument_ast(default, ctx.source))
    })?;
    let frame = model::Frame { name: &param.name, argument, parent: scope.frame() };
    let next = scope.with_frame(&frame);
    bind_params(ctx, index + 1, &next, finish)
}

/// The enum of `members` named as `link` names it, as a required union; an
/// enum takes no type arguments.
fn enum_analysis(members: &[UnionMember], link: &Chain<'_>) -> LookupOutcome {
    let ty = ValueType { kind: ValueKind::Union(members.to_vec()), nullish: Nullish::Neither };
    let name = link.arguments.is_empty().then(|| link.name.to_owned());
    LookupOutcome::Resolved {
        name,
        analysis: TypeAnalysis {
            ty,
            lattice: TypeCertainty::CONCRETE,
            is_fn_type: false,
            is_never: false,
        },
    }
}

/// How many dependency packages one lookup chain may pass through, so a chain of re-exports ends.
const MAX_PACKAGE_DEPTH: usize = 8;

/// How many lookup hops one chain may follow, so deep intra-package re-export chains cannot overflow the stack.
const MAX_CHAIN_DEPTH: usize = 64;

/// How many distinct instantiations of the same `(file, name, namespace)` may nest before cutting off growth cycles.
const MAX_SELF_RECURSION: usize = 8;

/// The names `source` declares; `resolve` says where each specifier it
/// imports leads.
pub(crate) fn parse(source: &str, mut resolve: impl FnMut(&str) -> Resolution) -> DeclarationFile {
    // A file that does not parse declares nothing.
    let Some((parsed, _)) = model::parse_module(source, true) else {
        return DeclarationFile::default();
    };
    let shared_source: Arc<str> = Arc::from(source);
    let entries: Vec<(String, Definition)> =
        parsed.body.iter().flat_map(|item| item_definitions(item, &shared_source)).collect();
    let values: BTreeMap<String, Definition> = parsed
        .body
        .iter()
        .filter_map(item_decl)
        .flat_map(|decl| var_definitions(decl, &shared_source))
        .collect();
    let class_params: BTreeMap<String, Vec<Param>> =
        parsed.body.iter().filter_map(item_decl).filter_map(class_type_params).collect();
    let declared = parsed.body.iter().filter_map(item_decl).filter_map(declared_name);
    let stars: Vec<String> = parsed
        .body
        .iter()
        .filter_map(|item| match item {
            ModuleItem::ModuleDecl(ModuleDecl::ExportAll(all)) => Some(&all.src),
            ModuleItem::ModuleDecl(_) | ModuleItem::Stmt(_) => None,
        })
        .map(|from| from.value.to_string_lossy().into_owned())
        .collect();
    let names: BTreeMap<String, Definition> = entries.into_iter().collect();
    let exports: BTreeMap<String, Definition> = parsed.body.iter().flat_map(item_exports).collect();
    let resolutions: Vec<(String, Resolution)> = names
        .values()
        .chain(values.values())
        .chain(exports.values())
        .filter_map(|definition| match definition {
            Definition::Import { from, .. } => from.as_ref(),
            Definition::Alias { .. } | Definition::Enum(_) => None,
        })
        .chain(&stars)
        .map(|specifier| (specifier.clone(), resolve(specifier)))
        .collect();
    let resolved = resolutions
        .iter()
        .filter_map(|(specifier, resolution)| match resolution {
            Resolution::Found(target) => Some((specifier.clone(), target.clone())),
            Resolution::NotCached(_) | Resolution::Nowhere(_) => None,
        })
        .collect();
    let absent = resolutions
        .iter()
        .filter_map(|(_, resolution)| match resolution {
            Resolution::NotCached(package) => package.dir.clone(),
            Resolution::Nowhere(wanted) => wanted.clone(),
            Resolution::Found(_) => None,
        })
        .collect();
    let missing = resolutions
        .into_iter()
        .filter_map(|(_, resolution)| match resolution {
            Resolution::NotCached(package) => Some(package),
            Resolution::Found(_) | Resolution::Nowhere(_) => None,
        })
        .collect();
    DeclarationFile {
        names,
        values,
        exports,
        class_params,
        source: Some(shared_source),
        declared: declared.collect(),
        stars,
        resolved,
        missing,
        absent,
    }
}

/// The lexical names `item` defines: what it imports by name, or the
/// alias, interface or enum it declares.
fn item_definitions(item: &ModuleItem, source: &Arc<str>) -> Vec<(String, Definition)> {
    match item {
        ModuleItem::ModuleDecl(ModuleDecl::ExportNamed(_) | ModuleDecl::ExportAll(_)) => Vec::new(),
        ModuleItem::ModuleDecl(ModuleDecl::Import(import)) => import
            .specifiers
            .iter()
            .filter_map(|specifier| import_definition(specifier, import))
            .collect(),
        other @ (ModuleItem::ModuleDecl(_) | ModuleItem::Stmt(_)) => item_decl(other)
            .and_then(|declaration| decl_definition(declaration, source))
            .into_iter()
            .collect(),
    }
}

/// The public names `item` forwards to local bindings or another module.
fn item_exports(item: &ModuleItem) -> Vec<(String, Definition)> {
    let ModuleItem::ModuleDecl(ModuleDecl::ExportNamed(export)) = item else {
        return Vec::new();
    };
    export.specifiers.iter().filter_map(|specifier| export_definition(specifier, export)).collect()
}

/// A named export forwarding to its source module or its local name.
fn export_definition(
    specifier: &ExportSpecifier,
    export: &NamedExport,
) -> Option<(String, Definition)> {
    let ExportSpecifier::Named(named) = specifier else {
        return None;
    };
    let name = named.orig.atom().to_string();
    let exported = named.exported.as_ref().unwrap_or(&named.orig).atom().to_string();
    let from = export.src.as_ref().map(|from| from.value.to_string_lossy().into_owned());
    // An identity export must keep the original declaration or import binding.
    if from.is_none() && exported == name {
        return None;
    }
    Some((exported, Definition::Import { from, name }))
}

/// `import { imported as local } from 'from'`: `local` imported from `from`.
fn import_definition(
    specifier: &ImportSpecifier,
    import: &ImportDecl,
) -> Option<(String, Definition)> {
    let ImportSpecifier::Named(named) = specifier else {
        return None;
    };
    Some((
        named.local.sym.to_string(),
        Definition::Import {
            from: Some(import.src.value.to_string_lossy().into_owned()),
            name: named
                .imported
                .as_ref()
                .map(|imported| imported.atom().to_string())
                .unwrap_or_else(|| named.local.sym.to_string()),
        },
    ))
}

/// Value bindings defined by `declare const X: T` or `const X = ... as const`.
fn var_definitions(declaration: &Decl, source: &Arc<str>) -> Vec<(String, Definition)> {
    let Decl::Var(var) = declaration else {
        return Vec::new();
    };
    var.decls.iter().filter_map(|decl| declarator_value(decl, source)).collect()
}

fn declarator_value(
    decl: &swc_ecma_ast::VarDeclarator,
    source: &Arc<str>,
) -> Option<(String, Definition)> {
    let Pat::Ident(binding) = &decl.name else {
        return None;
    };
    let body = binding
        .type_ann
        .as_ref()
        .map(|ann| Arc::new((*ann.type_ann).clone()))
        .or_else(|| decl.init.as_deref().and_then(const_expr_to_type).map(Arc::new))?;
    Some((
        binding.id.sym.to_string(),
        Definition::Alias { params: Vec::new(), body, source: Arc::clone(source) },
    ))
}

fn class_type_params(declaration: &Decl) -> Option<(String, Vec<Param>)> {
    let Decl::Class(class) = declaration else {
        return None;
    };
    let type_params = params(class.class.type_params.as_deref());
    (!type_params.is_empty()).then(|| (class.ident.sym.to_string(), type_params))
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "only constant expressions are synthesized into TypeScript AST types"
)]
fn const_expr_to_type(expr: &Expr) -> Option<TsType> {
    match expr {
        Expr::TsConstAssertion(c) => const_expr_to_type(&c.expr),
        Expr::Paren(p) => const_expr_to_type(&p.expr),
        Expr::TsSatisfies(s) => const_expr_to_type(&s.expr),
        Expr::TsAs(a) => Some((*a.type_ann).clone()),
        Expr::Lit(Lit::Str(s)) => {
            Some(TsType::TsLitType(TsLitType { span: s.span, lit: TsLit::Str(s.clone()) }))
        }
        Expr::Lit(Lit::Num(n)) => {
            Some(TsType::TsLitType(TsLitType { span: n.span, lit: TsLit::Number(n.clone()) }))
        }
        Expr::Lit(Lit::Bool(b)) => {
            Some(TsType::TsLitType(TsLitType { span: b.span, lit: TsLit::Bool(*b) }))
        }
        Expr::Lit(Lit::Null(n)) => Some(TsType::TsKeywordType(TsKeywordType {
            span: n.span,
            kind: TsKeywordTypeKind::TsNullKeyword,
        })),
        Expr::Unary(u) if u.op == UnaryOp::Minus => negative_number_lit(u.span, &u.arg),
        Expr::Array(arr) => const_array_to_tuple(arr),
        Expr::Object(obj) => const_object_to_lit(obj),
        _ => None,
    }
}

fn negative_number_lit(span: swc_common::Span, arg: &Expr) -> Option<TsType> {
    let Expr::Lit(Lit::Num(n)) = arg else {
        return None;
    };
    Some(TsType::TsLitType(TsLitType {
        span,
        lit: TsLit::Number(Number { span, value: -n.value, raw: None }),
    }))
}

fn const_array_to_tuple(arr: &swc_ecma_ast::ArrayLit) -> Option<TsType> {
    let elem_types =
        arr.elems.iter().map(|elem| const_array_elem(elem.as_ref())).collect::<Option<Vec<_>>>()?;
    Some(TsType::TsTupleType(TsTupleType { span: arr.span, elem_types }))
}

fn const_array_elem(elem: Option<&swc_ecma_ast::ExprOrSpread>) -> Option<TsTupleElement> {
    let elem = elem?;
    if elem.spread.is_some() {
        return None;
    }
    Some(TsTupleElement {
        span: elem.expr.span(),
        label: None,
        ty: Box::new(const_expr_to_type(&elem.expr)?),
    })
}

fn const_object_to_lit(obj: &swc_ecma_ast::ObjectLit) -> Option<TsType> {
    let members = obj.props.iter().map(const_prop_to_element).collect::<Option<Vec<_>>>()?;
    Some(TsType::TsTypeLit(TsTypeLit { span: obj.span, members }))
}

fn const_prop_to_element(prop: &PropOrSpread) -> Option<TsTypeElement> {
    let PropOrSpread::Prop(prop) = prop else {
        return None;
    };
    let Prop::KeyValue(kv) = &**prop else {
        return None;
    };
    let key = prop_name_expr(&kv.key)?;
    let type_ann = Box::new(TsTypeAnn {
        span: kv.value.span(),
        type_ann: Box::new(const_expr_to_type(&kv.value)?),
    });
    Some(TsTypeElement::TsPropertySignature(TsPropertySignature {
        span: kv.span(),
        readonly: true,
        key: Box::new(key),
        computed: false,
        optional: false,
        type_ann: Some(type_ann),
    }))
}

fn prop_name_expr(key: &PropName) -> Option<Expr> {
    match key {
        PropName::Ident(id) => Some(Expr::Ident(Ident::from(id.clone()))),
        PropName::Str(s) => Some(Expr::Lit(Lit::Str(s.clone()))),
        PropName::Num(n) => Some(Expr::Lit(Lit::Num(n.clone()))),
        PropName::Computed(_) | PropName::BigInt(_) => None,
    }
}

/// The alias, interface or enum `declaration` defines, if it is one sofi
/// models.
fn decl_definition(declaration: &Decl, source: &Arc<str>) -> Option<(String, Definition)> {
    match declaration {
        Decl::TsTypeAlias(alias) => alias_definition(alias, source),
        Decl::TsEnum(declaration) => enum_definition(declaration),
        Decl::TsInterface(declaration) => interface_definition(declaration, source),
        Decl::Class(_) | Decl::Fn(_) | Decl::Var(_) | Decl::Using(_) | Decl::TsModule(_) => None,
    }
}

/// The declaration `item` is or exports; a default export declares no name.
fn item_decl(item: &ModuleItem) -> Option<&Decl> {
    match item {
        ModuleItem::ModuleDecl(ModuleDecl::ExportDecl(export)) => Some(&export.decl),
        ModuleItem::Stmt(Stmt::Decl(declaration)) => Some(declaration),
        ModuleItem::ModuleDecl(_) | ModuleItem::Stmt(_) => None,
    }
}

/// The type name `declaration` declares.
fn declared_name(declaration: &Decl) -> Option<String> {
    match declaration {
        Decl::TsTypeAlias(alias) => Some(alias.id.sym.to_string()),
        Decl::TsInterface(interface) => Some(interface.id.sym.to_string()),
        Decl::TsEnum(declaration) => Some(declaration.id.sym.to_string()),
        Decl::Class(class) => Some(class.ident.sym.to_string()),
        Decl::Fn(_) | Decl::Var(_) | Decl::Using(_) | Decl::TsModule(_) => None,
    }
}

fn alias_definition(alias: &TsTypeAliasDecl, source: &Arc<str>) -> Option<(String, Definition)> {
    let params = params(alias.type_params.as_deref());
    let definition = if let TsType::TsImportType(import) = &*alias.type_ann {
        import_alias(import, &params)?
    } else {
        Definition::Alias {
            params,
            body: Arc::new((*alias.type_ann).clone()),
            source: Arc::clone(source),
        }
    };
    Some((alias.id.sym.to_string(), definition))
}

/// `import('from').Name` as an alias without type parameters or arguments:
/// `Name` imported from `from`.
fn import_alias(import: &TsImportType, params: &[Param]) -> Option<Definition> {
    let Some(TsEntityName::Ident(name)) = &import.qualifier else {
        return None;
    };
    (import.type_args.is_none() && params.is_empty()).then(|| Definition::Import {
        from: Some(import.arg.value.to_string_lossy().into_owned()),
        name: name.sym.to_string(),
    })
}

/// An interface, stored as its `TsTypeLit` AST body or intersection with `extends`.
fn interface_definition(
    declaration: &TsInterfaceDecl,
    source: &Arc<str>,
) -> Option<(String, Definition)> {
    let body_lit = TsType::TsTypeLit(TsTypeLit {
        span: declaration.body.span,
        members: declaration.body.body.clone(),
    });
    let body = if declaration.extends.is_empty() {
        body_lit
    } else {
        extended_interface_body(declaration, body_lit)?
    };
    Some((
        declaration.id.sym.to_string(),
        Definition::Alias {
            params: params(declaration.type_params.as_deref()),
            body: Arc::new(body),
            source: Arc::clone(source),
        },
    ))
}

fn extended_interface_body(declaration: &TsInterfaceDecl, own_lit: TsType) -> Option<TsType> {
    let bases: Vec<TsType> =
        declaration.extends.iter().map(interface_base_type).collect::<Option<Vec<_>>>()?;
    let types: Vec<Box<TsType>> = bases
        .into_iter()
        .chain((!declaration.body.body.is_empty()).then_some(own_lit))
        .map(Box::new)
        .collect();
    if let [single] = types.as_slice() {
        return Some((**single).clone());
    }
    Some(TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsIntersectionType(
        TsIntersectionType { span: declaration.span, types },
    )))
}

fn interface_base_type(ext: &TsExprWithTypeArgs) -> Option<TsType> {
    let type_name = expr_to_entity_name(&ext.expr)?;
    Some(TsType::TsTypeRef(TsTypeRef {
        span: ext.span,
        type_name,
        type_params: ext.type_args.clone(),
    }))
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "only identifier and qualified member expressions can name extended interfaces"
)]
fn expr_to_entity_name(expr: &Expr) -> Option<TsEntityName> {
    match expr {
        Expr::Ident(id) => Some(TsEntityName::Ident(id.clone())),
        Expr::Member(member) => member_to_entity_name(member),
        _ => None,
    }
}

fn member_to_entity_name(member: &swc_ecma_ast::MemberExpr) -> Option<TsEntityName> {
    let MemberProp::Ident(prop) = &member.prop else {
        return None;
    };
    Some(TsEntityName::TsQualifiedName(Box::new(TsQualifiedName {
        span: member.span,
        left: expr_to_entity_name(&member.obj)?,
        right: prop.clone(),
    })))
}

fn params(declaration: Option<&TsTypeParamDecl>) -> Vec<Param> {
    declaration
        .iter()
        .flat_map(|declaration| &declaration.params)
        .map(|param| Param {
            name: param.name.sym.to_string(),
            default: param.default.as_ref().map(|default| Arc::new((**default).clone())),
        })
        .collect()
}

/// `Box` with `number` → `BoxNumber`: the name of one instantiation.
fn instance_name(name: &str, arguments: &[Argument]) -> String {
    let words = arguments.iter().flat_map(|arg| arg.text.split(|c: char| !c.is_alphanumeric()));
    let capitalised = words.map(|word| {
        word.chars()
            .next()
            .map(|first| first.to_uppercase().chain(word.chars().skip(1)).collect::<String>())
    });
    std::iter::once(name.to_owned()).chain(capitalised.flatten()).collect()
}

/// Members of a TS `enum` with literal or no initialisers, rendering the
/// values.
fn enum_definition(declaration: &TsEnumDecl) -> Option<(String, Definition)> {
    let members: Option<Vec<UnionMember>> = declaration
        .members
        .iter()
        .scan(0.0_f64, |next, member| Some(enum_member(member, next)))
        .collect();
    Some((declaration.id.sym.to_string(), Definition::Enum(members?)))
}

/// The union member for `member`, whose implicit value is `next`; moves
/// `next` past it. `None` for an initialiser other than a literal.
fn enum_member(member: &TsEnumMember, next: &mut f64) -> Option<UnionMember> {
    let label = Some(match &member.id {
        TsEnumMemberId::Ident(id) => id.sym.to_string(),
        TsEnumMemberId::Str(value) => value.value.to_string_lossy().into_owned(),
    });
    match member.init.as_deref() {
        Some(Expr::Lit(Lit::Str(value))) => Some(UnionMember::StringLiteral {
            value: value.value.to_string_lossy().into_owned(),
            label,
        }),
        Some(Expr::Lit(Lit::Num(value))) => {
            *next = value.value + 1.0;
            Some(UnionMember::NumberLiteral { text: format!("{}", value.value), label })
        }
        None => {
            let text = format!("{next}");
            *next += 1.0;
            Some(UnionMember::NumberLiteral { text, label })
        }
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::{Cache, exports::DeclarationSources};
    use sofi_types::{
        package_name::PackageName,
        pin::{Pin, Pins},
    };

    /// The declarations under `root` that `modules` name and everything they
    /// import.
    fn load(root: &str, modules: &[&str]) -> Declarations {
        let root = Path::new(root);
        let (pins, cache) = (lion_pins(), Cache::new("../../tests/fixtures/cache"));
        crate::packages::exports::declarations(
            root,
            root,
            modules.iter().map(|module| preferred_entry(root, module)),
            &fixture_scope(&pins, &cache),
        )
        .0
    }

    /// The packages of lion that the cache fixture holds, each at the
    /// directory its digest names.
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

    fn pin(name: &str, version: &str, integrity: &str) -> (PackageName, Pin) {
        let pin = Pin { version: version.parse().unwrap(), integrity: integrity.parse().unwrap() };
        (name.parse().unwrap(), pin)
    }

    /// No library, `pins`, and `cache`.
    fn fixture_scope<'a>(pins: &'a Pins, cache: &'a Cache) -> DeclarationSources<'a> {
        DeclarationSources { library: None, pins: Some(pins), cache: Some(cache) }
    }

    /// `name` looked up in `file` without arguments, as the first link.
    fn lookup(declarations: &Declarations, file: &Path, name: &str) -> Option<ResolvedType> {
        declarations.lookup(
            &Chain { file, name, arguments: &[], parent: None, namespace: Namespace::Lexical },
            &model::TypeLookup::new(declarations, file, &[]),
        )
    }

    /// A dependency's own types and its dependencies' types resolve.
    #[test]
    fn follows_dependency_packages_recursively() {
        let root = "../../tests/fixtures/lion/dist-types";
        let declarations = load(root, &["components/input-tel/src/LionInputTel.js"]);
        let tel = preferred_entry(Path::new(root), "components/input-tel/src/LionInputTel.js");
        assert!(lookup(&declarations, &tel, "RegionCode").is_some());
        assert!(reaches(
            &declarations,
            "npm/sha512/01000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000/index.d.ts"
        ));
    }

    /// Whether the first read file ending in `suffix` resolves `Deeper` or
    /// `RegionCode`.
    fn reaches(declarations: &Declarations, suffix: &str) -> bool {
        let files = declarations.read_files();
        let file = files.iter().find(|file| file.ends_with(suffix));
        let resolves = |name| file.and_then(|file| lookup(declarations, file, name));
        resolves("Deeper").or_else(|| resolves("RegionCode")).is_some()
    }

    /// Two packages re-exporting each other end the lookup.
    #[test]
    fn package_cycle_terminates() {
        let cycle = Path::new(
            "../../tests/fixtures/cache/npm/sha512/02000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000/index.d.ts",
        );
        let (pins, cache) = (lion_pins(), Cache::new("../../tests/fixtures/cache"));
        let declarations = crate::packages::exports::declarations(
            Path::new("../../tests/fixtures/lion/dist-types"),
            Path::new("../../tests/fixtures/lion/dist-types"),
            [cycle.to_path_buf()],
            &fixture_scope(&pins, &cache),
        )
        .0;
        assert!(lookup(&declarations, cycle, "Missing").is_none());
        assert!(lookup(&declarations, cycle, "Found").is_some());
    }

    /// `Defaulted` for `Defaulted<T = …>` takes the default.
    #[test]
    fn generic_defaults_fill_missing_arguments() {
        let declarations = load("../../tests/fixtures/named", &["components/a.js"]);
        let file = Path::new("../../tests/fixtures/named/components/a.d.ts");
        let found = lookup(&declarations, file, "Defaulted");
        assert_eq!(
            found.map(|(name, ty)| (name, ty.kind)),
            Some(("Defaulted".to_owned(), union_of(&["on", "auto"])))
        );
        assert!(lookup(&declarations, file, "Choice").is_none());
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
                fields: vec![model::Field {
                    name: "T".into(),
                    shape: JsonShape::Number,
                    presence: model::Presence::Optional,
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
                    fields: vec![model::Field {
                        name: "id".into(),
                        shape: JsonShape::Number,
                        presence: model::Presence::Required
                    }],
                    dropped: vec!["listener".into()],
                }
            ))
        );
        assert!(read("Id<Missing>").kind.is_unknown());
        assert!(read("Loop<Local>").kind.is_unknown());
    }

    /// A union of string literals without labels.
    fn union_of(values: &[&str]) -> ValueKind {
        ValueKind::Union(
            values
                .iter()
                .map(|value| UnionMember::StringLiteral { value: (*value).to_owned(), label: None })
                .collect(),
        )
    }

    /// A parenthesised union and a union default flatten into one union.
    #[test]
    fn nested_unions_flatten() {
        let declarations = load("../../tests/fixtures/named", &["components/a.js"]);
        let file = Path::new("../../tests/fixtures/named/components/a.d.ts");
        let kinds = ["Nested", "UnionDefault"]
            .map(|name| lookup(&declarations, file, name).map(|(_, ty)| ty.kind));
        assert_eq!(
            kinds,
            [Some(union_of(&["a", "b", "auto"])), Some(union_of(&["a", "b", "auto"]))]
        );
    }

    /// Lookups read nothing: a file nobody loaded declares nothing.
    #[test]
    fn unloaded_files_declare_nothing() {
        let declarations = load("../../tests/fixtures/named", &[]);
        let file = Path::new("../../tests/fixtures/named/components/a.d.ts");
        assert!(lookup(&declarations, file, "Defaulted").is_none());
        assert!(!declarations.declares(file, "Defaulted", None));
        assert_eq!(declarations.read_files(), Vec::<PathBuf>::new());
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
        assert!(lookup(&declarations, entry, "Deep").is_none());
        assert!(!declarations.declares(entry, "Deep", None));
        let local = Path::new("local.d.ts");
        assert!(lookup(&declarations, local, "LocalOpaque").is_none());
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
