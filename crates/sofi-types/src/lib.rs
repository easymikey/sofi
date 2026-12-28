//! Internal types shared across `sofi` and `sofi-core`.
#![cfg_attr(not(any(feature = "model", test)), no_std)]
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]
#![cfg_attr(
    not(test),
    deny(clippy::std_instead_of_core, clippy::std_instead_of_alloc, clippy::alloc_instead_of_core)
)]

#[cfg(any(feature = "model", feature = "htmx", not(test)))]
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

#[cfg(feature = "model")]
pub mod cargo_toml;
#[cfg(feature = "model")]
pub mod codegen;
#[cfg(feature = "model")]
pub mod diff;
pub mod element;
#[cfg(feature = "model")]
mod error;
#[cfg(feature = "model")]
pub mod exports;
#[cfg(feature = "htmx")]
pub mod htmx;
#[cfg(feature = "model")]
pub mod import_base;
#[cfg(feature = "model")]
pub mod integrity;
#[cfg(feature = "model")]
pub mod lint;
#[cfg(feature = "model")]
pub mod package_json;
#[cfg(feature = "model")]
pub mod package_name;
#[cfg(feature = "model")]
pub mod paths;
#[cfg(feature = "model")]
pub mod pin;
#[cfg(feature = "model")]
pub mod range;
#[cfg(feature = "model")]
pub mod reconcile;
#[cfg(feature = "model")]
#[doc(hidden)]
pub mod record;
#[cfg(feature = "config")]
pub mod registry_url;
pub mod text;
#[cfg(feature = "model")]
pub mod validated;
