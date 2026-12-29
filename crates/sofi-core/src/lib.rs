//! Configuration and package resolution for the Sofi CLI.
//!
//! The shell handles filesystem access, environment variables, time and output.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]
#![deny(clippy::std_instead_of_core, clippy::std_instead_of_alloc, clippy::alloc_instead_of_core)]

#[cfg(feature = "config")]
extern crate alloc;

#[cfg(feature = "config")]
pub mod config;
#[cfg(feature = "config")]
pub mod diagnostics;
#[cfg(feature = "cli")]
pub mod fetch;
#[cfg(feature = "config")]
pub mod file;
#[cfg(feature = "config")]
pub mod registries;
#[cfg(feature = "cli")]
pub mod registry;
#[cfg(feature = "cli")]
pub mod resolve;
#[cfg(feature = "config")]
pub mod secret;
#[cfg(feature = "cli")]
mod stack;

#[cfg(feature = "cli")]
use core::fmt;

#[cfg(feature = "config")]
pub use sofi_types::{
    codegen, exports, integrity, package_json, package_name, paths, pin, range, registry_url,
    validated,
};

#[cfg(all(test, feature = "config"))]
type TestResult<T = ()> = Result<T, Box<dyn core::error::Error>>;

#[cfg(feature = "cli")]
pub(crate) fn separated(items: &[impl fmt::Display], separator: &str) -> impl fmt::Display {
    fmt::from_fn(move |f| write_separated(f, items, separator))
}

#[cfg(feature = "cli")]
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
