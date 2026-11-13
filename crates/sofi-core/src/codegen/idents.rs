//! Name allocation and Rust identifier helpers.

use super::{Ident, Span, ToSnakeCase, ToUpperCamelCase, deunicode_with_tofu, format_ident};

/// The field name base for a slot: `<name>_slot` when an attribute or
/// `children` already took `<name>`.
#[must_use]
pub fn slot_base(taken: &Names, slot: &str) -> String {
    let base = field_base(slot);
    if taken.taken.contains(&base) { format!("{base}_slot") } else { base }
}

/// Names taken in one scope; repeats get `2`, `3` (`_2` after a digit or in
/// `snake_case`).
#[derive(Debug, Default, Clone)]
pub struct Names {
    pub(super) taken: std::collections::BTreeSet<String>,
    /// The last count handed out per base, so repeats do not recount.
    pub(super) counts: std::collections::BTreeMap<String, usize>,
}

impl Names {
    /// The names with `bases` taken in order (repeats get `2`, `3`).
    pub(crate) fn taking<'a>(bases: impl IntoIterator<Item = &'a str>) -> Self {
        bases.into_iter().fold(Self::default(), |names, base| names.take(base).0)
    }

    /// Takes a name for each of `items` in order, the base of each given by
    /// `base`; returns the updated names and the names given.
    pub(super) fn take_each<T>(
        self,
        items: impl IntoIterator<Item = T>,
        base: impl Fn(&Self, &T) -> String,
    ) -> (Self, Vec<String>) {
        items
            .into_iter()
            .fold((self, Vec::new()), |taken, item| Self::take_one(&base(&taken.0, &item), taken))
    }

    /// Takes a name for `base` and appends it to the names given so far.
    fn take_one(base: &str, (names, given): (Self, Vec<String>)) -> (Self, Vec<String>) {
        let (names, name) = names.take(base);
        (names, [given, vec![name]].concat())
    }

    fn take(mut self, base: &str) -> (Self, String) {
        let name = self.fresh(base);
        (self, name)
    }

    /// `base`, or `base2`/`base_2`, … when taken; returns the name and takes
    /// it.
    pub fn fresh(&mut self, base: &str) -> String {
        let separator = count_separator(base);
        let start = self.counts.get(base).copied().unwrap_or(1);
        let (count, name) = std::iter::once((start, base.to_owned()))
            .chain(
                (start + 1..=usize::MAX).map(|count| (count, format!("{base}{separator}{count}"))),
            )
            .find(|(_, name)| self.taken.insert(name.clone()))
            .unwrap_or_else(|| (start, base.to_owned()));
        *self.counts.entry(base.to_owned()).or_insert(count) = count;
        name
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
pub(super) struct TypeNames(pub(super) Names);

impl TypeNames {
    pub(super) fn fresh(&mut self, base: &str) -> Ident {
        format_ident!("{}", self.0.fresh(base))
    }
}

/// Words `r#` makes usable as field names.
pub(super) const KEYWORDS: [&str; 48] = [
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "do", "dyn",
    "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl", "in", "let",
    "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref", "return",
    "static", "struct", "trait", "true", "try", "type", "typeof", "unsafe", "unsized", "use",
    "virtual", "where", "while", "yield",
];

/// `raw` as a `snake_case` field name of ASCII letters, digits and `_`:
/// no leading `_`, `v` before a leading digit, `empty` for nothing, `_` after
/// words `r#` cannot take.
#[must_use]
pub fn field_base(raw: &str) -> String {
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
pub fn field_ident(name: &str) -> Ident {
    if KEYWORDS.contains(&name) {
        Ident::new_raw(name, Span::call_site())
    } else {
        Ident::new(name, Span::call_site())
    }
}

/// `raw` in `UpperCamelCase` of ASCII letters and digits: `V` before a
/// leading digit, `Empty` for nothing, `SelfValue` for `Self`.
pub(super) fn pascal(raw: &str) -> String {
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
