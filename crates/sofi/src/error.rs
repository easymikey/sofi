//! The errors of a run live in `sofi-types`; this holds what combines them.

use std::path::{Path, PathBuf};

pub use sofi_types::codegen::{Error, Errors, PlacementProblem};

/// A check of the generator's own output that failed; [`Error::Internal`]
/// boxes it as its source.
#[derive(Debug, thiserror::Error)]
pub(crate) enum GenerationError {
    #[error("cannot format generated Rust: {0}")]
    Format(#[source] std::sync::Arc<std::io::Error>),
    #[error("cannot format generated Rust: rustfmt omitted a file")]
    MissingFormattedFile,
    /// The generated Rust does not parse.
    #[cfg(feature = "pretty")]
    #[error("cannot emit Rust")]
    Emit(#[source] syn::Error),
    /// A shared item names an element struct, so it cannot stay when the
    /// element's feature is off.
    #[cfg(feature = "pretty")]
    #[error("cannot put elements behind features as {0} names them")]
    SharedNamesElement(String),
    /// A port emitted two markup bodies under one placeholder.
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
    /// This as the [`Error::Internal`] of `manifest`.
    pub(crate) fn in_manifest(self, manifest: PathBuf) -> Error {
        Error::Internal { manifest, source: Box::new(self) }
    }
}

/// The checks of the code generator do not know the manifest: [`with_manifest_path`] adds it.
impl From<GenerationError> for Error {
    fn from(invalid: GenerationError) -> Self {
        invalid.in_manifest(PathBuf::new())
    }
}

/// The error of Rust that does not parse, of no manifest yet.
#[cfg(feature = "pretty")]
pub(crate) fn emit(error: syn::Error) -> Error {
    GenerationError::Emit(error).into()
}

/// `error`, an [`Error::Internal`] of no manifest yet being the one of `manifest`.
pub(crate) fn with_manifest_path(error: Error, manifest: &Path) -> Error {
    let Error::Internal { manifest: unnamed, source } = error else {
        return error;
    };
    let manifest = if unnamed.as_os_str().is_empty() { manifest.to_path_buf() } else { unnamed };
    Error::Internal { manifest, source }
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
    use super::{Error, Errors, GenerationError, all, with_manifest_path};
    use crate::TagName;

    #[test]
    fn an_internal_error_prints_its_detail_on_one_line() {
        let error = Error::from(GenerationError::DuplicateBody("p".to_owned()));
        let shown = Errors::from(with_manifest_path(error, "a.json".as_ref())).to_string();
        assert_eq!(
            shown,
            "sofi generated invalid code for a.json; please report it: two markup bodies for p"
        );
    }

    #[test]
    fn an_internal_error_of_a_manifest_keeps_it() {
        let error = GenerationError::DuplicateBody("p".to_owned()).in_manifest("a.json".into());
        let shown = Errors::from(with_manifest_path(error, "b.json".as_ref())).to_string();
        assert_eq!(
            shown,
            "sofi generated invalid code for a.json; please report it: two markup bodies for p"
        );
    }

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
}
