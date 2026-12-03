//! Parses CEM `type.text` into a small TypeScript type tree through swc.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use swc_common::{BytePos, FileName, SourceMap, Spanned};
use swc_ecma_ast::{
    Decl, EsVersion, Module, ModuleItem, Stmt, TsEntityName, TsFnOrConstructorType,
    TsKeywordTypeKind, TsLit, TsTupleElement, TsType, TsTypeOperatorOp, TsTypeRef,
    TsUnionOrIntersectionType,
};
use swc_ecma_parser::{Parser, StringInput, Syntax, TsSyntax, error::Error, lexer::Lexer};

use super::{
    Nullish, UnionMember, ValueKind, ValueType,
    value_type::{is_host, lower},
};
use crate::{manifest::cem, manifest::declarations};

/// Where type names are looked up: a declaration file of the package and the
/// manifest's `type.references`.
#[derive(Debug)]
pub(crate) struct TypeLookup<'p> {
    declarations: &'p declarations::Declarations,
    file: PathBuf,
    references: &'p [cem::Reference],
    /// The lookups that led here, when this scope reads an alias's text.
    chain: Option<&'p declarations::Chain<'p>>,
    range: LookupRange,
    bindings: BTreeMap<&'p str, declarations::Argument>,
}

/// How far a name the file does not import is looked up.
#[derive(Debug, Clone, Copy)]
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
            file: file.to_path_buf(),
            references,
            chain: None,
            range: LookupRange::File,
            bindings: BTreeMap::new(),
        }
    }

    /// This scope, also finding names declared anywhere in the package.
    pub(super) fn in_package(self) -> Self {
        Self { range: LookupRange::Package, ..self }
    }

    /// The scope of the text that the lookup `chain` found in `file`.
    pub(crate) fn in_lookup(
        declarations: &'p declarations::Declarations,
        file: &Path,
        chain: &'p declarations::Chain<'p>,
    ) -> Self {
        Self { chain: Some(chain), ..Self::new(declarations, file, &[]) }
    }

    /// The file whose public exports a local manifest reference names.
    fn referenced_file(&self, name: &str) -> Option<PathBuf> {
        self.references
            .iter()
            .find(|reference| reference.name == name && reference.package.is_none())
            .and_then(|reference| reference.module.as_deref())
            .map(|module| self.declarations.entry(module))
    }

    pub(crate) fn with_argument(mut self, name: &'p str, argument: declarations::Argument) -> Self {
        self.bindings.entry(name).or_insert(argument);
        self
    }

    pub(super) fn bound(&self, reference: &TsTypeRef) -> Option<&declarations::Argument> {
        match (&reference.type_name, &reference.type_params) {
            (TsEntityName::Ident(name), None) => self.bindings.get(&*name.sym),
            _ => None,
        }
    }

    pub(crate) fn argument(&self, text: &str) -> declarations::Argument {
        declarations::Argument { text: self.spelling(text), ty: parse_in(text, Some(self)) }
    }

    /// Expands parameter spellings in names and opaque text presented to callers.
    pub(crate) fn spelling(&self, text: &str) -> String {
        spelling(text, &self.bindings)
    }

    pub(crate) fn definition_scope<'a>(
        &'a self,
        link: &'a declarations::Chain<'a>,
    ) -> TypeLookup<'a> {
        TypeLookup::in_lookup(self.declarations, link.file, link)
    }

    pub(super) fn lookup(
        &self,
        name: &str,
        arguments: &[String],
    ) -> Option<declarations::ResolvedType> {
        let referenced = self.referenced_file(name);
        let file = referenced.as_deref().unwrap_or(&self.file);
        let link = declarations::Chain {
            file,
            name,
            arguments,
            parent: self.chain,
            namespace: declarations::Namespace::Lexical,
        };
        match referenced {
            Some(_) => self.declarations.lookup_exported(&link, self),
            None => self.declarations.lookup(&link, self).or_else(|| match self.range {
                LookupRange::File => None,
                LookupRange::Package => self.declarations.lookup_declared(&link, self),
            }),
        }
    }

    pub(super) fn declares(&self, name: &str) -> bool {
        match self.referenced_file(name) {
            Some(file) => self.declarations.declares_exported(&file, name, self.chain),
            None => self.declarations.declares(&self.file, name, self.chain),
        }
    }

    fn nullish_expansion(&self, name: &str, arguments: &[NullishExpansion]) -> NullishExpansion {
        let referenced = self.referenced_file(name);
        let file = referenced.as_deref().unwrap_or(&self.file);
        let link = declarations::Chain {
            file,
            name,
            arguments: &[],
            parent: self.chain,
            namespace: declarations::Namespace::Lexical,
        };
        match referenced {
            Some(_) => self.declarations.nullish_expansion_exported(&link, arguments),
            None => self.declarations.nullish_expansion(&link, arguments),
        }
    }
}

fn spelling(text: &str, bindings: &BTreeMap<&str, declarations::Argument>) -> String {
    if bindings.is_empty() {
        return text.to_owned();
    }
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let parts = std::iter::successors(Some(text), |rest| {
        let n = token_len(rest, word);
        rest.get(n..).filter(|rest| !rest.is_empty())
    });
    parts
        .map(|rest| {
            let n = token_len(rest, word);
            let token = rest.get(..n).unwrap_or_default();
            let after = rest.get(n..).unwrap_or_default().trim_start();
            let before = text.get(..text.len() - rest.len()).unwrap_or_default().trim_end();
            let member = after.starts_with(':') || after.starts_with("?:") || before.ends_with('.');
            bindings
                .get(token)
                .filter(|_| !member)
                .map(|arg| format!("({})", arg.text))
                .unwrap_or_else(|| token.to_owned())
        })
        .collect()
}

fn token_len(text: &str, word: impl Fn(char) -> bool) -> usize {
    let Some(first) = text.chars().next() else { return 0 };
    if matches!(first, '\'' | '"' | '`') {
        return quoted_len(text, first);
    }
    if word(first) {
        return text.find(|c| !word(c)).unwrap_or(text.len());
    }
    first.len_utf8()
}

fn quoted_len(text: &str, first: char) -> usize {
    text.char_indices()
        .skip(1)
        .scan(false, |escaped, (i, c)| {
            let closes = !*escaped && c == first;
            *escaped = !*escaped && c == '\\';
            Some(closes.then_some(i + c.len_utf8()))
        })
        .flatten()
        .next()
        .unwrap_or(text.len())
}

/// TypeScript type tree, as far as sofi walks it.
#[derive(Debug, PartialEq)]
pub(crate) enum Type {
    String,
    Number,
    Boolean,
    Null,
    Undefined,
    StringLiteral(String),
    NumberLiteral(f64),
    BooleanLiteral(bool),
    Union(Vec<Type>),
    /// `T[]` and `Array<T>`.
    Array(Box<Type>),
    Tuple(Vec<Type>),
    /// Object type literal; holds its source text.
    Object(String),
    Reference {
        name: String,
        arguments: Vec<Type>,
    },
    /// Function type; holds its source text.
    Function(String),
    /// Any other type; holds its source text.
    Other(String),
}

pub(super) const PREFIX: &str = "type __T = ";

/// Parses TypeScript type text such as `'a' | 'b' | undefined`.
#[cfg(test)]
pub(crate) fn parse_type(text: &str) -> ValueType {
    parse_in(text, None)
}

/// Parses type text, resolving names through `scope`.
pub(crate) fn parse_in(text: &str, scope: Option<&TypeLookup<'_>>) -> ValueType {
    with_type(text, |ty, source| lower(ty, source, scope)).unwrap_or_else(|| ValueType {
        kind: ValueKind::Unknown(text.trim().to_owned()),
        nullish: Nullish::Neither,
    })
}

/// Resolves the manifest type and records when it permits only nullish values.
pub(super) fn parse_typed(
    ty: &cem::TypeText,
    scope: Option<&TypeLookup<'_>>,
) -> (ValueType, Option<Nullish>) {
    let parsed = parse_in(&ty.text, scope);
    let declared = || nullish_expansion(&ty.text, scope, &BTreeMap::new());
    let declared_only = only_nullish(&parsed).filter(|_| declared() == NullishExpansion::Nullish);
    let Some(fallback) = ty.fallback.as_deref().filter(|_| parsed.kind.is_unknown()) else {
        return (parsed, declared_only);
    };
    let resolved = parse_in(fallback, scope);
    let nullish = parsed.nullish.union(resolved.nullish);
    let permits_fallback =
        || matches!(declared(), NullishExpansion::Nullish | NullishExpansion::Unresolved);
    let allowed = declared_only
        .or_else(|| only_nullish(&resolved).filter(|_| permits_fallback()).map(|_| nullish));
    let kind = if resolved.kind.is_unknown() { parsed.kind } else { resolved.kind };
    (ValueType { kind, nullish }, allowed)
}

fn only_nullish(ty: &ValueType) -> Option<Nullish> {
    (ty.nullish != Nullish::Neither && ty.kind.unmodelled() == Some("")).then_some(ty.nullish)
}

/// How much the declaration supports an exclusively nullish getter.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NullishExpansion {
    Nullish,
    /// A single unbound reference can take its type from the manifest expansion.
    Unresolved,
    /// Every non-nullish member is known to require a value.
    Concrete,
    Other,
}

pub(crate) fn nullish_expansion(
    text: &str,
    scope: Option<&TypeLookup<'_>>,
    bindings: &BTreeMap<&str, NullishExpansion>,
) -> NullishExpansion {
    if text.trim().is_empty() {
        return NullishExpansion::Unresolved;
    }
    with_type(text, |ty, source| classify(ty, source, scope, bindings))
        .unwrap_or(NullishExpansion::Other)
}

fn classify(
    ty: &TsType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
    bindings: &BTreeMap<&str, NullishExpansion>,
) -> NullishExpansion {
    flatten_union(ty).into_iter().fold(NullishExpansion::Nullish, |union, member| {
        let arm = member_expansion(member, source, scope, bindings);
        match (union, arm) {
            (NullishExpansion::Nullish, value) | (value, NullishExpansion::Nullish) => value,
            (NullishExpansion::Concrete, NullishExpansion::Concrete) => NullishExpansion::Concrete,
            _ => NullishExpansion::Other,
        }
    })
}

fn member_expansion(
    ty: &TsType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
    bindings: &BTreeMap<&str, NullishExpansion>,
) -> NullishExpansion {
    let TsType::TsTypeRef(reference) = ty else { return unnamed_expansion(ty) };
    let name = text_of(&reference.type_name, source);
    if let Some(value) = bindings.get(name) {
        return *value;
    }
    let builtin =
        name == "Record" || !matches!(reference_tree(reference, source), Type::Reference { .. });
    if is_host(ty, scope) || (builtin && !scope.is_some_and(|scope| scope.declares(name))) {
        return NullishExpansion::Concrete;
    }
    let Some(scope) = scope else { return NullishExpansion::Unresolved };
    let arguments: Vec<_> = type_arguments(reference)
        .into_iter()
        .map(|arg| classify(arg, source, Some(scope), bindings))
        .collect();
    scope.nullish_expansion(name, &arguments)
}

fn unnamed_expansion(ty: &TsType) -> NullishExpansion {
    use TsKeywordTypeKind as Keyword;

    let ty = unparen(ty);
    if let TsType::TsKeywordType(keyword) = ty {
        return match keyword.kind {
            Keyword::TsNullKeyword | Keyword::TsUndefinedKeyword => NullishExpansion::Nullish,
            Keyword::TsAnyKeyword
            | Keyword::TsUnknownKeyword
            | Keyword::TsVoidKeyword
            | Keyword::TsIntrinsicKeyword => NullishExpansion::Other,
            Keyword::TsStringKeyword
            | Keyword::TsBooleanKeyword
            | Keyword::TsNumberKeyword
            | Keyword::TsNeverKeyword
            | Keyword::TsObjectKeyword
            | Keyword::TsBigIntKeyword
            | Keyword::TsSymbolKeyword => NullishExpansion::Concrete,
        };
    }
    matches!(
        ty,
        TsType::TsLitType(_)
            | TsType::TsArrayType(_)
            | TsType::TsTupleType(_)
            | TsType::TsTypeLit(_)
            | TsType::TsFnOrConstructorType(_)
    )
    .then_some(NullishExpansion::Concrete)
    .unwrap_or(NullishExpansion::Other)
}

/// Runs `f` on the parsed type text and the source it was parsed from;
/// `None` when the text does not parse.
pub(super) fn with_type<R>(text: &str, f: impl FnOnce(&TsType, &str) -> R) -> Option<R> {
    let source = format!("{PREFIX}{text};");
    let ty = parse_alias(&source).or_else(|| parse_alias(&function_as_name(&source)))?;
    Some(f(&ty, &source))
}

/// The aliased type when `source` is exactly one `type` alias that parses
/// without errors.
pub(super) fn parse_alias(source: &str) -> Option<Box<TsType>> {
    let (module, errors) = parse_module(source, false)?;
    if !errors.is_empty() {
        return None;
    }
    match <[ModuleItem; 1]>::try_from(module.body) {
        Ok([ModuleItem::Stmt(Stmt::Decl(Decl::TsTypeAlias(alias)))]) => Some(alias.type_ann),
        _ => None,
    }
}

/// The module `source` parses to (a declaration file when `dts`) and the
/// errors the parser recovered from; `None` when it does not parse. Spans
/// start at position 1: the map is fresh.
pub(crate) fn parse_module(source: &str, dts: bool) -> Option<(Module, Vec<Error>)> {
    let map = SourceMap::default();
    let file = map.new_source_file(FileName::Anon.into(), source.to_owned());
    let lexer = Lexer::new(
        Syntax::Typescript(TsSyntax { dts, ..TsSyntax::default() }),
        EsVersion::default(),
        StringInput::from(&*file),
        None,
    );
    let parser = &mut Parser::new_from(lexer);
    let module = parser.parse_module().ok()?;
    Some((module, parser.take_errors()))
}

/// `source` with every word `function` outside string literals, which
/// JSDoc-style texts use as a type and swc rejects as a keyword, replaced by a
/// name of the same length that no rule matches, so spans and texts stay those
/// of `source`.
pub(super) fn function_as_name(source: &str) -> String {
    // shortcut: a quote inside the other kind of quote toggles too; no fixture
    // has one
    // Every piece but the last ends at a quote, so odd pieces are inside one.
    source
        .split_inclusive(['\'', '"'])
        .enumerate()
        .map(|(index, piece)| match index % 2 {
            0 => function_words_renamed(piece),
            _ => piece.to_owned(),
        })
        .collect()
}

/// `text` with each whole word `function` replaced by `__func__`.
pub(super) fn function_words_renamed(text: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let end = |at: usize| at + "function".len();
    let (out, last) = text
        .match_indices("function")
        .map(|(at, _)| at)
        .filter(|&at| {
            !text.get(..at).unwrap_or_default().ends_with(word)
                && !text.get(end(at)..).unwrap_or_default().starts_with(word)
        })
        .fold((String::new(), 0), |(out, last), at| {
            (format!("{out}{}__func__", text.get(last..at).unwrap_or_default()), end(at))
        });
    format!("{out}{}", text.get(last..).unwrap_or_default())
}

/// The members of union `ty`, or `ty` itself when it is not a union.
pub(super) fn union_members(ty: &TsType) -> Vec<&TsType> {
    let ty = unparen(ty);
    if let TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(union)) = ty {
        union.types.iter().map(|member| &**member).collect()
    } else {
        vec![ty]
    }
}

pub(super) fn type_arguments(reference: &TsTypeRef) -> Vec<&TsType> {
    reference
        .type_params
        .iter()
        .flat_map(|arguments| &arguments.params)
        .map(|argument| &**argument)
        .collect()
}

/// Union members, with resolved names spliced in; `None` when any member is
/// not modelled.
pub(super) fn union(
    trees: &[Type],
    resolved: &[Option<declarations::ResolvedType>],
) -> Option<Vec<UnionMember>> {
    let out = trees.iter().zip(resolved).try_fold(Vec::new(), |out, (member, found)| {
        Some(member_values(member, found.as_ref())?.into_iter().fold(out, with_new_member))
    })?;
    (!out.is_empty()).then_some(out)
}

/// The union members one `member` stands for; `None` when it is not modelled.
fn member_values(
    member: &Type,
    found: Option<&declarations::ResolvedType>,
) -> Option<Vec<UnionMember>> {
    Some(match (member, found) {
        (_, Some((_, ty))) => match &ty.kind {
            ValueKind::String => vec![UnionMember::String],
            ValueKind::Number => vec![UnionMember::Number],
            ValueKind::Boolean => vec![UnionMember::Boolean],
            ValueKind::Union(members) | ValueKind::Alias { members, .. } => members.clone(),
            ValueKind::Json(_) | ValueKind::JsOnly(_) | ValueKind::Unknown(_) => {
                return None;
            }
        },
        (Type::StringLiteral(value), None) => {
            vec![UnionMember::StringLiteral { value: value.clone(), label: None }]
        }
        (Type::NumberLiteral(value), None) => {
            vec![UnionMember::NumberLiteral { text: format!("{value}"), label: None }]
        }
        (Type::String, None) => vec![UnionMember::String],
        (Type::Number, None) => vec![UnionMember::Number],
        (Type::Boolean, None) => vec![UnionMember::Boolean],
        (
            Type::Null
            | Type::Undefined
            | Type::BooleanLiteral(_)
            | Type::Union(_)
            | Type::Array(_)
            | Type::Tuple(_)
            | Type::Object(_)
            | Type::Reference { .. }
            | Type::Function(_)
            | Type::Other(_),
            None,
        ) => return None,
    })
}

/// `out` with `value` appended unless it is already there.
fn with_new_member(out: Vec<UnionMember>, value: UnionMember) -> Vec<UnionMember> {
    if out.contains(&value) { out } else { out.into_iter().chain([value]).collect() }
}

pub(super) fn unparen(ty: &TsType) -> &TsType {
    if let TsType::TsParenthesizedType(inner) = ty {
        unparen(&inner.type_ann)
    } else if let TsType::TsTypeOperator(operator) = ty
        && operator.op == TsTypeOperatorOp::ReadOnly
    {
        unparen(&operator.type_ann)
    } else {
        ty
    }
}

/// The members of `ty`, splicing parenthesised nested unions in.
pub(super) fn flatten_union(ty: &TsType) -> Vec<&TsType> {
    let ty = unparen(ty);
    if let TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(union)) = ty {
        union.types.iter().flat_map(|member| flatten_union(member)).collect()
    } else {
        vec![ty]
    }
}

/// The source text of `node`, parsed from `source` in a fresh `SourceMap`,
/// where the first file starts at position 1.
pub(crate) fn text_of<'s>(node: &impl Spanned, source: &'s str) -> &'s str {
    let span = node.span();
    let offset = |pos: BytePos| usize::try_from(pos.0.saturating_sub(1)).ok();
    offset(span.lo).zip(offset(span.hi)).and_then(|(lo, hi)| source.get(lo..hi)).unwrap_or_default()
}

pub(super) fn tree(ty: &TsType, source: &str) -> Type {
    match ty {
        TsType::TsKeywordType(keyword) => match keyword.kind {
            TsKeywordTypeKind::TsStringKeyword => Type::String,
            TsKeywordTypeKind::TsNumberKeyword => Type::Number,
            TsKeywordTypeKind::TsBooleanKeyword => Type::Boolean,
            TsKeywordTypeKind::TsNullKeyword => Type::Null,
            TsKeywordTypeKind::TsUndefinedKeyword => Type::Undefined,
            TsKeywordTypeKind::TsAnyKeyword
            | TsKeywordTypeKind::TsUnknownKeyword
            | TsKeywordTypeKind::TsObjectKeyword
            | TsKeywordTypeKind::TsBigIntKeyword
            | TsKeywordTypeKind::TsSymbolKeyword
            | TsKeywordTypeKind::TsVoidKeyword
            | TsKeywordTypeKind::TsNeverKeyword
            | TsKeywordTypeKind::TsIntrinsicKeyword => Type::Other(text_of(ty, source).to_owned()),
        },
        TsType::TsLitType(literal) => match &literal.lit {
            TsLit::Str(value) => Type::StringLiteral(value.value.to_string_lossy().into_owned()),
            TsLit::Number(value) => Type::NumberLiteral(value.value),
            TsLit::Bool(value) => Type::BooleanLiteral(value.value),
            TsLit::BigInt(_) | TsLit::Tpl(_) => Type::Other(text_of(ty, source).to_owned()),
        },
        TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(union)) => {
            Type::Union(union.types.iter().map(|member| tree(member, source)).collect())
        }
        TsType::TsParenthesizedType(_) | TsType::TsTypeOperator(_)
            if !std::ptr::eq(unparen(ty), ty) =>
        {
            tree(unparen(ty), source)
        }
        TsType::TsArrayType(array) => Type::Array(Box::new(tree(&array.elem_type, source))),
        TsType::TsTupleType(tuple) => Type::Tuple(
            tuple.elem_types.iter().map(|element| tuple_element(element, source)).collect(),
        ),
        TsType::TsTypeLit(_) => Type::Object(text_of(ty, source).to_owned()),
        TsType::TsFnOrConstructorType(TsFnOrConstructorType::TsFnType(_)) => {
            Type::Function(text_of(ty, source).to_owned())
        }
        TsType::TsTypeRef(reference) => reference_tree(reference, source),
        TsType::TsThisType(_)
        | TsType::TsTypeQuery(_)
        | TsType::TsOptionalType(_)
        | TsType::TsRestType(_)
        | TsType::TsConditionalType(_)
        | TsType::TsInferType(_)
        | TsType::TsIndexedAccessType(_)
        | TsType::TsMappedType(_)
        | TsType::TsTypePredicate(_)
        | TsType::TsImportType(_)
        | TsType::TsParenthesizedType(_)
        | TsType::TsTypeOperator(_)
        | TsType::TsFnOrConstructorType(_)
        | TsType::TsUnionOrIntersectionType(_) => Type::Other(text_of(ty, source).to_owned()),
    }
}

/// A tuple element; labelled, optional and rest elements stay text.
fn tuple_element(element: &TsTupleElement, source: &str) -> Type {
    if element.label.is_some()
        || matches!(&*element.ty, TsType::TsOptionalType(_) | TsType::TsRestType(_))
    {
        Type::Other(text_of(element, source).to_owned())
    } else {
        tree(&element.ty, source)
    }
}

/// A type reference: arrays and boxed primitives, or a named reference.
fn reference_tree(reference: &TsTypeRef, source: &str) -> Type {
    let arguments: Vec<Type> =
        type_arguments(reference).into_iter().map(|argument| tree(argument, source)).collect();
    match (&reference.type_name, arguments.as_slice()) {
        (TsEntityName::Ident(name), [_]) if name.sym == "Array" || name.sym == "ReadonlyArray" => {
            Type::Array(Box::new(arguments.into_iter().next().unwrap_or(Type::Undefined)))
        }
        (TsEntityName::Ident(name), []) if name.sym == "String" => Type::String,
        (TsEntityName::Ident(name), []) if name.sym == "Number" => Type::Number,
        (TsEntityName::Ident(name), []) if name.sym == "Boolean" => Type::Boolean,
        (name, _) => Type::Reference { name: text_of(name, source).to_owned(), arguments },
    }
}

#[cfg(test)]
mod tests {
    use super::{Type, tree, with_type};

    fn tree_of(text: &str) -> Type {
        with_type(text, tree).unwrap_or_else(|| Type::Other(String::new()))
    }

    #[test]
    fn builds_type_tree() {
        let string = || Type::StringLiteral("a".to_owned());
        let cases = [
            ("string", Type::String),
            ("number", Type::Number),
            ("boolean", Type::Boolean),
            ("null", Type::Null),
            ("undefined", Type::Undefined),
            ("'a'", string()),
            ("1.5", Type::NumberLiteral(1.5)),
            ("true", Type::BooleanLiteral(true)),
            ("-2", Type::NumberLiteral(-2.0)),
            (
                "function | null",
                Type::Union(vec![
                    Type::Reference { name: "function".to_owned(), arguments: Vec::new() },
                    Type::Null,
                ]),
            ),
            (
                "function | 'function'",
                Type::Union(vec![
                    Type::Reference { name: "function".to_owned(), arguments: Vec::new() },
                    Type::StringLiteral("function".to_owned()),
                ]),
            ),
            ("\n | 'a'\n | 'b'", Type::Union(vec![string(), Type::StringLiteral("b".to_owned())])),
            ("('a')", string()),
            ("string[]", Type::Array(Box::new(Type::String))),
            ("Array<string>", Type::Array(Box::new(Type::String))),
            (
                "string[] | undefined",
                Type::Union(vec![Type::Array(Box::new(Type::String)), Type::Undefined]),
            ),
            ("[string, number]", Type::Tuple(vec![Type::String, Type::Number])),
            ("{ a: string }", Type::Object("{ a: string }".to_owned())),
            (
                "Map<string, number>",
                Type::Reference {
                    name: "Map".to_owned(),
                    arguments: vec![Type::String, Type::Number],
                },
            ),
            ("(value: number) => string", Type::Function("(value: number) => string".to_owned())),
            ("keyof T", Type::Other("keyof T".to_owned())),
        ];
        let actual = cases.iter().map(|(text, _)| tree_of(text)).collect::<Vec<_>>();
        let expected = cases.into_iter().map(|(_, tree)| tree).collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }
}
