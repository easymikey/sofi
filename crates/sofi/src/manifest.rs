//! What sofi reads: the Custom Elements Manifest, the `.d.ts` declarations
//! of its package and the tags it names.
use serde::Deserialize;

pub(crate) mod cem;
pub(crate) mod declarations;
pub(crate) mod tag;

/// `deprecated` on a manifest entry: a flag or a note.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum Deprecated {
    /// `deprecated: true`.
    Flag(bool),
    /// `deprecated: "reason"`.
    Note(String),
}
