//! The pure part of the sofi binary: everything except the real world. No
//! code here reads a file, the environment or the clock, or prints.

extern crate alloc;

pub mod config;
pub mod npmrc;
pub mod package;
pub mod registry;
pub mod resolve;
