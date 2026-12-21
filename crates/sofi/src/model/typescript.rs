//! Parses CEM `type.text` into an Oxc arena and provides lexical lookup scopes.

use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_ast::ast::{Statement, TSType, TSTypeOperatorOperator};
use oxc_parser::Parser;
use oxc_span::SourceType;

#[cfg(test)]
use crate::manifest::declarations::DeclarationSource;
use crate::manifest::{
    cem,
    declarations::{self, ArenaDeclarations},
};
use crate::model::{TypeCertainty, eval};
use sofi_codegen::ir::{Nullish, ValueKind, ValueType};

/// Combined single-pass analysis result: modelled value type and expansion lattice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TypeAnalysis {
    pub(crate) ty: ValueType,
    pub(crate) lattice: TypeCertainty,
    pub(crate) is_fn_type: bool,
    pub(crate) is_never: bool,
}

/// Result of analyzing a manifest `TypeText` (and at most once its fallback).
pub(in crate::model) struct TypedAnalysis<'a> {
    pub(in crate::model) declared_ast: Option<(&'a TSType<'a>, &'a str)>,
    pub(in crate::model) effective: ValueType,
    pub(in crate::model) only_nullish: Option<Nullish>,
    pub(in crate::model) required_value: bool,
}

/// Where type names are looked up: a declaration file of the package and the
/// manifest's `type.references`.
#[derive(Debug)]
pub(crate) struct TypeLookup<'p> {
    declarations: &'p declarations::Declarations,
    file: PathBuf,
    declaration_file: Option<PathBuf>,
    references: &'p [cem::Reference],
    range: LookupRange,
    class_name: Option<&'p str>,
}

/// How far a name the file does not import is looked up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LookupRange {
    /// Only the file and what it imports.
    File,
    /// Also every declaration of the package.
    Package,
}

impl<'p> TypeLookup<'p> {
    pub(crate) fn new(
        declarations: &'p declarations::Declarations,
        file: impl Into<PathBuf>,
        references: &'p [cem::Reference],
    ) -> Self {
        Self {
            declarations,
            file: file.into(),
            declaration_file: None,
            references,
            range: LookupRange::File,
            class_name: None,
        }
    }

    /// Also resolves type names in the declaration file defining `name`, when
    /// `self.file` re-exports `name` from a chunk that keeps field types private.
    /// Bind generic defaults from the same class used to find the declaration.
    pub(in crate::model) fn for_declaration(self, name: &'p str) -> Self {
        let declaration_file = self.declarations.declaration_file(&self.file, name);
        Self { declaration_file, class_name: Some(name), ..self }
    }

    /// This scope, also finding names declared anywhere in the package.
    pub(in crate::model) fn in_package(self) -> Self {
        Self { range: LookupRange::Package, ..self }
    }

    pub(in crate::model) fn file(&self) -> &Path {
        &self.file
    }

    pub(in crate::model) fn declaration_file(&self) -> Option<&Path> {
        self.declaration_file.as_deref()
    }

    pub(in crate::model) fn references(&self) -> &'p [cem::Reference] {
        self.references
    }

    pub(in crate::model) fn is_package_range(&self) -> bool {
        self.range == LookupRange::Package
    }

    pub(in crate::model) fn class_name(&self) -> Option<&str> {
        self.class_name
    }

    /// The file whose public exports a local manifest reference names.
    pub(in crate::model) fn referenced_file(&self, name: &str) -> Option<PathBuf> {
        local_reference_module(self.references, name).map(|module| self.declarations.entry(module))
    }

    pub(in crate::model) fn declares(&self, name: &str) -> bool {
        self.referenced_file(name)
            .map(|file| self.declarations.declares_exported(&file, name, None))
            .unwrap_or_else(|| self.declares_local(name))
    }

    fn declares_local(&self, name: &str) -> bool {
        self.declarations.declares(&self.file, name, None)
            || self
                .declaration_file
                .as_deref()
                .is_some_and(|file| self.declarations.declares(file, name, None))
            || self
                .declarations
                .is_package_own(&self.file)
                .then(|| self.declarations.package_entry())
                .flatten()
                .filter(|entry| *entry != self.file)
                .is_some_and(|entry| self.declarations.declares_exported(entry, name, None))
    }
}

// A local reference without a module shadows later entries of the same name.
pub(in crate::model) fn local_reference_module<'a>(
    refs: &'a [cem::Reference],
    name: &str,
) -> Option<&'a str> {
    refs.iter().find(|r| r.name == name && r.package.is_none())?.module.as_deref()
}

/// Unwraps parentheses and `readonly` type operators.
pub(in crate::model) fn unparen<'a>(ty: &'a TSType<'a>) -> &'a TSType<'a> {
    let mut inner = ty.without_parenthesized();
    while let TSType::TSTypeOperatorType(op) = inner
        && op.operator == TSTypeOperatorOperator::Readonly
    {
        inner = op.type_annotation.without_parenthesized();
    }
    inner
}

/// Parses inline CEM `type.text` into `allocator` via `type __Sofi = (\n{text}\n);`.
pub(crate) fn parse_type_in_arena<'a>(
    allocator: &'a Allocator,
    text: &str,
) -> Option<(&'a TSType<'a>, &'a str)> {
    let wrapped = allocator.alloc_str(&format!("type __Sofi = (\n{text}\n);"));
    let ty = parse_alias_in_arena(allocator, wrapped)?;
    Some((ty, wrapped))
}

fn parse_alias_in_arena<'a>(allocator: &'a Allocator, source: &'a str) -> Option<&'a TSType<'a>> {
    let ret = Parser::new(allocator, source, SourceType::ts()).parse();
    if ret.fatal_error || !ret.diagnostics.is_empty() {
        return None;
    }
    let program = allocator.alloc(ret.program);
    let [Statement::TSTypeAliasDeclaration(alias)] = program.body.as_slice() else {
        return None;
    };
    let inner = if let TSType::TSParenthesizedType(paren) = &alias.type_annotation {
        &paren.type_annotation
    } else {
        &alias.type_annotation
    };
    Some(inner)
}

pub(in crate::model) fn unparsed_analysis(text: &str) -> TypeAnalysis {
    let trimmed = text.trim();
    let lattice =
        if trimmed.is_empty() { TypeCertainty::UNRESOLVED } else { TypeCertainty::OPAQUE_OR_ANY };
    TypeAnalysis {
        ty: ValueType { kind: ValueKind::Unknown(trimmed.to_owned()), nullish: Nullish::Neither },
        lattice,
        is_fn_type: false,
        is_never: false,
    }
}

/// Parses TypeScript type text such as `'a' | 'b' | undefined`.
#[cfg(test)]
pub(crate) fn parse_type(text: &str) -> ValueType {
    parse_in(text, None)
}

/// Parses type text, resolving names through `scope`.
#[cfg(test)]
pub(crate) fn parse_in(text: &str, scope: Option<&TypeLookup<'_>>) -> ValueType {
    let allocator = Allocator::default();
    let arena = scope.map(|s| s.declarations.arena(&allocator));
    eval::analyze_type_in_arena(&allocator, arena.as_ref(), text, scope).ty
}

/// Single-pass analysis of a manifest `TypeText` (and at most once its fallback) in `allocator`.
pub(in crate::model) fn parse_typed_analysis_in<'a>(
    allocator: &'a Allocator,
    arena: Option<&ArenaDeclarations<'a>>,
    ty: &cem::TypeText,
    scope: Option<&TypeLookup<'_>>,
) -> TypedAnalysis<'a> {
    let declared_ast = parse_type_in_arena(allocator, &ty.text);
    let parsed = declared_ast
        .map(|(ast, source)| eval::analyze_ast_in_arena(arena, ast, source, scope))
        .unwrap_or_else(|| unparsed_analysis(&ty.text));
    let declared_only = (parsed.lattice.is_only_nullish() && parsed.ty.nullish != Nullish::Neither)
        .then_some(parsed.ty.nullish);
    let fallback = ty
        .fallback
        .as_deref()
        .filter(|_| parsed.ty.kind.is_unknown())
        .map(|fb| eval::analyze_type_in_arena(allocator, arena, fb, scope));
    let Some(resolved) = fallback else {
        let required_value = is_required_value(&parsed.ty, parsed.lattice, None);
        return TypedAnalysis {
            declared_ast,
            effective: parsed.ty,
            only_nullish: declared_only,
            required_value,
        };
    };
    let nullish = parsed.ty.nullish.union(resolved.ty.nullish);
    let fallback_only = (resolved.lattice.is_only_nullish()
        && resolved.ty.nullish != Nullish::Neither
        && parsed.lattice.permits_fallback())
    .then_some(nullish);
    let kind = if resolved.ty.kind.is_unknown() { parsed.ty.kind } else { resolved.ty.kind };
    let effective = ValueType { kind, nullish };
    let required_value = is_required_value(&effective, parsed.lattice, Some(resolved.lattice));
    TypedAnalysis {
        declared_ast,
        effective,
        only_nullish: declared_only.or(fallback_only),
        required_value,
    }
}

fn is_required_value(
    effective: &ValueType,
    declared: TypeCertainty,
    fallback: Option<TypeCertainty>,
) -> bool {
    if effective.nullish != Nullish::Neither
        || !matches!(effective.kind, ValueKind::Unknown(_) | ValueKind::JsOnly(_))
    {
        return false;
    }
    declared.is_strictly_concrete()
        || (declared.permits_fallback()
            && declared.has_unresolved
            && fallback.is_some_and(TypeCertainty::is_strictly_concrete))
}

/// The members of union `ty`, or `ty` itself when it is not a union.
pub(in crate::model) fn union_members<'a>(ty: &'a TSType<'a>) -> Vec<&'a TSType<'a>> {
    let ty = unparen(ty);
    if let TSType::TSUnionType(union) = ty { union.types.iter().collect() } else { vec![ty] }
}

pub(in crate::model) fn type_arguments<'a>(
    reference: &'a oxc_ast::ast::TSTypeReference<'a>,
) -> &'a [TSType<'a>] {
    reference.type_arguments.as_deref().map(|args| args.params.as_slice()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use oxc_allocator::Allocator;

    use crate::{
        manifest::{
            cem,
            declarations::{self, DeclarationSource, Declarations},
        },
        model::typescript::TypeLookup,
    };

    use crate::model::typescript::parse_typed_analysis_in;
    use sofi_codegen::ir::{Nullish, ValueKind};

    #[rstest::rstest]
    #[case::first_local_wins(Some("first.js"), ValueKind::Number)]
    #[case::moduleless_local_blocks_later_reference(None, ValueKind::String)]
    fn manifest_reference_order(#[case] module: Option<&str>, #[case] expected: ValueKind) {
        let files = [
            ("root.d.ts", "type Choice = string;"),
            ("first.d.ts", "export type Choice = number;"),
            ("other.d.ts", "export type Choice = boolean;"),
        ];
        let modules = files
            .into_iter()
            .map(|(path, src)| {
                (path.into(), declarations::parse(src, |_| declarations::Resolution::Nowhere(None)))
            })
            .collect();
        let package = Declarations::new(Path::new("").into(), modules, None, None);
        let refs = [(Some("external"), Some("other.js")), (None, module), (None, Some("other.js"))]
            .map(|(external, module)| cem::Reference {
                name: "Choice".to_owned(),
                module: module.map(str::to_owned),
                package: external.map(str::to_owned),
            });
        let scope = TypeLookup::new(&package, Path::new("root.d.ts"), &refs);
        assert_eq!(crate::model::typescript::parse_in("Choice", Some(&scope)).kind, expected);
    }

    #[rstest::rstest]
    #[case::string_union_with_missing_blocks_null_fallback(
        "string | Missing",
        Some("null"),
        None,
        false
    )]
    #[case::generic_choice_with_missing_blocks_null_fallback(
        "Choice<Missing>",
        Some("null"),
        None,
        false
    )]
    #[case::only_undefined("undefined", None, Some(Nullish::Undefined), false)]
    #[case::host_is_required("HTMLElement", None, None, true)]
    #[case::concrete_with_unresolved_is_not_required("HTMLElement | Missing", None, None, false)]
    fn parse_typed_analysis_lattice_certainty(
        #[case] text: &str,
        #[case] fallback: Option<&str>,
        #[case] expected_only_nullish: Option<Nullish>,
        #[case] expected_required: bool,
    ) {
        let defs = declarations::parse("type Choice<T> = string | T;", |_| {
            declarations::Resolution::Nowhere(None)
        });
        let package =
            Declarations::new(Path::new("").into(), [("a.d.ts".into(), defs)].into(), None, None);
        let allocator = Allocator::default();
        let arena = package.arena(&allocator);
        let scope = TypeLookup::new(&package, Path::new("a.d.ts"), &[]);
        let ty = cem::TypeText {
            text: text.to_owned(),
            fallback: fallback.map(str::to_owned),
            references: Box::default(),
        };
        let analyzed = parse_typed_analysis_in(&allocator, Some(&arena), &ty, Some(&scope));
        assert_eq!(analyzed.only_nullish, expected_only_nullish);
        assert_eq!(analyzed.required_value, expected_required);
    }
}
