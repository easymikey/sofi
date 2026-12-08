//! Non-empty collections and applicative validation combinators.
#![deny(clippy::std_instead_of_core, clippy::std_instead_of_alloc, clippy::alloc_instead_of_core)]

use alloc::vec::IntoIter;
use core::iter::{Chain, Once, once};

fn into_single_or_vec<T>(head: T, tail: Vec<T>) -> Result<T, Vec<T>> {
    if tail.is_empty() { Ok(head) } else { Err(once(head).chain(tail).collect()) }
}

/// A vector guaranteed to hold at least one element.
///
/// # Examples
///
/// ```
/// use sofi_types::validated::NonEmptyVec;
///
/// let items = NonEmptyVec::singleton("a").append(NonEmptyVec::singleton("b"));
/// assert_eq!(items.into_vec(), vec!["a", "b"]);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NonEmptyVec<T>(Box<(T, Vec<T>)>);

/// A validation result accumulating one or more `E` errors when invalid.
pub type Validated<T, E> = Result<T, NonEmptyVec<E>>;

impl<T> NonEmptyVec<T> {
    /// Creates a one-element vector.
    #[must_use]
    pub fn singleton(head: T) -> Self {
        Self(Box::new((head, Vec::new())))
    }

    /// Converts an iterator into `Some(NonEmptyVec)` when non-empty.
    #[must_use]
    pub fn from_iter_non_empty(items: impl IntoIterator<Item = T>) -> Option<Self> {
        let mut iter = items.into_iter();
        iter.next().map(|head| Self(Box::new((head, iter.collect()))))
    }

    /// Borrows every element in order.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        once(&self.0.0).chain(&self.0.1)
    }

    /// Converts into a standard `Vec<T>`, preserving order.
    #[must_use]
    pub fn into_vec(self) -> Vec<T> {
        let (head, tail) = *self.0;
        once(head).chain(tail).collect()
    }

    /// Unpacks the guaranteed first element and the remaining elements.
    #[must_use]
    pub fn into_parts(self) -> (T, Vec<T>) {
        *self.0
    }

    /// Returns `Ok(single)` if this vector holds one element, or `Err(vec)` if
    /// it holds more than one.
    ///
    /// # Errors
    ///
    /// Returns all elements in order as a `Vec<T>` when there are two or more.
    pub fn try_into_single(self) -> Result<T, Vec<T>> {
        let (head, tail) = *self.0;
        into_single_or_vec(head, tail)
    }

    /// Appends `other` after `self`, preserving order.
    #[must_use]
    pub fn append(self, other: Self) -> Self {
        let (head, tail) = *self.0;
        Self(Box::new((head, tail.into_iter().chain(other).collect())))
    }

    /// Transforms every element with `f`.
    #[must_use]
    pub fn map<U>(self, mut f: impl FnMut(T) -> U) -> NonEmptyVec<U> {
        let (head, tail) = *self.0;
        NonEmptyVec(Box::new((f(head), tail.into_iter().map(f).collect())))
    }
}

impl<T> From<T> for NonEmptyVec<T> {
    fn from(head: T) -> Self {
        Self::singleton(head)
    }
}

impl<T> IntoIterator for NonEmptyVec<T> {
    type Item = T;
    type IntoIter = Chain<Once<T>, IntoIter<T>>;

    fn into_iter(self) -> Self::IntoIter {
        let (head, tail) = *self.0;
        once(head).chain(tail)
    }
}

impl<'a, T> IntoIterator for &'a NonEmptyVec<T> {
    type Item = &'a T;
    type IntoIter = Chain<Once<&'a T>, core::slice::Iter<'a, T>>;

    fn into_iter(self) -> Self::IntoIter {
        once(&self.0.0).chain(&self.0.1)
    }
}

/// Combines two independent validations without short-circuiting.
///
/// # Errors
///
/// Returns accumulated errors from `left` and `right` when either fails.
pub fn zip_validated<A, B, E>(
    left: Validated<A, E>,
    right: Validated<B, E>,
) -> Validated<(A, B), E> {
    match (left, right) {
        (Ok(a), Ok(b)) => Ok((a, b)),
        (Err(errors), Ok(_)) | (Ok(_), Err(errors)) => Err(errors),
        (Err(first), Err(second)) => Err(first.append(second)),
    }
}

/// Collects every `Ok` value, or accumulates all errors from failed validations.
///
/// # Errors
///
/// Returns accumulated errors from every `Err` item in `results`.
pub fn collect_validated<T, E>(
    results: impl IntoIterator<Item = Validated<T, E>>,
) -> Validated<Vec<T>, E> {
    let mut iter = results.into_iter();
    iter.by_ref()
        .collect::<Result<Vec<T>, NonEmptyVec<E>>>()
        .map_err(|first| iter.filter_map(Result::err).fold(first, NonEmptyVec::append))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_values_or_accumulates_all_errors_in_order() {
        let ok: Validated<Vec<i32>, &str> = collect_validated([Ok(1), Ok(2)]);
        assert_eq!(ok, Ok(vec![1, 2]));

        let err = zip_validated::<_, i32, _>(
            collect_validated::<i32, _>([Ok(1), Err("a".into()), Err("b".into())]),
            Err(NonEmptyVec::singleton("c")),
        )
        .unwrap_err();
        assert_eq!(err.into_vec(), vec!["a", "b", "c"]);
    }
}
