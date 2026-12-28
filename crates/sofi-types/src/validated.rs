//! Non-empty collections and applicative validation combinators.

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
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::validated::NonEmptyVec;
    /// assert_eq!(NonEmptyVec::singleton(42).into_vec(), vec![42]);
    /// ```
    #[must_use]
    pub fn singleton(head: T) -> Self {
        Self(Box::new((head, Vec::new())))
    }

    /// Collects the items in order, returning `None` for an empty iterator.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::validated::NonEmptyVec;
    ///
    /// assert_eq!(NonEmptyVec::try_from_iter(1..=3).map(NonEmptyVec::into_vec), Some(vec![1, 2, 3]));
    /// assert_eq!(NonEmptyVec::try_from_iter(0..0), None);
    /// ```
    #[must_use]
    pub fn try_from_iter(items: impl IntoIterator<Item = T>) -> Option<Self> {
        let mut iter = items.into_iter();
        iter.next().map(|head| Self(Box::new((head, iter.collect()))))
    }

    /// Borrows every element in order.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::validated::NonEmptyVec;
    /// let items = NonEmptyVec::singleton(1);
    /// assert_eq!(items.iter().copied().collect::<Vec<_>>(), vec![1]);
    /// ```
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        once(&self.0.0).chain(&self.0.1)
    }

    /// Converts into a standard `Vec<T>`, preserving order.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::validated::NonEmptyVec;
    /// assert_eq!(NonEmptyVec::singleton("a").into_vec(), vec!["a"]);
    /// ```
    #[must_use]
    pub fn into_vec(self) -> Vec<T> {
        let (head, tail) = *self.0;
        once(head).chain(tail).collect()
    }

    /// Unpacks the guaranteed first element and the remaining elements.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::validated::NonEmptyVec;
    /// assert_eq!(NonEmptyVec::singleton(1).into_parts(), (1, vec![]));
    /// ```
    #[must_use]
    pub fn into_parts(self) -> (T, Vec<T>) {
        *self.0
    }

    /// Unwraps a single element, or returns every element as `Err(vec)` when more than one exists.
    ///
    /// # Errors
    ///
    /// Returns all elements in order as a `Vec<T>` when there are two or more.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::validated::NonEmptyVec;
    /// assert_eq!(NonEmptyVec::singleton(7).try_into_single(), Ok(7));
    /// ```
    pub fn try_into_single(self) -> Result<T, Vec<T>> {
        let (head, tail) = *self.0;
        into_single_or_vec(head, tail)
    }

    /// Appends `other` after `self`, preserving order.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::validated::NonEmptyVec;
    /// let combined = NonEmptyVec::singleton(1).append(NonEmptyVec::singleton(2));
    /// assert_eq!(combined.into_vec(), vec![1, 2]);
    /// ```
    #[must_use]
    pub fn append(self, other: Self) -> Self {
        self.append_items(other)
    }

    fn append_items(mut self, items: impl IntoIterator<Item = T>) -> Self {
        let tail = core::mem::take(&mut self.0.1);
        self.0.1 = tail.into_iter().chain(items).collect();
        self
    }

    /// Transforms every element with `f`.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::validated::NonEmptyVec;
    /// assert_eq!(NonEmptyVec::singleton(2).map(|x| x * 3).into_vec(), vec![6]);
    /// ```
    #[must_use]
    pub fn map<U>(self, mut f: impl FnMut(T) -> U) -> NonEmptyVec<U> {
        let (head, tail) = *self.0;
        NonEmptyVec(Box::new((f(head), tail.into_iter().map(f).collect())))
    }
}

impl<T> TryFrom<Vec<T>> for NonEmptyVec<T> {
    type Error = ();

    fn try_from(items: Vec<T>) -> Result<Self, Self::Error> {
        Self::try_from_iter(items).ok_or(())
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
///
/// # Examples
///
/// ```
/// use sofi_types::validated::{self, Validated};
///
/// let name: Validated<_, &str> = Ok("button");
/// assert_eq!(validated::zip(name, Ok(2)), Ok(("button", 2)));
/// ```
pub fn zip<A, B, E>(left: Validated<A, E>, right: Validated<B, E>) -> Validated<(A, B), E> {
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
///
/// # Examples
///
/// ```
/// use sofi_types::validated;
///
/// let result: validated::Validated<_, &str> =
///     validated::collect([Err("a".into()), Ok(1), Err("b".into())]);
/// assert_eq!(result.map_err(|errors| errors.into_vec()), Err(vec!["a", "b"]));
/// ```
pub fn collect<T, E>(results: impl IntoIterator<Item = Validated<T, E>>) -> Validated<Vec<T>, E> {
    let mut iter = results.into_iter();
    iter.by_ref().collect::<Result<Vec<T>, NonEmptyVec<E>>>().map_err(|first| {
        let mut remaining = iter.filter_map(Result::err);
        match remaining.next() {
            None => first,
            Some(second) => first.append_items(second.into_iter().chain(remaining.flatten())),
        }
    })
}

#[cfg(test)]
mod tests {
    use alloc::rc::Rc;

    use crate::validated::{NonEmptyVec, Validated, collect, zip};

    #[test]
    fn rejects_empty_vec_on_conversion() {
        assert_eq!(NonEmptyVec::<u8>::try_from(Vec::new()), Err(()));
        assert_eq!(NonEmptyVec::<u8>::try_from(vec![1, 2, 3]).unwrap().into_vec(), [1, 2, 3]);
    }

    #[test]
    fn accumulates_errors_across_collect_and_zip() {
        let ok: Validated<Vec<i32>, &str> = collect([Ok(1), Ok(2)]);
        assert_eq!(ok, Ok(vec![1, 2]));

        let err = zip::<_, i32, _>(
            collect::<i32, _>([Ok(1), Err("a".into()), Err("b".into())]),
            Err(NonEmptyVec::singleton("c")),
        )
        .unwrap_err();
        assert_eq!(err.into_vec(), vec!["a", "b", "c"]);
    }

    #[test]
    fn preserves_error_order_across_large_streams() {
        let products =
            (0..4096).map(|i| zip::<(), (), _>(Err((i, 'a').into()), Err((i, 'b').into())));

        let errors = collect(products).unwrap_err();

        assert!(errors.into_iter().eq((0..4096).flat_map(|i| [(i, 'a'), (i, 'b')])));
    }

    #[test]
    fn retains_grouped_errors_on_single_failure() {
        let errors = NonEmptyVec::try_from_iter([1, 2, 3]).unwrap();

        let result = collect([Ok(()), Err(errors), Ok(())]);

        assert_eq!(result.unwrap_err().into_vec(), [1, 2, 3]);
    }

    #[test]
    fn drops_successes_eagerly_after_first_error() {
        let value = Rc::new(());
        let results =
            (0..6).inspect(|&i| assert!(i < 2 || Rc::strong_count(&value) == 1)).map(|i| match i {
                0 | 2 | 4 => Ok(Rc::clone(&value)),
                1 => Err(NonEmptyVec::try_from_iter([1, 2]).unwrap()),
                3 => Err(3.into()),
                _ => Err(NonEmptyVec::try_from_iter([4, 5]).unwrap()),
            });
        assert_eq!(collect(results).unwrap_err().into_vec(), [1, 2, 3, 4, 5]);
    }
}
