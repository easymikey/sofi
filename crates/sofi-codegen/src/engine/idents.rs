//! Name allocation and Rust identifier helpers.

use crate::engine::{
    Ident, Span, ToSnakeCase, ToUpperCamelCase, deunicode_with_tofu, format_ident,
};

/// The field name base for a slot: `<name>_slot` when an attribute or
/// `children` already took `<name>`.
#[must_use]
pub(crate) fn slot_base(taken: &Names, slot: &str) -> String {
    let base = field_base(slot);
    if taken.contains(&base) { format!("{base}_slot") } else { base }
}

/// Names taken in one scope; repeats get `2`, `3` (`_2` after a digit or in
/// `snake_case`).
#[derive(Debug, Default, Clone)]
pub(crate) struct Names {
    pub(in crate::engine) taken: crate::engine::Seen<String>,
    /// The last count handed out per base, so repeats do not recount.
    pub(in crate::engine) counts: std::collections::BTreeMap<String, usize>,
}

impl Names {
    /// Whether `name` is already taken in this scope.
    #[must_use]
    pub(crate) fn contains(&self, name: &str) -> bool {
        self.taken.contains_key(name)
    }

    /// Marks `name` as taken in this scope; returns whether it was newly taken.
    pub(crate) fn reserve(&mut self, name: String) -> bool {
        crate::engine::record(&mut self.taken, name)
    }

    /// The names with `bases` taken in order (repeats get `2`, `3`).
    pub(crate) fn taking<'a>(bases: impl IntoIterator<Item = &'a str>) -> Self {
        let mut names = Self::default();
        bases.into_iter().for_each(|base| drop(names.fresh(base)));
        names
    }

    /// Runs `each` over `items` in order with these names carried through;
    /// returns the names and the results.
    pub(crate) fn thread<T, R>(
        mut self,
        items: impl IntoIterator<Item = T>,
        mut each: impl FnMut(&mut Self, T) -> R,
    ) -> (Self, Vec<R>) {
        let made = items.into_iter().map(|item| each(&mut self, item)).collect();
        (self, made)
    }

    /// Runs `each` on `item` when `Some`, threading these names through.
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    pub(crate) fn thread_opt<T, R>(
        mut self,
        item: Option<T>,
        each: impl FnOnce(&mut Self, T) -> R,
    ) -> (Self, Option<R>) {
        let made = item.map(|item| each(&mut self, item));
        (self, made)
    }

    /// `base`, or `base2`/`base_2`, … when taken; returns the name and takes
    /// it.
    pub(crate) fn fresh(&mut self, base: &str) -> String {
        fresh_name(self, base)
    }

    /// Allocates a fresh field identifier from `base`.
    pub(crate) fn next(&mut self, base: &str) -> Ident {
        field_ident(&self.fresh(base))
    }
}

fn fresh_name(names: &mut Names, base: &str) -> String {
    if !names.contains(base) {
        names.reserve(base.to_owned());
        record_count(&mut names.counts, base, 1);
        return base.to_owned();
    }
    let separator = count_separator(base);
    let start = names.counts.get(base).copied().unwrap_or(1);
    let (count, name) = (start + 1..=usize::MAX)
        .map(|count| (count, format!("{base}{separator}{count}")))
        .find(|(_, candidate)| !names.contains(candidate))
        .unwrap_or_else(|| (start, base.to_owned()));
    names.reserve(name.clone());
    record_count(&mut names.counts, base, count);
    name
}

fn record_count(counts: &mut std::collections::BTreeMap<String, usize>, base: &str, count: usize) {
    if let Some(entry) = counts.get_mut(base) {
        *entry = count;
    } else {
        counts.entry(base.to_owned()).or_insert(count);
    }
}

/// What goes between `base` and the count of a repeat.
fn count_separator(base: &str) -> &'static str {
    // `Size2`, `foo_2`, `V1_2`: no `_` after a letter in a camel-case
    // name, which `non_camel_case_types` rejects.
    let camel = base.starts_with(|c: char| c.is_ascii_uppercase())
        && base.ends_with(|c: char| c.is_ascii_alphabetic());
    if camel || base.ends_with('_') { "" } else { "_" }
}

/// [`Names`] for types; std prelude names the generated code uses are taken.
pub(in crate::engine) struct TypeNames(pub(in crate::engine) Names);

impl TypeNames {
    pub(in crate::engine) fn fresh(&mut self, base: &str) -> Ident {
        format_ident!("{}", self.0.fresh(base))
    }
}

/// `raw` as a `snake_case` field name of ASCII letters, digits and `_`:
/// no leading `_`, `v` before a leading digit, `empty` for nothing, `_` after
/// words `r#` cannot take.
#[must_use]
pub(crate) fn field_base(raw: &str) -> String {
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

/// The identifier for a [`field_base`] name; keywords become raw.
#[must_use]
pub(crate) fn field_ident(name: &str) -> Ident {
    // Reuse the call-site span instead of registering a source file per field.
    let token = proc_macro2::TokenTree::Ident(Ident::new(name, Span::call_site()));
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

    use crate::engine::idents::{Names, field_base, pascal};

    #[rstest]
    #[case::ordinary("some-name", "some_name", "SomeName")]
    #[case::keyword("type", "r#type", "Type")]
    #[case::rust_2024("gen", "r#gen", "Gen")]
    #[case::self_type("Self", "self_", "SelfValue")]
    #[case::super_path("super", "super_", "Super")]
    #[case::crate_path("crate", "crate_", "Crate")]
    #[case::underscore("_", "empty", "Empty")]
    fn generated_names_are_valid_rust(#[case] raw: &str, #[case] field: &str, #[case] ty: &str) {
        let ident = Names::default().next(&field_base(raw));
        let name = pascal(raw);
        assert_eq!(ident.to_string(), field);
        assert_eq!(name, ty);
        syn::parse_str::<syn::ItemStruct>(&format!("struct {name} {{ {ident}: bool }}")).unwrap();
    }

    #[test]
    fn taking_reserves_numbered_names_in_order() {
        let mut names = Names::taking(["a", "a", "a_2"]);
        assert_eq!(names.fresh("a_2"), "a_2_3");
        assert_eq!(names.fresh("a"), "a_3");
    }

    #[test]
    fn thread_allocates_distinct_names_for_repeated_bases() {
        let (_, given) = Names::default().thread(["a", "a"], Names::fresh);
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
        assert_eq!(crate::engine::idents::slot_base(&names, "size"), "size_slot");
        assert_eq!(crate::engine::idents::slot_base(&names, "other"), "other");
        assert_eq!(names.fresh("Size"), "Size");
        assert_eq!(names.fresh("Size"), "Size2");
        assert_eq!(names.fresh("V1"), "V1");
        assert_eq!(names.fresh("V1"), "V1_2");
    }
}
