//! Where self-hosted or CDN-hosted packages are served from.
#![deny(clippy::std_instead_of_core, clippy::std_instead_of_alloc, clippy::alloc_instead_of_core)]

use core::{fmt, net::Ipv6Addr, str::FromStr};

/// Where the packages of the import map are served from: each package at
/// `{base}/{name}@{version}/`, where `sofi vendor` puts it.
///
/// A base is a path from the site root (`/vendor`) or an absolute http(s) URL
/// (`https://cdn.example.com/lib`); trailing slashes are dropped, so
/// `/vendor/` and `/vendor` are one base.
///
/// # Examples
///
/// ```
/// use sofi_types::import_base::{ImportBase, ImportBaseProblem};
///
/// # fn main() -> Result<(), ImportBaseProblem> {
/// assert_eq!("/vendor/".parse::<ImportBase>()?, ImportBase::default());
/// assert!("vendor".parse::<ImportBase>().is_err());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct ImportBase(String);

/// What is wrong with an import base.
///
/// # Examples
///
/// ```
/// use sofi_types::import_base::{ImportBase, ImportBaseProblem};
///
/// assert_eq!("".parse::<ImportBase>(), Err(ImportBaseProblem::Empty));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(feature = "config", derive(miette::Diagnostic))]
#[non_exhaustive]
pub enum ImportBaseProblem {
    /// The base is empty.
    #[error("the import base is empty")]
    #[cfg_attr(feature = "config", diagnostic(code(SOFI0240)))]
    Empty,
    /// The base is neither a path from the root nor an absolute http(s) URL.
    #[error("{:?} is neither a path from the root (/vendor) nor an absolute http(s) URL", crate::range::diagnostic_value(.0))]
    #[cfg_attr(feature = "config", diagnostic(code(SOFI0241)))]
    Neither(String),
    /// The base is the root itself, so a package would sit beside the pages.
    #[error("the import base is the root itself, give a directory such as /vendor")]
    #[cfg_attr(feature = "config", diagnostic(code(SOFI0242)))]
    Root,
    /// The base has a character that cannot be in the prefix of a URL.
    #[error("the import base has {0:?}, which a URL prefix cannot have")]
    #[cfg_attr(feature = "config", diagnostic(code(SOFI0243)))]
    Character(char),
}

impl FromStr for ImportBase {
    type Err = ImportBaseProblem;

    fn from_str(text: &str) -> Result<Self, ImportBaseProblem> {
        let kept = text.trim_end_matches('/');
        let url = is_http_url(text);
        let path = text.starts_with('/') && !text.starts_with("//");
        match text.chars().find(|c| c.is_whitespace() || c.is_control() || "?#\\".contains(*c)) {
            _ if text.is_empty() => Err(ImportBaseProblem::Empty),
            Some(c) => Err(ImportBaseProblem::Character(c)),
            None if path && kept.is_empty() => Err(ImportBaseProblem::Root),
            None if path || url => Ok(Self(kept.to_owned())),
            None => Err(ImportBaseProblem::Neither(text.to_owned())),
        }
    }
}

impl TryFrom<String> for ImportBase {
    type Error = ImportBaseProblem;

    fn try_from(text: String) -> Result<Self, ImportBaseProblem> {
        text.parse()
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

impl fmt::Display for ImportBase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Default for ImportBase {
    fn default() -> Self {
        Self("/vendor".to_owned())
    }
}

impl ImportBase {
    /// The URL prefix without any trailing slash.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The URL of the package directory.
    #[must_use]
    pub fn package(&self, name: &str, version: &str) -> String {
        alloc::format!("{}/{name}@{version}", self.0)
    }
}
