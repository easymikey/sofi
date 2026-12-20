//! What to generate and where: the [`Elements`](crate::Elements) of a
//! manifest, their [`Codegen`](crate::Codegen) under an output root, the import
//! map, the changes between two modules and the cargo side of a build script.
pub(crate) mod build_script;
#[cfg(all(test, feature = "leptos"))]
mod client_ref;
#[cfg(feature = "tooling")]
pub(crate) mod diff;
pub(crate) mod elements;
pub(crate) mod import_map;
pub(crate) mod placement;
pub(crate) mod reconcile;
