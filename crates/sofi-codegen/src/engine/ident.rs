//! Name allocation and Rust identifier helpers.

#[cfg(any(feature = "leptos", feature = "dioxus"))]
use std::collections::BTreeSet;
use std::{borrow::Cow, collections::BTreeMap};

use deunicode::deunicode_with_tofu;
use heck::{ToSnakeCase, ToUpperCamelCase};
use proc_macro2::{Ident, Span, TokenTree};
use quote::format_ident;

/// Names taken in one scope; repeats get `2`, `3` (`_2` after a digit or in
/// `snake_case`).
#[derive(Debug, Default, Clone)]
pub(crate) struct Names {
    /// Stores the last count issued for each reserved spelling as a base.
    /// Allocating `x_2` advances `x` to two, but starts `x_2` at one.
    counts: BTreeMap<String, usize>,
}

impl Names {
    /// Whether `name` is already taken in this scope.
    #[must_use]
    pub(crate) fn contains(&self, name: &str) -> bool {
        self.counts.contains_key(name)
    }

    /// Marks `name` as taken in this scope; returns whether it was newly taken.
    pub(crate) fn reserve(&mut self, name: String) -> bool {
        let before = self.counts.len();
        self.counts.entry(name).or_insert(1);
        self.counts.len() != before
    }

    /// The names with `bases` taken in order (repeats get `2`, `3`).
    pub(crate) fn from_bases<'a>(bases: impl IntoIterator<Item = &'a str>) -> Self {
        bases.into_iter().fold(Self::default(), Self::with_base)
    }

    fn with_base(mut self, base: &str) -> Self {
        fresh_name(&mut self, base);
        self
    }

    /// Runs `each` over `items` in order with these names carried through;
    /// returns the names and the results.
    pub(crate) fn allocate<T, R>(
        mut self,
        items: impl IntoIterator<Item = T>,
        mut each: impl FnMut(&mut Self, T) -> R,
    ) -> (Self, Vec<R>) {
        let allocated = items.into_iter().map(|item| each(&mut self, item)).collect();
        (self, allocated)
    }

    /// Runs `each` on `item` when `Some`, threading these names through.
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    pub(crate) fn allocate_optional<T, R>(
        mut self,
        item: Option<T>,
        each: impl FnOnce(&mut Self, T) -> R,
    ) -> (Self, Option<R>) {
        let allocated = item.map(|item| each(&mut self, item));
        (self, allocated)
    }

    /// `base`, or `base2`/`base_2`, … when taken; returns the name and takes
    /// it.
    pub(crate) fn fresh(&mut self, base: &str) -> String {
        fresh_name(self, base).into_owned()
    }

    /// Allocates a fresh field identifier from `base`.
    pub(crate) fn fresh_field(&mut self, base: &str) -> Ident {
        field(&fresh_name(self, base))
    }
}

/// Reserves a slot name, adding `_slot` if an attribute or `children` took it.
pub(crate) fn slot_name(names: &mut Names, slot: &str) -> String {
    let base = snake(slot);
    if names.contains(&base) { names.fresh(&format!("{base}_slot")) } else { names.fresh(&base) }
}

fn fresh_name<'a>(names: &mut Names, base: &'a str) -> Cow<'a, str> {
    let Some(&last) = names.counts.get(base) else {
        names.reserve(base.to_owned());
        return Cow::Borrowed(base);
    };
    let separator = suffix_separator(base);
    let Some((count, name)) = (last..=usize::MAX)
        .skip(1)
        .map(|count| (count, format!("{base}{separator}{count}")))
        .find(|(_, candidate)| !names.contains(candidate))
    else {
        return Cow::Borrowed(base);
    };
    if let Some(entry) = names.counts.get_mut(base) {
        *entry = count;
    }
    names.reserve(name.clone());
    Cow::Owned(name)
}

/// What goes between `base` and the count of a repeat.
fn suffix_separator(base: &str) -> &'static str {
    // `Size2`, `foo_2`, `V1_2`: no `_` after a letter in a camel-case
    // name, which `non_camel_case_types` rejects.
    let camel = base.starts_with(|c: char| c.is_ascii_uppercase())
        && base.ends_with(|c: char| c.is_ascii_alphabetic());
    if camel || base.ends_with('_') { "" } else { "_" }
}

const PRELUDE_TYPES: &[&str] = &[
    "String",
    "Option",
    "Some",
    "None",
    "Vec",
    "Default",
    "Box",
    "Result",
    "Ok",
    "Err",
    "Copy",
    "Clone",
    "Debug",
    "PartialEq",
    "Eq",
];

/// [`Names`] for types; std prelude names the generated code uses are taken.
pub(in crate::engine) struct TypeNames(Names);

impl Default for TypeNames {
    fn default() -> Self {
        Self(Names::from_bases(PRELUDE_TYPES.iter().copied()))
    }
}

impl TypeNames {
    /// Excludes prelude names from imports into the component module.
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    pub(in crate::engine) fn parent_types(&self) -> BTreeSet<&str> {
        self.0
            .counts
            .keys()
            .map(String::as_str)
            .filter(|name| !PRELUDE_TYPES.contains(name))
            .collect()
    }

    pub(in crate::engine) fn contains(&self, name: &str) -> bool {
        self.0.contains(name)
    }

    pub(in crate::engine) fn reserve(&mut self, name: String) {
        self.0.reserve(name);
    }

    pub(in crate::engine) fn fresh(&mut self, base: &str) -> Ident {
        format_ident!("{}", fresh_name(&mut self.0, base))
    }
}

/// `raw` as a `snake_case` field name of ASCII letters, digits and `_`:
/// no leading `_`, `v` before a leading digit, `empty` for nothing, `_` after
/// words `r#` cannot take.
#[must_use]
pub(crate) fn snake(raw: &str) -> String {
    let ascii = deunicode_with_tofu(raw, " ");
    let snake: String =
        ascii.to_snake_case().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let snake = snake.trim_start_matches('_');
    match snake {
        "" => "empty".to_owned(),
        "self" | "super" | "crate" | "_" => format!("{snake}_"),
        _ if snake.starts_with(|c: char| c.is_ascii_digit()) => format!("v{snake}"),
        _ => snake.to_owned(),
    }
}

/// The identifier for a [`snake`] name; keywords become raw.
#[must_use]
pub(crate) fn field(name: &str) -> Ident {
    // Reuse the call-site span instead of registering a source file per field.
    let token = TokenTree::Ident(Ident::new(name, Span::call_site()));
    match syn::parse2::<Ident>(token.into()) {
        // syn accepts `gen`, reserved since Rust 2024.
        Ok(ident) if name != "gen" => ident,
        Ok(_) | Err(_) => Ident::new_raw(name, Span::call_site()),
    }
}

/// `raw` in `UpperCamelCase` of ASCII letters and digits: `V` before a
/// leading digit, `Empty` for nothing, `SelfValue` for `Self`.
pub(crate) fn pascal(raw: &str) -> String {
    let ascii = deunicode_with_tofu(raw, " ");
    let camel: String =
        ascii.to_upper_camel_case().chars().filter(char::is_ascii_alphanumeric).collect();
    match camel.chars().next() {
        None => "Empty".to_owned(),
        Some(c) if c.is_ascii_digit() => format!("V{camel}"),
        Some(_) if camel == "Self" => "SelfValue".to_owned(),
        Some(_) => camel,
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::engine::ident::{Names, pascal, slot_name, snake};

    #[rstest]
    #[case::ordinary("some-name", "some_name", "SomeName")]
    #[case::keyword("type", "r#type", "Type")]
    #[case::rust_2024("gen", "r#gen", "Gen")]
    #[case::self_type("Self", "self_", "SelfValue")]
    #[case::super_path("super", "super_", "Super")]
    #[case::crate_path("crate", "crate_", "Crate")]
    #[case::underscore("_", "empty", "Empty")]
    fn generated_names_are_valid_rust(#[case] raw: &str, #[case] field: &str, #[case] ty: &str) {
        let ident = Names::default().fresh_field(&snake(raw));
        let name = pascal(raw);
        assert_eq!(ident.to_string(), field);
        assert_eq!(name, ty);
        syn::parse_str::<syn::ItemStruct>(&format!("struct {name} {{ {ident}: bool }}")).unwrap();
    }

    #[test]
    fn repeated_bases_reserve_numbered_names_in_order() {
        let mut names = Names::from_bases(["a", "a", "a_2"]);
        assert_eq!(names.fresh("a_2"), "a_2_3");
        assert_eq!(names.fresh("a"), "a_3");
    }

    #[test]
    fn allocates_distinct_names_for_repeated_bases() {
        let (_, given) = Names::default().allocate(["a", "a"], Names::fresh);
        assert_eq!(given, ["a", "a_2"]);
    }

    #[test]
    fn contains_and_reserve_avoid_collisions() {
        let mut names = Names::default();
        assert!(!names.contains("size"));
        assert!(names.reserve("size".to_owned()));
        assert!(!names.reserve("size".to_owned()));
        assert!(names.contains("size"));
        assert_eq!(names.fresh("size"), "size_2");
        assert_eq!(slot_name(&mut names, "size"), "size_slot");
        assert_eq!(slot_name(&mut names, "other"), "other");
        assert_eq!(names.fresh("Size"), "Size");
        assert_eq!(names.fresh("Size"), "Size2");
        assert_eq!(names.fresh("V1"), "V1");
        assert_eq!(names.fresh("V1"), "V1_2");
    }

    #[rstest]
    #[case::latin("café", "cafe", "Cafe")]
    #[case::cyrillic_phrase("размер шрифта", "razmer_shrifta", "RazmerShrifta")]
    #[case::cyrillic_yo("Ёлка", "iolka", "Iolka")]
    #[case::german("Größe", "grosse", "Grosse")]
    #[case::cjk("中", "zhong", "Zhong")]
    #[case::private_use("\u{e000}", "empty", "Empty")]
    fn transliterates_non_ascii_identifiers(
        #[case] raw: &str,
        #[case] expected_snake: &str,
        #[case] expected_pascal: &str,
    ) {
        assert_eq!(snake(raw), expected_snake);
        assert_eq!(pascal(raw), expected_pascal);
    }
}
