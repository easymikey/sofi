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
    /// Specifiers of `export * from`.
    stars: Vec<String>,
}

#[derive(Debug)]
enum Definition {
    /// Non-generic alias; holds the aliased type text.
    Alias(String),
    Enum(Vec<Member>),
    /// `import { name } from`, `export { name } from`, `import('from').name`.
    Import {
        from: String,
        name: String,
    },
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

    /// Looks `name` up in `file`, following imports and re-exports.
    pub(crate) fn lookup(&self, file: &Path, name: &str) -> Option<Resolved> {
        let key = (file.to_path_buf(), name.to_owned());
        if !self.active.borrow_mut().insert(key.clone()) {
            return None;
        }
        let found = self.find(file, name);
        self.active.borrow_mut().remove(&key);
        found
    }

    fn find(&self, file: &Path, name: &str) -> Option<Resolved> {
        let module = self.module(file);
        match module.names.get(name) {
            Some(Definition::Alias(text)) => {
                let mut ty = ir::parse_in(text, Some(&ir::Scope::new(self, file, &[])));
                if let Kind::Json(Shape::Object { name: object, .. }) = &mut ty.kind {
                    object.get_or_insert_with(|| name.to_owned());
                }
                (!matches!(ty.kind, Kind::Unknown(_))).then(|| (name.to_owned(), ty))
            }
            Some(Definition::Enum(members)) => Some((
                name.to_owned(),
                AttrType {
                    kind: Kind::Union(members.clone()),
                    presence: Presence::Required,
                },
            )),
            Some(Definition::Import {
                from,
                name: imported,
            }) => self.lookup(&self.resolve(file, from)?, imported),
            None => module.stars.iter().find_map(|from| {
                self.resolve(file, from)
                    .and_then(|target| self.lookup(&target, name))
            }),
        }
    }

    fn resolve(&self, file: &Path, specifier: &str) -> Option<PathBuf> {
        self.resolver
            .resolve(file.parent()?, specifier)
            .ok()
            .map(oxc_resolver::Resolution::into_path_buf)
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

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "statements and types that declare no named type are skipped"
)]
fn alias_definition(
    alias: &oxc_ast::ast::TSTypeAliasDeclaration<'_>,
    source: &str,
) -> Option<(String, Definition)> {
    use oxc_ast::ast::{TSImportTypeQualifier, TSType};
    if alias.type_parameters.is_some() {
        return None;
    }
    let definition = match &alias.type_annotation {
        TSType::TSImportType(import) => {
            let Some(TSImportTypeQualifier::Identifier(name)) = &import.qualifier
            else {
                return None;
            };
            if import.type_arguments.is_some() {
                return None;
            }
            Definition::Import {
                from: import.source.value.display().to_string(),
                name: name.name.to_string(),
            }
        }
        other => Definition::Alias(
            oxc_span::GetSpan::span(other)
                .source_text(source)
                .to_owned(),
        ),
    };
    Some((alias.id.name.to_string(), definition))
}

/// An interface without type parameters or `extends`, as the text of its
/// body, which reads as an object type.
fn interface_definition(
    declaration: &oxc_ast::ast::TSInterfaceDeclaration<'_>,
    source: &str,
) -> Option<(String, Definition)> {
    (declaration.type_parameters.is_none() && declaration.extends.is_empty()).then(
        || {
            (
                declaration.id.name.to_string(),
                Definition::Alias(
                    oxc_span::GetSpan::span(&*declaration.body)
                        .source_text(source)
                        .to_owned(),
                ),
            )
        },
    )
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
                members.push(Member::StringLiteral(value.value.display().to_string()));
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
