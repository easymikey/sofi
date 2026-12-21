use sofi::{Diagnostic, GeneratedModule, html::Elements};

const PACKAGE: &str = "fixtures/named";

/// The fixture manifest with its `.d.ts` files under `types`.
fn elements(types: &str) -> Elements {
    Elements::new("fixtures/named.json").types(types)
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
    is_send_sync::<GeneratedModule>();
};

/// The text of every `Unresolved` diagnostic for the fixture with `types`.
fn unresolved(types: &str) -> Vec<String> {
    elements(types)
        .generate()
        .iter()
        .flat_map(GeneratedModule::diagnostics)
        .filter(|diagnostic| matches!(diagnostic, Diagnostic::Unresolved { .. }))
        .map(ToString::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::named::{PACKAGE, elements, generated, unresolved};

    /// Without the directory every named type is unknown (`Event` is a host type,
    /// so `pick` is `string`). With it only cycles
    /// and unknown names (`loop`, `missing`) stay unknown; `b.d.ts` declares its
    /// own `Event`, so `Event | string` (`pick`) is not narrowed to `string` by
    /// dropping a host part; generic instances (`boxed`, `choice`) are lowered.
    #[test]
    fn named_types_come_from_the_types_directory() {
        assert_eq!(
            unresolved("fixtures/no-such-directory"),
            [
                "<x-a> attribute size: type \"Size\" is not modelled",
                "<x-a> attribute tone: type \"Size | 'huge'\" is not modelled",
                "<x-a> attribute shade: type \"Shade\" is not modelled",
                "<x-a> attribute align: type \"Align\" is not modelled",
                "<x-a> attribute level: type \"Level\" is not modelled",
                "<x-a> attribute loop: type \"Loop\" is not modelled",
                "<x-a> attribute missing: type \"Missing\" is not modelled",
                "<x-a> attribute boxed: type \"Box<number>\" is not modelled",
                "<x-a> attribute choice: type \"Choice<'x'>\" is not modelled",
                "<x-b> attribute size: type \"Size\" is not modelled",
            ]
        );
        assert_eq!(
            unresolved(PACKAGE),
            [
                "<x-a> attribute loop: type \"Loop\" is not modelled",
                "<x-a> attribute missing: type \"Missing\" is not modelled",
                "<x-b> attribute pick: type \"Event | string\" is not modelled",
            ]
        );
    }

    #[test]
    fn snapshot() {
        insta::assert_snapshot!(generated());
    }

    /// A plan can be built on one thread and run on another.
    const _: fn() = is_send_sync::<sofi::Codegen>;

    const fn is_send_sync<T: Send + Sync>() {}

    #[test]
    fn a_run_reports_the_d_ts_files_generation_reads_as_inputs() {
        let output = sofi::Codegen::file("named.rs", elements(PACKAGE)).output().unwrap();
        insta::assert_debug_snapshot!(output.inputs);
    }
}
