//! Heap links for suspended searches and event waves. Adding or removing a
//! link is constant work, even for many requirements of the same package.

use core::fmt;

pub(crate) struct Stack<T>(Option<Box<Link<T>>>);

struct Link<T> {
    item: T,
    previous: Option<Box<Self>>,
}

impl<T> Default for Stack<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Stack<T> {
    pub(crate) const fn new() -> Self {
        Self(None)
    }

    pub(crate) fn prepend(&mut self, item: T) {
        self.0 = Some(Box::new(Link { item, previous: self.0.take() }));
    }

    pub(crate) fn pop(&mut self) -> Option<T> {
        let link = self.0.take()?;
        self.0 = link.previous;
        Some(link.item)
    }

    pub(crate) fn newest_first(&self) -> impl Iterator<Item = &T> {
        core::iter::successors(self.0.as_deref(), |link| link.previous.as_deref())
            .map(|link| &link.item)
    }
}

impl<T: fmt::Debug> fmt::Debug for Stack<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.newest_first()).finish()
    }
}

impl<T> Drop for Stack<T> {
    fn drop(&mut self) {
        // A successful search or an early error may leave the entire stack live.
        drain(self);
    }
}

fn drain<T>(stack: &mut Stack<T>) {
    while stack.pop().is_some() {}
}
