//! Parses CEM `type.text` with SWC for model lowering.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use swc_common::{BytePos, FileName, SourceMap, Spanned};
use swc_ecma_ast::{
    Decl, EsVersion, Module, ModuleItem, Stmt, TsEntityName, TsKeywordTypeKind, TsLit, TsType,
    TsTypeOperatorOp, TsTypeRef, TsUnionOrIntersectionType,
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

/// Facts a lowering step needs about one union arm. Structured shapes use the SWC node.
#[derive(Debug, PartialEq)]
pub(super) enum Arm<'s> {
    String,
    Number,
    Boolean,
    Null,
    Undefined,
    StringLiteral(&'s swc_ecma_ast::Str),
    NumberLiteral(f64),
    Reference(&'s str),
    Other,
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
        name == "Record" || !matches!(reference_arm(reference, source), Arm::Reference(_));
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
    arms: &[Arm<'_>],
    resolved: &[Option<declarations::ResolvedType>],
) -> Option<Vec<UnionMember>> {
    let out = arms.iter().zip(resolved).try_fold(Vec::new(), |out, (member, found)| {
        Some(member_values(member, found.as_ref())?.into_iter().fold(out, with_new_member))
    })?;
    (!out.is_empty()).then_some(out)
}

/// The union members one `member` stands for; `None` when it is not modelled.
fn member_values(
    member: &Arm<'_>,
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
        (Arm::StringLiteral(value), None) => {
            vec![UnionMember::StringLiteral {
                value: value.value.to_string_lossy().into_owned(),
                label: None,
            }]
        }
        (Arm::NumberLiteral(value), None) => {
            vec![UnionMember::NumberLiteral { text: format!("{value}"), label: None }]
        }
        (Arm::String, None) => vec![UnionMember::String],
        (Arm::Number, None) => vec![UnionMember::Number],
        (Arm::Boolean, None) => vec![UnionMember::Boolean],
        (Arm::Null | Arm::Undefined | Arm::Reference(_) | Arm::Other, None) => return None,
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

pub(super) fn arm<'s>(ty: &'s TsType, source: &'s str) -> Arm<'s> {
    match unparen(ty) {
        TsType::TsKeywordType(k) => match k.kind {
            TsKeywordTypeKind::TsStringKeyword => Arm::String,
            TsKeywordTypeKind::TsNumberKeyword => Arm::Number,
            TsKeywordTypeKind::TsBooleanKeyword => Arm::Boolean,
            TsKeywordTypeKind::TsNullKeyword => Arm::Null,
            TsKeywordTypeKind::TsUndefinedKeyword => Arm::Undefined,
            TsKeywordTypeKind::TsAnyKeyword
            | TsKeywordTypeKind::TsUnknownKeyword
            | TsKeywordTypeKind::TsObjectKeyword
            | TsKeywordTypeKind::TsBigIntKeyword
            | TsKeywordTypeKind::TsSymbolKeyword
            | TsKeywordTypeKind::TsVoidKeyword
            | TsKeywordTypeKind::TsNeverKeyword
            | TsKeywordTypeKind::TsIntrinsicKeyword => Arm::Other,
        },
        TsType::TsLitType(lit) => match &lit.lit {
            TsLit::Str(s) => Arm::StringLiteral(s),
            TsLit::Number(n) => Arm::NumberLiteral(n.value),
            TsLit::Bool(_) | TsLit::BigInt(_) | TsLit::Tpl(_) => Arm::Other,
        },
        TsType::TsTypeRef(reference) => reference_arm(reference, source),
        TsType::TsArrayType(_)
        | TsType::TsTupleType(_)
        | TsType::TsTypeLit(_)
        | TsType::TsThisType(_)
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
        | TsType::TsUnionOrIntersectionType(_) => Arm::Other,
    }
}

pub(super) fn reference_arm<'s>(reference: &TsTypeRef, source: &'s str) -> Arm<'s> {
    let arity = reference.type_params.as_ref().map(|params| params.params.len()).unwrap_or(0);
    match (&reference.type_name, arity) {
        (TsEntityName::Ident(name), 1) if name.sym == "Array" || name.sym == "ReadonlyArray" => {
            Arm::Other
        }
        (TsEntityName::Ident(name), 0) if name.sym == "String" => Arm::String,
        (TsEntityName::Ident(name), 0) if name.sym == "Number" => Arm::Number,
        (TsEntityName::Ident(name), 0) if name.sym == "Boolean" => Arm::Boolean,
        (name, _) => Arm::Reference(text_of(name, source)),
    }
}
