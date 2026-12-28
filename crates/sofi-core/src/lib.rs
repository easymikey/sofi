//! Pure command planning for the Sofi CLI.
//!
//! The shell handles filesystem access, environment variables, time and output.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

#[cfg(feature = "config")]
extern crate alloc;

#[cfg(feature = "cli")]
pub mod advisory;
#[cfg(feature = "cli")]
pub mod cli;
#[cfg(feature = "cli")]
pub mod command;
#[cfg(feature = "config")]
pub mod config;
#[cfg(feature = "config")]
pub mod diagnostics;
#[cfg(feature = "cli")]
pub mod elements;
#[cfg(feature = "cli")]
pub mod error;
#[cfg(feature = "cli")]
pub mod event;
#[cfg(feature = "cli")]
pub mod exchange;
#[cfg(feature = "cli")]
pub mod fetch;
#[cfg(feature = "config")]
pub mod file;
#[cfg(feature = "config")]
pub mod npmrc;
#[cfg(feature = "cli")]
pub mod plan;
#[cfg(feature = "cli")]
pub mod registry;
#[cfg(feature = "cli")]
pub mod report;
#[cfg(feature = "cli")]
pub mod resolve;
#[cfg(feature = "config")]
pub mod secret;
#[cfg(feature = "cli")]
mod stack;

#[cfg(feature = "config")]
use core::fmt;

#[cfg(feature = "cli")]
pub use cli::{Round, execute};
#[cfg(feature = "cli")]
pub use command::Command;
#[cfg(feature = "cli")]
pub use exchange::{Request, Requests, Responses};
#[cfg(feature = "cli")]
pub use plan::{Plan, Project};
#[cfg(feature = "config")]
pub use sofi_types::{
    codegen, exports, integrity, package_json, package_name, paths, pin, range, registry_url,
    validated,
};

#[cfg(all(test, feature = "config"))]
type TestResult<T = ()> = Result<T, Box<dyn core::error::Error>>;

#[cfg(feature = "config")]
pub(crate) fn separated(items: &[impl fmt::Display], separator: &str) -> impl fmt::Display {
    fmt::from_fn(move |f| write_separated(f, items, separator))
}

#[cfg(feature = "config")]
fn write_separated(
    f: &mut fmt::Formatter<'_>,
    items: &[impl fmt::Display],
    separator: &str,
) -> fmt::Result {
    let Some((first, rest)) = items.split_first() else { return Ok(()) };
    write!(f, "{first}")?;
    for item in rest {
        write!(f, "{separator}{item}")?;
    }
    Ok(())
}
