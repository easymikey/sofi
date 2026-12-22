//! Failed checks of generated Rust before returning it to the caller.

use sofi_types::codegen::Error;

/// A check of the generator's own output that failed; [`Error::Internal`]
/// boxes it as its source.
#[derive(Debug, thiserror::Error)]
pub(in crate::engine) enum GenerationError {
    /// The generated Rust does not parse.
    #[cfg(feature = "pretty")]
    #[error("cannot emit Rust")]
    Emit(#[source] syn::Error),
    /// A shared item names an element struct, so it cannot stay when the
    /// element's feature is off.
    #[cfg(feature = "pretty")]
    #[error("cannot put elements behind features as {0} names them")]
    SharedNamesElement(String),
    /// A backend emitted two markup bodies under one placeholder.
    #[error("two markup bodies for {0}")]
    DuplicateBody(String),
    /// A doc, a string or a markup body contains the text of a placeholder.
    #[error("a doc, a string or a body contains the markup placeholder {0}")]
    PlaceholderInText(String),
    /// A markup body's placeholder is not exactly one identifier of the code,
    /// or a placeholder identifier has no body.
    #[error("markup placeholder {0} must occur once in the code, with one body")]
    UnmatchedPlaceholder(String),
}

impl GenerationError {
    pub(in crate::engine) fn in_manifest(self, manifest: &str) -> Error {
        Error::Internal { manifest: manifest.into(), source: Box::new(self) }
    }
}

#[cfg(test)]
mod tests {
    use sofi_types::codegen::Errors;

    use crate::engine::error::GenerationError;

    #[test]
    fn an_internal_error_prints_its_detail_on_one_line() {
        let error = GenerationError::DuplicateBody("p".to_owned()).in_manifest("a.json");
        assert_eq!(
            Errors::from(error).to_string(),
            "sofi generated invalid code for a.json; please report it: two markup bodies for p"
        );
    }
}
