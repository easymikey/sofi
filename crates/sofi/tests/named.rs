//! Named types resolved from the hand-written `named` package fixture.

use sofi::{Diagnostic, Generated, html::Elements};

const PACKAGE: &str = "tests/fixtures/named";

/// The fixture manifest with its `.d.ts` files under `types`.
fn elements(types: &str) -> Elements {
    Elements::new("tests/fixtures/named.json").types(types)
}

fn generated() -> String {
    elements(PACKAGE)
        .generate()
        .map(|generated| generated.to_string())
        .unwrap_or_else(|errors| errors.to_string())
}

/// A module can be shared between threads, so a build script or a test
/// harness may generate several at once.
const _: fn() = || {
    fn is_send_sync<T: Send + Sync>() {}
    is_send_sync::<Generated>();
};

/// The text of every `Unresolved` diagnostic for the fixture with `types`.
fn unresolved(types: &str) -> Vec<String> {
    elements(types)
        .generate()
        .iter()
        .flat_map(Generated::diagnostics)
        .filter(|diagnostic| matches!(diagnostic, Diagnostic::Unresolved { .. }))
        .map(ToString::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without the directory every named type is unknown (`Event` is a host type,
    /// so `pick` is `string`). With it only cycles
    /// and unknown names (`loop`, `missing`) stay unknown; `b.d.ts` declares its
    /// own `Event`, so `Event | string` (`pick`) is not narrowed to `string` by
    /// dropping a host part; generic instances (`boxed`, `choice`) are lowered.
    #[test]
    fn named_types_come_from_the_types_directory() {
        assert_eq!(
            unresolved("tests/fixtures/no-such-directory"),
            [
                "<x-a> size, tone, shade, align, level, loop, missing, boxed, choice typed Unknown",
                "<x-b> size typed Unknown",
            ]
        );
        assert_eq!(
            unresolved(PACKAGE),
            ["<x-a> loop, missing typed Unknown", "<x-b> pick typed Unknown"]
        );
    }

    #[test]
    fn snapshot() {
        insta::assert_snapshot!(generated());
    }

    /// A plan can be built on one thread and run on another.
    const _: fn() = is_send_sync::<sofi::Codegen>;

    const fn is_send_sync<T: Send + Sync>() {}

    fn is_input(value: &serde_json::Value) -> bool {
        value.pointer("/kind").and_then(serde_json::Value::as_str) == Some("input")
    }

    fn input_path(value: &serde_json::Value) -> Option<std::path::PathBuf> {
        value
            .pointer("/file/path")
            .and_then(serde_json::Value::as_str)
            .map(std::path::PathBuf::from)
    }

    #[test]
    fn a_run_reports_the_d_ts_files_generation_reads_as_inputs() {
        let dir = std::env::temp_dir().join(format!("sofi-named-{}", std::process::id()));
        let effects = sofi::Codegen::file("named.rs", elements(PACKAGE))
            .check(&dir)
            .map_err(|errors| errors.to_string());
        let inputs: Vec<std::path::PathBuf> = effects
            .iter()
            .flatten()
            .filter_map(|effect| serde_json::to_value(effect).ok())
            .filter(is_input)
            .filter_map(|value| input_path(&value))
            .collect();
        assert!(inputs.contains(&std::path::PathBuf::from("tests/fixtures/named.json")));
        assert!(
            inputs.iter().any(|path| path.extension().is_some_and(|ext| ext == "ts")),
            "{inputs:?}"
        );
        assert_eq!(
            inputs.len(),
            inputs.iter().collect::<std::collections::BTreeSet<_>>().len(),
            "each input once: {inputs:?}"
        );
        assert!(inputs.iter().all(|path| path.is_relative()), "no machine path: {inputs:?}");
    }
}
