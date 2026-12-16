//! What sofi reads: the Custom Elements Manifest, the `.d.ts` declarations
//! of its package and the tags it names.
use serde::Deserialize;

pub(crate) mod cem;
pub(crate) mod declarations;

/// `deprecated` on a manifest entry: a flag or a note.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
#[non_exhaustive]
pub(crate) enum Deprecated {
    /// `deprecated: true`.
    Flag(bool),
    /// `deprecated: "reason"`.
    Note(String),
}
