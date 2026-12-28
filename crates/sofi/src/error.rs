//! The errors of a run live in `sofi-types`; this holds what combines them.

use sofi_types::codegen::{Error, Errors};

/// External formatter failures are internal errors of the current placement.
#[derive(Debug, thiserror::Error)]
pub(crate) enum GenerationError {
    #[error("cannot format generated Rust: {0}")]
    Format(#[source] std::sync::Arc<std::io::Error>),
    #[error("cannot format generated Rust: rustfmt omitted a file")]
    MissingFormattedFile,
}

impl GenerationError {
    pub(crate) fn in_manifest(self, manifest: &std::path::Path) -> Error {
        Error::Internal { manifest: manifest.to_path_buf(), source: Box::new(self) }
    }
}

/// `Ok` when `errors` is empty, else all of them.
pub(crate) fn check(errors: Vec<Error>) -> Result<(), Errors> {
    errors.into_iter().map(Errors::from).reduce(Errors::combine).map(Err).unwrap_or(Ok(()))
}

/// Both results when both succeed, else every error of both.
pub(crate) fn both<A, B>(a: Result<A, Errors>, b: Result<B, Errors>) -> Result<(A, B), Errors> {
    match (a, b) {
        (Ok(a), Ok(b)) => Ok((a, b)),
        (Err(errors), Ok(_)) | (Ok(_), Err(errors)) => Err(errors),
        (Err(a), Err(b)) => Err(a.combine(b)),
    }
}

/// All values when every result succeeds, else every error of every result.
pub(crate) fn all<T, E: Into<Errors>>(
    results: impl IntoIterator<Item = Result<T, E>>,
) -> Result<Vec<T>, Errors> {
    let (values, errors): (Vec<_>, Vec<_>) = results.into_iter().partition(Result::is_ok);
    errors
        .into_iter()
        .filter_map(Result::err)
        .map(Into::into)
        .reduce(Errors::combine)
        .map(Err)
        .unwrap_or_else(|| Ok(values.into_iter().filter_map(Result::ok).collect()))
}

#[cfg(test)]
mod tests {
    use sofi_types::{
        codegen::{Error, Errors},
        element::TagName,
    };

    use crate::error::all;

    fn bad(text: &str) -> Result<(), Errors> {
        let renamed = |tag| Error::RenamedTag {
            tag,
            from: "x-*".to_owned(),
            to: "y-*".to_owned(),
            renamed: text.to_owned(),
        };
        "x-a".parse::<TagName>().map(|tag| Err(renamed(tag).into())).unwrap_or(Ok(()))
    }

    #[test]
    fn all_keeps_every_error_in_order() {
        let shown = all([Ok(1), bad("a").map(|()| 2), Ok(3), bad("b").map(|()| 4)])
            .map_err(|errors| errors.to_string());
        assert_eq!(
            shown,
            Err("2 errors:\n  \
                 renaming <x-a> with \"x-*\" = \"y-*\" gives \"a\", which is not a custom element name\n  \
                 renaming <x-a> with \"x-*\" = \"y-*\" gives \"b\", which is not a custom element name"
                .to_owned())
        );
    }

    #[test]
    fn all_keeps_every_value_in_order() {
        let values = all([Ok::<_, Errors>(1), Ok(2), Ok(3)]).ok();
        assert_eq!(values, Some(vec![1, 2, 3]));
    }

    #[test]
    fn generation_error_in_manifest_keeps_path_and_code() {
        let error = crate::error::GenerationError::MissingFormattedFile
            .in_manifest(std::path::Path::new("ui/custom-elements.json"));
        assert_eq!(error.diagnostic_code(), "SOFI0512");
        assert_eq!(error.diagnostic_path(), Some(std::path::Path::new("ui/custom-elements.json")));
        assert_eq!(
            error.to_string(),
            "sofi generated invalid code for ui/custom-elements.json; please report it"
        );
    }
}
