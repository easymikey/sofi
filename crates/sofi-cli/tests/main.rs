//! The `sofi` binary end to end, as one test binary.
#![expect(clippy::disallowed_methods, reason = "tests check what the binary wrote on disk")]

mod cli;
mod cli_docs;
mod npm;
mod path_dependency;
mod registry_add;
#[cfg(test)]
mod registry_set;
mod support;
