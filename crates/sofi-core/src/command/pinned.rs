//! Project commands that must not substitute a newly resolved release for a pin.

use sofi_types::{package_name::PackageId, range::Version};

use crate::{
    command::{
        Lockfile, PathLibraries, ProjectRoots, ResolutionPolicy, read_document, resolve_project,
        update,
    },
    config::{Config, ConfigDocument},
    file::Paths,
    plan::{
        Plan, Project,
        answer::{Audited, Resolved},
        stage,
    },
    resolve::{PreferredVersions, Resolution},
};

pub(in crate::command) fn project<C: Paths, Policy: ResolutionPolicy>(
    project: Project<'_>,
    command: C,
    policy: impl FnOnce(ConfigDocument, Option<Lockfile>) -> Policy,
) -> Plan<'_, PinnedTree<Policy>, stage::Resolved> {
    resolve_project(project, command, |read| {
        let (_, text, doc, lockfile, registries) = read_document(read)?;
        let (dir, mut entries) = doc.entries_for_resolution(Some(&text))?;
        entries.pins = lockfile.as_ref().map(|lock| lock.pins.clone()).unwrap_or(entries.pins);
        let config = Config::from_entries(dir, entries, registries);
        Ok(ProjectRoots::new(config, PathLibraries::from_config(&doc)?, policy(doc, lockfile)))
    })
    .try_map(PinnedTree::try_from)
}

/// Every reachable release matches its stored version. Unreachable pins may remain.
pub(in crate::command) struct PinnedTree<Policy>(Resolved<ProjectRoots<Policy>>);

impl<Policy> TryFrom<Resolved<ProjectRoots<Policy>>> for PinnedTree<Policy> {
    type Error = update::Error;

    fn try_from(resolved: Resolved<ProjectRoots<Policy>>) -> Result<Self, Self::Error> {
        let (roots, resolution) = resolved.parts();
        // The config preserves the stored versions even when the solver skips a preference.
        match unpinned_version(resolution, roots.config.preferred_versions()) {
            Some(id) => Err(update::Error::UnpinnedVersion(id)),
            None => Ok(Self(resolved)),
        }
    }
}

// A pin records the exact build, not just its semver precedence.
pub(in crate::command) fn same_version(stored: &Version, found: &Version) -> bool {
    stored == found && stored.build() == found.build()
}

fn unpinned_version(resolution: &Resolution, pins: &PreferredVersions) -> Option<PackageId> {
    let (name, version) = resolution
        .versions()
        .find(|&(name, version)| pins.get(name).is_none_or(|pin| !same_version(pin, version)))?;
    Some(PackageId { name: name.clone(), version: version.clone() })
}

impl<'w> Plan<'w, PinnedTree<()>, stage::Resolved> {
    pub(in crate::command) fn audit_pinned(
        self,
    ) -> Plan<'w, Audited<Resolved<ProjectRoots<()>>>, stage::Audited> {
        self.map(|tree| tree.0).audit()
    }
}

impl<Policy> PinnedTree<Policy> {
    pub(in crate::command) fn into_parts(self) -> (Policy, Resolution) {
        let (roots, resolution) = self.0.into_parts();
        (roots.policy, resolution)
    }
}
