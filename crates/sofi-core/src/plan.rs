//! Where generated modules go: a [`Plan`] says which [`Elements`] land at
//! which path under an output root it does not know, and `run`, `write_to`
//! and `check` interpret it. Everything here is pure except the calls into
//! `disk.rs` (reads and writes) and `cargo.rs` (`run`).
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    iter::once,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use proc_macro2::Ident;
use serde::Serialize;

use crate::{
    Backend,
    Diagnostic,
    Elements,
    Error,
    Errors,
    GENERATED_HEADER,
    Generated,
    PlacementProblem,
    disk,
    emit::{self, Link},
    error::both,
    ir,
};

/// Where the modules of several [`Elements`] go, relative to an output root
/// that the interpreters choose: [`run`](Self::run) takes `OUT_DIR`,
/// [`write_to`](Self::write_to) and [`check`](Self::check) take a directory.
///
/// A plan is a value: building it reads nothing, and plans combine with
/// [`FromIterator`] and `From<[Plan; N]>`, so combining is associative and
/// total. The interpreters check the placements, generate every one, and only
/// when nothing failed compare with the target and write.
///
/// ```no_run
/// use sofi_core::{Plan, html::Elements};
///
/// fn main() -> Result<(), sofi_core::Errors> {
///     Plan::from([
///         Plan::file("shoelace.rs", Elements::new("a/custom-elements.json")),
///         Plan::modules("material", Elements::new("b/custom-elements.json")),
///     ])
///     .run()
/// }
/// ```
///
/// A plan is made of placements; its fields are private:
///
/// ```compile_fail
/// let plan = sofi_core::Plan { placements: Vec::new() };
/// ```
///
/// Only a plan writes or prints; an `Elements` description cannot:
///
/// ```compile_fail
/// sofi_core::html::Elements::new("x.json").run();
/// ```
#[derive(Debug, Clone, Default)]
#[must_use]
pub struct Plan {
    placements: Vec<Placement>,
}

/// One description at one relative path.
#[derive(Debug, Clone)]
struct Placement {
    path: PathBuf,
    shape: Shape,
    elements: Arc<dyn Describe>,
}

/// What the path of a placement names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// One file.
    File,
    /// A directory with `mod.rs` and a file per element.
    Modules,
    /// As `Modules`, each element module behind its feature.
    Features,
}

/// A description of one generation, whatever its backend: what lets a plan
/// mix backends.
trait Describe: fmt::Debug + Send + Sync {
    fn manifest_path(&self) -> &Path;
    fn produce(&self) -> Result<Generated, Errors>;
}

impl<B: Backend + Default + 'static> Describe for Elements<B> {
    fn manifest_path(&self) -> &Path {
        &self.manifest
    }

    fn produce(&self) -> Result<Generated, Errors> {
        self.generate()
    }
}

impl Plan {
    /// The module of `elements` as one file at `path`.
    pub fn file<B: Backend + Default + 'static>(
        path: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(path.into(), Shape::File, elements)
    }

    /// The module of `elements` as the directory `dir`: `mod.rs` for what
    /// several elements share and a file per element holding its struct and
    /// the types only it uses.
    pub fn modules<B: Backend + Default + 'static>(
        dir: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(dir.into(), Shape::Modules, elements)
    }

    /// As [`modules`](Self::modules), each element module behind the cargo
    /// feature named after its tag; the `[features]` table of a crate that
    /// includes it comes back as an [`Effect::Features`].
    pub fn features<B: Backend + Default + 'static>(
        dir: impl Into<PathBuf>,
        elements: Elements<B>,
    ) -> Self {
        Self::placed(dir.into(), Shape::Features, elements)
    }

    fn placed<B: Backend + Default + 'static>(
        path: PathBuf,
        shape: Shape,
        elements: Elements<B>,
    ) -> Self {
        Self {
            placements: vec![Placement {
                path,
                shape,
                elements: Arc::new(elements),
            }],
        }
    }

    /// Writes into `root` the files that differ from what is there, removes
    /// the stale files of module directories and returns what it did. Nothing
    /// is written when any placement or generation fails. Files that do not
    /// change are not touched, so their modification times stay.
    ///
    /// # Errors
    ///
    /// Every bad placement and every failed generation together, a file or
    /// directory of `root` that cannot be read, a file that cannot be written
    /// or removed.
    pub fn write_to(&self, root: impl AsRef<Path>) -> Result<Vec<Effect>, Errors> {
        let effects = self.effects_at(root.as_ref())?;
        disk::apply(&effects)?;
        Ok(effects)
    }

    /// What [`write_to`](Self::write_to) would do, with nothing written: on
    /// an unchanged `root` the same effects, and after `write_to` no
    /// [`Effect::Write`] and no [`Effect::Remove`].
    ///
    /// # Errors
    ///
    /// As [`write_to`](Self::write_to), but for writing.
    pub fn check(&self, root: impl AsRef<Path>) -> Result<Vec<Effect>, Errors> {
        self.effects_at(root.as_ref())
    }

    fn effects_at(&self, root: &Path) -> Result<Vec<Effect>, Errors> {
        self.stage(|_| Link::Mod).resolve(Ok(root))
    }

    /// Every file a run reads: the manifests, also of a placement that
    /// failed, and the package.json and `.d.ts` files generation read. A
    /// watcher reruns when one of them changes; the reads are the ones
    /// `run`, `write_to` and `check` do anyway, nothing is written.
    #[must_use]
    pub fn inputs(&self) -> BTreeSet<PathBuf> {
        self.stage(|_| Link::Mod).inputs()
    }

    /// Checks the placements and generates every one, whatever else failed;
    /// `link` says how `mod.rs` reaches the files of a module directory, given
    /// the directory.
    pub(crate) fn stage(&self, link: fn(&str) -> Link<'_>) -> Staged {
        Staged {
            manifests: self
                .placements
                .iter()
                .map(|placement| placement.elements.manifest_path().to_path_buf())
                .collect(),
            placement: placement_errors(&self.placements),
            placed: self
                .placements
                .iter()
                .map(|placement| placement.place_named(link))
                .collect(),
        }
    }
}

impl FromIterator<Plan> for Plan {
    fn from_iter<I: IntoIterator<Item = Self>>(plans: I) -> Self {
        Self {
            placements: plans.into_iter().flat_map(|plan| plan.placements).collect(),
        }
    }
}

impl<const N: usize> From<[Plan; N]> for Plan {
    fn from(plans: [Plan; N]) -> Self {
        plans.into_iter().collect()
    }
}

/// A record of one effect done or due.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Effect {
    /// A file that is created or changed; by `check`, that would be.
    Write {
        /// The file, under the output root.
        path: PathBuf,
        /// What it held; `None` when it did not exist.
        old: Option<String>,
        /// What it holds now.
        new: String,
    },
    /// A stale file of a module directory: generated by sofi earlier, no
    /// longer part of the module.
    Remove {
        /// The file.
        path: PathBuf,
        /// What it held.
        old: String,
    },
    /// A `.rs` file in a module directory that sofi did not generate, left
    /// alone.
    Keep {
        /// The file.
        path: PathBuf,
    },
    /// Something the person running sofi should hear about.
    Warn {
        /// The manifest the diagnostic is about, as given.
        manifest: PathBuf,
        /// What happened.
        diagnostic: Diagnostic,
    },
    /// The `[features]` table for the Cargo.toml of a crate that includes a
    /// [`Plan::features`] directory.
    Features {
        /// The module directory under the output root.
        dir: PathBuf,
        /// The table.
        table: FeatureTable,
    },
}

impl Effect {
    /// Whether the effect changes the target: a [`Write`](Self::Write) or a
    /// [`Remove`](Self::Remove). After [`Plan::write_to`], [`Plan::check`]
    /// returns no such effect.
    #[must_use]
    pub const fn changes_disk(&self) -> bool {
        matches!(self, Self::Write { .. } | Self::Remove { .. })
    }
}

/// The `[features]` table for the Cargo.toml of a crate that includes a
/// [`Plan::features`] module: each feature with the features it enables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FeatureTable(pub(crate) Vec<(String, Vec<String>)>);

impl fmt::Display for FeatureTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[features]")?;
        self.0.iter().try_for_each(|(feature, needs)| {
            let needs = needs
                .iter()
                .map(|need| format!("{need:?}"))
                .collect::<Vec<_>>()
                .join(", ");
            write!(f, "\n{feature:?} = [{needs}]")
        })
    }
}

/// Every placement of a plan after checking and generation.
pub(crate) struct Staged {
    /// The manifest of every placement, generated or not.
    pub(crate) manifests: Vec<PathBuf>,
    placement: Vec<Error>,
    placed: Vec<Result<Placed, Errors>>,
}

impl Staged {
    /// The manifests and every file generation read, each once.
    pub(crate) fn inputs(&self) -> BTreeSet<PathBuf> {
        self.manifests
            .iter()
            .map(PathBuf::as_path)
            .chain(self.generated().flat_map(Placed::watched))
            .map(Path::to_path_buf)
            .collect()
    }

    /// The placements that generated.
    pub(crate) fn generated(&self) -> impl Iterator<Item = &Placed> {
        self.placed.iter().filter_map(|placed| placed.as_ref().ok())
    }

    /// The effects that bring the target under `root` to what the placements
    /// say, or every error together: of the placements, of generation, of
    /// `root` itself, of reading the target, and a file that exists without
    /// the generated header, which nothing overwrites.
    pub(crate) fn resolve(
        self,
        root: Result<impl AsRef<Path>, Error>,
    ) -> Result<Vec<Effect>, Errors> {
        let (placed, failed): (Vec<_>, Vec<_>) =
            self.placed.into_iter().partition(Result::is_ok);
        // A bad path is reported above; the target is not read under it.
        let placed: Vec<Placed> = placed
            .into_iter()
            .flatten()
            .filter(|placed| path_problem(&placed.path).is_none())
            .collect();
        let earlier = Errors::from_vec(self.placement)
            .into_iter()
            .chain(failed.into_iter().filter_map(Result::err))
            .reduce(Errors::combine)
            .map_or(Ok(()), Err);
        let target = root
            .map_err(Errors::from)
            .and_then(|root| target_effects(root.as_ref(), &placed));
        both(earlier, target).map(|((), effects)| effects)
    }
}

/// One placement after generation: the files it writes, relative to the
/// output root.
pub(crate) struct Placed {
    manifest: PathBuf,
    path: PathBuf,
    shape: Shape,
    files: Vec<(PathBuf, String)>,
    features: Option<FeatureTable>,
    generated: Generated,
}

impl Placement {
    /// [`place`](Self::place), each error naming the manifest.
    fn place_named(&self, link: fn(&str) -> Link<'_>) -> Result<Placed, Errors> {
        self.place(link).map_err(|errors| {
            errors.map(|error| {
                if matches!(error, Error::Json { .. } | Error::Read { .. }) {
                    error
                } else {
                    Error::In {
                        manifest: self.elements.manifest_path().to_path_buf(),
                        error: Box::new(error),
                    }
                }
            })
        })
    }

    fn place(&self, link: fn(&str) -> Link<'_>) -> Result<Placed, Errors> {
        let generated = self.elements.produce()?;
        let dir = slashed(&self.path);
        let link = link(&dir);
        let (files, features) = match self.shape {
            Shape::File => (
                vec![(self.path.clone(), generated.module().to_owned())],
                None,
            ),
            Shape::Modules => (generated.modules(&self.path, self.shape, link)?, None),
            Shape::Features => (
                generated.modules(&self.path, self.shape, link)?,
                Some(generated.feature_table()?),
            ),
        };
        Ok(Placed {
            manifest: self.elements.manifest_path().to_path_buf(),
            path: self.path.clone(),
            shape: self.shape,
            files,
            features,
            generated,
        })
    }
}

impl Placed {
    /// The module directory under `root`; none for a single file.
    pub(crate) fn dir(&self, root: &Path) -> Option<PathBuf> {
        match self.shape {
            Shape::File => None,
            Shape::Modules | Shape::Features => Some(root.join(&self.path)),
        }
    }

    /// The files this placement writes, under `root`.
    pub(crate) fn paths<'p>(
        &'p self,
        root: &'p Path,
    ) -> impl Iterator<Item = PathBuf> + 'p {
        self.files.iter().map(|(path, _)| root.join(path))
    }

    /// The files whose change makes cargo run the build script again, besides
    /// the manifest: the package.json and the `.d.ts` files that were read.
    pub(crate) fn watched(&self) -> impl Iterator<Item = &Path> {
        self.generated
            .parts
            .package_json
            .as_deref()
            .into_iter()
            .chain(self.generated.read_files.iter().map(PathBuf::as_path))
    }

    fn effects(&self, root: &Path, disk: &OnDisk) -> Vec<Effect> {
        let warnings = self.generated.diagnostics().map(|diagnostic| Effect::Warn {
            manifest: self.manifest.clone(),
            diagnostic: diagnostic.clone(),
        });
        let writes = self.files.iter().filter_map(|(path, new)| {
            let path = root.join(path);
            let old = disk.0.get(&path);
            (old != Some(new)).then(|| Effect::Write {
                old: old.cloned(),
                new: new.clone(),
                path,
            })
        });
        let features = self.features.iter().map(|table| Effect::Features {
            dir: root.join(&self.path),
            table: table.clone(),
        });
        warnings
            .chain(writes)
            .chain(self.leftovers(root, disk))
            .chain(features)
            .collect()
    }

    /// The `.rs` files in the module directory that no file of the placement
    /// replaces: removed when sofi generated them, else kept.
    fn leftovers(&self, root: &Path, disk: &OnDisk) -> Vec<Effect> {
        let written: BTreeSet<PathBuf> = self.paths(root).collect();
        self.dir(root).map_or_else(Vec::new, |dir| {
            disk.0
                .iter()
                .filter(|(path, _)| {
                    path.parent() == Some(dir.as_path())
                        && path.extension().is_some_and(|ext| ext == "rs")
                        && !written.contains(*path)
                })
                .map(|(path, old)| {
                    if old.starts_with(GENERATED_HEADER) {
                        Effect::Remove {
                            path: path.clone(),
                            old: old.clone(),
                        }
                    } else {
                        Effect::Keep { path: path.clone() }
                    }
                })
                .collect()
        })
    }
}

/// What the target held before any effect: the text of every file a
/// placement writes and of every `.rs` file in a module directory, by path
/// under the output root. A file that is not here did not exist.
pub(crate) struct OnDisk(pub(crate) BTreeMap<PathBuf, String>);

impl FromIterator<(PathBuf, String)> for OnDisk {
    fn from_iter<I: IntoIterator<Item = (PathBuf, String)>>(files: I) -> Self {
        Self(files.into_iter().collect())
    }
}

/// The effects that bring the target `disk` to the state `placed` describes,
/// placement by placement: warnings, writes of the files that differ, stale
/// and kept files of module directories, the feature table.
pub(crate) fn effects(root: &Path, placed: &[Placed], disk: &OnDisk) -> Vec<Effect> {
    placed
        .iter()
        .flat_map(|placed| placed.effects(root, disk))
        .collect()
}

/// [`effects`] against the target as it is now.
///
/// A file a placement writes that exists without the generated header is an
/// error, so nothing overwrites a hand-written file.
fn target_effects(root: &Path, placed: &[Placed]) -> Result<Vec<Effect>, Errors> {
    let disk = disk::read_target(root, placed)?;
    let foreign = placed
        .iter()
        .flat_map(|placed| {
            placed.files.iter().filter_map(|(path, _)| {
                let path = root.join(path);
                disk.0
                    .get(&path)
                    .filter(|old| !old.starts_with(GENERATED_HEADER))
                    .map(|_| Error::Placement {
                        path: placed.path.clone(),
                        problem: PlacementProblem::NotGenerated(path),
                    })
            })
        })
        .collect();
    Errors::from_vec(foreign).map_or_else(|| Ok(effects(root, placed, &disk)), Err)
}

/// Every bad path of the placements, and every placement that overlaps an
/// earlier one.
fn placement_errors(placements: &[Placement]) -> Vec<Error> {
    let checked: Vec<(&Path, PathBuf, Option<PlacementProblem>)> = placements
        .iter()
        .map(|placement| {
            (
                placement.path.as_path(),
                normal(&placement.path),
                path_problem(&placement.path),
            )
        })
        .collect();
    checked
        .iter()
        .enumerate()
        .flat_map(|(at, (path, key, problem))| {
            let own = problem.iter().map(move |problem| Error::Placement {
                path: path.to_path_buf(),
                problem: problem.clone(),
            });
            let overlaps = checked
                .iter()
                .take(at)
                .filter(move |(_, other, other_problem)| {
                    problem.is_none()
                        && other_problem.is_none()
                        && (key.starts_with(other) || other.starts_with(key))
                })
                .map(move |(other, ..)| Error::Placement {
                    path: path.to_path_buf(),
                    problem: PlacementProblem::Overlaps(other.to_path_buf()),
                });
            own.chain(overlaps)
        })
        .collect()
}

/// What keeps `path` from being relative to an output root with only normal
/// components.
fn path_problem(path: &Path) -> Option<PlacementProblem> {
    path.components()
        .find_map(|component| match component {
            Component::RootDir | Component::Prefix(_) => {
                Some(PlacementProblem::Absolute)
            }
            Component::ParentDir => Some(PlacementProblem::Parent),
            Component::CurDir | Component::Normal(_) => None,
        })
        .or_else(|| {
            path.components()
                .all(|component| component == Component::CurDir)
                .then_some(PlacementProblem::Empty)
        })
}

/// The components of `path` joined by `/`, without its `.` components.
fn slashed(path: &Path) -> String {
    normal(path)
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// `path` without its `.` components.
fn normal(path: &Path) -> PathBuf {
    path.components()
        .filter(|component| matches!(component, Component::Normal(_)))
        .collect()
}

/// What [`Generated`] needs beyond the one-file text to be placed.
#[derive(Debug)]
pub(crate) struct Parts {
    /// The one-file module when `Generated::code` holds `mod.rs`.
    whole: Option<String>,
    /// The elements the module emits, under their renamed tags.
    pub(crate) elements: Vec<ir::Element>,
    /// The struct names of `elements`, in order; text because a `proc_macro2`
    /// identifier is not `Send`.
    structs: Vec<String>,
    /// The module with its macro bodies still placeholders, which a split
    /// formats per file.
    printed: emit::Printed,
    /// The package.json next to the manifest, when it was read.
    pub(crate) package_json: Option<PathBuf>,
}

impl Parts {
    pub(crate) fn new(
        whole: Option<String>,
        printed: emit::Printed,
        elements: Vec<ir::Element>,
        structs: &[Ident],
    ) -> Self {
        Self {
            whole,
            printed,
            elements,
            structs: structs.iter().map(ToString::to_string).collect(),
            package_json: None,
        }
    }

    fn idents(&self) -> Result<Vec<Ident>, Error> {
        self.structs
            .iter()
            .map(|name| syn::parse_str(name).map_err(Error::Emit))
            .collect()
    }
}

impl Generated {
    /// The one-file module.
    pub(crate) fn module(&self) -> &str {
        self.parts.whole.as_deref().unwrap_or(&self.code)
    }

    /// This module, generated from a manifest with the package.json at
    /// `path`, when there is one.
    pub(crate) fn watching(self, path: Option<PathBuf>) -> Self {
        Self {
            parts: Parts {
                package_json: path,
                ..self.parts
            },
            ..self
        }
    }

    /// `mod.rs` and a file per element in `dir`, with their texts; `mod.rs`
    /// reaches the files as `link` says.
    fn modules(
        &self,
        dir: &Path,
        shape: Shape,
        link: Link<'_>,
    ) -> Result<Vec<(PathBuf, String)>, Errors> {
        let parts = &self.parts;
        let split = emit::split_with(
            &parts.printed,
            &parts.elements,
            &parts.idents()?,
            shape == Shape::Features,
            link,
        )?;
        Ok(once(("mod.rs".to_owned(), split.shared))
            .chain(split.files)
            .map(|(name, text)| (dir.join(name), text))
            .collect())
    }

    /// The cargo features that guard each element module of a
    /// [`Plan::features`] directory.
    fn feature_table(&self) -> Result<FeatureTable, Errors> {
        let parts = &self.parts;
        Ok(FeatureTable(emit::features(
            &parts.printed,
            &parts.elements,
            &parts.idents()?,
        )?))
    }
}
