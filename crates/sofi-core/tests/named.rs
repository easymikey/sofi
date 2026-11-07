//! Named types resolved from the hand-written `named` package fixture.

const FIXTURE: &str = include_str!("fixtures/named.json");
const PACKAGE: &str = "tests/fixtures/named";

fn generated() -> String {
    sofi_core::generate(FIXTURE, "tests/fixtures/named.json", Some(PACKAGE.as_ref()))
        .unwrap_or_else(|error| error.to_string())
}

#[test]
fn snapshot() {
    insta::assert_snapshot!(generated());
}

#[test]
fn shared_alias_is_emitted_once() {
    assert_eq!(generated().matches("pub enum Size {").count(), 1);
}

#[test]
fn cycles_and_unknown_names_stay_unknown() {
    let unknown = sofi_core::type_coverage(FIXTURE, Some(PACKAGE.as_ref()))
        .map(|coverage| coverage.unknown)
        .map_err(|error| error.to_string());
    assert_eq!(
        unknown,
        Ok(vec![("Loop".to_owned(), 1), ("Missing".to_owned(), 1)])
    );
}
