//! Check the producers without adding a dependency from the generator tests to the CLI.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::{Path, PathBuf},
};

use sofi_test_common::fixture;
use syn::{
    Attribute, Expr, Ident, Item, Meta, Pat, Token,
    buffer::{Cursor, TokenBuffer},
    punctuated::Punctuated,
    visit::Visit,
};

use crate::architecture::files;

fn arguments(meta: &Meta) -> Punctuated<Meta, Token![,]> {
    meta.require_list().unwrap().parse_args_with(Punctuated::parse_terminated).unwrap()
}

fn string_literal(expr: &Expr) -> Option<String> {
    let Expr::Lit(literal) = expr else { return None };
    let syn::Lit::Str(value) = &literal.lit else { return None };
    Some(value.value())
}

// Inspect the CLI surface of sofi-types. In particular a cfg_attr(test, ...)
// must not be able to supply a missing production code.
fn options(meta: &Meta, name: &str) -> Vec<Meta> {
    if meta.path().is_ident(name) {
        return arguments(meta).into_iter().collect();
    }
    if !meta.path().is_ident("cfg_attr") {
        return Vec::new();
    }
    let mut args = arguments(meta).into_iter();
    let Some(Meta::NameValue(predicate)) = args.next() else { return Vec::new() };
    if !predicate.path.is_ident("feature")
        || !matches!(string_literal(&predicate.value).as_deref(), Some("cli" | "config"))
    {
        return Vec::new();
    }
    args.flat_map(|arg| options(&arg, name)).collect()
}

fn derives(attrs: &[Attribute], name: &str) -> bool {
    attrs
        .iter()
        .flat_map(|attr| options(&attr.meta, "derive"))
        .any(|arg| arg.path().segments.last().is_some_and(|segment| segment.ident == name))
}

fn diagnostic_body(item: &syn::ImplItem) -> Option<&syn::ExprMatch> {
    let syn::ImplItem::Fn(method) = item else { return None };
    if method.sig.ident != "diagnostic_code" || method.sig.receiver().is_none() {
        return None;
    }
    let syn::Stmt::Expr(Expr::Match(mapping), None) = method.block.stmts.last()? else {
        return None;
    };
    matches!(&*mapping.expr, Expr::Path(path) if path.path.is_ident("self")).then_some(mapping)
}

fn diagnostic_match<'a>(item: &'a Item, name: &Ident) -> Option<&'a syn::ExprMatch> {
    let Item::Impl(block) = item else { return None };
    let syn::Type::Path(ty) = &*block.self_ty else { return None };
    if block.trait_.is_some() || !ty.path.is_ident(name) {
        return None;
    }
    block.items.iter().find_map(diagnostic_body)
}

// Rust checks exhaustiveness, including nested patterns. Require named cases
// so a fallback arm cannot silently take on a future variant.
fn names_variant(pattern: &Pat, name: &Ident) -> bool {
    if let Pat::Or(patterns) = pattern {
        return patterns.cases.iter().any(|case| names_variant(case, name));
    }
    let named = |path: &syn::Path| path.segments.last().is_some_and(|s| s.ident == *name);
    matches!(pattern, Pat::Path(case) if named(&case.path))
        || matches!(pattern, Pat::Struct(case) if named(&case.path))
        || matches!(pattern, Pat::TupleStruct(case) if named(&case.path))
}

fn detail_only(path: &Path, name: &Ident) -> bool {
    // Progress events, Display fragments and internal causes of Error::Internal.
    (path.ends_with("sofi-core/src/event.rs") && name == "Event")
        || (path.ends_with("sofi-types/src/codegen.rs")
            && matches!(name.to_string().as_str(), "Member" | "Omission" | "Suggestion"))
        || (name == "GenerationError"
            && (path.ends_with("sofi/src/error.rs")
                || path.ends_with("sofi-codegen/src/engine/error.rs")))
}

#[derive(Default)]
struct Coverage {
    uses: BTreeMap<String, PathBuf>,
    missing: String,
}

struct Producers<'a> {
    path: &'a Path,
    items: &'a [Item],
    coverage: &'a mut Coverage,
}

fn record(producers: &mut Producers<'_>, value: String) {
    producers.coverage.uses.entry(value).or_insert_with(|| producers.path.to_owned());
}

fn native_option(producers: &mut Producers<'_>, arg: &Meta) -> bool {
    if !arg.path().is_ident("code") {
        return arg.path().is_ident("transparent") || arg.path().is_ident("forward");
    }
    let code = match arg {
        Meta::NameValue(pair) => string_literal(&pair.value).unwrap(),
        Meta::List(list) => list
            .parse_args::<Ident>()
            .map(|id| id.to_string())
            .unwrap_or_else(|_| list.parse_args::<syn::LitStr>().unwrap().value()),
        Meta::Path(_) => panic!("empty diagnostic code in {}", producers.path.display()),
    };
    record(producers, code);
    true
}

fn native(producers: &mut Producers<'_>, attrs: &[Attribute], fields: &syn::Fields, subject: &str) {
    // Context wrappers use the typed cause in the renderer. Forwarding all
    // miette fields here would also repeat the cause's related diagnostics.
    let mut coded = fields
        .iter()
        .any(|field| field.attrs.iter().any(|attr| attr.path().is_ident("diagnostic_source")));
    for arg in attrs.iter().flat_map(|attr| options(&attr.meta, "diagnostic")) {
        coded |= native_option(producers, &arg);
    }
    if !coded {
        writeln!(producers.coverage.missing, "{}: {subject}", producers.path.display()).unwrap();
    }
}

fn check_enum(producers: &mut Producers<'_>, item: &syn::ItemEnum) {
    let name = &item.ident;
    if derives(&item.attrs, "Diagnostic") {
        return native_cases(producers, item);
    }
    let mapping = producers.items.iter().find_map(|i| diagnostic_match(i, name));
    if mapping.is_none() && (!derives(&item.attrs, "Error") || detail_only(producers.path, name)) {
        return;
    }
    // Even a malformed literal (including the empty string) is a code here.
    let arms = mapping.into_iter().flat_map(|m| &m.arms);
    for value in arms.clone().filter_map(|arm| string_literal(&arm.body)) {
        record(producers, value);
    }
    let missing =
        |case: &&syn::Variant| !arms.clone().any(|arm| names_variant(&arm.pat, &case.ident));
    for case in item.variants.iter().filter(missing) {
        writeln!(
            producers.coverage.missing,
            "{}: {name}::{}",
            producers.path.display(),
            case.ident
        )
        .unwrap();
    }
}

fn native_cases(producers: &mut Producers<'_>, item: &syn::ItemEnum) {
    for case in &item.variants {
        native(producers, &case.attrs, &case.fields, &format!("{}::{}", item.ident, case.ident));
    }
}

fn literal(producers: &mut Producers<'_>, text: String) {
    if text
        .strip_prefix("SOFI")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()))
    {
        record(producers, text);
    }
}

// syn does not visit the expressions inside e.g. json!({"code": "SOFI..."}).
fn macro_token(producers: &mut Producers<'_>, cursor: Cursor<'_>) {
    if let Some((inner, ..)) = cursor.any_group() {
        macro_literals(producers, inner);
    } else if let Some((token, _)) = cursor.literal()
        && let Ok(text) = syn::parse_str::<syn::LitStr>(&token.to_string())
    {
        literal(producers, text.value());
    }
}

fn macro_literals(producers: &mut Producers<'_>, mut cursor: Cursor<'_>) {
    while let Some((_, rest)) = cursor.token_tree() {
        macro_token(producers, cursor);
        cursor = rest;
    }
}

fn test_only(attr: &Attribute) -> bool {
    attr.path().is_ident("cfg") && attr.parse_args::<Ident>().is_ok_and(|id| id == "test")
}

fn check_module(producers: &mut Producers<'_>, item: &syn::ItemMod) {
    if !item.attrs.iter().any(test_only)
        && let Some((_, items)) = &item.content
    {
        scan(producers.coverage, producers.path, items);
    }
}

fn check_struct(producers: &mut Producers<'_>, item: &syn::ItemStruct) {
    if derives(&item.attrs, "Diagnostic") {
        native(producers, &item.attrs, &item.fields, &item.ident.to_string());
    }
}

impl<'ast> Visit<'ast> for Producers<'_> {
    fn visit_item_mod(&mut self, i: &'ast syn::ItemMod) {
        check_module(self, i);
    }

    fn visit_item_struct(&mut self, i: &'ast syn::ItemStruct) {
        check_struct(self, i);
    }

    fn visit_item_enum(&mut self, i: &'ast syn::ItemEnum) {
        check_enum(self, i);
    }

    fn visit_lit_str(&mut self, i: &'ast syn::LitStr) {
        literal(self, i.value());
    }

    fn visit_macro(&mut self, i: &'ast syn::Macro) {
        macro_literals(self, TokenBuffer::new2(i.tokens.clone()).begin());
    }
}

fn scan(coverage: &mut Coverage, path: &Path, items: &[Item]) {
    let mut visitor = Producers { path, items, coverage };
    for item in items {
        visitor.visit_item(item);
    }
}

fn production(path: &Path) -> bool {
    let mut parts = path.iter().skip(1);
    parts.next().is_some_and(|dir| dir == "src")
        && !parts.any(|part| part == "tests" || part == "tests.rs")
}

fn producers(repo: &Path) -> Coverage {
    let mut coverage = Coverage::default();
    let crates = repo.join("crates");
    let core = crates.join("sofi-core/src");
    let catalog = [core.join("diagnostics"), core.join("diagnostics.rs")];
    let paths = files(crates.clone(), &catalog, |p| p.extension().is_some_and(|ext| ext == "rs"));
    for path in paths.iter().filter(|p| production(p.strip_prefix(&crates).unwrap())) {
        let source = fixture::read_text(path).unwrap();
        let file = syn::parse_file(&source).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        scan(&mut coverage, path.strip_prefix(&crates).unwrap(), &file.items);
    }
    coverage
}

fn unregistered<'a>(coverage: &'a Coverage, active: &BTreeSet<String>) -> Vec<(&'a str, &'a Path)> {
    coverage
        .uses
        .iter()
        .filter(|(code, _)| !active.contains(*code))
        .map(|(code, path)| (code.as_str(), path.as_path()))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, path::Path};

    use sofi_test_common::fixture;

    use crate::architecture::{
        diagnostics::{Coverage, producers, scan, unregistered},
        root,
    };

    #[test]
    fn producers_cover_the_explain_catalog() {
        // cli_docs checks these generated filenames against entries() exactly;
        // the CLI list, lookup and retirement locks test that same iterator.
        let repo = root();
        let active: BTreeSet<_> = fixture::entries(repo.join("docs/diagnostics"))
            .unwrap()
            .iter()
            .filter(|p| !p.ends_with("index.md"))
            .map(|p| p.file_stem().unwrap().to_str().unwrap().to_owned())
            .collect();
        let coverage = producers(&repo);
        let unknown = unregistered(&coverage, &active);
        let unused: Vec<_> =
            active.iter().filter(|code| !coverage.uses.contains_key(*code)).collect();
        assert!(
            coverage.missing.is_empty() && unknown.is_empty() && unused.is_empty(),
            "missing diagnostic code or delegation:\n{}unregistered: {unknown:?}\nunused: {unused:?}",
            coverage.missing
        );
    }

    #[test]
    fn only_explicit_codes_and_delegation_count() {
        let file = syn::parse_file(
            r#"
            #[cfg_attr(feature = "cli", derive(miette::Diagnostic))]
            enum Native {
                #[cfg_attr(feature = "cli", diagnostic(code(SOFI9999)))] Unregistered,
                #[diagnostic(transparent)] Wrap(Other),
                TypedCause(#[diagnostic_source] Other),
                UntypedCause(#[source] Other),
                #[diagnostic(forward(source))] Context { source: Other },
                #[diagnostic(forward(source), code = "SOFI9994")] Override { source: Other },
                #[cfg_attr(test, diagnostic(code(SOFI9998)))]
                #[diagnostic(help("code(SOFI9998)"))] New,
            }
            #[derive(thiserror::Error)] enum Typed { Old, Added }
            impl Typed {
                fn diagnostic_code(&self) -> &'static str {
                    match self { Self::Old => "SOFI9997", _ => "SOFI9996" }
                }
            }
            fn report() { json!({"code": "SOFI9995"}); }
        "#,
        )
        .unwrap();
        let mut coverage = Coverage::default();
        scan(&mut coverage, Path::new("fixture"), &file.items);
        assert_eq!(
            coverage.missing,
            "fixture: Native::UntypedCause\nfixture: Native::New\nfixture: Typed::Added\n"
        );
        let active = BTreeSet::from([String::from("SOFI9996")]);
        let unknown = unregistered(&coverage, &active);
        assert_eq!(
            unknown.into_iter().map(|(code, _)| code).collect::<Vec<_>>(),
            ["SOFI9994", "SOFI9995", "SOFI9997", "SOFI9999"]
        );
    }
}
