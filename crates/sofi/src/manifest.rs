//! What sofi reads: the Custom Elements Manifest, the `.d.ts` declarations
//! of its package and the tags it names.

pub(crate) mod cem;
pub(crate) mod declarations;

pub(crate) use sofi_codegen::ir::Deprecated;
