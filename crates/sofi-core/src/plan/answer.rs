//! The answers of the shell: [`Routed`], [`Resolved`], [`Audited`], [`Read`],
//! [`Listed`], [`Fetched`] and [`Described`]. Their fields are private to the
//! parent module, and only the effect steps of [`Plan`](super::Plan) build
//! them: a value of one of these types is proof that the effect ran. Their
//! accessors share four names, and each answer has only those a command or a
//! test calls: `value()` (the value the effect was asked for), a getter named
//! after the answer (`advisories()`, `dirs()`, `unpacked()`, `modules()`),
//! `into_value()` and `into_parts()`. That none can be forged is pinned by
//! `tests/compile_fail.md`.

use std::path::PathBuf;

use crate::{
    elements::{Error, Finding, Module},
    exchange::InCache,
    fetch::Unpacked,
    file::{Dir, File},
    npmrc::Routing,
    package::{PackageName, RegistryUrl},
    registry::advisory::Advisory,
    resolve::Resolution,
};

/// A value and the routing of its project: what `.routes()` answered. Only
/// [`Plan::routes`](super::Plan::routes) makes one.
#[derive(Debug)]
#[must_use = "routes do nothing until `.resolve()` or `.fetch()` uses them"]
pub struct Routed<T> {
    pub(super) value: T,
    pub(super) routing: Routing,
}

impl<T> Routed<T> {
    /// The value the routes were read for.
    pub const fn value(&self) -> &T {
        &self.value
    }

    /// The value, the routes dropped.
    pub fn into_value(self) -> T {
        self.value
    }

    /// The value and its routing, each owned.
    pub fn into_parts(self) -> (T, Routing) {
        (self.value, self.routing)
    }

    /// The same value with `scope` sent to `registry` as well: all a pure
    /// step may change of what `.npmrc` answered. It adds or moves one
    /// scope; it cannot drop a route, touch a token or bring routes of its own.
    pub fn with_scope(self, scope: &str, registry: RegistryUrl) -> Self {
        Self { value: self.value, routing: self.routing.scoped(scope, registry) }
    }
}

/// A value, the routing it was resolved by, and what the search found: what
/// `.resolve()` answered. Only [`Plan::resolve`](super::Plan::resolve) and
/// [`Plan::try_resolve`](super::Plan::try_resolve) make one, and a failed
/// search never does.
#[derive(Debug)]
#[must_use = "a finished search does nothing until a pure step reads what it found"]
pub struct Resolved<T> {
    pub(super) value: T,
    pub(super) routing: Routing,
    pub(super) resolution: Resolution,
}

impl<T> Resolved<T> {
    /// The value, its routing and what was found, each owned.
    pub fn into_parts(self) -> (T, Routing, Resolution) {
        (self.value, self.routing, self.resolution)
    }
}

/// A value and what the registries warn of its packages, in the order of
/// their names: what `.audit()` answered. No advisory is an empty list:
/// whether one is a failure is for the command to say.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "advisories do nothing until a pure step reads them"]
pub struct Audited<T> {
    pub(super) value: T,
    pub(super) advisories: Vec<Advisory>,
}

impl<T> Audited<T> {
    /// What the registries warn of.
    pub fn advisories(&self) -> &[Advisory] {
        &self.advisories
    }

    /// The value and the advisories, each owned.
    pub fn into_parts(self) -> (T, Vec<Advisory>) {
        (self.value, self.advisories)
    }
}

/// A value and the files it wanted, in the order it named them: what
/// `.read()` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "files that were read do nothing until a pure step uses them"]
pub struct Read<T> {
    pub(super) value: T,
    pub(super) files: Vec<File>,
}

impl<T> Read<T> {
    /// The value and its files, each owned.
    pub fn into_parts(self) -> (T, Vec<File>) {
        (self.value, self.files)
    }
}

/// A value and, for each of its directories, where the shell keeps it and
/// the files under it, relative to it: what `.list()` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a listing does nothing until a pure step uses it"]
pub struct Listed<T> {
    pub(super) value: T,
    pub(super) dirs: Vec<(Dir, PathBuf, Vec<PathBuf>)>,
}

impl<T> Listed<T> {
    /// Each directory, where it is, and its files.
    pub fn dirs(&self) -> &[(Dir, PathBuf, Vec<PathBuf>)] {
        &self.dirs
    }
}

/// A value and what the cache holds of each release it named, in the order
/// it named them: what `.cached()` answered. A release the cache lacks is an
/// answer, not a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "the cache state does nothing until a pure step uses it"]
pub struct Cached<T> {
    pub(super) value: T,
    pub(super) found: Vec<InCache>,
}

impl<T> Cached<T> {
    /// The value and the cache state of its releases, each owned.
    pub fn into_parts(self) -> (T, Vec<InCache>) {
        (self.value, self.found)
    }
}

/// A value and how each of its packages got into the cache: what
/// `.fetch()` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "fetched packages are not reported until a pure step ends the plan"]
pub struct Fetched<T> {
    pub(super) value: T,
    pub(super) unpacked: Vec<(PackageName, Unpacked)>,
}

impl<T> Fetched<T> {
    /// The value the packages were fetched for.
    pub const fn value(&self) -> &T {
        &self.value
    }

    /// The value, what was fetched dropped.
    pub fn into_value(self) -> T {
        self.value
    }

    /// What became of each package.
    pub fn unpacked(&self) -> &[(PackageName, Unpacked)] {
        &self.unpacked
    }
}

/// A value and the module of each manifest it asked for, in that order, or
/// why a manifest has none: what `.describe()` answered. A manifest without
/// elements is a module without tags. Whether a manifest that cannot be
/// described fails the run is for the command to say.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "described modules do nothing until a pure step uses them"]
pub struct Described<T> {
    pub(super) value: T,
    pub(super) modules: Vec<Result<Module, Error>>,
}

/// The mistakes found in the markup files: what `.lint()` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "findings do nothing until a pure step uses them"]
pub struct Linted {
    pub(super) findings: Vec<Finding>,
}

impl Linted {
    /// The mistakes, file by file in the order of the sources.
    #[must_use]
    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }
}

impl<T> Described<T> {
    /// The value the manifests were described for.
    pub const fn value(&self) -> &T {
        &self.value
    }

    /// The value, the modules dropped.
    pub fn into_value(self) -> T {
        self.value
    }

    /// The module of each manifest.
    pub fn modules(&self) -> &[Result<Module, Error>] {
        &self.modules
    }

    /// The value and its modules, each owned.
    pub fn into_parts(self) -> (T, Vec<Result<Module, Error>>) {
        (self.value, self.modules)
    }
}
