//! Shared types of sofi.
//!
//! This crate is internal and makes no stability promise. Use the types
//! through `sofi` or `sofi-core`, which re-export them.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

extern crate alloc;

pub mod cargo_toml;
pub mod codegen;
pub mod diff;
pub mod element;
mod error;
pub mod exports;
pub mod integrity;
pub mod lint;
pub mod package_json;
pub mod package_name;
pub mod paths;
pub mod pin;
pub mod range;
pub mod reconcile;
pub mod registry_url;
