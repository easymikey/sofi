//! The `sofi` binary end to end, as one test binary.
#![expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "integration tests check disk outputs and bind localhost mock servers"
)]

mod cargo_bundle;
mod cli;
mod cli_docs;
mod new;
mod npm;
mod path_dependency;
mod registry_add;
#[cfg(test)]
mod registry_set;
mod support;
mod sync_and_bundle;
