//! The `sofi` binary end to end, as one test binary.

mod binstall;
mod cargo_bundle;
#[cfg(test)]
mod cli;
mod cli_build;
mod cli_docs;
#[cfg(test)]
mod npm;
mod support;
