// style: legacy
//! Parses CEM `type.text` into a small TypeScript type tree through swc.

use std::path::{Path, PathBuf};

use swc_common::{BytePos, FileName, SourceMap, Spanned};
use swc_ecma_ast::{
    Decl,
    EsVersion,
    ModuleItem,
    Stmt,
    TsEntityName,
    TsFnOrConstructorType,
    TsKeywordTypeKind,
    TsLit,
    TsType,
    TsTypeOperatorOp,
    TsTypeRef,
    TsUnionOrIntersectionType,
};
use swc_ecma_parser::{Parser, StringInput, Syntax, TsSyntax, lexer::Lexer};

use super::{AttributeKind, AttributeType, Presence, UnionMember, attr_type::lower};
use crate::{declarations, manifest};

/// Where type names are looked up: a declaration file of the package and the
/// manifest's `type.references`.
#[derive(Debug)]
pub(crate) struct TypeLookup<'p> {
    package: &'p declarations::Declarations,
    file: PathBuf,
    references: &'p [manifest::Reference],
    /// The lookups that led here, when this scope reads an alias's text.
    chain: Option<&'p declarations::Chain<'p>>,
    reach: Reach,
}

/// How far a name the file does not import is looked up.
#[derive(Debug, Clone, Copy)]
enum Reach {
    /// Only the file and what it imports.
    File,
    /// Also every declaration of the package.
    Package,
}

impl<'p> TypeLookup<'p> {
    pub(crate) fn new(
        package: &'p declarations::Declarations,
        file: &Path,
        references: &'p [manifest::Reference],
    ) -> Self {
        Self {
            package,
            file: file.to_path_buf(),
            references,
            chain: None,
            reach: Reach::File,
        }
    }

    /// This scope, also finding names declared anywhere in the package.
    pub(super) fn anywhere(self) -> Self {
        Self {
            reach: Reach::Package,
            ..self
        }
    }

    /// The scope of the text that the lookup `chain` found in `file`.
    pub(crate) fn in_lookup(
        package: &'p declarations::Declarations,
        file: &Path,
        chain: &'p declarations::Chain<'p>,
    ) -> Self {
        Self {
            chain: Some(chain),
            ..Self::new(package, file, &[])
        }
    }

    /// The file to look `name` up in: its manifest reference, else this one.
    fn file(&self, name: &str) -> PathBuf {
        self.references
            .iter()
            .find(|reference| reference.name == name && reference.package.is_none())
            .and_then(|reference| reference.module.as_deref())
            .map_or_else(
                || self.file.clone(),
                |module| declarations::entry(&self.package.root, module),
            )
    }

    pub(super) fn lookup(
        &self,
        name: &str,
        arguments: &[String],
    ) -> Option<declarations::Resolved> {
        self.package
            .lookup(&self.file(name), name, arguments, self.chain)
            .or_else(|| match self.reach {
                Reach::File => None,
                Reach::Package => {
                    self.package.lookup_declared(name, arguments, self.chain)
                }
            })
    }

    pub(super) fn declares(&self, name: &str) -> bool {
        self.package.declares(&self.file(name), name, self.chain)
    }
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
pub(crate) fn parse_type(text: &str) -> AttributeType {
    parse_in(text, None)
}

/// Parses type text, resolving names through `scope`.
pub(crate) fn parse_in(text: &str, scope: Option<&TypeLookup<'_>>) -> AttributeType {
    with_type(text, |ty, source| lower(ty, source, scope)).unwrap_or_else(|| {
        AttributeType {
            kind: AttributeKind::Unknown(text.trim().to_owned()),
            presence: Presence::Required,
        }
    })
}

/// `ty.text`, or the analyzer's resolved fallback text when sofi cannot
/// model `ty.text`.
pub(super) fn parse_typed(
    ty: &manifest::TypeText,
    scope: Option<&TypeLookup<'_>>,
) -> AttributeType {
    let parsed = parse_in(&ty.text, scope);
    match &ty.fallback {
        Some(fallback) if matches!(parsed.kind, AttributeKind::Unknown(_)) => {
            let resolved = parse_in(fallback, scope);
            if matches!(resolved.kind, AttributeKind::Unknown(_)) {
                parsed
            } else {
                resolved
            }
        }
        _ => parsed,
    }
}

/// Runs `f` on the parsed type text and the source it was parsed from;
/// `None` when the text does not parse.
pub(super) fn with_type<R>(
    text: &str,
    f: impl FnOnce(&TsType, &str) -> R,
) -> Option<R> {
    let source = format!("{PREFIX}{text};");
    let ty =
        parse_alias(&source).or_else(|| parse_alias(&function_as_name(&source)))?;
    Some(f(&ty, &source))
}

/// The aliased type when `source` is exactly one `type` alias that parses
/// without errors.
pub(super) fn parse_alias(source: &str) -> Option<Box<TsType>> {
    let map = SourceMap::default();
    let file = map.new_source_file(FileName::Anon.into(), source.to_owned());
    let lexer = Lexer::new(
        Syntax::Typescript(TsSyntax::default()),
        EsVersion::default(),
        StringInput::from(&*file),
        None,
    );
    let mut parser = Parser::new_from(lexer);
    let mut body = parser.parse_module().ok()?.body;
    if !parser.take_errors().is_empty() {
        return None;
    }
    match (body.pop(), body.is_empty()) {
        (Some(ModuleItem::Stmt(Stmt::Decl(Decl::TsTypeAlias(alias)))), true) => {
            Some(alias.type_ann)
        }
        _ => None,
    }
}

/// `source` with every word `function` outside string literals, which
/// JSDoc-style texts use as a type and swc rejects as a keyword, replaced by a
/// name of the same length that no rule matches, so spans and texts stay those
/// of `source`.
pub(super) fn function_as_name(source: &str) -> String {
    // shortcut: a quote inside the other kind of quote toggles too; no fixture
    // has one
    source
        .split_inclusive(['\'', '"'])
        .scan(Quoting::Outside, |quoting, piece| {
            let text = match quoting {
                Quoting::Outside => function_words_renamed(piece),
                Quoting::Inside => piece.to_owned(),
            };
            if piece.ends_with(['\'', '"']) {
                *quoting = quoting.flipped();
            }
            Some(text)
        })
        .collect()
}

/// Whether a piece of a type text sits inside a string literal.
#[derive(Clone, Copy)]
pub(super) enum Quoting {
    Outside,
    Inside,
}

impl Quoting {
    fn flipped(self) -> Self {
        match self {
            Self::Outside => Self::Inside,
            Self::Inside => Self::Outside,
        }
    }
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
            (
                out + text.get(last..at).unwrap_or_default() + "__func__",
                end(at),
            )
        });
    out + text.get(last..).unwrap_or_default()
}

/// The members of union `ty`, or `ty` itself when it is not a union.
pub(super) fn union_members(ty: &TsType) -> Vec<&TsType> {
    let ty = unparen(ty);
    if let TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(
        union,
    )) = ty
    {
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
    resolved: &[Option<declarations::Resolved>],
) -> Option<Vec<UnionMember>> {
    let mut out: Vec<UnionMember> = Vec::new();
    for (member, found) in trees.iter().zip(resolved) {
        let members = match (member, found) {
            (_, Some((_, ty))) => match &ty.kind {
                AttributeKind::String => vec![UnionMember::String],
                AttributeKind::Number => vec![UnionMember::Number],
                AttributeKind::Boolean => vec![UnionMember::Boolean],
                AttributeKind::Union(members)
                | AttributeKind::Alias { members, .. } => members.clone(),
                AttributeKind::Json(_)
                | AttributeKind::JsOnly(_)
                | AttributeKind::Unknown(_) => return None,
            },
            (Type::StringLiteral(value), None) => {
                vec![UnionMember::StringLiteral {
                    value: value.clone(),
                    label: None,
                }]
            }
            (Type::NumberLiteral(value), None) => {
                vec![UnionMember::NumberLiteral {
                    text: format!("{value}"),
                    label: None,
                }]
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
        };
        for value in members {
            if !out.contains(&value) {
                out.push(value);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "other type nodes are their own unwrapped form"
)]
pub(super) fn unparen(ty: &TsType) -> &TsType {
    match ty {
        TsType::TsParenthesizedType(inner) => unparen(&inner.type_ann),
        TsType::TsTypeOperator(operator)
            if operator.op == TsTypeOperatorOp::ReadOnly =>
        {
            unparen(&operator.type_ann)
        }
        _ => ty,
    }
}

/// Pushes the members of `ty`, splicing parenthesised nested unions in.
pub(super) fn flatten_union<'b>(ty: &'b TsType, out: &mut Vec<&'b TsType>) {
    let ty = unparen(ty);
    if let TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(
        union,
    )) = ty
    {
        for member in &union.types {
            flatten_union(member, out);
        }
    } else {
        out.push(ty);
    }
}

/// The source text of `node`, parsed from `source` in a fresh `SourceMap`,
/// where the first file starts at position 1.
pub(super) fn text_of<'s>(node: &impl Spanned, source: &'s str) -> &'s str {
    let span = node.span();
    let offset = |pos: BytePos| usize::try_from(pos.0.saturating_sub(1)).ok();
    offset(span.lo)
        .zip(offset(span.hi))
        .and_then(|(lo, hi)| source.get(lo..hi))
        .unwrap_or_default()
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "type nodes sofi does not walk all become `Other`"
)]
pub(super) fn tree(ty: &TsType, source: &str) -> Type {
    match ty {
        TsType::TsKeywordType(keyword) => match keyword.kind {
            TsKeywordTypeKind::TsStringKeyword => Type::String,
            TsKeywordTypeKind::TsNumberKeyword => Type::Number,
            TsKeywordTypeKind::TsBooleanKeyword => Type::Boolean,
            TsKeywordTypeKind::TsNullKeyword => Type::Null,
            TsKeywordTypeKind::TsUndefinedKeyword => Type::Undefined,
            _ => Type::Other(text_of(ty, source).to_owned()),
        },
        TsType::TsLitType(literal) => match &literal.lit {
            TsLit::Str(value) => {
                Type::StringLiteral(value.value.to_string_lossy().into_owned())
            }
            TsLit::Number(value) => Type::NumberLiteral(value.value),
            TsLit::Bool(value) => Type::BooleanLiteral(value.value),
            _ => Type::Other(text_of(ty, source).to_owned()),
        },
        TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(
            union,
        )) => Type::Union(
            union
                .types
                .iter()
                .map(|member| tree(member, source))
                .collect(),
        ),
        TsType::TsParenthesizedType(_) | TsType::TsTypeOperator(_)
            if !std::ptr::eq(unparen(ty), ty) =>
        {
            tree(unparen(ty), source)
        }
        TsType::TsArrayType(array) => {
            Type::Array(Box::new(tree(&array.elem_type, source)))
        }
        TsType::TsTupleType(tuple) => Type::Tuple(
            tuple
                .elem_types
                .iter()
                .map(|element| {
                    if element.label.is_some()
                        || matches!(
                            &*element.ty,
                            TsType::TsOptionalType(_) | TsType::TsRestType(_)
                        )
                    {
                        Type::Other(text_of(element, source).to_owned())
                    } else {
                        tree(&element.ty, source)
                    }
                })
                .collect(),
        ),
        TsType::TsTypeLit(_) => Type::Object(text_of(ty, source).to_owned()),
        TsType::TsFnOrConstructorType(TsFnOrConstructorType::TsFnType(_)) => {
            Type::Function(text_of(ty, source).to_owned())
        }
        TsType::TsTypeRef(reference) => {
            let arguments: Vec<Type> = type_arguments(reference)
                .into_iter()
                .map(|argument| tree(argument, source))
                .collect();
            match (&reference.type_name, arguments.as_slice()) {
                (TsEntityName::Ident(name), [_])
                    if name.sym == "Array" || name.sym == "ReadonlyArray" =>
                {
                    Type::Array(Box::new(
                        arguments.into_iter().next().unwrap_or(Type::Undefined),
                    ))
                }
                (TsEntityName::Ident(name), []) if name.sym == "String" => Type::String,
                (TsEntityName::Ident(name), []) if name.sym == "Number" => Type::Number,
                (TsEntityName::Ident(name), []) if name.sym == "Boolean" => {
                    Type::Boolean
                }
                (name, _) => Type::Reference {
                    name: text_of(name, source).to_owned(),
                    arguments,
                },
            }
        }
        _ => Type::Other(text_of(ty, source).to_owned()),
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
                    Type::Reference {
                        name: "function".to_owned(),
                        arguments: Vec::new(),
                    },
                    Type::Null,
                ]),
            ),
            (
                "function | 'function'",
                Type::Union(vec![
                    Type::Reference {
                        name: "function".to_owned(),
                        arguments: Vec::new(),
                    },
                    Type::StringLiteral("function".to_owned()),
                ]),
            ),
            (
                "\n | 'a'\n | 'b'",
                Type::Union(vec![string(), Type::StringLiteral("b".to_owned())]),
            ),
            ("('a')", string()),
            ("string[]", Type::Array(Box::new(Type::String))),
            ("Array<string>", Type::Array(Box::new(Type::String))),
            (
                "string[] | undefined",
                Type::Union(vec![Type::Array(Box::new(Type::String)), Type::Undefined]),
            ),
            (
                "[string, number]",
                Type::Tuple(vec![Type::String, Type::Number]),
            ),
            ("{ a: string }", Type::Object("{ a: string }".to_owned())),
            (
                "Map<string, number>",
                Type::Reference {
                    name: "Map".to_owned(),
                    arguments: vec![Type::String, Type::Number],
                },
            ),
            (
                "(value: number) => string",
                Type::Function("(value: number) => string".to_owned()),
            ),
            ("keyof T", Type::Other("keyof T".to_owned())),
        ];
        for (text, expected) in cases {
            assert_eq!(tree_of(text), expected, "{text}");
        }
    }
}
