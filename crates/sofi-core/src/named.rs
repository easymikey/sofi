// style: legacy
//! Named types (`type X = …`, `enum X { … }`) from a package's `.d.ts` files.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
};

use crate::ir::{self, AttrType, Kind, Member, Presence, Shape};

/// The `.d.ts` files of one package, parsed on first use.
pub(crate) struct Package {
    root: PathBuf,
    resolver: oxc_resolver::Resolver,
    modules: RefCell<HashMap<PathBuf, Rc<Module>>>,
    /// `(file, name)` pairs being resolved, to stop alias cycles.
    active: RefCell<HashSet<(PathBuf, String)>>,
}

impl std::fmt::Debug for Package {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Package")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// The names one file declares or brings in.
#[derive(Debug, Default)]
struct Module {
    names: HashMap<String, Definition>,
    /// Every type, interface, enum and class name the file declares, modelled
    /// or not.
    declared: HashSet<String>,
    /// Specifiers of `export * from`.
    stars: Vec<String>,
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

impl Package {
    pub(crate) fn new(root: &Path) -> Self {
        let ts = || vec![".d.ts".to_owned(), ".ts".to_owned()];
        let options = oxc_resolver::ResolveOptions {
            extensions: ts(),
            extension_alias: vec![(".js".to_owned(), ts())],
            condition_names: vec!["types".to_owned(), "import".to_owned()],
            main_fields: vec!["types".to_owned(), "typings".to_owned()],
            ..oxc_resolver::ResolveOptions::default()
        };
        Self {
            root: root.to_path_buf(),
            resolver: oxc_resolver::Resolver::new(options),
            modules: RefCell::default(),
            active: RefCell::default(),
        }
    }

    /// The declaration file for a manifest module path such as `a/b.js`.
    pub(crate) fn entry(&self, module: &str) -> PathBuf {
        self.root.join(module).with_extension("d.ts")
    }

    /// Looks `name` instantiated with `arguments` (TS type text) up in
    /// `file`, following imports and re-exports.
    pub(crate) fn lookup(
        &self,
        file: &Path,
        name: &str,
        arguments: &[String],
    ) -> Option<Resolved> {
        let key = (file.to_path_buf(), name.to_owned());
        if self.too_deep(file) || !self.active.borrow_mut().insert(key.clone()) {
            return None;
        }
        let found = self.find(file, name, arguments);
        self.active.borrow_mut().remove(&key);
        found
    }

    fn find(&self, file: &Path, name: &str, arguments: &[String]) -> Option<Resolved> {
        let module = self.module(file);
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
                    ir::parse_in(&text, Some(&ir::Scope::new(self, file, &[])));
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
            }) => self.lookup(&self.resolve(file, from)?, imported, arguments),
            Some(Definition::Enum(_)) => None,
            None => module.stars.iter().find_map(|from| {
                self.resolve(file, from)
                    .and_then(|target| self.lookup(&target, name, arguments))
            }),
        }
    }

    /// Whether `name` is declared in `file` or what it imports and re-exports.
    pub(crate) fn declares(&self, file: &Path, name: &str) -> bool {
        let key = (file.to_path_buf(), name.to_owned());
        if !self.active.borrow_mut().insert(key.clone()) {
            return false;
        }
        let module = self.module(file);
        let found = module.declared.contains(name)
            || match module.names.get(name) {
                Some(Definition::Import {
                    from,
                    name: imported,
                }) => self
                    .resolve(file, from)
                    .is_some_and(|target| self.declares(&target, imported)),
                Some(Definition::Alias { .. } | Definition::Enum(_)) => true,
                None => module.stars.iter().any(|from| {
                    self.resolve(file, from)
                        .is_some_and(|target| self.declares(&target, name))
                }),
            };
        self.active.borrow_mut().remove(&key);
        found
    }

    /// Whether looking into `file` would enter a dependency package beyond
    /// [`MAX_PACKAGE_DEPTH`] packages on the current lookup chain.
    fn too_deep(&self, file: &Path) -> bool {
        let Some(package) = dependency_root(file) else {
            return false;
        };
        let active = self.active.borrow();
        let packages: HashSet<&Path> = active
            .iter()
            .filter_map(|(entry, _)| dependency_root(entry))
            .collect();
        !packages.contains(package) && packages.len() >= MAX_PACKAGE_DEPTH
    }

    /// Resolves `specifier` from `file`, following dependency packages and
    /// their own dependencies.
    fn resolve(&self, file: &Path, specifier: &str) -> Option<PathBuf> {
        self.resolver
            .resolve(file.parent()?, specifier)
            .ok()
            .map(oxc_resolver::Resolution::into_path_buf)
    }

    /// Every existing file looked up so far, sorted.
    pub(crate) fn read_files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = self
            .modules
            .borrow()
            .keys()
            .filter(|file| file.is_file())
            .cloned()
            .collect();
        files.sort();
        files
    }

    fn module(&self, file: &Path) -> Rc<Module> {
        if let Some(module) = self.modules.borrow().get(file) {
            return Rc::clone(module);
        }
        let module = Rc::new(
            std::fs::read_to_string(file)
                .map(|source| parse(&source))
                .unwrap_or_default(),
        );
        self.modules
            .borrow_mut()
            .insert(file.to_path_buf(), Rc::clone(&module));
        module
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
fn parse(source: &str) -> Module {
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

    /// A dependency's own types and its dependencies' types resolve.
    #[test]
    fn follows_dependency_packages_recursively() {
        let package = Package::new(Path::new("tests/fixtures/lion/dist-types"));
        let tel = package.entry("components/input-tel/src/LionInputTel.js");
        assert!(package.lookup(&tel, "RegionCode", &[]).is_some());
        let dependency = Path::new(
            "tests/fixtures/lion/node_modules/awesome-phonenumber/index.d.ts",
        );
        assert!(package.lookup(dependency, "RegionCode", &[]).is_some());
        assert!(package.lookup(dependency, "Deeper", &[]).is_some());
    }

    /// Two packages re-exporting each other end the lookup.
    #[test]
    fn package_cycle_terminates() {
        let package = Package::new(Path::new("tests/fixtures/lion/dist-types"));
        let cycle = Path::new("tests/fixtures/lion/node_modules/cycle-a/index.d.ts");
        assert!(package.lookup(cycle, "Missing", &[]).is_none());
        assert!(package.lookup(cycle, "Found", &[]).is_some());
    }

    /// `Defaulted` for `Defaulted<T = …>` takes the default.
    #[test]
    fn generic_defaults_fill_missing_arguments() {
        let package = Package::new(Path::new("tests/fixtures/named"));
        let file = Path::new("tests/fixtures/named/components/a.d.ts");
        let found = package.lookup(file, "Defaulted", &[]);
        assert!(
            found.as_ref().is_some_and(|(name, ty)| name == "Defaulted"
                && matches!(&ty.kind, Kind::Union(members) if members.len() == 2)),
            "{found:?}"
        );
        assert!(package.lookup(file, "Choice", &[]).is_none());
    }

    /// A parenthesised union and a union default flatten into one union.
    #[test]
    fn nested_unions_flatten() {
        let package = Package::new(Path::new("tests/fixtures/named"));
        let file = Path::new("tests/fixtures/named/components/a.d.ts");
        for name in ["Nested", "UnionDefault"] {
            let found = package.lookup(file, name, &[]);
            assert!(
                found.as_ref().is_some_and(
                    |(_, ty)| matches!(&ty.kind, Kind::Union(members) if members.len() == 3)
                ),
                "{name}: {found:?}"
            );
        }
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
