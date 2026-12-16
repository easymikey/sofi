//! The pure part of the sofi binary: everything except the real world. No
//! code here reads a file, the environment or the clock, or prints.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

extern crate alloc;

pub mod advisory;
pub mod cli;
pub mod command;
pub mod config;
pub mod diagnostics;
pub mod elements;
pub mod error;
pub mod event;
pub mod exchange;
pub mod fetch;
pub mod file;
pub mod npmrc;
pub mod plan;
pub mod registry;
pub mod report;
pub mod resolve;
pub mod secret;
mod stack;

pub use cli::{Cli, Round, Subcommand, execute};
pub use command::Command;
pub use exchange::{Request, Requests, Responses};
pub use plan::{Plan, Project};
pub use sofi_types::{
    codegen, exports, integrity, package_json, package_name, paths, pin, range, registry_url,
    validated,
};
