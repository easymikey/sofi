//! Named types resolved from the hand-written `named` package fixture.

use sofi_core::{Diagnostic, Generated, html::Elements};

const FIXTURE: &str = include_str!("fixtures/named.json");
const PACKAGE: &str = "tests/fixtures/named";

/// The fixture manifest with its `.d.ts` files under `types`.
fn elements(types: &str) -> Elements {
    Elements::new("tests/fixtures/named.json").types(types)
}

fn generated() -> String {
    elements(PACKAGE).generate().map_or_else(
        |errors| errors.to_string(),
        |generated| generated.to_string(),
    )
}

/// A module can be shared between threads, so a build script or a test
/// harness may generate several at once.
const _: fn() = || {
    fn is_send_sync<T: Send + Sync>() {}
    is_send_sync::<Generated>();
};

#[test]
fn named_types_come_from_the_types_directory() {
    let empty = elements("tests/fixtures/no-such-directory")
        .generate()
        .map_or_else(
            |errors| errors.to_string(),
            |generated| generated.to_string(),
        );
    assert_eq!(empty.matches("pub enum Size {").count(), 0);
    assert_eq!(generated().matches("pub enum Size {").count(), 1);
}

#[test]
fn unmodelled_types_are_counted_once_each() {
    let counts: Vec<usize> = elements(PACKAGE)
        .generate()
        .iter()
        .flat_map(Generated::diagnostics)
        .filter_map(|diagnostic| {
            if let Diagnostic::Unresolved { count } = diagnostic {
                Some(*count)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(counts, vec![3]);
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
        Ok(vec![
            ("Event | string".to_owned(), 1),
            ("Loop".to_owned(), 1),
            ("Missing".to_owned(), 1)
        ])
    );
}

/// `b.d.ts` declares its own `Event`, so `Event | string` is not narrowed to
/// `string` by dropping a host part; it stays unmodelled.
#[test]
fn package_type_named_like_a_host_type_is_not_host() {
    let unknown = sofi_core::type_coverage(FIXTURE, Some(PACKAGE.as_ref()))
        .map(|coverage| coverage.unknown)
        .map_err(|error| error.to_string());
    assert!(
        unknown
            .as_ref()
            .is_ok_and(|names| names.contains(&("Event | string".to_owned(), 1))),
        "{unknown:?}"
    );
}

#[test]
fn generic_instances_are_lowered() {
    let unknown = sofi_core::type_coverage(FIXTURE, Some(PACKAGE.as_ref()))
        .map(|coverage| coverage.unknown)
        .map_err(|error| error.to_string());
    assert!(
        unknown.as_ref().is_ok_and(|names| !names
            .iter()
            .any(|(name, _)| name.starts_with("Box") || name.starts_with("Choice"))),
        "{unknown:?}"
    );
}

/// A plan can be built on one thread and run on another.
const _: fn() = || {
    fn is_send_sync<T: Send + Sync>() {}
    is_send_sync::<sofi_core::Plan>();
};

#[test]
fn inputs_list_the_d_ts_files_generation_reads() {
    let inputs = sofi_core::Plan::file("named.rs", elements(PACKAGE)).inputs();
    assert!(inputs.contains(std::path::Path::new("tests/fixtures/named.json")));
    assert!(
        inputs
            .iter()
            .any(|path| path.extension().is_some_and(|ext| ext == "ts")),
        "{inputs:?}"
    );
}
