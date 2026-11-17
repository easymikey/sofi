//! The pure part of the sofi binary: everything except the real world. No
//! code here reads a file, the environment or the clock, or prints.

extern crate alloc;

pub mod app;
pub mod ask;
pub mod command;
pub mod config;
pub mod elements;
pub mod error;
pub mod event;
pub mod exchange;
pub mod fetch;
pub mod file;
pub mod lock;
pub mod npmrc;
pub mod plan;
pub mod registry;
pub mod report;
pub mod resolve;
pub mod secret;

pub use app::{Cli, Round, Subcommand, execute};
pub use command::Command;
pub use exchange::{Request, Responses};
pub use plan::{Plan, Project};
pub use sofi_types::package;

// Carries the doctests of tests/compile_fail.md: what a plan must refuse is
// pinned by the compiler, not by text.
#[cfg(doctest)]
#[doc = include_str!("../tests/compile_fail.md")]
struct CompileFail;
