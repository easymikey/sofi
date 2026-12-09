//! Parses CEM `type.text` into an Oxc arena and provides lexical lookup scopes.

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use oxc_allocator::Allocator;
use oxc_ast::ast::{Statement, TSType, TSTypeOperatorOperator};
use oxc_parser::Parser;
use oxc_span::{SourceType, Span};

use super::{Nullish, TypeCertainty, ValueKind, ValueType, eval};
use crate::manifest::{
    cem,
    declarations::{self, ArenaDeclarations},
};

/// Combined single-pass analysis result: modelled value type and expansion lattice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TypeAnalysis {
    pub(crate) ty: ValueType,
    pub(crate) lattice: TypeCertainty,
    pub(crate) is_fn_type: bool,
    pub(crate) is_never: bool,
}

/// Result of analyzing a manifest `TypeText` (and at most once its fallback).
pub(super) struct TypedAnalysis<'a> {
    pub(super) declared_ast: Option<(&'a TSType<'a>, &'a str)>,
    pub(super) effective: ValueType,
    pub(super) only_nullish: Option<Nullish>,
    pub(super) required_value: bool,
}

/// Where type names are looked up: a declaration file of the package and the
/// manifest's `type.references`.
#[derive(Debug)]
pub(crate) struct TypeLookup<'p> {
    declarations: &'p declarations::Declarations,
    file: Cow<'p, Path>,
    declaration_file: Option<PathBuf>,
    references: &'p [cem::Reference],
    range: LookupRange,
    class_name: Option<String>,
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
        file: &Path,
        references: &'p [cem::Reference],
    ) -> Self {
        Self {
            declarations,
            file: Cow::Owned(file.to_path_buf()),
            declaration_file: None,
            references,
            range: LookupRange::File,
            class_name: None,
        }
    }

    /// Also resolves type names in the declaration file defining `name`, when
    /// `self.file` re-exports `name` from a chunk that keeps field types private.
    pub(super) fn for_declaration(self, name: &str) -> Self {
        let declaration_file = self.declarations.declaration_file(&self.file, name);
        Self { declaration_file, ..self }
    }

    /// Records the enclosing class name so class generic parameter defaults
    /// (`<Value = unknown>`) are bound during arena evaluation.
    pub(super) fn with_class_params(self, class: &str) -> Self {
        Self { class_name: Some(class.to_owned()), ..self }
    }

    /// This scope, also finding names declared anywhere in the package.
    pub(super) fn in_package(self) -> Self {
        Self { range: LookupRange::Package, ..self }
    }

    pub(super) fn file(&self) -> &Path {
        &self.file
    }

    pub(super) fn declaration_file(&self) -> Option<&Path> {
        self.declaration_file.as_deref()
    }

    pub(super) fn references(&self) -> &'p [cem::Reference] {
        self.references
    }

    pub(super) fn is_package_range(&self) -> bool {
        self.range == LookupRange::Package
    }

    pub(super) fn class_name(&self) -> Option<&str> {
        self.class_name.as_deref()
    }

    /// The file whose public exports a local manifest reference names.
    pub(super) fn referenced_file(&self, name: &str) -> Option<PathBuf> {
        self.references
            .iter()
            .find(|reference| reference.name == name && reference.package.is_none())
            .and_then(|reference| reference.module.as_deref())
            .map(|module| self.declarations.entry(module))
    }

    pub(super) fn declares(&self, name: &str) -> bool {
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
                .filter(|entry| *entry != &*self.file)
                .is_some_and(|entry| self.declarations.declares_exported(entry, name, None))
    }
}

/// Unwraps parentheses and `readonly` type operators.
pub(super) fn unparen<'a>(mut ty: &'a TSType<'a>) -> &'a TSType<'a> {
    while let Some(next) = step_unparen(ty) {
        ty = next;
    }
    ty
}

fn step_unparen<'a>(ty: &'a TSType<'a>) -> Option<&'a TSType<'a>> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "non-paren and non-readonly AST variants stop unwrapping"
    )]
    match ty {
        TSType::TSParenthesizedType(inner) => Some(&inner.type_annotation),
        TSType::TSTypeOperatorType(op) if op.operator == TSTypeOperatorOperator::Readonly => {
            Some(&op.type_annotation)
        }
        _ => None,
    }
}

/// Unwraps only parentheses (preserving `readonly`).
pub(super) fn unparen_only<'a>(mut ty: &'a TSType<'a>) -> &'a TSType<'a> {
    while let TSType::TSParenthesizedType(inner) = ty {
        ty = &inner.type_annotation;
    }
    ty
}

/// The source text covered by `span` in `source`.
pub(crate) fn text_of(span: Span, source: &str) -> &str {
    span.source_text(source)
}

/// Parses inline CEM `type.text` into `allocator` via `type __Sofi = (\n{text}\n);`.
/// Falls back once to renaming unquoted `function` keywords to `__func__` for `@type {function}`.
pub(crate) fn parse_type_in_arena<'a>(
    allocator: &'a Allocator,
    text: &str,
) -> Option<(&'a TSType<'a>, &'a str)> {
    let wrapped = allocator.alloc_str(&format!("type __Sofi = (\n{text}\n);"));
    if let Some(ty) = parse_alias_in_arena(allocator, wrapped) {
        return Some((ty, wrapped));
    }
    let renamed = allocator.alloc_str(&function_as_name(wrapped));
    let ty = parse_alias_in_arena(allocator, renamed)?;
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

pub(super) fn unparsed_analysis(text: &str) -> TypeAnalysis {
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
    let arena = scope.map(|s| s.declarations.parse_arena(&allocator));
    eval::analyze_type_in_arena(&allocator, arena.as_ref(), text, scope).ty
}

/// Single-pass analysis of a manifest `TypeText` (and at most once its fallback) in `allocator`.
pub(super) fn parse_typed_analysis_in<'a>(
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

/// `source` with every word `function` outside `'`, `"`, or `` ` `` string
/// literals replaced by `__func__` of equal byte length so spans stay exact.
pub(super) fn function_as_name(source: &str) -> String {
    let mut pos = 0usize;
    core::iter::from_fn(move || next_function_segment(source, &mut pos)).collect()
}

fn next_function_segment<'s>(source: &'s str, pos: &mut usize) -> Option<Cow<'s, str>> {
    let rest = source.get(*pos..).filter(|s| !s.is_empty())?;
    let Some(delim) = rest.chars().next().filter(|c| matches!(c, '\'' | '"' | '`')) else {
        let end = rest.find(['\'', '"', '`']).unwrap_or(rest.len());
        *pos += end;
        return Some(Cow::Owned(function_words_renamed(rest.get(..end).unwrap_or_default())));
    };
    let head = delim.len_utf8();
    let end = head + closing_quote(rest.get(head..).unwrap_or_default(), delim);
    *pos += end;
    Some(Cow::Borrowed(rest.get(..end).unwrap_or_default()))
}

fn closing_quote(rest: &str, delim: char) -> usize {
    rest.char_indices()
        .try_fold(false, |escaped, (i, c)| match (escaped, c) {
            (false, '\\') => core::ops::ControlFlow::Continue(true),
            (false, c) if c == delim => core::ops::ControlFlow::Break(i + c.len_utf8()),
            _ => core::ops::ControlFlow::Continue(false),
        })
        .break_value()
        .unwrap_or(rest.len())
}

/// `text` with each whole word `function` replaced by `__func__`.
pub(super) fn function_words_renamed(text: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let end = |at: usize| at + "function".len();
    let mut last = 0usize;
    let prefix: String = text
        .match_indices("function")
        .map(|(at, _)| at)
        .filter(|&at| {
            !text.get(..at).unwrap_or_default().ends_with(word)
                && !text.get(end(at)..).unwrap_or_default().starts_with(word)
        })
        .flat_map(|at| {
            let slice = text.get(last..at).unwrap_or_default();
            last = end(at);
            [slice, "__func__"]
        })
        .collect();
    format!("{prefix}{}", text.get(last..).unwrap_or_default())
}

/// The members of union `ty`, or `ty` itself when it is not a union.
pub(super) fn union_members<'a>(ty: &'a TSType<'a>) -> Vec<&'a TSType<'a>> {
    let ty = unparen(ty);
    if let TSType::TSUnionType(union) = ty { union.types.iter().collect() } else { vec![ty] }
}

pub(super) fn type_arguments<'a>(
    reference: &'a oxc_ast::ast::TSTypeReference<'a>,
) -> Vec<&'a TSType<'a>> {
    reference.type_arguments.iter().flat_map(|arguments| &arguments.params).collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use oxc_allocator::Allocator;

    use crate::{
        manifest::{
            cem,
            declarations::{self, Declarations},
        },
        model::{Nullish, TypeLookup},
    };

    use super::{function_as_name, parse_typed_analysis_in};

    #[rstest::rstest]
    #[case::double_containing_single(r#""a'b" | function"#, r#""a'b" | __func__"#)]
    #[case::single_containing_double(r#"'a"b' | function"#, r#"'a"b' | __func__"#)]
    #[case::escaped_single_quote(r"'a\'b' | function", r"'a\'b' | __func__")]
    #[case::template_containing_single("`a'b` | function", "`a'b` | __func__")]
    #[case::word_boundaries(
        r#""function" | function | myfunction"#,
        r#""function" | __func__ | myfunction"#
    )]
    fn function_as_name_tracks_quote_delimiters_and_escapes(
        #[case] input: &str,
        #[case] expected: &str,
    ) {
        assert_eq!(function_as_name(input), expected);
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
        let arena = package.parse_arena(&allocator);
        let scope = TypeLookup::new(&package, Path::new("a.d.ts"), &[]);
        let ty = cem::TypeText {
            text: text.to_owned(),
            fallback: fallback.map(str::to_owned),
            references: Vec::new(),
        };
        let analyzed = parse_typed_analysis_in(&allocator, Some(&arena), &ty, Some(&scope));
        assert_eq!(analyzed.only_nullish, expected_only_nullish);
        assert_eq!(analyzed.required_value, expected_required);
    }
}
