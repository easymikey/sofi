// style: legacy
//! Named types (`type X = …`, `enum X { … }`) from a package's `.d.ts` files.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};

use crate::{
    ir::{self, AttrType, Kind, Member, Presence, Shape},
    manifest::{Declaration, Manifest, Reference},
};

/// The `.d.ts` files of one package, parsed and linked; every lookup is a
/// pure function of this value. `disk::declarations` reads them.
#[derive(Debug)]
pub(crate) struct Declarations {
    /// The directory the manifest's module paths are relative to.
    pub(crate) root: PathBuf,
    /// Every file that could be read.
    modules: HashMap<PathBuf, Module>,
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
pub(crate) struct Module {
    names: HashMap<String, Definition>,
    /// Every type, interface, enum and class name the file declares, modelled
    /// or not.
    declared: HashSet<String>,
    /// Specifiers of `export * from`.
    stars: Vec<String>,
    /// Where each specifier of `import`, `export from` and `export *` leads.
    resolved: HashMap<String, PathBuf>,
}

impl Module {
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
    Enum(Vec<Member>),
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
pub(crate) type Resolved = (String, AttrType);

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
    pub(crate) fn new(root: PathBuf, modules: HashMap<PathBuf, Module>) -> Self {
        Self { root, modules }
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
        if Self::too_deep(file, chain) || Chain::contains(chain, file, name) {
            return None;
        }
        let link = Chain {
            file,
            name,
            parent: chain,
        };
        self.find(file, name, arguments, &link)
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
                let mut ty =
                    ir::parse_in(&text, Some(&ir::Scope::in_lookup(self, file, link)));
                if let Kind::Json(Shape::Object { name: object, .. }) = &mut ty.kind {
                    object.get_or_insert_with(|| name.clone());
                }
                (!matches!(ty.kind, Kind::Unknown(_))).then_some((name, ty))
            }
            Some(Definition::Enum(members)) if arguments.is_empty() => Some((
                name.to_owned(),
                AttrType {
                    kind: Kind::Union(members.clone()),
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
    fn too_deep(file: &Path, chain: Option<&Chain<'_>>) -> bool {
        let Some(package) = dependency_root(file) else {
            return false;
        };
        let packages: HashSet<&Path> = Chain::steps(chain)
            .filter_map(|step| dependency_root(step.file))
            .collect();
        !packages.contains(package) && packages.len() >= MAX_PACKAGE_DEPTH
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

/// The `node_modules/<name>` (or `node_modules/@scope/name`) directory
/// `file` lies in, if any.
fn dependency_root(file: &Path) -> Option<&Path> {
    let parts: Vec<_> = file.components().collect();
    let at = parts
        .iter()
        .rposition(|part| part.as_os_str() == "node_modules")?;
    let scoped = parts
        .get(at + 1)?
        .as_os_str()
        .to_str()
        .is_some_and(|name| name.starts_with('@'));
    let mut root = file;
    for _ in (at + usize::from(scoped) + 2)..parts.len() {
        root = root.parent()?;
    }
    Some(root)
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "statements and types that declare no named type are skipped"
)]
/// The names `source` declares; `resolve` maps each specifier it imports to
/// the file it leads to.
pub(crate) fn parse(source: &str, resolve: impl Fn(&str) -> Option<PathBuf>) -> Module {
    use oxc_ast::ast::{Declaration, ImportDeclarationSpecifier, Statement};
    let allocator = oxc_allocator::Allocator::default();
    let parsed =
        oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::d_ts())
            .parse();
    let mut module = Module::default();
    for statement in &parsed.program.body {
        if let Some(name) = declared_name(statement) {
            module.declared.insert(name);
        }
        let found = match statement {
            Statement::TSTypeAliasDeclaration(alias) => alias_definition(alias, source),
            Statement::TSEnumDeclaration(declaration) => enum_definition(declaration),
            Statement::TSInterfaceDeclaration(declaration) => {
                interface_definition(declaration, source)
            }
            Statement::ExportFromDeclaration(export) => {
                for specifier in &export.specifiers {
                    module.names.insert(
                        specifier.exported.name().to_string(),
                        Definition::Import {
                            from: export.source.value.display().to_string(),
                            name: specifier.local.name().to_string(),
                        },
                    );
                }
                None
            }
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::TSTypeAliasDeclaration(alias) => {
                    alias_definition(alias, source)
                }
                Declaration::TSEnumDeclaration(declaration) => {
                    enum_definition(declaration)
                }
                Declaration::TSInterfaceDeclaration(declaration) => {
                    interface_definition(declaration, source)
                }
                _ => None,
            },
            Statement::ExportAllDeclaration(all) if all.exported.is_none() => {
                module.stars.push(all.source.value.display().to_string());
                None
            }
            Statement::ImportDeclaration(import) => {
                for specifier in import.specifiers.iter().flatten() {
                    if let ImportDeclarationSpecifier::ImportSpecifier(specifier) =
                        specifier
                    {
                        module.names.insert(
                            specifier.local.name.to_string(),
                            Definition::Import {
                                from: import.source.value.display().to_string(),
                                name: specifier.imported.name().to_string(),
                            },
                        );
                    }
                }
                None
            }
            _ => None,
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

/// The type name `statement` declares, exported or not.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "statements that declare no type name are skipped"
)]
fn declared_name(statement: &oxc_ast::ast::Statement<'_>) -> Option<String> {
    use oxc_ast::ast::{Declaration, Statement};
    let declaration = match statement {
        Statement::ExportDeclaration(export) => &export.declaration,
        Statement::ExportDefaultDeclaration(_) => return None,
        other => other.as_declaration()?,
    };
    match declaration {
        Declaration::TSTypeAliasDeclaration(alias) => Some(alias.id.name.to_string()),
        Declaration::TSInterfaceDeclaration(interface) => {
            Some(interface.id.name.to_string())
        }
        Declaration::TSEnumDeclaration(declaration) => {
            Some(declaration.id.name.to_string())
        }
        Declaration::ClassDeclaration(class) => {
            class.id.as_ref().map(|id| id.name.to_string())
        }
        _ => None,
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "statements and types that declare no named type are skipped"
)]
fn alias_definition(
    alias: &oxc_ast::ast::TSTypeAliasDeclaration<'_>,
    source: &str,
) -> Option<(String, Definition)> {
    use oxc_ast::ast::{TSImportTypeQualifier, TSType};
    let params = params(alias.type_parameters.as_deref(), source);
    let definition = match &alias.type_annotation {
        TSType::TSImportType(import) => {
            let Some(TSImportTypeQualifier::Identifier(name)) = &import.qualifier
            else {
                return None;
            };
            if import.type_arguments.is_some() || !params.is_empty() {
                return None;
            }
            Definition::Import {
                from: import.source.value.display().to_string(),
                name: name.name.to_string(),
            }
        }
        other => Definition::Alias {
            params,
            text: oxc_span::GetSpan::span(other)
                .source_text(source)
                .to_owned(),
        },
    };
    Some((alias.id.name.to_string(), definition))
}

/// An interface without `extends`, as the text of its body, which reads as
/// an object type.
fn interface_definition(
    declaration: &oxc_ast::ast::TSInterfaceDeclaration<'_>,
    source: &str,
) -> Option<(String, Definition)> {
    declaration.extends.is_empty().then(|| {
        (
            declaration.id.name.to_string(),
            Definition::Alias {
                params: params(declaration.type_parameters.as_deref(), source),
                text: oxc_span::GetSpan::span(&*declaration.body)
                    .source_text(source)
                    .to_owned(),
            },
        )
    })
}

fn params(
    declaration: Option<&oxc_ast::ast::TSTypeParameterDeclaration<'_>>,
    source: &str,
) -> Vec<Param> {
    declaration
        .iter()
        .flat_map(|declaration| &declaration.params)
        .map(|param| Param {
            name: param.name.name.to_string(),
            default: param.default.as_ref().map(|default| {
                oxc_span::GetSpan::span(default)
                    .source_text(source)
                    .to_owned()
            }),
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
fn enum_definition(
    declaration: &oxc_ast::ast::TSEnumDeclaration<'_>,
) -> Option<(String, Definition)> {
    use oxc_ast::ast::Expression;
    let mut next = 0.0_f64;
    let mut members = Vec::new();
    for member in &declaration.body.members {
        let label = Some(member.id.static_name().display().to_string());
        match &member.initializer {
            Some(Expression::StringLiteral(value)) => {
                members.push(Member::StringLiteral {
                    value: value.value.display().to_string(),
                    label,
                });
            }
            Some(Expression::NumericLiteral(value)) => {
                members.push(Member::NumberLiteral {
                    text: format!("{}", value.value),
                    label,
                });
                next = value.value + 1.0;
            }
            None => {
                members.push(Member::NumberLiteral {
                    text: format!("{next}"),
                    label,
                });
                next += 1.0;
            }
            Some(_) => return None,
        }
    }
    Some((declaration.id.name.to_string(), Definition::Enum(members)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The declarations under `root` that `modules` name and everything they
    /// import.
    fn load(root: &str, modules: &[&str]) -> Declarations {
        let root = Path::new(root);
        crate::disk::declarations(
            root,
            root,
            modules.iter().map(|module| entry(root, module)),
        )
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
        assert!(reaches("node_modules/awesome-phonenumber/index.d.ts"));
    }

    /// Two packages re-exporting each other end the lookup.
    #[test]
    fn package_cycle_terminates() {
        let cycle = Path::new("tests/fixtures/lion/node_modules/cycle-a/index.d.ts");
        let package = crate::disk::declarations(
            Path::new("tests/fixtures/lion/dist-types"),
            Path::new("tests/fixtures/lion/dist-types"),
            [cycle.to_path_buf()],
        );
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
                && matches!(&ty.kind, Kind::Union(members) if members.len() == 2)),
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
                    |(_, ty)| matches!(&ty.kind, Kind::Union(members) if members.len() == 3)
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
        let root = |path: &str| dependency_root(Path::new(path)).map(Path::to_path_buf);
        assert_eq!(
            root("a/node_modules/b/c/d.d.ts"),
            Some("a/node_modules/b".into())
        );
        assert_eq!(
            root("a/node_modules/@s/b/d.d.ts"),
            Some("a/node_modules/@s/b".into())
        );
        assert_eq!(root("a/b.d.ts"), None);
    }
}
