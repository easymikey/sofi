use std::{fmt::Debug, str::FromStr};

use sofi::{Backend, Elements};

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
