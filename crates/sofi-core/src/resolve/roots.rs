//! Root requirements, selected update trees and one shortest path per root.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque, btree_map};
use std::path::PathBuf;

use crate::resolve::{Error, Requester, Requirement, Requirements, Resolution};
use sofi_types::{package_json::PackageJson, package_name::PackageName, range::Range};

/// Collects registry requirements while retaining the local package that requested each one.
///
/// # Examples
/// ```
/// let mut roots = sofi_core::resolve::Roots::default();
/// roots.registry("lit".parse()?, "^3".parse()?);
/// assert_eq!(roots.requirements().len(), 1);
/// # Ok::<(), sofi_core::range::ParseError>(())
/// ```
#[derive(Debug, Default)]
pub struct Roots {
    registry: BTreeMap<PackageName, Requirement>,
    local: Vec<(PackageName, Requirements)>,
}

impl Roots {
    /// Records a direct npm range.
    ///
    /// # Examples
    /// ```
    /// let mut roots = sofi_core::resolve::Roots::default();
    /// roots.registry("lit".parse()?, "^3".parse()?);
    /// assert_eq!(roots.requirements()[0].1.range.as_str(), "^3");
    /// # Ok::<(), sofi_core::range::ParseError>(())
    /// ```
    pub fn registry(&mut self, name: PackageName, range: Range) {
        self.registry.entry(name).insert_entry(Requirement { range, by: Requester::Project });
    }

    /// Records a local library's required runtime and peer dependencies.
    ///
    /// # Errors
    /// A dependency range cannot be resolved.
    ///
    /// # Examples
    /// ```
    /// let mut roots = sofi_core::resolve::Roots::default();
    /// let package = r#"{"dependencies":{"lit":"^3"}}"#.parse()?;
    /// roots.local("kit".parse()?, "./kit", &package)?;
    /// assert_eq!(roots.requirements()[0].0.as_str(), "lit");
    /// # Ok::<(), Box<dyn core::error::Error>>(())
    /// ```
    pub fn local(
        &mut self,
        name: PackageName,
        dir: &str,
        package: &PackageJson,
    ) -> Result<(), Error> {
        let requirements = package_requirements(dir, package)?;
        // Local chains must follow their order in the configuration.
        let _added = self.local.push_mut((name, requirements));
        Ok(())
    }

    /// Returns the complete set of solver inputs.
    ///
    /// # Examples
    /// ```
    /// assert!(sofi_core::resolve::Roots::default().requirements().is_empty());
    /// ```
    #[must_use]
    pub fn requirements(&self) -> Requirements {
        self.registry
            .iter()
            .map(|(name, req)| (name.clone(), req.clone()))
            .chain(self.local.iter().flat_map(|(_, deps)| deps).cloned())
            .collect()
    }

    /// Expands selected local entries to the pinned dependencies they request.
    ///
    /// # Examples
    /// ```
    /// let names = ["lit".parse()?].into();
    /// assert_eq!(sofi_core::resolve::Roots::default().selected(&names), names);
    /// # Ok::<(), sofi_core::range::ParseError>(())
    /// ```
    #[must_use]
    pub fn selected(&self, names: &BTreeSet<PackageName>) -> BTreeSet<PackageName> {
        let indirect = self
            .local
            .iter()
            .filter(|(name, _)| names.contains(name))
            .flat_map(|(_, deps)| deps)
            .map(|(name, _)| name);
        names.iter().chain(indirect).cloned().collect()
    }
}

/// Returns a shortest chain from each direct dependency that reaches the named package.
///
/// # Examples
/// ```
/// use sofi_core::resolve::{Resolution, Roots, why};
/// fn explain(roots: &Roots, tree: &Resolution) -> Result<Vec<Vec<String>>, sofi_core::range::ParseError> {
///     Ok(why(roots, &"lit".parse()?, tree))
/// }
/// ```
#[must_use]
pub fn why(roots: &Roots, package: &PackageName, resolution: &Resolution) -> Vec<Vec<String>> {
    let direct = roots.registry.keys().filter_map(|name| {
        shortest_chain(None, core::iter::once(name), package.as_str(), resolution)
    });
    let local = roots.local.iter().filter_map(|(name, deps)| {
        shortest_chain(
            Some(name.as_str()),
            deps.iter().map(|(root, _)| root),
            package.as_str(),
            resolution,
        )
    });
    direct.chain(local).collect()
}

fn package_requirements(dir: &str, package: &PackageJson) -> Result<Requirements, Error> {
    let by = Requester::Library { path: PathBuf::from(dir) };
    package
        .required_dependencies()
        .into_iter()
        .map(|(name, range)| {
            let range = range.clone().map_err(|source| Error::Dependency {
                by: by.clone(),
                dependency: name.to_string(),
                source,
            })?;
            Ok((name.clone(), Requirement { range, by: by.clone() }))
        })
        .collect()
}

/// The shortest chain from this entry to `package`, if one exists.
fn shortest_chain<'a>(
    prefix: Option<&str>,
    roots: impl Iterator<Item = &'a PackageName>,
    package: &str,
    resolution: &Resolution,
) -> Option<Vec<String>> {
    if prefix == Some(package) {
        return Some(vec![package.to_owned()]);
    }
    let (mut parents, mut level): (BTreeMap<_, _>, VecDeque<_>) =
        roots.map(|name| ((name.as_str(), None), name)).unzip();
    while !parents.contains_key(package) {
        level.front()?;
        level = next_level(level, resolution, &mut parents);
    }
    let path = core::iter::successors(Some(package), |name| parents.get(name).copied().flatten());
    let mut chain: Vec<_> = path.chain(prefix).map(str::to_owned).collect();
    chain.reverse();
    Some(chain)
}

/// Record only the first route to each name, including when several parents share it.
fn next_level<'a>(
    level: VecDeque<&'a PackageName>,
    resolution: &'a Resolution,
    parents: &mut BTreeMap<&'a str, Option<&'a str>>,
) -> VecDeque<&'a PackageName> {
    level
        .into_iter()
        .filter_map(|name| resolution.get(name).map(|resolved| (name, resolved)))
        .flat_map(|(name, resolved)| {
            resolved.release.dependencies.iter().map(move |(next, _)| (name, next))
        })
        .filter_map(|(name, next)| discover(parents, name, next))
        .collect()
}

fn discover<'a>(
    parents: &mut BTreeMap<&'a str, Option<&'a str>>,
    name: &'a PackageName,
    next: &'a PackageName,
) -> Option<&'a PackageName> {
    let btree_map::Entry::Vacant(slot) = parents.entry(next.as_str()) else { return None };
    slot.insert(Some(name.as_str()));
    Some(next)
}
