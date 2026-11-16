//! The `sofi` binary against a local npm registry: one test binary, so the
//! shared `support` module is used as a whole.

mod add;
mod audit;
mod init;
mod outdated;
mod pins;
mod prune;
mod registry;
mod registry_dependency;
mod remove;
mod script;
mod support;
mod update;
mod why;

#[path = "../support/mod.rs"]
mod shared;
