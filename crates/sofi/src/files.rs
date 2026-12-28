//! Gather inputs, bound reads, stage outputs, and carry out plan effects.
pub(crate) mod bounded;
pub(crate) mod output;
pub(crate) mod read;
pub(crate) mod stage;
pub(crate) mod watch;
pub(crate) mod write;

#[cfg(feature = "packages")]
use std::path::{Path, PathBuf};

/// Walk a LIFO frontier of directory batches without copying pending siblings.
#[cfg(feature = "packages")]
pub(crate) fn depth_first<T, E>(
    root: &Path,
    mut visit: impl FnMut(PathBuf) -> Result<(Vec<PathBuf>, T), E>,
) -> impl Iterator<Item = Result<T, E>> {
    let mut frame = Frame { pending: vec![root.to_owned()], parent: None };
    std::iter::from_fn(move || {
        let batch = visit(next_path(&mut frame)?);
        let (children, output) = match batch {
            Ok(pair) => pair,
            Err(error) => return Some(Err(error)),
        };
        descend(&mut frame, children);
        Some(Ok(output))
    })
}

#[cfg(feature = "packages")]
struct Frame {
    pending: Vec<PathBuf>,
    parent: Option<Box<Frame>>,
}

#[cfg(feature = "packages")]
fn next_path(frame: &mut Frame) -> Option<PathBuf> {
    while frame.pending.is_empty() {
        *frame = *frame.parent.take()?;
    }
    frame.pending.pop()
}

#[cfg(feature = "packages")]
fn descend(frame: &mut Frame, children: Vec<PathBuf>) {
    if children.is_empty() {
        return;
    }
    let pending = std::mem::replace(&mut frame.pending, children);
    if !pending.is_empty() {
        frame.parent = Some(Box::new(Frame { pending, parent: frame.parent.take() }));
    }
}
