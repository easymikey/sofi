//! The errors of a run live in `sofi-types`; this holds what combines them.

use sofi_types::codegen::{Error, Errors};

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
    use sofi_types::codegen::{Error, Errors};

    use crate::error::all;

    #[test]
    fn all_keeps_every_error_in_order() {
        let bad = |path: &str| Error::NoElements { manifest: path.into() };
        let errors = all([Ok(1), Err(bad("a.json")), Ok(3), Err(bad("b.json"))]).unwrap_err();
        let paths: Vec<_> = errors.iter().filter_map(Error::diagnostic_path).collect();
        assert_eq!(paths, [std::path::Path::new("a.json"), std::path::Path::new("b.json")]);
    }

    #[test]
    fn all_keeps_every_value_in_order() {
        let values = all([Ok::<_, Errors>(1), Ok(2), Ok(3)]).ok();
        assert_eq!(values, Some(vec![1, 2, 3]));
    }
}
