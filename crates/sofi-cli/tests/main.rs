//! The `sofi` binary end to end, as one test binary.

mod binstall;
mod cargo_bundle;
mod cli;
mod cli_build;
mod cli_docs;
mod new;
mod npm;
mod path_dependency;
mod registry_add;
#[cfg(test)]
mod registry_set;
mod support;
mod sync_and_bundle;
