use std::{fmt::Debug, path::Path, process::Command, str::FromStr};

use sofi::maud::Elements;
use sofi_test_common::fixture;

/// Each text parsed as a `T`, such as a `TagGlob`; a text that does not parse fails the test.
pub(crate) fn parsed<T: FromStr<Err: Debug>, const N: usize>(texts: [&str; N]) -> [T; N] {
    texts.map(|text| text.parse().unwrap())
}

/// Returns the generated Maud bindings or the generation error text.
pub(crate) fn code(elements: &Elements) -> String {
    elements
        .generate()
        .map(|generated| generated.to_string())
        .unwrap_or_else(|errors| errors.to_string())
}

pub(crate) fn fixture_code(name: &str) -> String {
    Elements::new(format!("fixtures/{name}.json")).generate().unwrap().to_string()
}

/// Check the generated public types by name, independently of source formatting.
pub(crate) fn assert_fields(code: &str, expected: &[(&str, &str, &str)]) {
    let file = syn::parse_file(code).unwrap();
    let structs: Vec<_> = file.items.iter().filter_map(public_struct).collect();
    for &(name, member, ty) in expected {
        let item = structs.iter().find(|item| item.ident == name).unwrap();
        let field = item
            .fields
            .iter()
            .find(|field| field.ident.as_ref().is_some_and(|id| id == member))
            .unwrap();
        assert!(matches!(field.vis, syn::Visibility::Public(_)));
        assert!(
            matches!(&field.ty, syn::Type::Path(path) if path.path.is_ident(ty)),
            "{name}.{member} should be {ty}"
        );
    }
}

fn public_struct(item: &syn::Item) -> Option<&syn::ItemStruct> {
    let syn::Item::Struct(item) = item else { return None };
    matches!(item.vis, syn::Visibility::Public(_)).then_some(item)
}

// Cargo can place each dependency in its own directory, even within a single profile.
pub(crate) fn with_maud(mut command: Command) -> Command {
    let output = fixture::maud_artifacts().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8(output.stderr).unwrap());
    let messages = String::from_utf8(output.stdout).unwrap();
    command.args(messages.lines().filter_map(compiler_arg));
    command
}

fn compiler_arg(message: &str) -> Option<String> {
    let artifact: serde_json::Value = serde_json::from_str(message).unwrap();
    let target = &artifact["target"];
    if artifact["reason"] != "compiler-artifact" || target["kind"][0] == "custom-build" {
        return None;
    }
    let file = artifact["filenames"][0].as_str().unwrap();
    if target["name"] == "maud" {
        return Some(format!("--extern=maud={file}"));
    }
    let dir = Path::new(file).parent().unwrap();
    Some(format!("-Ldependency={}", dir.display()))
}
