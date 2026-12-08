//! Shared types of sofi.
//!
//! This crate is internal and makes no stability promise. Use the types
//! through `sofi` or `sofi-core`, which re-export them.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

extern crate alloc;

/// Implements string-newtype accessors and standard conversion traits.
macro_rules! impl_str_newtype {
    (@str_traits $ty:ty) => {
        impl core::fmt::Display for $ty {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl AsRef<str> for $ty {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl core::borrow::Borrow<str> for $ty {
            fn borrow(&self) -> &str {
                self.as_str()
            }
        }

        impl core::ops::Deref for $ty {
            type Target = str;

            fn deref(&self) -> &str {
                self.as_str()
            }
        }
    };
    (@parse_traits $ty:ty, err = $err:ty, parse = $parse:expr) => {
        impl core::str::FromStr for $ty {
            type Err = $err;

            fn from_str(text: &str) -> Result<Self, $err> {
                $parse(text)
            }
        }

        impl TryFrom<&str> for $ty {
            type Error = $err;

            fn try_from(text: &str) -> Result<Self, $err> {
                core::str::FromStr::from_str(text)
            }
        }

        impl TryFrom<String> for $ty {
            type Error = $err;

            fn try_from(text: String) -> Result<Self, $err> {
                core::str::FromStr::from_str(&text)
            }
        }
    };
    (@custom_as_str $ty:ty, err = $err:ty, parse = $parse:expr) => {
        impl_str_newtype!(@str_traits $ty);
        impl_str_newtype!(@parse_traits $ty, err = $err, parse = $parse);
    };
    ($ty:ident, doc = $doc:literal) => {
        impl $ty {
            #[doc = $doc]
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        impl_str_newtype!(@str_traits $ty);
    };
    ($ty:ident, err = $err:ty, parse = $parse:expr, doc = $doc:literal) => {
        impl_str_newtype!($ty, doc = $doc);
        impl_str_newtype!(@parse_traits $ty, err = $err, parse = $parse);
    };
}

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
pub mod validated;
