// style: legacy
//! Named types (`type X = …`, `enum X { … }`) from a package's `.d.ts` files.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};

use swc_common::{BytePos, FileName, SourceMap, Span, Spanned};
use swc_ecma_ast::{
    Decl,
    ExportSpecifier,
    Expr,
    Lit,
    ModuleDecl,
    ModuleItem,
    Stmt,
    TsEntityName,
    TsEnumDecl,
    TsEnumMemberId,
    TsInterfaceDecl,
    TsType,
    TsTypeAliasDecl,
    TsTypeParamDecl,
};

use crate::{
    manifest::{Declaration, Manifest, Reference},
    model::{self, AttributeKind, AttributeType, JsonShape, Presence, UnionMember},
};

/// The `.d.ts` files of one package, parsed and linked; every lookup is a
/// pure function of this value. `resolution::declarations` reads them.
#[derive(Debug)]
pub(crate) struct Declarations {
    /// The directory the manifest's module paths are relative to.
    pub(crate) root: PathBuf,
    /// Every file that could be read.
    modules: HashMap<PathBuf, DeclarationFile>,
    /// The canonical `npm` directory of the package cache; a file under it is
    /// a dependency's.
    cache: Option<PathBuf>,
    /// The canonical types directory of the library being generated: its
    /// files are not a dependency's even when the library sits in the cache.
    own: Option<PathBuf>,
}

/// One step of a lookup chain: the `(file, name)` pair being resolved and
/// the pair that asked for it. Seeing a pair again stops alias cycles.
#[derive(Debug)]
pub(crate) struct Chain<'a> {
    file: &'a Path,
    name: &'a str,
    parent: Option<&'a Chain<'a>>,
}

impl Chain<'_> {
    /// This step and the ones before it, latest first.
    fn steps<'b>(chain: Option<&'b Chain<'b>>) -> impl Iterator<Item = &'b Chain<'b>> {
        std::iter::successors(chain, |step| step.parent)
    }

    fn contains(chain: Option<&Chain<'_>>, file: &Path, name: &str) -> bool {
        Self::steps(chain).any(|step| step.file == file && step.name == name)
    }
}

/// The names one file declares or brings in.
#[derive(Debug, Default)]
pub(crate) struct DeclarationFile {
    names: HashMap<String, Definition>,
    /// Every type, interface, enum and class name the file declares, modelled
    /// or not.
    declared: HashSet<String>,
    /// Specifiers of `export * from`.
    stars: Vec<String>,
    /// Where each specifier of `import`, `export from` and `export *` leads.
    resolved: HashMap<String, PathBuf>,
}

impl DeclarationFile {
    /// The files this one imports from.
    pub(crate) fn links(&self) -> impl Iterator<Item = &PathBuf> {
        self.resolved.values()
    }
}

#[derive(Debug)]
enum Definition {
    /// Alias or interface body: its type parameters and the aliased type
    /// text.
    Alias {
        params: Vec<Param>,
        text: String,
    },
    Enum(Vec<UnionMember>),
    /// `import { name } from`, `export { name } from`, `import('from').name`.
    Import {
        from: String,
        name: String,
    },
}

/// A type parameter and the text of its default, if any.
#[derive(Debug)]
struct Param {
    name: String,
    default: Option<String>,
}

/// A named type found in the package: its declared name and lowered type.
pub(crate) type Resolved = (String, AttributeType);

/// The declaration file for a manifest module path such as `a/b.js`.
pub(crate) fn entry(root: &Path, module: &str) -> PathBuf {
    root.join(module).with_extension("d.ts")
}

/// The declaration files that `manifest` names: its modules and the modules
/// its types refer to.
pub(crate) fn entries(root: &Path, manifest: &Manifest) -> BTreeSet<PathBuf> {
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
        .map(|module| entry(root, module))
        .collect()
}

/// The references of every attribute, member and event type of `declaration`.
fn type_references(declaration: &Declaration) -> impl Iterator<Item = &Reference> {
    let attributes = declaration.attributes.iter().map(|item| &item.ty);
    let members = declaration.members.iter().map(|item| &item.ty);
    let events = declaration.events.iter().map(|item| &item.ty);
    attributes
        .chain(members)
        .chain(events)
        .flatten()
        .flat_map(|ty| &ty.references)
}

impl Declarations {
    pub(crate) fn new(
        root: PathBuf,
        modules: HashMap<PathBuf, DeclarationFile>,
        cache: Option<PathBuf>,
        own: Option<PathBuf>,
    ) -> Self {
        Self {
            root,
            modules,
            cache,
            own,
        }
    }

    /// Looks `name` instantiated with `arguments` (TS type text) up in
    /// `file`, following imports and re-exports. `chain` is the lookup that
    /// asked for this one.
    pub(crate) fn lookup(
        &self,
        file: &Path,
        name: &str,
        arguments: &[String],
        chain: Option<&Chain<'_>>,
    ) -> Option<Resolved> {
        if self.too_deep(file, chain) || Chain::contains(chain, file, name) {
            return None;
        }
        let link = Chain {
            file,
            name,
            parent: chain,
        };
        self.find(file, name, arguments, &link)
    }

    /// Looks `name` up in the package's own files when the file that names it
    /// does not import it (a `@fires` type is not in the `.d.ts`). A name
    /// two files declare is ambiguous and stays unresolved.
    pub(crate) fn lookup_declared(
        &self,
        name: &str,
        arguments: &[String],
        chain: Option<&Chain<'_>>,
    ) -> Option<Resolved> {
        let mut owners = self.modules.iter().filter(|(file, module)| {
            self.dependency_root(file).is_none()
                && matches!(
                    module.names.get(name),
                    Some(Definition::Alias { .. } | Definition::Enum(_))
                )
        });
        let (file, _) = owners.next()?;
        if owners.next().is_some() {
            return None;
        }
        self.lookup(file, name, arguments, chain)
    }

    fn find(
        &self,
        file: &Path,
        name: &str,
        arguments: &[String],
        link: &Chain<'_>,
    ) -> Option<Resolved> {
        let module = self.modules.get(file)?;
        match module.names.get(name) {
            Some(Definition::Alias { params, text }) => {
                let filled = params
                    .iter()
                    .enumerate()
                    .map(|(index, param)| {
                        arguments.get(index).or(param.default.as_ref()).cloned()
                    })
                    .collect::<Option<Vec<_>>>()?;
                if arguments.len() > params.len() {
                    return None;
                }
                let names: Vec<String> =
                    params.iter().map(|param| param.name.clone()).collect();
                let text = substitute(text, &names, &filled);
                let name = instance_name(name, arguments);
                let mut ty = model::parse_in(
                    &text,
                    Some(&model::TypeLookup::in_lookup(self, file, link)),
                );
                if let AttributeKind::Json(JsonShape::Object { name: object, .. }) =
                    &mut ty.kind
                {
                    object.get_or_insert_with(|| name.clone());
                }
                (!matches!(ty.kind, AttributeKind::Unknown(_))).then_some((name, ty))
            }
            Some(Definition::Enum(members)) if arguments.is_empty() => Some((
                name.to_owned(),
                AttributeType {
                    kind: AttributeKind::Union(members.clone()),
                    presence: Presence::Required,
                },
            )),
            Some(Definition::Import {
                from,
                name: imported,
            }) => {
                self.lookup(module.resolved.get(from)?, imported, arguments, Some(link))
            }
            Some(Definition::Enum(_)) => None,
            None => module.stars.iter().find_map(|from| {
                module
                    .resolved
                    .get(from)
                    .and_then(|target| self.lookup(target, name, arguments, Some(link)))
            }),
        }
    }

    /// Whether `name` is declared in `file` or what it imports and re-exports.
    pub(crate) fn declares(
        &self,
        file: &Path,
        name: &str,
        chain: Option<&Chain<'_>>,
    ) -> bool {
        if Chain::contains(chain, file, name) {
            return false;
        }
        let link = Chain {
            file,
            name,
            parent: chain,
        };
        self.modules.get(file).is_some_and(|module| {
            module.declared.contains(name)
                || match module.names.get(name) {
                    Some(Definition::Import {
                        from,
                        name: imported,
                    }) => module.resolved.get(from).is_some_and(|target| {
                        self.declares(target, imported, Some(&link))
                    }),
                    Some(Definition::Alias { .. } | Definition::Enum(_)) => true,
                    None => module.stars.iter().any(|from| {
                        module.resolved.get(from).is_some_and(|target| {
                            self.declares(target, name, Some(&link))
                        })
                    }),
                }
        })
    }

    /// Whether looking into `file` would enter a dependency package beyond
    /// [`MAX_PACKAGE_DEPTH`] packages on the current lookup chain.
    fn too_deep(&self, file: &Path, chain: Option<&Chain<'_>>) -> bool {
        let Some(package) = self.dependency_root(file) else {
            return false;
        };
        let packages: HashSet<&Path> = Chain::steps(chain)
            .filter_map(|step| self.dependency_root(step.file))
            .collect();
        !packages.contains(package) && packages.len() >= MAX_PACKAGE_DEPTH
    }

    /// The `<cache>/<name>@<version>` (or `<cache>/@scope/<name>@<version>`)
    /// directory `file` lies in, if any.
    fn dependency_root<'f>(&self, file: &'f Path) -> Option<&'f Path> {
        let cache = self.cache.as_deref()?;
        if self.own.as_deref().is_some_and(|own| file.starts_with(own)) {
            return None;
        }
        file.ancestors().find(|dir| {
            dir.parent().is_some_and(|parent| {
                parent == cache
                    || (parent.parent() == Some(cache)
                        && parent.file_name().is_some_and(|scope| {
                            scope.as_encoded_bytes().starts_with(b"@")
                        }))
            })
        })
    }

    /// Every file that was read, sorted.
    pub(crate) fn read_files(&self) -> Vec<PathBuf> {
        self.modules
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

/// How many dependency packages one lookup chain may pass through.
const MAX_PACKAGE_DEPTH: usize = 8;

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "statements and types that declare no named type are skipped"
)]
/// The names `source` declares; `resolve` maps each specifier it imports to
/// the file it leads to.
pub(crate) fn parse(
    source: &str,
    resolve: impl Fn(&str) -> Option<PathBuf>,
) -> DeclarationFile {
    use swc_ecma_ast::{EsVersion, ImportSpecifier};
    use swc_ecma_parser::{Parser, StringInput, Syntax, TsSyntax, lexer::Lexer};
    let map = SourceMap::default();
    let file = map.new_source_file(FileName::Anon.into(), source.to_owned());
    let lexer = Lexer::new(
        Syntax::Typescript(TsSyntax {
            dts: true,
            ..TsSyntax::default()
        }),
        EsVersion::default(),
        StringInput::from(&*file),
        None,
    );
    // A file that does not parse declares nothing.
    let Ok(parsed) = Parser::new_from(lexer).parse_module() else {
        return DeclarationFile::default();
    };
    let base = file.start_pos;
    let mut module = DeclarationFile::default();
    for item in &parsed.body {
        if let Some(name) = item_decl(item).and_then(declared_name) {
            module.declared.insert(name);
        }
        let found = match item {
            ModuleItem::ModuleDecl(ModuleDecl::ExportNamed(export)) => {
                for specifier in &export.specifiers {
                    if let (ExportSpecifier::Named(named), Some(from)) =
                        (specifier, &export.src)
                    {
                        module.names.insert(
                            named
                                .exported
                                .as_ref()
                                .unwrap_or(&named.orig)
                                .atom()
                                .to_string(),
                            Definition::Import {
                                from: from.value.to_string_lossy().into_owned(),
                                name: named.orig.atom().to_string(),
                            },
                        );
                    }
                }
                None
            }
            ModuleItem::ModuleDecl(ModuleDecl::ExportAll(all)) => {
                module
                    .stars
                    .push(all.src.value.to_string_lossy().into_owned());
                None
            }
            ModuleItem::ModuleDecl(ModuleDecl::Import(import)) => {
                for specifier in &import.specifiers {
                    if let ImportSpecifier::Named(named) = specifier {
                        module.names.insert(
                            named.local.sym.to_string(),
                            Definition::Import {
                                from: import.src.value.to_string_lossy().into_owned(),
                                name: named.imported.as_ref().map_or_else(
                                    || named.local.sym.to_string(),
                                    |imported| imported.atom().to_string(),
                                ),
                            },
                        );
                    }
                }
                None
            }
            other => item_decl(other).and_then(|declaration| match declaration {
                Decl::TsTypeAlias(alias) => alias_definition(alias, source, base),
                Decl::TsEnum(declaration) => enum_definition(declaration),
                Decl::TsInterface(declaration) => {
                    interface_definition(declaration, source, base)
                }
                _ => None,
            }),
        };
        if let Some((name, definition)) = found {
            module.names.insert(name, definition);
        }
    }
    module.resolved = module
        .names
        .values()
        .filter_map(|definition| match definition {
            Definition::Import { from, .. } => Some(from),
            Definition::Alias { .. } | Definition::Enum(_) => None,
        })
        .chain(&module.stars)
        .filter_map(|specifier| {
            resolve(specifier).map(|target| (specifier.clone(), target))
        })
        .collect();
    module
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
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "declarations that declare no type name are skipped"
)]
fn declared_name(declaration: &Decl) -> Option<String> {
    match declaration {
        Decl::TsTypeAlias(alias) => Some(alias.id.sym.to_string()),
        Decl::TsInterface(interface) => Some(interface.id.sym.to_string()),
        Decl::TsEnum(declaration) => Some(declaration.id.sym.to_string()),
        Decl::Class(class) => Some(class.ident.sym.to_string()),
        _ => None,
    }
}

/// The source text of `span`; `base` is where the file starts in the map.
fn text(source: &str, base: BytePos, span: Span) -> String {
    let offset = |pos: BytePos| usize::try_from(pos.0.saturating_sub(base.0)).ok();
    offset(span.lo)
        .zip(offset(span.hi))
        .and_then(|(lo, hi)| source.get(lo..hi))
        .unwrap_or_default()
        .to_owned()
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "statements and types that declare no named type are skipped"
)]
fn alias_definition(
    alias: &TsTypeAliasDecl,
    source: &str,
    base: BytePos,
) -> Option<(String, Definition)> {
    let params = params(alias.type_params.as_deref(), source, base);
    let definition = match &*alias.type_ann {
        TsType::TsImportType(import) => {
            let Some(TsEntityName::Ident(name)) = &import.qualifier else {
                return None;
            };
            if import.type_args.is_some() || !params.is_empty() {
                return None;
            }
            Definition::Import {
                from: import.arg.value.to_string_lossy().into_owned(),
                name: name.sym.to_string(),
            }
        }
        other => Definition::Alias {
            params,
            text: text(source, base, other.span()),
        },
    };
    Some((alias.id.sym.to_string(), definition))
}

/// An interface without `extends`, as the text of its body, which reads as
/// an object type.
fn interface_definition(
    declaration: &TsInterfaceDecl,
    source: &str,
    base: BytePos,
) -> Option<(String, Definition)> {
    declaration.extends.is_empty().then(|| {
        (
            declaration.id.sym.to_string(),
            Definition::Alias {
                params: params(declaration.type_params.as_deref(), source, base),
                text: text(source, base, declaration.body.span),
            },
        )
    })
}

fn params(
    declaration: Option<&TsTypeParamDecl>,
    source: &str,
    base: BytePos,
) -> Vec<Param> {
    declaration
        .iter()
        .flat_map(|declaration| &declaration.params)
        .map(|param| Param {
            name: param.name.sym.to_string(),
            default: param
                .default
                .as_ref()
                .map(|default| text(source, base, default.span())),
        })
        .collect()
}

/// `text` with each type parameter name in `params` replaced by its
/// argument. Member names (before `:` or `?:`) and qualified parts (after
/// `.`) are left alone.
fn substitute(text: &str, params: &[String], arguments: &[String]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) =
        rest.find(|c: char| c.is_alphabetic() || c == '_' || c == '$')
    {
        let (before, word) = rest.split_at(start);
        out.push_str(before);
        let end = word
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(word.len());
        let (word, after) = word.split_at(end);
        let next = after.trim_start();
        let member = next.starts_with(':') || next.starts_with("?:");
        let qualified = out.trim_end().ends_with('.');
        match params
            .iter()
            .position(|param| param == word)
            .and_then(|index| arguments.get(index))
        {
            Some(argument) if !member && !qualified => {
                out.push('(');
                out.push_str(argument);
                out.push(')');
            }
            _ => out.push_str(word),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `Box` with `number` → `BoxNumber`: the name of one instantiation.
fn instance_name(name: &str, arguments: &[String]) -> String {
    let mut out = name.to_owned();
    for argument in arguments {
        for word in argument.split(|c: char| !c.is_alphanumeric()) {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                out.extend(first.to_uppercase());
                out.push_str(chars.as_str());
            }
        }
    }
    out
}

/// Members of a TS `enum` with literal or no initialisers, rendering the
/// values.
fn enum_definition(declaration: &TsEnumDecl) -> Option<(String, Definition)> {
    let mut next = 0.0_f64;
    let mut members = Vec::new();
    for member in &declaration.members {
        let label = Some(match &member.id {
            TsEnumMemberId::Ident(id) => id.sym.to_string(),
            TsEnumMemberId::Str(value) => value.value.to_string_lossy().into_owned(),
        });
        match member.init.as_deref() {
            Some(Expr::Lit(Lit::Str(value))) => {
                members.push(UnionMember::StringLiteral {
                    value: value.value.to_string_lossy().into_owned(),
                    label,
                });
            }
            Some(Expr::Lit(Lit::Num(value))) => {
                members.push(UnionMember::NumberLiteral {
                    text: format!("{}", value.value),
                    label,
                });
                next = value.value + 1.0;
            }
            None => {
                members.push(UnionMember::NumberLiteral {
                    text: format!("{next}"),
                    label,
                });
                next += 1.0;
            }
            Some(_) => return None,
        }
    }
    Some((declaration.id.sym.to_string(), Definition::Enum(members)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The declarations under `root` that `modules` name and everything they
    /// import.
    fn load(root: &str, modules: &[&str]) -> Declarations {
        let root = Path::new(root);
        crate::resolution::declarations(
            root,
            root,
            modules.iter().map(|module| entry(root, module)),
            Some(Path::new("tests/fixtures/cache")),
            None,
        )
        .0
    }

    /// A dependency's own types and its dependencies' types resolve.
    #[test]
    fn follows_dependency_packages_recursively() {
        let root = "tests/fixtures/lion/dist-types";
        let package = load(root, &["components/input-tel/src/LionInputTel.js"]);
        let tel = entry(Path::new(root), "components/input-tel/src/LionInputTel.js");
        assert!(package.lookup(&tel, "RegionCode", &[], None).is_some());
        let files = package.read_files();
        let reaches = |suffix: &str| {
            files
                .iter()
                .find(|file| file.ends_with(suffix))
                .is_some_and(|dependency| {
                    package.lookup(dependency, "Deeper", &[], None).is_some()
                        || package
                            .lookup(dependency, "RegionCode", &[], None)
                            .is_some()
                })
        };
        assert!(reaches("npm/awesome-phonenumber@6.0.0/index.d.ts"));
    }

    /// Two packages re-exporting each other end the lookup.
    #[test]
    fn package_cycle_terminates() {
        let cycle = Path::new("tests/fixtures/cache/npm/cycle-a@1.0.0/index.d.ts");
        let package = crate::resolution::declarations(
            Path::new("tests/fixtures/lion/dist-types"),
            Path::new("tests/fixtures/lion/dist-types"),
            [cycle.to_path_buf()],
            Some(Path::new("tests/fixtures/cache")),
            None,
        )
        .0;
        assert!(package.lookup(cycle, "Missing", &[], None).is_none());
        assert!(package.lookup(cycle, "Found", &[], None).is_some());
    }

    /// `Defaulted` for `Defaulted<T = …>` takes the default.
    #[test]
    fn generic_defaults_fill_missing_arguments() {
        let package = load("tests/fixtures/named", &["components/a.js"]);
        let file = Path::new("tests/fixtures/named/components/a.d.ts");
        let found = package.lookup(file, "Defaulted", &[], None);
        assert!(
            found.as_ref().is_some_and(|(name, ty)| name == "Defaulted"
                && matches!(&ty.kind, AttributeKind::Union(members) if members.len() == 2)),
            "{found:?}"
        );
        assert!(package.lookup(file, "Choice", &[], None).is_none());
    }

    /// A parenthesised union and a union default flatten into one union.
    #[test]
    fn nested_unions_flatten() {
        let package = load("tests/fixtures/named", &["components/a.js"]);
        let file = Path::new("tests/fixtures/named/components/a.d.ts");
        for name in ["Nested", "UnionDefault"] {
            let found = package.lookup(file, name, &[], None);
            assert!(
                found.as_ref().is_some_and(
                    |(_, ty)| matches!(&ty.kind, AttributeKind::Union(members) if members.len() == 3)
                ),
                "{name}: {found:?}"
            );
        }
    }

    /// Lookups read nothing: a file nobody loaded declares nothing.
    #[test]
    fn unloaded_files_declare_nothing() {
        let package = load("tests/fixtures/named", &[]);
        let file = Path::new("tests/fixtures/named/components/a.d.ts");
        assert!(package.lookup(file, "Defaulted", &[], None).is_none());
        assert!(!package.declares(file, "Defaulted", None));
        assert_eq!(package.read_files(), Vec::<PathBuf>::new());
    }

    #[test]
    fn dependency_root_of_plain_and_scoped_packages() {
        let package = Declarations::new(
            PathBuf::new(),
            HashMap::new(),
            Some("/c/npm".into()),
            None,
        );
        let root = |path: &str| {
            package
                .dependency_root(Path::new(path))
                .map(Path::to_path_buf)
        };
        assert_eq!(root("/c/npm/b@1/c/d.d.ts"), Some("/c/npm/b@1".into()));
        assert_eq!(root("/c/npm/@s/b@1/d.d.ts"), Some("/c/npm/@s/b@1".into()));
        assert_eq!(root("/a/b.d.ts"), None);
    }
}
