//! Host-type partitioning and union-arm helpers over Oxc TypeScript AST nodes.

use core::fmt::Write as _;

use oxc_ast::ast::{TSType, TSTypeName, TSTypeReference};
use oxc_span::GetSpan;

use crate::model::{
    HostKind,
    typescript::{TypeLookup, type_arguments, union_members, unparen},
};

/// Partitions a type's top-level union members into `(host_arms, rest_arms)`.
pub(in crate::model) fn split_host_arms<'a>(
    ty: &'a TSType<'a>,
    scope: Option<&TypeLookup<'_>>,
) -> (Vec<&'a TSType<'a>>, Vec<&'a TSType<'a>>) {
    union_members(ty).into_iter().partition(|member| is_host(member, scope))
}

/// Whether `ty` has at least one host union arm.
pub(in crate::model) fn has_host_member<'a>(
    ty: &'a TSType<'a>,
    scope: Option<&TypeLookup<'_>>,
) -> bool {
    union_members(ty).into_iter().any(|member| is_host(member, scope))
}

/// The source texts of `types` joined as a TS union.
pub(in crate::model) fn union_text<'a>(types: &[&'a TSType<'a>], source: &str) -> String {
    let mut output = String::new();
    let () = write_separated(&mut output, types, " | ", |out, member| {
        out.write_str(member.span().source_text(source))
    })
    .unwrap_or(());
    output
}

pub(in crate::model) fn write_separated<T>(
    out: &mut String,
    items: &[T],
    separator: &str,
    mut write_item: impl FnMut(&mut String, &T) -> core::fmt::Result,
) -> core::fmt::Result {
    let Some((first, rest)) = items.split_first() else { return Ok(()) };
    write_item(out, first)?;
    rest.iter().try_for_each(|item| {
        out.write_str(separator)?;
        write_item(out, item)
    })
}

/// Whether `ty` only exists in JS: DOM and built-in objects, promises,
/// functions, and arrays of them. A name the package declares itself is not
/// a host type.
pub(in crate::model) fn is_host<'a>(ty: &'a TSType<'a>, scope: Option<&TypeLookup<'_>>) -> bool {
    host_kind(ty, scope).is_some()
}

pub(in crate::model) fn host_kind<'a>(
    ty: &'a TSType<'a>,
    scope: Option<&TypeLookup<'_>>,
) -> Option<HostKind> {
    let ty = unparen(ty);
    if matches!(ty, TSType::TSFunctionType(_) | TSType::TSConstructorType(_)) {
        Some(HostKind::Function)
    } else if let TSType::TSArrayType(array) = ty {
        is_host(&array.element_type, scope).then_some(HostKind::Opaque)
    } else if let TSType::TSTypeReference(reference) = ty {
        host_reference(reference, scope)
    } else {
        None
    }
}

pub(in crate::model) fn host_reference<'a>(
    reference: &'a TSTypeReference<'a>,
    scope: Option<&TypeLookup<'_>>,
) -> Option<HostKind> {
    let TSTypeName::IdentifierReference(id) = &reference.type_name else {
        return None;
    };
    let name = id.name.as_str();
    if scope.is_some_and(|scope| scope.declares(name)) {
        return None;
    }
    host_name_kind(name, type_arguments(reference), scope)
}

pub(in crate::model) fn host_name_kind<'a>(
    name: &str,
    params: &'a [TSType<'a>],
    scope: Option<&TypeLookup<'_>>,
) -> Option<HostKind> {
    match (name, params) {
        ("Array" | "ReadonlyArray", [element]) => {
            is_host(element, scope).then_some(HostKind::Opaque)
        }
        ("Function" | "function", []) => Some(HostKind::Function),
        ("Element", []) => Some(HostKind::Element),
        ("Date", []) => Some(HostKind::Date),
        (
            "Node" | "Event" | "File" | "Blob" | "Promise" | "Map" | "Set" | "RegExp" | "Function"
            | "Element" | "Date" | "Uint8Array" | "Int8Array" | "Uint16Array" | "Int16Array"
            | "Uint32Array" | "Int32Array" | "Float32Array" | "Float64Array" | "Uint8ClampedArray"
            | "BigInt64Array" | "BigUint64Array" | "ArrayBuffer" | "SharedArrayBuffer" | "DataView",
            _,
        ) => Some(HostKind::Opaque),
        _ if name.starts_with("HTML") && name.ends_with("Element") => Some(HostKind::Opaque),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::model::{
        Field, HostKind, HostValue, JsonShape, Nullish, Presence, UnionMember, ValueKind,
        ValueType, typescript::parse_type,
    };

    fn lit(values: &[&str]) -> ValueKind {
        ValueKind::Union(
            values
                .iter()
                .map(|v| UnionMember::StringLiteral { value: (*v).to_owned(), label: None })
                .collect(),
        )
    }

    #[test]
    fn lowers_type_text() {
        let num = |text: &str| UnionMember::NumberLiteral { text: text.to_owned(), label: None };
        let s = |text: &str| UnionMember::StringLiteral { value: text.to_owned(), label: None };
        let unknown = |text: &str| ValueKind::Unknown(text.to_owned());
        let cases = [
            ("string", ValueKind::String, Nullish::Neither),
            ("number", ValueKind::Number, Nullish::Neither),
            ("boolean", ValueKind::Boolean, Nullish::Neither),
            ("string | undefined", ValueKind::String, Nullish::Undefined),
            ("number | null", ValueKind::Number, Nullish::Null),
            ("(string)", ValueKind::String, Nullish::Neither),
            ("'a' | 'b'", lit(&["a", "b"]), Nullish::Neither),
            ("\n | 'a'\n | 'b'", lit(&["a", "b"]), Nullish::Neither),
            ("\"x\" | 'y' | undefined", lit(&["x", "y"]), Nullish::Undefined),
            (
                "HTMLElement | undefined",
                ValueKind::JsOnly(HostValue {
                    kind: HostKind::Opaque,
                    text: "HTMLElement".to_owned(),
                }),
                Nullish::Undefined,
            ),
            (
                "1 | 2.5 | -3",
                ValueKind::Union(vec![num("1"), num("2.5"), num("-3")]),
                Nullish::Neither,
            ),
            (
                "number | 'any'",
                ValueKind::Union(vec![UnionMember::Number, s("any")]),
                Nullish::Neither,
            ),
            (
                "string | number | undefined",
                ValueKind::Union(vec![UnionMember::String, UnionMember::Number]),
                Nullish::Undefined,
            ),
            (
                "'_self' | '_blank' | string",
                ValueKind::Union(vec![s("_self"), s("_blank"), UnionMember::String]),
                Nullish::Neither,
            ),
            ("string | 'a'", ValueKind::Union(vec![UnionMember::String, s("a")]), Nullish::Neither),
            (
                "boolean | null | 1",
                ValueKind::Union(vec![UnionMember::Boolean, num("1")]),
                Nullish::Null,
            ),
            ("'a' | Date", unknown("'a' | Date"), Nullish::Neither),
            ("undefined", unknown(""), Nullish::Undefined),
            ("String", ValueKind::String, Nullish::Neither),
            ("Number | undefined", ValueKind::Number, Nullish::Undefined),
            ("Boolean", ValueKind::Boolean, Nullish::Neither),
            (
                "string[] | undefined",
                ValueKind::Json(JsonShape::Array(Box::new(JsonShape::String))),
                Nullish::Undefined,
            ),
            ("'a' |", unknown("'a' |"), Nullish::Neither),
        ];
        let actual = cases.iter().map(|(text, ..)| parse_type(text)).collect::<Vec<_>>();
        let expected = cases
            .into_iter()
            .map(|(_, kind, nullish)| ValueType { kind, nullish })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }

    #[test]
    fn lowers_json_shapes() {
        let json = |shape: JsonShape| ValueKind::Json(shape);
        let array = |shape: JsonShape| JsonShape::Array(Box::new(shape));
        let literals = JsonShape::Union {
            name: None,
            members: vec![
                UnionMember::StringLiteral { value: "a".to_owned(), label: None },
                UnionMember::StringLiteral { value: "b".to_owned(), label: None },
            ],
        };
        let cases = [
            ("Array<number>", json(array(JsonShape::Number))),
            ("ReadonlyArray<boolean>", json(array(JsonShape::Boolean))),
            ("string[][]", json(array(array(JsonShape::String)))),
            ("('a' | 'b')[]", json(array(literals))),
            (
                "[string, number]",
                json(JsonShape::Tuple(vec![
                    (JsonShape::String, Presence::Required),
                    (JsonShape::Number, Presence::Required),
                ])),
            ),
            (
                "[string, number?]",
                json(JsonShape::Tuple(vec![
                    (JsonShape::String, Presence::Required),
                    (JsonShape::Number, Presence::Optional),
                ])),
            ),
            (
                "[string, ...number[]]",
                json(JsonShape::Rest {
                    first: Box::new(JsonShape::String),
                    rest: Box::new(JsonShape::Number),
                }),
            ),
            ("string | string[]", json(JsonShape::OneOrMany(Box::new(JsonShape::String)))),
            ("number[] | number", json(JsonShape::OneOrMany(Box::new(JsonShape::Number)))),
            ("Record<string, number>", json(JsonShape::Map(Box::new(JsonShape::Number)))),
            ("Record<'a' | 'b', string>", json(JsonShape::Map(Box::new(JsonShape::String)))),
            ("{ [key: string]: boolean }", json(JsonShape::Map(Box::new(JsonShape::Boolean)))),
            ("{ [key: number]: string }", json(JsonShape::Map(Box::new(JsonShape::String)))),
            ("Boolean[]", json(array(JsonShape::Boolean))),
            ("readonly string[]", json(array(JsonShape::String))),
        ];
        let actual = cases.iter().map(|(text, _)| parse_type(text)).collect::<Vec<_>>();
        let expected = cases
            .into_iter()
            .map(|(_, kind)| ValueType { kind, nullish: Nullish::Neither })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }

    #[test]
    fn lowers_json_objects_and_js_only_types() {
        let json = |shape: JsonShape| ValueKind::Json(shape);
        let array = |shape: JsonShape| JsonShape::Array(Box::new(shape));
        let field = |name: &str, shape: JsonShape, presence: Presence| Field {
            name: name.to_owned(),
            shape,
            presence,
        };
        let literals = JsonShape::Union {
            name: None,
            members: vec![
                UnionMember::StringLiteral { value: "a".to_owned(), label: None },
                UnionMember::StringLiteral { value: "b".to_owned(), label: None },
            ],
        };
        let cases = [
            (
                "{ a: string; 'b-c'?: number; d: boolean | null }",
                json(JsonShape::Object {
                    name: None,
                    fields: vec![
                        field("a", JsonShape::String, Presence::Required),
                        field("b-c", JsonShape::Number, Presence::Optional),
                        field("d", JsonShape::Boolean, Presence::Optional),
                    ],
                    dropped: Vec::new(),
                }),
            ),
            (
                "Array<{ id: string; tags?: ('a' | 'b')[] }>",
                json(array(JsonShape::Object {
                    name: None,
                    fields: vec![
                        field("id", JsonShape::String, Presence::Required),
                        field("tags", array(literals), Presence::Optional),
                    ],
                    dropped: Vec::new(),
                })),
            ),
            (
                "{ a: readonly number[] }",
                json(JsonShape::Object {
                    name: None,
                    fields: vec![field("a", array(JsonShape::Number), Presence::Required)],
                    dropped: Vec::new(),
                }),
            ),
            (
                "Element[]",
                ValueKind::JsOnly(HostValue {
                    kind: HostKind::Opaque,
                    text: "Element[]".to_owned(),
                }),
            ),
            (
                "() => void",
                ValueKind::JsOnly(HostValue {
                    kind: HostKind::Function,
                    text: "() => void".to_owned(),
                }),
            ),
            (
                "Promise<void> | HTMLInputElement",
                ValueKind::JsOnly(HostValue {
                    kind: HostKind::Opaque,
                    text: "Promise<void> | HTMLInputElement".to_owned(),
                }),
            ),
            (
                "Array<Date>",
                ValueKind::JsOnly(HostValue {
                    kind: HostKind::Opaque,
                    text: "Array<Date>".to_owned(),
                }),
            ),
            ("{ f(): void }", ValueKind::Unknown("{ f(): void }".to_owned())),
            (
                "{ a: string; f(): void; g?: () => void }",
                json(JsonShape::Object {
                    name: None,
                    fields: vec![field("a", JsonShape::String, Presence::Required)],
                    dropped: vec!["f".to_owned(), "g".to_owned()],
                }),
            ),
            ("[...string[], number]", ValueKind::Unknown("[...string[], number]".to_owned())),
            ("string | number[]", ValueKind::Unknown("string | number[]".to_owned())),
        ];
        let actual = cases.iter().map(|(text, _)| parse_type(text)).collect::<Vec<_>>();
        let expected = cases
            .into_iter()
            .map(|(_, kind)| ValueType { kind, nullish: Nullish::Neither })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }

    #[rstest::rstest]
    #[case::double_quote_before_function_and_undefined(
        r#""a'b" | function | undefined"#,
        ValueKind::Unknown(r#""a'b" | function"#.to_owned()),
        Nullish::Undefined,
    )]
    #[case::escaped_single_before_function_and_undefined(
        r"'a\'b' | function | undefined",
        ValueKind::Unknown(r"'a\'b' | function".to_owned()),
        Nullish::Undefined,
    )]
    #[case::readonly_tuple(
        "readonly [string, number]",
        ValueKind::Json(JsonShape::Tuple(vec![
            (JsonShape::String, Presence::Required),
            (JsonShape::Number, Presence::Required),
        ])),
        Nullish::Neither,
    )]
    #[case::direct_conditional_true(
        "'a' extends string ? number : boolean",
        ValueKind::Number,
        Nullish::Neither
    )]
    #[case::direct_conditional_false(
        "'a' extends number ? string : boolean",
        ValueKind::Boolean,
        Nullish::Neither
    )]
    fn lowers_quote_parity_readonly_and_direct_conditionals(
        #[case] input: &str,
        #[case] kind: ValueKind,
        #[case] nullish: Nullish,
    ) {
        assert_eq!(parse_type(input), ValueType { kind, nullish });
    }

    #[rstest::rstest]
    #[case::rest_tuple_spread(
        "List<[string, number]>",
        ValueType {
            kind: ValueKind::Json(JsonShape::Tuple(vec![
                (JsonShape::String, Presence::Required),
                (JsonShape::Number, Presence::Required),
            ])),
            nullish: Nullish::Neither,
        },
    )]
    #[case::rest_array_spread(
        "List<string[]>",
        ValueType {
            kind: ValueKind::Json(JsonShape::Array(Box::new(JsonShape::String))),
            nullish: Nullish::Neither,
        },
    )]
    #[case::tail_rest_tuple(
        "Tail<number, [string, boolean]>",
        ValueType {
            kind: ValueKind::Json(JsonShape::Tuple(vec![
                (JsonShape::Number, Presence::Required),
                (JsonShape::String, Presence::Required),
                (JsonShape::Boolean, Presence::Required),
            ])),
            nullish: Nullish::Neither,
        },
    )]
    #[case::non_null_conditional(
        "NonNull<string | null | undefined>",
        ValueType { kind: ValueKind::String, nullish: Nullish::Neither },
    )]
    #[case::non_null_union_literals(
        "NonNull<'a' | 'b' | null>",
        ValueType {
            kind: ValueKind::Alias {
                name: "NonNullABNull".to_owned(),
                members: vec![
                    UnionMember::StringLiteral { value: "a".to_owned(), label: None },
                    UnionMember::StringLiteral { value: "b".to_owned(), label: None },
                ],
            },
            nullish: Nullish::Neither,
        },
    )]
    #[case::non_null_union_with_never_arm(
        "string | NonNull<null>",
        ValueType { kind: ValueKind::String, nullish: Nullish::Neither },
    )]
    fn lowers_generic_rest_tuples_and_conditionals(
        #[case] expr: &str,
        #[case] expected: ValueType,
    ) {
        use std::path::Path;

        use crate::manifest::declarations::{self, Declarations};
        use crate::model::typescript::{TypeLookup, parse_in};

        let defs = declarations::parse(
            "type List<T> = [...T];
             type Tail<H, T> = [H, ...T];
             type NonNull<T> = T extends null | undefined ? never : T;",
            |_| declarations::Resolution::Nowhere(None),
        );
        let package =
            Declarations::new(Path::new("").into(), [("a.d.ts".into(), defs)].into(), None, None);
        let scope = TypeLookup::new(&package, Path::new("a.d.ts"), &[]);
        assert_eq!(parse_in(expr, Some(&scope)), expected);
    }

    #[rstest::rstest]
    #[case::direct("declare const first: typeof first;")]
    #[case::mutual("declare const first: typeof second; declare const second: typeof first;")]
    fn cyclic_typeof_is_unknown(#[case] values: &str) {
        let dts = format!("{values} export type Selection = typeof first;");
        assert_eq!(
            parse_dts("a.d.ts", &dts, "Selection").kind,
            ValueKind::Unknown("Selection".into())
        );
    }

    fn parse_dts(file: &str, dts: &str, expr: &str) -> ValueType {
        use std::path::Path;

        use crate::manifest::declarations::{self, Declarations};
        use crate::model::typescript::{TypeLookup, parse_in};

        let defs = declarations::parse(dts, |_| declarations::Resolution::Nowhere(None));
        let package =
            Declarations::new(Path::new("").into(), [(file.into(), defs)].into(), None, None);
        let scope = TypeLookup::new(&package, Path::new(file), &[]);
        parse_in(expr, Some(&scope))
    }

    #[test]
    fn preserves_host_spelling_without_free_type_references() {
        let text = "Promise<  { T: 'T'; fn<T>(x: T): T; q: ns.T } /* T */ >";
        let dts = format!("type Wrapped<T> = {text};");
        assert_eq!(
            parse_dts("a.d.ts", &dts, "Wrapped<string>").kind,
            ValueKind::JsOnly(HostValue { kind: HostKind::Opaque, text: text.to_owned() })
        );
    }

    #[test]
    fn cached_alias_preserves_argument_spelling() {
        let dts = "type Callback<T> = (x: T) => T;";
        let actual =
            parse_dts("a.d.ts", dts, "[Callback<string | number>, Callback<| string | number>][1]");
        assert_eq!(
            actual.kind,
            ValueKind::JsOnly(HostValue {
                kind: HostKind::Function,
                text: "(x: | string | number) => | string | number".into(),
            })
        );
    }

    #[rstest::rstest]
    #[case::references_only(
        "(T: { T: T; 'T': 'T'; fn<T>(x: T): T; after: T }) => `T-${T}`",
        "number",
        "(T: { T: number; 'T': 'T'; fn<T>(x: T): T; after: number }) => `T-${number}`"
    )]
    #[case::shadowing(
        "(f: <T>(x: T) => T, m: { [T in keyof T]: T }) => T extends Promise<infer T> ? T : T",
        "string",
        "(f: <T>(x: T) => T, m: { [T in keyof string]: T }) => string extends Promise<infer T> ? T : string"
    )]
    #[case::nested_scopes(
        "(f: <T>(x: <T>() => T) => T) => T extends [infer T, infer T] ? (T extends infer T ? T : T) : T",
        "string",
        "(f: <T>(x: <T>() => T) => T) => string extends [infer T, infer T] ? (T extends infer T ? T : T) : string"
    )]
    #[case::precedence(
        "(xs: T[], key: keyof T) => [T['x'], T & U, (T)[], T?, ...T[]]",
        "A | B",
        "(xs: (A | B)[], key: keyof (A | B)) => [(A | B)['x'], (A | B) & U, (A | B)[], (A | B)?, ...(A | B)[]]"
    )]
    #[case::leading_union(
        "(x: null | T) => [T[], T]",
        "| A /* keep */ | B",
        "(x: null | (| A /* keep */ | B)) => [(| A /* keep */ | B)[], | A /* keep */ | B]"
    )]
    #[case::leading_intersection("(x: U & T) => T", "& A & B", "(x: U & (& A & B)) => & A & B")]
    #[case::callback_argument(
        "(x: T | null) => Promise<T>",
        "() => number",
        "(x: (() => number) | null) => Promise<() => number>"
    )]
    fn substitutes_free_type_references_in_callbacks(
        #[case] body: &str,
        #[case] argument: &str,
        #[case] expected: &str,
    ) {
        let dts = format!("type Callback<T> = {body};");
        let actual = parse_dts("a.d.ts", &dts, &format!("Callback<{argument}>"));
        assert_eq!(
            actual.kind,
            ValueKind::JsOnly(HostValue { kind: HostKind::Function, text: expected.to_owned() })
        );
    }

    #[rstest::rstest]
    #[case::scalar("true", ValueKind::Boolean)]
    #[case::union("false | number", ValueKind::Union(vec![UnionMember::Boolean, UnionMember::Number]))]
    #[case::field("{ ok: true }", ValueKind::Json(JsonShape::Object {
        name: None,
        fields: vec![Field { name: "ok".into(), shape: JsonShape::Boolean, presence: Presence::Required }],
        dropped: vec![],
    }))]
    #[case::nullable_callbacks(
        "{ z: (() => void) | null; b: number; a: undefined | (() => string); c: string | null }",
        ValueKind::Json(JsonShape::Object {
            name: None,
            fields: vec![
                Field { name: "b".into(), shape: JsonShape::Number, presence: Presence::Required },
                Field { name: "c".into(), shape: JsonShape::String, presence: Presence::Optional },
            ],
            dropped: vec!["z".into(), "a".into()],
        })
    )]
    #[case::map(
        "Record<`data-${string}`, string>",
        ValueKind::Json(JsonShape::Map(Box::new(JsonShape::String)))
    )]
    #[case::callback("function", ValueKind::JsOnly(HostValue { kind: HostKind::Function, text: "function".into() }))]
    fn lowers_literals_pattern_keys_and_callbacks(
        #[case] input: &str,
        #[case] expected: ValueKind,
    ) {
        assert_eq!(parse_type(input).kind, expected);
    }

    #[test]
    fn function_names_are_not_rewritten() {
        assert_eq!(parse_type("__func__").kind, ValueKind::Unknown("__func__".into()));
        assert_eq!(parse_type("'function' | 'myfunction'").kind, lit(&["function", "myfunction"]));
        assert_eq!(
            parse_type("function | undefined"),
            ValueType {
                kind: ValueKind::JsOnly(HostValue {
                    kind: HostKind::Function,
                    text: "function".into()
                }),
                nullish: Nullish::Undefined,
            }
        );
    }

    #[test]
    fn child_field_overrides_inherited_type_and_presence() {
        let dts = "interface Base { value?: string } interface Child extends Base { value: 'yes' }";
        let expected = parse_dts("a.d.ts", "interface Child { value: 'yes' }", "Child");
        assert_eq!(parse_dts("a.d.ts", dts, "Child"), expected);
    }

    #[rstest::rstest]
    #[case::negative("Prev = -1, Current, Next", ["-1", "0", "1"])]
    #[case::flags("Prev = 1 << 0, Current = Prev | 2, Next", ["1", "3", "4"])]
    #[case::masked_shifts("Prev = -9 >> 33, Current = -1 >>> -1, Next = 3 << 34", ["-5", "1", "12"])]
    #[case::js_integers("Prev = 4294967299.9 & 7, Current = Prev ^ 6, Next = -7 % 3", ["3", "5", "-1"])]
    #[case::powers("Prev = 2 ** -1, Current = 2 ** 16, Next", ["0.5", "65536", "65537"])]
    #[case::qualified("Prev, Current, Next = ~(Step.Current << 1)", ["0", "1", "-3"])]
    fn enum_counts_from_initializer(#[case] members: &str, #[case] values: [&str; 3]) {
        let dts = &format!("enum Step {{ {members} }}");
        let actual = parse_dts("a.d.ts", dts, "Step");
        assert_eq!(
            actual,
            alias_ty(
                "Step",
                ["Prev", "Current", "Next"]
                    .into_iter()
                    .zip(values)
                    .map(|(label, text)| UnionMember::NumberLiteral {
                        text: text.into(),
                        label: Some(label.into())
                    })
                    .collect()
            )
        );
    }

    #[rstest::rstest]
    #[case::implicit_after_string("A = 'a', B")]
    #[case::forward_reference("A = B | 1, B = 2")]
    #[case::infinite("A = 1 / 0")]
    #[case::nonfinite_operand("A = (1 / 0) | 2")]
    #[case::boolean_operand("A = (1 < 2) + 1")]
    #[case::side_effect("A = (f(), 1) + 2")]
    fn enum_rejects_unknown_values(#[case] members: &str) {
        let ty = parse_dts("a.d.ts", &format!("enum Invalid {{ {members} }}"), "Invalid");
        assert_eq!(ty.kind, ValueKind::Unknown("Invalid".into()));
    }

    #[rstest::rstest]
    #[case::radix("'0x10' extends `${number}` ? boolean : string")]
    #[case::whitespace("'\u{feff}0b10 ' extends `${infer N extends number}` ? boolean : string")]
    #[case::radix_sign("'0x+1' extends `${number}` ? string : boolean")]
    #[case::empty("'' extends `${number}` ? string : boolean")]
    #[case::exponent("`${1e21}` extends '1e+21' ? boolean : string")]
    #[case::pattern("'inf' extends `${number}` ? string : boolean")]
    #[case::inferred("'NaN' extends `${infer N extends number}` ? string : boolean")]
    fn template_number_semantics(#[case] expr: &str) {
        assert_eq!(parse_type(expr).kind, ValueKind::Boolean);
    }

    #[test]
    fn noncanonical_number_capture_widens() {
        let ty = parse_type("'0o10' extends `${infer N extends number}` ? N : never");
        assert_eq!(ty.kind, ValueKind::Number);
    }

    #[test]
    fn const_numbers_use_js_arithmetic_and_keys() {
        let dts = "const obj = { 1e21: 1 << 31, ['x']: -1 >>> 0 } as const; type Values = (typeof obj)[1e21 | 'x'];";
        assert_eq!(
            parse_dts("a.d.ts", dts, "Values"),
            alias_ty("Values", vec![num_lit("-2147483648"), num_lit("4294967295")])
        );
    }

    #[test]
    fn computed_identifier_is_not_a_literal_key() {
        let dts = "const obj = { [key]: 1 } as const; type Keys = keyof typeof obj;";
        assert_eq!(parse_dts("a.d.ts", dts, "Keys").kind, ValueKind::Unknown("Keys".into()));
    }

    fn str_lit(value: &str) -> UnionMember {
        UnionMember::StringLiteral { value: value.to_owned(), label: None }
    }

    fn num_lit(text: &str) -> UnionMember {
        UnionMember::NumberLiteral { text: text.to_owned(), label: None }
    }

    fn alias_ty(name: &str, members: Vec<UnionMember>) -> ValueType {
        ValueType {
            kind: ValueKind::Alias { name: name.to_owned(), members },
            nullish: Nullish::Neither,
        }
    }

    #[test]
    fn lowers_typeof_const_arrays_and_keyof_lookups() {
        let dts = r#"
            declare const SPINNER_SIZES: readonly ["xl", "l", "m", "s", "xs", "2xs"];
            type SpinnerSize = (typeof SPINNER_SIZES)[number];
            const SIZES = ["sm", "md"] as const;
            type ConstSize = (typeof SIZES)[number];

            type Tokens = {
                typography: {
                    fontSize: { xs: string; m: string; l: string };
                    fontWeight: { 400: number; 500: number; 600: number };
                };
            };
            type FontSizes = keyof Tokens["typography"]["fontSize"];
            type FontWeights = keyof Tokens["typography"]["fontWeight"];
        "#;
        assert_eq!(
            parse_dts("a.d.ts", dts, "SpinnerSize"),
            alias_ty(
                "SpinnerSize",
                ["xl", "l", "m", "s", "xs", "2xs"].into_iter().map(str_lit).collect()
            ),
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "ConstSize"),
            alias_ty("ConstSize", vec![str_lit("sm"), str_lit("md")]),
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "FontSizes"),
            alias_ty("FontSizes", vec![str_lit("xs"), str_lit("m"), str_lit("l")]),
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "FontWeights"),
            alias_ty("FontWeights", vec![num_lit("400"), num_lit("500"), num_lit("600")]),
        );
    }

    #[test]
    fn lowers_template_literals_and_open_string_unions() {
        let dts = r#"
            type Gap = "s" | "m" | (string & {});
            type CssVariable = `var(--${string})`;
            type TagCombo = `${"xs" | "sm"}-${"red" | "blue"}`;
        "#;
        assert_eq!(
            parse_dts("a.d.ts", dts, "Gap"),
            alias_ty("Gap", vec![str_lit("s"), str_lit("m"), UnionMember::String]),
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "CssVariable"),
            ValueType { kind: ValueKind::String, nullish: Nullish::Neither },
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "TagCombo"),
            alias_ty(
                "TagCombo",
                vec![str_lit("xs-red"), str_lit("xs-blue"), str_lit("sm-red"), str_lit("sm-blue")],
            ),
        );
    }

    #[test]
    fn lowers_object_and_string_utility_types() {
        let dts = r#"
            interface Base { a: "one"; extra: number }
            interface Derived extends Base { b: "two" }
            type Picked = Pick<Derived, "a" | "b">;
            type Omitted = Omit<Derived, "extra">;
            type PartialObj = Partial<{ req: string }>;
            type RequiredObj = Required<{ opt?: boolean }>;
            type OnlyB = Extract<"a" | "b" | number, string>;
            type Upper = Uppercase<"left" | "right">;
        "#;
        let expected_obj = |name: &str| ValueType {
            kind: ValueKind::Json(JsonShape::Object {
                name: Some(name.to_owned()),
                fields: vec![
                    Field {
                        name: "a".to_owned(),
                        shape: JsonShape::Union { name: None, members: vec![str_lit("one")] },
                        presence: Presence::Required,
                    },
                    Field {
                        name: "b".to_owned(),
                        shape: JsonShape::Union { name: None, members: vec![str_lit("two")] },
                        presence: Presence::Required,
                    },
                ],
                dropped: Vec::new(),
            }),
            nullish: Nullish::Neither,
        };
        assert_eq!(parse_dts("a.d.ts", dts, "Picked"), expected_obj("Picked"));
        assert_eq!(parse_dts("a.d.ts", dts, "Omitted"), expected_obj("Omitted"));
        assert_eq!(
            parse_dts("a.d.ts", dts, "PartialObj"),
            ValueType {
                kind: ValueKind::Json(JsonShape::Object {
                    name: Some("PartialObj".to_owned()),
                    fields: vec![Field {
                        name: "req".to_owned(),
                        shape: JsonShape::String,
                        presence: Presence::Optional,
                    }],
                    dropped: Vec::new(),
                }),
                nullish: Nullish::Neither,
            },
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "RequiredObj"),
            ValueType {
                kind: ValueKind::Json(JsonShape::Object {
                    name: Some("RequiredObj".to_owned()),
                    fields: vec![Field {
                        name: "opt".to_owned(),
                        shape: JsonShape::Boolean,
                        presence: Presence::Required,
                    }],
                    dropped: Vec::new(),
                }),
                nullish: Nullish::Neither,
            },
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "OnlyB"),
            alias_ty("OnlyB", vec![str_lit("a"), str_lit("b")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "Upper"),
            alias_ty("Upper", vec![str_lit("LEFT"), str_lit("RIGHT")])
        );
    }

    #[test]
    fn lowers_intrinsic_and_shadowed_referrer_policy() {
        let ref_members = [
            "",
            "no-referrer",
            "no-referrer-when-downgrade",
            "origin",
            "origin-when-cross-origin",
            "same-origin",
            "strict-origin",
            "strict-origin-when-cross-origin",
            "unsafe-url",
        ]
        .into_iter()
        .map(str_lit)
        .collect();
        assert_eq!(
            parse_dts("a.d.ts", "", "ReferrerPolicy"),
            alias_ty("ReferrerPolicy", ref_members)
        );
        assert_eq!(
            parse_dts("b.d.ts", "type ReferrerPolicy = 'strict';", "ReferrerPolicy"),
            alias_ty("ReferrerPolicy", vec![str_lit("strict")]),
        );
    }

    const DESIGN_TOKENS_DTS: &str =
        include_str!("../../../../tests/fixtures/dts/design-tokens.d.ts");

    #[test]
    fn lowers_design_token_leaves_and_top_paths() {
        assert_eq!(
            parse_dts("tokens.d.ts", DESIGN_TOKENS_DTS, "Colors"),
            alias_ty(
                "Colors",
                vec![
                    str_lit("primitive.brand.100"),
                    str_lit("primitive.brand.200"),
                    str_lit("primitive.neutral.50"),
                    str_lit("surface.primary"),
                    str_lit("border.subtle"),
                ],
            ),
        );
        assert_eq!(
            parse_dts("tokens.d.ts", DESIGN_TOKENS_DTS, "TopPaths"),
            alias_ty(
                "TopPaths",
                vec![
                    str_lit("primitive"),
                    str_lit("primitive.brand"),
                    str_lit("primitive.brand.100"),
                    str_lit("primitive.brand.200"),
                    str_lit("primitive.neutral"),
                    str_lit("primitive.neutral.50"),
                    str_lit("surface"),
                    str_lit("surface.primary"),
                    str_lit("border"),
                    str_lit("border.subtle"),
                ],
            ),
        );
    }

    #[test]
    fn lowers_design_token_deep_pick_variants() {
        assert_eq!(
            parse_dts(
                "tokens.d.ts",
                DESIGN_TOKENS_DTS,
                "PickTokensPath<'primitive.brand' | 'surface'>"
            ),
            alias_ty(
                "PickTokensPathPrimitiveBrandSurface",
                vec![
                    str_lit("primitive.brand.100"),
                    str_lit("primitive.brand.200"),
                    str_lit("surface.primary")
                ],
            ),
        );
        assert_eq!(
            parse_dts(
                "tokens.d.ts",
                DESIGN_TOKENS_DTS,
                "PickTokensMapped<'primitive' | 'surface'>"
            ),
            alias_ty(
                "PickTokensMappedPrimitiveSurface",
                vec![
                    str_lit("primitive.brand.100"),
                    str_lit("primitive.brand.200"),
                    str_lit("primitive.neutral.50"),
                    str_lit("surface.primary"),
                ],
            ),
        );
        assert_eq!(
            parse_dts(
                "tokens.d.ts",
                DESIGN_TOKENS_DTS,
                "PickTokensMapped<'primitive.neutral' | 'surface'>"
            ),
            alias_ty(
                "PickTokensMappedPrimitiveNeutralSurface",
                vec![str_lit("primitive.neutral.50"), str_lit("surface.primary")],
            ),
        );
    }

    #[test]
    fn eval_keys_distinguish_generic_object_instantiations_and_long_unions() {
        let dts = r#"
            type Boxed<T> = { value: T };
            type Both = Boxed<"a"> | Boxed<"b">;
            type BothValues = Both["value"];
            type ReadVal<B> = B extends { value: string } ? B["value"] : never;
            type ReadBoth = ReadVal<Boxed<"a">> | ReadVal<Boxed<"b">>;
            type LookupSig<R> = R[string];
            type Sigs = LookupSig<Record<string, "x">> | LookupSig<Record<string, "y">>;
            type Twenty =
                | "v01" | "v02" | "v03" | "v04" | "v05" | "v06" | "v07" | "v08"
                | "v09" | "v10" | "v11" | "v12" | "v13" | "v14" | "v15" | "v16"
                | "v17" | "v18" | "v19" | "v20";
            type TailMember<U> = Extract<U, "v17" | "v20">;
            type TailA = TailMember<Twenty | "extra-a">;
            type TailB = TailMember<Twenty | "extra-b">;
            type Has<U, K> = K extends U ? "yes" : "no";
            type CheckExtraB = Has<Twenty | "extra-a", "extra-b">;
        "#;
        assert_eq!(
            parse_dts("a.d.ts", dts, "BothValues"),
            alias_ty("BothValues", vec![str_lit("a"), str_lit("b")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "ReadBoth"),
            alias_ty("ReadBoth", vec![str_lit("a"), str_lit("b")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "Sigs"),
            alias_ty("Sigs", vec![str_lit("x"), str_lit("y")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "TailA"),
            alias_ty("TailA", vec![str_lit("v17"), str_lit("v20")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "TailB"),
            alias_ty("TailB", vec![str_lit("v17"), str_lit("v20")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "CheckExtraB"),
            alias_ty("CheckExtraB", vec![str_lit("no")])
        );
    }

    #[test]
    fn handles_index_signatures_mixed_literals_and_open_mapped_records() {
        let dts = r#"
            type Mixed = { a: "one"; [key: string]: string | number };
            type MixedProp = Mixed["a"];
            type MixedKeys = keyof Mixed;
            type NumIndexedWithNamed = { a: "only"; [key: number]: boolean };
            type NamedFromNumIndexed = NumIndexedWithNamed["a"];
            type RecLookup = Record<string, number>[string];
            type NumRecLookup = Record<number, boolean>[number];
            type MappedFromRec = { [K in keyof Record<string, number>]: boolean };
            type KeyofPartialRec = keyof Partial<Record<string, number>>;
            type KeyofOmitRec = keyof Omit<Record<string, number>, "a">;
        "#;
        assert_eq!(
            parse_dts("a.d.ts", dts, "MixedProp"),
            alias_ty("MixedProp", vec![str_lit("one")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "Mixed"),
            ValueType { kind: ValueKind::Unknown("Mixed".to_owned()), nullish: Nullish::Neither }
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "MixedKeys"),
            alias_ty("MixedKeys", vec![UnionMember::String, UnionMember::Number])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "NamedFromNumIndexed"),
            alias_ty("NamedFromNumIndexed", vec![str_lit("only")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "RecLookup"),
            ValueType { kind: ValueKind::Number, nullish: Nullish::Neither }
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "NumRecLookup"),
            ValueType { kind: ValueKind::Boolean, nullish: Nullish::Neither }
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "MappedFromRec"),
            ValueType {
                kind: ValueKind::Json(JsonShape::Map(Box::new(JsonShape::Boolean))),
                nullish: Nullish::Neither,
            }
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "KeyofPartialRec"),
            ValueType {
                kind: ValueKind::Unknown("KeyofPartialRec".to_owned()),
                nullish: Nullish::Neither
            }
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "KeyofOmitRec"),
            ValueType {
                kind: ValueKind::Unknown("KeyofOmitRec".to_owned()),
                nullish: Nullish::Neither
            }
        );
    }
}
