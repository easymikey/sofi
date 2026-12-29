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
    (@display $ty:ty) => {
        impl core::fmt::Display for $ty {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
    (@parse $ty:ty, err = $err:ty, parse = $parse:expr $(, from = $source:ty)?) => {
        impl_str_newtype!(@display $ty);

        impl core::str::FromStr for $ty {
            type Err = $err;

            fn from_str(text: &str) -> Result<Self, $err> {
                $parse(text)
            }
        }

        $(
            impl TryFrom<$source> for $ty {
                type Error = $err;

                fn try_from(text: $source) -> Result<Self, $err> {
                    text.parse()
                }
            }
        )?
    };
    ($ty:ident, $(err = $err:ty, parse = $parse:expr,)? doc = $doc:literal) => {
        impl $ty {
            #[doc = $doc]
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
        $(impl_str_newtype!(@parse $ty, err = $err, parse = $parse, from = String);)?
    };
}

/// Maud API used by generated Rust bindings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MaudVersion {
    /// Maud 0.27 with `Render`.
    #[default]
    V027,
    /// Maud 0.28 with `ToHtml`.
    V028,
}

impl MaudVersion {
    const COMPILED: Self = if cfg!(all(feature = "maud-0-28", not(feature = "maud-0-27"))) {
        Self::V028
    } else {
        Self::V027
    };

    /// Selects the in-process API, preferring 0.27 when both versions are enabled.
    ///
    /// # Examples
    /// ```
    /// let version = sofi_types::MaudVersion::compiled();
    /// ```
    #[must_use]
    pub const fn compiled() -> Self {
        Self::COMPILED
    }
}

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
pub mod integrity;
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
#[doc(hidden)]
pub mod record;
#[cfg(feature = "config")]
pub mod registry_url;
pub mod text;
#[cfg(feature = "model")]
pub mod validated;
