//! Defines URL prefixes for self-hosted or CDN-hosted packages.

use core::net::Ipv6Addr;

/// Holds the root-relative path or absolute HTTP(S) URL prefix for import-map packages.
///
/// # Examples
///
/// ```
/// # use sofi_types::import_base::{ImportBase, ImportBaseProblem};
/// # fn main() -> Result<(), ImportBaseProblem> {
/// assert_eq!("/vendor/".parse::<ImportBase>()?, ImportBase::default());
/// assert!("vendor".parse::<ImportBase>().is_err());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct ImportBase(String);

/// Describes why an [`ImportBase`] spelling was rejected.
///
/// # Examples
///
/// ```
/// use sofi_types::import_base::{ImportBase, ImportBaseProblem};
/// assert_eq!("".parse::<ImportBase>(), Err(ImportBaseProblem::Empty));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ImportBaseProblem {
    /// Rejects an empty base.
    #[error("the import base is empty")]
    Empty,
    /// Rejects text that is neither a root-relative path nor an HTTP(S) URL.
    #[error("{:?} is neither a path from the root (/vendor) nor an absolute http(s) URL", crate::range::diagnostic_value(.0))]
    Neither(String),
    /// Rejects `/` itself so vendored packages do not collide with site root routes.
    #[error("the import base is the root itself, give a directory such as /vendor")]
    Root,
    /// Rejects characters disallowed in a URL prefix.
    #[error("the import base has {0:?}, which a URL prefix cannot have")]
    Character(char),
}

impl ImportBaseProblem {
    /// Returns the stable diagnostic code for this failure.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::import_base::ImportBaseProblem;
    /// assert_eq!(ImportBaseProblem::Empty.diagnostic_code(), "SOFI0240");
    /// ```
    #[must_use]
    pub const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::Empty => "SOFI0240",
            Self::Neither(_) => "SOFI0241",
            Self::Root => "SOFI0242",
            Self::Character(_) => "SOFI0243",
        }
    }
}

impl_str_newtype!(
    ImportBase,
    err = ImportBaseProblem,
    parse = parse_import_base,
    doc = "Returns the URL prefix without any trailing slash."
);

fn parse_import_base(text: &str) -> Result<ImportBase, ImportBaseProblem> {
    let kept = text.trim_end_matches('/');
    let url = is_http_url(text);
    let path = text.starts_with('/') && !text.starts_with("//");
    match text.chars().find(|c| c.is_whitespace() || c.is_control() || "?#\\".contains(*c)) {
        _ if text.is_empty() => Err(ImportBaseProblem::Empty),
        Some(c) => Err(ImportBaseProblem::Character(c)),
        None if path && kept.is_empty() => Err(ImportBaseProblem::Root),
        None if path || url => Ok(ImportBase(kept.to_owned())),
        None => Err(ImportBaseProblem::Neither(text.to_owned())),
    }
}

fn is_http_url(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")) else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    let host_port = authority.rsplit_once('@').map(|(_, hp)| hp).unwrap_or(authority);
    valid_host_port(host_port)
}

fn valid_host_port(authority: &str) -> bool {
    if let Some(after_open) = authority.strip_prefix('[') {
        return valid_ipv6_port(after_open);
    }
    if authority.contains(['[', ']']) {
        return false;
    }
    match authority.split_once(':') {
        Some((host, port)) => valid_host(host) && valid_port(port),
        None => valid_host(authority),
    }
}

fn valid_ipv6_port(after_open: &str) -> bool {
    after_open.split_once(']').is_some_and(|(addr, after_close)| {
        addr.parse::<Ipv6Addr>().is_ok() && valid_port_suffix(after_close)
    })
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && !host.contains([':', '[', ']', '@', '<', '>', '"', '`', '{', '}', '|', '^', '%'])
}

fn valid_port_suffix(suffix: &str) -> bool {
    suffix.is_empty() || suffix.strip_prefix(':').is_some_and(valid_port)
}

fn valid_port(port: &str) -> bool {
    port.is_empty() || (port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok())
}

impl Default for ImportBase {
    fn default() -> Self {
        Self("/vendor".to_owned())
    }
}

impl ImportBase {
    /// Formats the URL of a vendored package directory.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::import_base::ImportBase;
    /// assert_eq!(ImportBase::default().package("lit", "3.1.0"), "/vendor/lit@3.1.0");
    /// ```
    #[must_use]
    pub fn package(&self, name: &str, version: &str) -> String {
        alloc::format!("{}/{name}@{version}", self.0)
    }
}
