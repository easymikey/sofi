//! What `sofi gen` asks of the generator and what it gets back. The generator
//! lives in another crate, so the plan asks the shell for the jobs it planned,
//! and what comes back is data: what each job would change, and the errors of
//! the generator, which the shell draws.

use alloc::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use std::path::PathBuf;

use sofi_types::{
    codegen::{DataAttributeName, Diagnostic, Errors},
    integrity::Integrity,
    package_name::PackageId,
};

use crate::{command::generate::libraries::GenerationJob, config::AssetPath, report::Format};

/// The custom data files a run writes, each from the elements of every job.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct CustomDataOutputs {
    /// The VS Code `html.customData` file.
    pub html: Option<PathBuf>,
    /// The VS Code `css.customData` file.
    pub css: Option<PathBuf>,
}

/// The jobs of a config file, to be generated; the shell answers with a
/// [`CodegenResponse`], or with the lines of what stops it, as the shell draws
/// them: its problems with the jobs are not the generator's errors.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CodegenRequest {
    /// The config file the jobs come from.
    pub config: PathBuf,
    /// One per library, in the order of the config file.
    pub jobs: Vec<GenerationJob>,
    /// The custom data files to produce; none when nothing is to be written.
    pub custom_data: CustomDataOutputs,
    /// How the lines of errors are drawn.
    pub format: Format,
    /// Tree-shake all jobs to components used in project sources (`--used` or `[vendor] used = true`).
    pub used: bool,
    /// Configured `[vendor].dir` (joined to config dir) to skip while scanning sources.
    pub skip_vendor_dir: Option<PathBuf>,
    /// Optional relative directories or glob patterns from `[vendor].scan`.
    pub scan: Vec<String>,
    /// Configured `[build].data-attributes` names for typed Maud templates.
    pub data_attributes: Option<BTreeSet<DataAttributeName>>,
    /// Optional single-file bundle URL override (e.g. `"/vendor/bundle.a1b2c3d4e5f6.js"`) for `IMPORT_MAP`.
    pub bundle_url: Option<String>,
    /// Ordered stylesheet URLs or the package inputs needed to resolve them.
    pub stylesheets: Stylesheets,
}

/// Stylesheets for head helpers. A vendor result, even an empty one, is final.
///
/// # Examples
/// ```
/// use sofi_core::exchange::Stylesheets;
/// let none = Stylesheets::Resolved(Vec::new());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stylesheets {
    /// URLs supplied directly, for example by `sync` after bundling.
    Resolved(Vec<String>),
    /// Assets in dependency declaration order, to expand against package files.
    Configured {
        /// Public base of the vendor directory.
        url_prefix: String,
        /// Each package and its configured asset paths.
        packages: Vec<(AssetSource, Vec<AssetPath>)>,
    },
}

/// The package containing configured assets, independent of any generation job.
///
/// # Examples
/// ```
/// use sofi_core::exchange::AssetSource;
/// let local = AssetSource::Directory("app/kit".into());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum AssetSource {
    /// Local library root, already joined to the config directory.
    Directory(PathBuf),
    /// Pinned package identity and cache key.
    Registry(PackageId, Integrity),
}

/// What one job changes on disk, and what the generator said of it.
///
/// # Examples
///
/// ```
/// # use sofi_core::exchange::CodegenChanges;
/// assert_eq!(CodegenChanges::default().features_table(), None);
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodegenChanges {
    /// The target directory the paths below are under.
    pub root: PathBuf,
    /// The files that are new or differ: what each holds now, if it exists,
    /// and what it should hold.
    pub write: BTreeMap<PathBuf, (Option<String>, String)>,
    /// The files sofi wrote and no longer generates, with what each holds.
    pub remove: BTreeMap<PathBuf, String>,
    /// The files of a module directory that sofi did not write.
    pub keep: BTreeSet<PathBuf>,
    /// What the generator skipped, with the manifest it is about.
    pub diagnostics: Vec<(PathBuf, Diagnostic)>,
    /// The cargo `[features]` table of a `features` layout; empty for the others.
    pub features: BTreeMap<String, Vec<String>>,
}

impl CodegenChanges {
    /// The `[features]` table of Cargo.toml, or `None` when the layout has none.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::exchange::CodegenChanges;
    /// let changes = CodegenChanges {
    ///     features: [("sl-button".to_owned(), vec!["sl-icon".to_owned()])].into(),
    ///     ..CodegenChanges::default()
    /// };
    /// assert_eq!(
    ///     changes.features_table().as_deref(),
    ///     Some("[features]\n\"sl-button\" = [\"sl-icon\"]")
    /// );
    /// ```
    #[must_use]
    pub fn features_table(&self) -> Option<String> {
        let rows =
            self.features.iter().map(|(feature, needs)| format!("\n{feature:?} = {needs:?}"));
        (!self.features.is_empty())
            .then(|| core::iter::once("[features]".to_owned()).chain(rows).collect())
    }
}

/// What the generator planned for the jobs of a [`CodegenRequest`].
#[derive(Debug, Clone)]
pub struct CodegenResponse {
    /// Each job planned: what it changes, or what is wrong with it. One per
    /// job, in order.
    pub jobs: Vec<Result<CodegenChanges, Arc<Errors>>>,
    /// The custom data files with their text, or what is wrong. The errors are shared
    /// because a plan reads its response again each round.
    pub custom_data_files: Result<Vec<(PathBuf, String)>, Arc<Errors>>,
    /// Project-level advisory diagnostics (such as unused `[build].data-attributes`), paired with the config path.
    pub diagnostics: Vec<(PathBuf, Diagnostic)>,
}
