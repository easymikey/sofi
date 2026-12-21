#[cfg(any(feature = "dioxus", feature = "leptos"))]
use std::path::Path;
use std::{fmt::Debug, str::FromStr};

use sofi::{Backend, Codegen, Elements};

pub(crate) type Layout<E> = fn(&'static str, E) -> Codegen;

/// Each text parsed as a `T`, such as a `TagGlob` or a `RenameRule`; a text that does not parse fails the test.
pub(crate) fn parsed<T: FromStr<Err: Debug>, const N: usize>(texts: [&str; N]) -> [T; N] {
    texts.map(|text| text.parse().unwrap())
}

/// The fixture `name` (without `.json`) as backend `B` describes it; the generated header names this path.
pub(crate) fn fixture<B: Backend + Default>(name: &str) -> Elements<B> {
    Elements::new(format!("fixtures/{name}.json"))
}

/// The `B`-backend code for `elements`, else the error text.
pub(crate) fn code<B: Backend + Default>(elements: &Elements<B>) -> String {
    elements
        .generate()
        .map(|generated| generated.to_string())
        .unwrap_or_else(|errors| errors.to_string())
}

/// The `B`-backend code for the fixture `name`.
pub(crate) fn fixture_code<B: Backend + Default>(name: &str) -> String {
    code(&fixture::<B>(name))
}

#[cfg(any(feature = "dioxus", feature = "leptos"))]
pub(crate) fn components(text: &str) -> &str {
    let (_, module) = text.split_once("pub mod components {").unwrap();
    module.split_once("\n}\n").unwrap().0
}

/// Compare standalone layouts after rustfmt, but snapshot the include! source
/// and require its multiline macro bodies to survive in the standalone files.
#[cfg(any(feature = "dioxus", feature = "leptos"))]
pub(crate) fn shoelace_components<B: Backend + Default + 'static>(markup: &str) -> String {
    let elements = || fixture::<B>("shoelace-2.20.1");
    let included = elements().generate().unwrap().to_string();
    let file = Codegen::file("elements.rs", elements()).output().unwrap();
    let modules = Codegen::modules("elements", elements()).output().unwrap();
    let standalone = components(&file.files[Path::new("elements.rs")]);
    let split = components(&modules.files[Path::new("elements/mod.rs")]);
    assert_eq!(standalone, split);
    let start = format!("\n        {markup} {{\n");
    let original = components(&included);
    assert!(original.contains(&start));
    let body = |part| str::split_once(part, "\n        }").unwrap().0;
    assert!(original.split(&start).skip(1).map(body).eq(split.split(&start).skip(1).map(body)));
    original.to_owned()
}
