//! The `sofi` binary against a local npm registry: one test binary, so the
//! shared `support` module is used as a whole.

mod add;
mod init;
mod registry;
mod registry_dependency;
mod remove;
mod script;
mod support;
mod update;

#[path = "../support/mod.rs"]
mod shared;
