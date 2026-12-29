//! Configures and runs code generation for a single manifest via [`Elements`].

#[cfg(feature = "build")]
use std::sync::Arc;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use sofi_codegen::{
    MaudVersion,
    engine::{self, PreparedModule},
    ir::Element,
};
use sofi_types::{
    codegen::{Diagnostic, Error, Errors, Input, TagGlob},
    element::TagName,
    pin::Pins,
};

#[cfg(feature = "build")]
use crate::packages::Cache;
use crate::{
    GeneratedModule,
    files::read,
    glob::matches_glob,
    model::{
        from_manifest::{self, Projection},
        specifier::with_specifiers,
    },
    packages::exports::{ManifestCache, Packages},
    plan::placement::Codegen,
};

/// Configures element selection, type resolution, and Maud generation for one manifest.
///
/// Combinators match manifest tags in any order and perform no I/O until [`Self::generate`].
///
/// # Examples
///
/// ```no_run
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let module = sofi::maud::Elements::new("custom-elements.json")
///     .only(["x-*".parse()?])
///     .strip_prefix("x-")
///     .generate()?;
/// # let _ = module;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
#[must_use]
pub struct Elements {
    pub(crate) manifest: PathBuf,
    #[cfg(test)]
    fixture: Option<String>,
    types: Option<PathBuf>,
    bundle_url: Option<String>,
    stylesheet_urls: Vec<String>,
    #[cfg(feature = "build")]
    cache: Option<Cache>,
    manifests: ManifestCache,
    /// The packages pinned for the library, given instead of the `sofi.toml`
    /// ones.
    pins: Option<Pins>,
    selection_globs: SelectionGlobs,
    strip_prefix: Option<String>,
    tokens: Vec<PathBuf>,
    #[cfg(feature = "build")]
    selection: UsageSelection,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum EmptySelection {
    #[default]
    Reject,
    #[cfg(feature = "build")]
    Allow,
}

#[cfg(feature = "build")]
#[derive(Debug, Clone)]
enum UsageSelection {
    All(EmptySelection),
    Pruned(Arc<crate::used::UsedMentions>),
}

impl Elements {
    /// Creates an [`Elements`] plan for `manifest` keeping all tags unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::maud::Elements::new("custom-elements.json");
    /// # let _ = plan;
    /// ```
    pub fn new(manifest: impl Into<PathBuf>) -> Self {
        Self::from_path(manifest.into())
    }

    fn from_path(manifest: PathBuf) -> Self {
        Self {
            manifest,
            #[cfg(test)]
            fixture: None,
            types: None,
            bundle_url: None,
            stylesheet_urls: Vec::new(),
            #[cfg(feature = "build")]
            cache: None,
            manifests: ManifestCache::default(),
            pins: None,
            selection_globs: SelectionGlobs::default(),
            strip_prefix: None,
            tokens: Vec::new(),
            #[cfg(feature = "build")]
            selection: UsageSelection::All(EmptySelection::Reject),
        }
    }

    /// Keeps only elements whose manifest tag matches any of `globs`.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), sofi::GlobProblem> {
    /// let plan = sofi::maud::Elements::new("kit.json").only(["x-*".parse()?]);
    /// # let _ = plan;
    /// # Ok(())
    /// # }
    /// ```
    pub fn only(self, globs: impl IntoIterator<Item = TagGlob>) -> Self {
        self.add_only(&mut globs.into_iter())
    }

    fn add_only(self, globs: &mut dyn Iterator<Item = TagGlob>) -> Self {
        Self { selection_globs: self.selection_globs.only_iter(globs), ..self }
    }

    /// Excludes elements whose manifest tag matches any of `globs`.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), sofi::GlobProblem> {
    /// let plan = sofi::maud::Elements::new("kit.json").except(["x-icon".parse()?]);
    /// # let _ = plan;
    /// # Ok(())
    /// # }
    /// ```
    pub fn except(self, globs: impl IntoIterator<Item = TagGlob>) -> Self {
        self.add_except(&mut globs.into_iter())
    }

    fn add_except(self, globs: &mut dyn Iterator<Item = TagGlob>) -> Self {
        Self { selection_globs: self.selection_globs.except_iter(globs), ..self }
    }

    /// Strips a literal manifest tag `prefix` from generated Rust builder names while preserving HTML tag names.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::maud::Elements::new("kit.json").strip_prefix("sl-");
    /// # let _ = plan;
    /// ```
    pub fn strip_prefix(self, prefix: impl Into<String>) -> Self {
        self.with_strip_prefix(prefix.into())
    }

    fn with_strip_prefix(self, prefix: String) -> Self {
        Self { strip_prefix: Some(prefix), ..self }
    }

    /// Scans `--*` CSS custom property declarations from `path` into `pub mod tokens`.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::maud::Elements::new("kit.json").tokens_from("theme.css");
    /// # let _ = plan;
    /// ```
    pub fn tokens_from(self, path: impl Into<PathBuf>) -> Self {
        self.with_tokens_from(path.into())
    }

    fn with_tokens_from(self, path: PathBuf) -> Self {
        let tokens = self.tokens.into_iter().chain([path]).collect();
        Self { tokens, ..self }
    }

    /// Overrides the directory searched for `.d.ts` declaration files.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::maud::Elements::new("kit.json").types("dist/types");
    /// # let _ = plan;
    /// ```
    pub fn types(self, dir: impl Into<PathBuf>) -> Self {
        self.with_types(dir.into())
    }

    fn with_types(self, dir: PathBuf) -> Self {
        Self { types: Some(dir), ..self }
    }

    /// Sets the bundled module URL for Maud’s `head()`.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::maud::Elements::new("kit.json").bundle_url(Some("/vendor/bundle.js".into()));
    /// # let _ = plan;
    /// ```
    pub fn bundle_url(self, url: Option<String>) -> Self {
        Self { bundle_url: url.or(self.bundle_url), ..self }
    }

    /// Sets ordered public stylesheet URLs for `STYLESHEET_URLS`, `STYLESHEET_TAGS`, and head helpers.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::maud::Elements::new("kit.json").stylesheet_urls(["/vendor/theme.css".into()]);
    /// # let _ = plan;
    /// ```
    pub fn stylesheet_urls(self, urls: impl IntoIterator<Item = String>) -> Self {
        self.with_stylesheet_urls(&mut urls.into_iter())
    }

    fn with_stylesheet_urls(self, urls: &mut dyn Iterator<Item = String>) -> Self {
        Self { stylesheet_urls: urls.collect(), ..self }
    }

    /// Prunes generated elements to tags and identifiers in `mentions` plus transitive dependencies.
    ///
    /// # Examples
    ///
    /// ```
    /// let mentions = sofi::used::UsedMentions::default();
    /// let plan = sofi::maud::Elements::new("kit.json").used_in(Some(mentions.into()));
    /// # let _ = plan;
    /// ```
    #[cfg(feature = "build")]
    pub fn used_in(self, mentions: Option<Arc<crate::used::UsedMentions>>) -> Self {
        match mentions {
            Some(used) => Self { selection: UsageSelection::Pruned(used), ..self },
            None => self,
        }
    }

    /// Allows zero selected elements without returning [`Error::NothingSelected`].
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::maud::Elements::new("kit.json").allow_empty(true);
    /// # let _ = plan;
    /// ```
    #[cfg(feature = "build")]
    pub fn allow_empty(self, allow_empty: bool) -> Self {
        let selection = match self.selection {
            UsageSelection::All(_) if allow_empty => UsageSelection::All(EmptySelection::Allow),
            UsageSelection::All(_) => UsageSelection::All(EmptySelection::Reject),
            UsageSelection::Pruned(used) => UsageSelection::Pruned(used),
        };
        Self { selection, ..self }
    }

    /// Returns selected component module specifiers after filtering and transitive dependency closure.
    ///
    /// # Errors
    ///
    /// Returns [`Errors`] if reading or validating the manifest fails.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// let specs = sofi::maud::Elements::new("kit.json").selected_module_specifiers()?;
    /// # let _ = specs;
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "build")]
    pub fn selected_module_specifiers(&self) -> Result<Vec<String>, Errors> {
        let selected = self.select_configured(Projection::Specifiers)?;
        Ok(selected
            .elements
            .into_iter()
            .chain(selected.dependencies)
            .map(|element| element.module.as_str().to_owned())
            .collect())
    }

    /// Overrides the [`Cache`] used to resolve dependency types (default [`Cache::user`]).
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::maud::Elements::new("kit.json").cache(sofi::Cache::new("/tmp/sofi"));
    /// # let _ = plan;
    /// ```
    #[cfg(feature = "build")]
    pub fn cache(self, cache: impl Into<Option<Cache>>) -> Self {
        self.with_cache(cache.into())
    }

    #[cfg(feature = "build")]
    fn with_cache(self, cache: Option<Cache>) -> Self {
        Self { cache: cache.or(self.cache), ..self }
    }

    /// Supplies explicit package [`Pins`] for dependency `.d.ts` files.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::maud::Elements::new("kit.json").pins(sofi::Pins::default());
    /// # let _ = plan;
    /// ```
    pub fn pins(self, pins: impl Into<Option<Pins>>) -> Self {
        self.with_pins(pins.into())
    }

    fn with_pins(self, pins: Option<Pins>) -> Self {
        Self { pins: pins.or(self.pins), ..self }
    }

    /// Writes `$OUT_DIR/elements.rs` from `manifest` and prints Cargo watch directives.
    ///
    /// # Errors
    ///
    /// Returns [`Errors`] if reading, generating, or writing fails.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// sofi::maud::Elements::build("custom-elements.json")
    /// # }
    /// ```
    pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
        Self::build_path(manifest.into())
    }

    pub(crate) fn build_path(manifest: PathBuf) -> Result<(), Errors> {
        Codegen::file_path(Path::new("elements.rs"), Self::from_path(manifest)).run()
    }

    /// Reads manifest and type inputs and generates a [`GeneratedModule`] in memory.
    ///
    /// # Errors
    ///
    /// Returns [`Errors`] for unreadable inputs, invalid inputs, or an empty selection.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// let module = sofi::maud::Elements::new("custom-elements.json").generate()?;
    /// # let _ = module;
    /// # Ok(())
    /// # }
    /// ```
    pub fn generate(&self) -> Result<GeneratedModule, Errors> {
        let source = self.generate_source("")?;
        Ok(GeneratedModule {
            diagnostics: source.output.diagnostics,
            inputs: source.inputs,
            source: source.output.root.included(),
            #[cfg(feature = "build")]
            elements: source.elements,
        })
    }

    /// Uses the placement path to distinguish multiple schemas for one manifest.
    pub(crate) fn generate_source(&self, scope: &str) -> Result<GeneratedSource, Errors> {
        let selected = self.select_configured(Projection::Bindings)?;
        let target = Target { version: MaudVersion::compiled(), scope };
        let generated = self.emit(&selected, None, target);
        let diagnostics = selected
            .diagnostics
            .into_iter()
            .chain(generated.diagnostics)
            .chain(selected.cache_diagnostics)
            .collect();
        Ok(GeneratedSource {
            output: engine::Generated { diagnostics, ..generated },
            #[cfg(feature = "build")]
            elements: selected.elements,
            inputs: selected.tracked.into_iter().collect(),
            package_json: selected.package_json.map(|package| package.path),
        })
    }

    /// Reuses the bundler's package manifests for declarations and module specifiers.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi::build::bundle::{BundleError, PackageRegistry};
    /// # fn main() -> Result<(), BundleError> {
    /// let registry = PackageRegistry::new(&[], &[])?;
    /// let plan = sofi::maud::Elements::new("kit.json").package_registry(&registry);
    /// # let _ = plan;
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "build")]
    pub fn package_registry(self, registry: &crate::build::bundle::PackageRegistry) -> Self {
        Self { manifests: Arc::clone(&registry.manifests), ..self }
    }

    /// Collects the selected bindings and their transitive script dependencies.
    #[cfg(feature = "build")]
    pub(crate) fn bundle_source(
        &self,
        data_attributes: Option<&DataAttributes>,
        policy: BindingPolicy,
        target: Target<'_>,
    ) -> Result<Option<BundleSource>, Errors> {
        let projection = Projection::Bindings;
        let empty = EmptySelection::Reject;
        let selection = match policy {
            BindingPolicy::Required => Some(self.select(projection, empty)?),
            BindingPolicy::IfDeclared => try_select(self, projection, empty)?,
        };
        Ok(selection.map(|selected| self.emit_bundle(selected, data_attributes, target)))
    }

    #[cfg(feature = "build")]
    fn emit_bundle(
        &self,
        selected: Selection,
        data_attributes: Option<&DataAttributes>,
        target: Target<'_>,
    ) -> BundleSource {
        let generated = self.emit(&selected, data_attributes, target);
        BundleSource {
            code: generated.root.included(),
            names: generated.names,
            elements: selected.elements,
            dependencies: selected.dependencies,
        }
    }

    #[cfg(feature = "build")]
    fn builder_names(&self, elements: &[Element]) -> Vec<String> {
        engine::tooling::builder_names(elements, self.strip_prefix.as_deref())
    }

    fn select_configured(&self, projection: Projection) -> Result<Selection, Errors> {
        #[cfg(feature = "build")]
        let empty_selection = match &self.selection {
            UsageSelection::All(empty) => *empty,
            UsageSelection::Pruned(_) => EmptySelection::Allow,
        };
        #[cfg(not(feature = "build"))]
        let empty_selection = EmptySelection::Reject;
        self.select(projection, empty_selection)
    }

    #[cfg(test)]
    pub(crate) fn from_manifest_json(json: &str) -> Self {
        Self { fixture: Some(json.to_owned()), ..Self::new("custom-elements.json") }
    }

    fn select(
        &self,
        projection: Projection,
        empty_selection: EmptySelection,
    ) -> Result<Selection, Errors> {
        let missing = || Error::Read {
            path: self.manifest.clone(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "no custom-elements.json or usable HTMLElementTagNameMap in the declaration entry",
            ),
        };
        try_select(self, projection, empty_selection)?.ok_or_else(missing).map_err(Into::into)
    }

    fn emit(
        &self,
        selected: &Selection,
        data_attributes: Option<&DataAttributes>,
        Target { version, scope }: Target<'_>,
    ) -> engine::Generated {
        let bundle_url = self.bundle_url.as_deref();
        let prepared = PreparedModule {
            schema_scope: scope,
            stylesheets: &self.stylesheet_urls,
            bundle_url,
            data_attributes,
            strip_prefix: self.strip_prefix.as_deref(),
            tokens_css: &selected.tokens_css,
            ..PreparedModule::new(&selected.source, &selected.elements)
        };
        #[cfg(feature = "build")]
        let output = engine::tooling::emit_pruned(&prepared, version, &selected.context);
        #[cfg(not(feature = "build"))]
        let output = prepared.emit_for(version);
        output
    }
}

/// Consumer API and module identity for generated Maud bindings.
pub(crate) struct Target<'a> {
    pub(crate) version: MaudVersion,
    pub(crate) scope: &'a str,
}

#[cfg(feature = "build")]
#[derive(Clone, Copy)]
pub(crate) enum BindingPolicy {
    Required,
    IfDeclared,
}

// A package used for scripts or styles may declare unrelated TypeScript types.
// Only the absence of a tag map is optional, never CEM or file errors.
fn try_select(
    plan: &Elements,
    projection: Projection,
    empty_selection: EmptySelection,
) -> Result<Option<Selection>, Errors> {
    let allocator = oxc_allocator::Allocator::default();
    let inputs = load_inputs(plan, &allocator, projection)?;
    let read::Inputs { source, manifest, package_json, tokens_css, tracked } = inputs;
    let read::LoadedManifest { manifest, declarations, cache_diagnostics } = manifest;
    let package = package_json
        .as_ref()
        .and_then(|p| p.value.as_ref().ok())
        .and_then(|p| p.manifest.name.as_ref())
        .map(sofi_types::package_name::PackageName::as_str);
    let tag_map = matches!(manifest, read::ElementSource::TagMap);
    let (all, manifest_diagnostics) = match manifest {
        read::ElementSource::Cem(cem) => {
            from_manifest::project(&cem, Some(&declarations), projection)
        }
        read::ElementSource::TagMap => crate::manifest::declarations::synthesis::elements(
            &allocator,
            &declarations,
            package,
            projection,
        ),
    };
    if all.is_empty() && tag_map {
        return Ok(None);
    }
    if all.is_empty() {
        return Err(Error::NoElements { manifest: PathBuf::from(&source) }.into());
    }
    #[cfg(feature = "build")]
    let names = |items: &[_]| plan.builder_names(items);
    #[cfg(feature = "build")]
    let mut context = Vec::new();
    #[cfg(feature = "build")]
    let used = match &plan.selection {
        UsageSelection::Pruned(mentions) => Some(mentions.as_ref()),
        UsageSelection::All(_) => None,
    };
    let (elements, dependencies, selection_diagnostics) = select_elements(
        all,
        &plan.selection_globs,
        #[cfg(feature = "build")]
        used.map(|mentions| UsageFilter { mentions, names, context: &mut context }),
    );
    ensure_nonempty_selection(empty_selection, &elements, &selection_diagnostics, &plan.manifest)?;
    let resolved = apply_package_json(package_json.as_ref(), elements, dependencies);
    let diagnostics =
        manifest_diagnostics.into_iter().chain(selection_diagnostics).chain(resolved.2).collect();
    Ok(Some(Selection {
        #[cfg(feature = "build")]
        context,
        elements: resolved.0,
        #[cfg(feature = "build")]
        dependencies: resolved.1,
        diagnostics,
        cache_diagnostics,
        source,
        package_json,
        tokens_css,
        tracked,
    }))
}

fn load_inputs<'a>(
    elements: &Elements,
    allocator: &'a oxc_allocator::Allocator,
    projection: Projection,
) -> Result<read::Inputs<'a>, Error> {
    #[cfg(test)]
    if let Some(json) = &elements.fixture {
        return read::fixture(json);
    }

    let packages = Packages {
        #[cfg(feature = "build")]
        cache: elements.cache.as_ref(),
        pins: elements.pins.as_ref(),
        manifests: &elements.manifests,
    };
    read::inputs(
        (allocator, &elements.manifest),
        (elements.types.as_deref(), &elements.tokens),
        packages,
        projection,
    )
}

/// Selected elements with package specifiers, before Rust code generation.
struct Selection {
    #[cfg(feature = "build")]
    context: Vec<TagName>,
    elements: Vec<Element>,
    #[cfg(feature = "build")]
    dependencies: Vec<Element>,
    diagnostics: Vec<Diagnostic>,
    cache_diagnostics: Vec<Diagnostic>,
    source: String,
    package_json: Option<read::PackageJson>,
    tokens_css: Vec<String>,
    tracked: Vec<Input>,
}

/// Generated source and the inputs that the build script must track.
pub(crate) struct GeneratedSource {
    pub(crate) output: engine::Generated,
    #[cfg(feature = "build")]
    pub(crate) elements: Vec<Element>,
    pub(crate) inputs: BTreeSet<Input>,
    pub(crate) package_json: Option<PathBuf>,
}

pub(crate) type DataAttributes = BTreeSet<sofi_types::codegen::DataAttributeName>;

/// The selected elements and their generated names for the persisted build catalog.
#[cfg(feature = "build")]
pub(crate) struct BundleSource {
    pub(crate) code: String,
    pub(crate) names: Vec<(String, String)>,
    pub(crate) elements: Vec<Element>,
    pub(crate) dependencies: Vec<Element>,
}

#[cfg(feature = "build")]
type UsageSource = (Vec<Element>, Vec<(String, String)>, Vec<Element>);

// Cross-library reachability needs the catalog's names and script edges, not its Rust source.
#[cfg(feature = "build")]
pub(crate) fn usage_source(library: &Elements) -> Result<UsageSource, Errors> {
    let Selection { elements, dependencies, context, .. } =
        library.select(Projection::Specifiers, EmptySelection::Reject)?;
    let builders = library.builder_names(&elements);
    // A prior `used_in` keeps a subsequence of the original roots. Even removed roots
    // reserve their variant numbers, but only surviving roots get a builder.
    let tags = if context.is_empty() { manifest_tags(&elements) } else { context };
    let mut roots = elements.iter().peekable();
    let variants = tags
        .iter()
        .zip(engine::tooling::variant_names(&tags))
        .filter_map(|(tag, variant)| roots.next_if(|el| &el.tag == tag).map(|_| variant));
    let names = builders.into_iter().zip(variants).collect();
    Ok((elements, names, dependencies))
}

fn closest_glob(diagnostic: &Diagnostic) -> Option<String> {
    let Diagnostic::UnusedGlob { closest, .. } = diagnostic else {
        return None;
    };
    closest.as_ref().map(ToString::to_string)
}

/// The nearest tag within edit distance two, breaking ties by tag name.
#[cfg(feature = "build")]
fn closest<'a>(name: &str, candidates: impl Iterator<Item = &'a TagName>) -> Option<&'a TagName> {
    candidates
        .filter_map(|tag| {
            sofi_types::text::bounded_levenshtein(name, tag.as_str(), 2).map(|d| (d, tag))
        })
        .min()
        .map(|(_, tag)| tag)
}

/// Which elements to keep, by tag glob.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SelectionGlobs {
    only: Vec<TagGlob>,
    except: Vec<TagGlob>,
}

impl SelectionGlobs {
    /// `globs` added to the ones that select.
    #[cfg(test)]
    fn only(self, globs: impl IntoIterator<Item = TagGlob>) -> Self {
        self.only_iter(&mut globs.into_iter())
    }

    /// `globs` added to the ones that select.
    fn only_iter(self, globs: &mut dyn Iterator<Item = TagGlob>) -> Self {
        Self { only: self.only.into_iter().chain(globs).collect(), ..self }
    }

    /// `globs` added to the ones that drop.
    #[cfg(test)]
    fn except(self, globs: impl IntoIterator<Item = TagGlob>) -> Self {
        self.except_iter(&mut globs.into_iter())
    }

    /// `globs` added to the ones that drop.
    fn except_iter(self, globs: &mut dyn Iterator<Item = TagGlob>) -> Self {
        Self { except: self.except.into_iter().chain(globs).collect(), ..self }
    }

    /// Whether the element with the manifest tag `tag` is kept: no `only`
    /// glob was given or one matches, and no `except` glob matches.
    fn keeps(&self, tag: &str) -> bool {
        let matches = |globs: &[TagGlob]| globs.iter().any(|glob| matches_glob(glob.as_str(), tag));
        (self.only.is_empty() || matches(&self.only)) && !matches(&self.except)
    }

    /// A diagnostic for each `only` and `except` glob that matches none of
    /// `tags`.
    fn unused<'tag>(
        &self,
        tags: impl Iterator<Item = &'tag TagName> + Clone,
    ) -> impl Iterator<Item = Diagnostic> {
        #[cfg(feature = "build")]
        let candidates = tags.clone();
        self.only
            .iter()
            .chain(&self.except)
            .map(TagGlob::as_str)
            .filter(move |glob| !tags.clone().any(|tag| matches_glob(glob, tag.as_str())))
            .map(move |glob| Diagnostic::UnusedGlob {
                glob: glob.to_owned(),
                #[cfg(feature = "build")]
                closest: closest(&glob.replace('*', ""), candidates.clone()).cloned(),
                #[cfg(not(feature = "build"))]
                closest: None,
            })
    }
}

fn ensure_nonempty_selection(
    empty_selection: EmptySelection,
    elements: &[Element],
    diagnostics: &[Diagnostic],
    manifest: &Path,
) -> Result<(), Errors> {
    if empty_selection == EmptySelection::Reject && elements.is_empty() {
        let hint = diagnostics.iter().find_map(closest_glob);
        return Err(Error::NothingSelected { manifest: manifest.to_path_buf(), hint }.into());
    }
    Ok(())
}

fn apply_package_json(
    package_json: Option<&read::PackageJson>,
    elements: Vec<Element>,
    dependencies: Vec<Element>,
) -> (Vec<Element>, Vec<Element>, Option<Diagnostic>) {
    match package_json {
        Some(read::PackageJson { value: Ok(value), .. }) => (
            with_specifiers(elements, &value.manifest),
            with_specifiers(dependencies, &value.manifest),
            None,
        ),
        Some(read::PackageJson { path, value: Err(problem) }) => (
            elements,
            dependencies,
            Some(Diagnostic::InvalidPackageJson {
                path: path.clone(),
                problem: problem.to_string(),
            }),
        ),
        None => (elements, dependencies, None),
    }
}

/// The elements, their dependencies and the selection diagnostics of [`select_elements`].
type SelectedElements = (Vec<Element>, Vec<Element>, Vec<Diagnostic>);

#[cfg(feature = "build")]
struct UsageFilter<'a, F> {
    context: &'a mut Vec<TagName>,
    mentions: &'a crate::used::UsedMentions,
    names: F,
}

/// Selects manifest elements and their transitive dependencies in tag order.
fn select_elements(
    all: Vec<Element>,
    selection: &SelectionGlobs,
    #[cfg(feature = "build")] used: Option<UsageFilter<'_, impl Fn(&[Element]) -> Vec<String>>>,
) -> SelectedElements {
    let unused_globs: Vec<_> = selection.unused(all.iter().map(|element| &element.tag)).collect();
    let (kept, others): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|element| selection.keeps(element.tag.as_str()));
    #[cfg(feature = "build")]
    let (kept, others) = match used {
        Some(mut filter) => prune_unused(kept, others, &mut filter),
        None => (kept, others),
    };
    let (reached, unknown) = collect_dependencies(kept.iter(), &others);
    let diagnostics: Vec<Diagnostic> = unused_globs
        .into_iter()
        .chain(unknown.into_iter().map(|(tag, dependency)| Diagnostic::UnknownDependency {
            tag: tag.clone(),
            dependency: dependency.clone(),
        }))
        .collect();
    let reached: BTreeSet<TagName> = reached.iter().map(|element| element.tag.clone()).collect();
    let dependencies =
        others.into_iter().filter(|element| reached.contains(&element.tag)).collect();
    (kept, first_by_tag(dependencies, |element| &element.tag), diagnostics)
}

#[cfg(feature = "build")]
fn manifest_tags(elements: &[Element]) -> Vec<TagName> {
    elements.iter().map(|element| element.tag.clone()).collect()
}

#[cfg(feature = "build")]
fn prune_unused(
    kept: Vec<Element>,
    others: Vec<Element>,
    filter: &mut UsageFilter<'_, impl Fn(&[Element]) -> Vec<String>>,
) -> (Vec<Element>, Vec<Element>) {
    let names = (filter.names)(&kept);
    *filter.context = manifest_tags(&kept);
    let reachable = crate::used::reachable_tags(
        &kept,
        names.into_iter().zip(engine::tooling::variant_names(filter.context)),
        filter.mentions,
    );
    let (used_kept, pruned): (Vec<_>, Vec<_>) =
        kept.into_iter().partition(|element| reachable.contains(element.tag.as_str()));
    (used_kept, others.into_iter().chain(pruned).collect())
}

/// `items` ordered by tag, the first of each equal tag only.
fn first_by_tag<T>(items: Vec<T>, tag: impl Fn(&T) -> &TagName) -> Vec<T> {
    // Reversed, so the first item of a tag is the last insert and wins.
    items
        .into_iter()
        .rev()
        .map(|item| (tag(&item).clone(), item))
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect()
}

/// An element tag and a dependency of it that the manifest lacks.
type MissingDependency<'a> = (&'a TagName, &'a TagName);

/// Within a breadth-first layer the last parent wins. The roots are in
/// manifest order; later parents are visited in dependency tag order.
type Frontier<'a> = BTreeMap<&'a TagName, &'a TagName>;

fn schedule_dependencies<'a>(layer: &mut Frontier<'a>, parent: &'a Element) {
    for dependency in &parent.dependency_tags {
        layer.entry(dependency).and_modify(|tag| *tag = &parent.tag).or_insert(&parent.tag);
    }
}

struct DependencyWalk<'a> {
    candidates: &'a [Element],
    index: Option<BTreeMap<&'a TagName, &'a Element>>,
    seen: crate::Seen<&'a TagName>,
    reached: BTreeMap<&'a TagName, &'a Element>,
    pending: Frontier<'a>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LookupStrategy {
    Linear,
    Indexed,
}

/// Avoid building an index for tiny manifests and for a lone initial lookup.
fn first_definition<'a>(
    traversal: &mut DependencyWalk<'a>,
    dependency: &TagName,
    strategy: LookupStrategy,
) -> Option<&'a Element> {
    let candidates = traversal.candidates;
    if strategy == LookupStrategy::Linear || candidates.len() <= 8 {
        return candidates.iter().find(|element| &element.tag == dependency);
    }
    let by_tag = traversal.index.get_or_insert_with(|| {
        // Last insert wins, so traverse the manifest backwards.
        candidates.iter().rev().map(|element| (&element.tag, element)).collect()
    });
    by_tag.get(dependency).copied()
}

fn visit_dependency<'a>(
    traversal: &mut DependencyWalk<'a>,
    dependency: &'a TagName,
    parent: &'a TagName,
    strategy: LookupStrategy,
) -> Option<MissingDependency<'a>> {
    if !crate::record(&mut traversal.seen, dependency) {
        return None;
    }
    let Some(element) = first_definition(traversal, dependency, strategy) else {
        return Some((parent, dependency));
    };
    traversal.reached.entry(dependency).or_insert(element);
    schedule_dependencies(&mut traversal.pending, element);
    None
}

fn next_layer<'a>(traversal: &mut DependencyWalk<'a>) -> Option<Vec<MissingDependency<'a>>> {
    if traversal.pending.is_empty() {
        return None;
    }
    let current = std::mem::take(&mut traversal.pending);
    let strategy = if traversal.reached.is_empty() && current.len() == 1 {
        LookupStrategy::Linear
    } else {
        LookupStrategy::Indexed
    };
    let missing = current
        .into_iter()
        .filter_map(|(dependency, parent)| {
            visit_dependency(traversal, dependency, parent, strategy)
        })
        .collect();
    Some(missing)
}

/// The elements of `candidates` that `kept` elements render, directly or through
/// each other, and are not kept themselves, by tag, and the
/// dependencies `candidates` lacks.
fn collect_dependencies<'a>(
    kept: impl Iterator<Item = &'a Element> + Clone,
    candidates: &'a [Element],
) -> (Vec<&'a Element>, Vec<MissingDependency<'a>>) {
    let mut pending = Frontier::default();
    for element in kept.clone() {
        schedule_dependencies(&mut pending, element);
    }
    if pending.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut traversal = DependencyWalk {
        candidates,
        index: None,
        seen: kept.map(|element| &element.tag).collect(),
        reached: BTreeMap::new(),
        pending,
    };
    let missing = std::iter::from_fn(|| next_layer(&mut traversal)).flatten().collect();
    (traversal.reached.into_values().collect(), missing)
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use sofi_codegen::ir::{Element, Module, ModuleSpecifier, Style};
    use sofi_types::{
        codegen::{Diagnostic, TagGlob},
        element::TagName,
    };

    use crate::{
        maud,
        plan::elements::{SelectionGlobs, collect_dependencies, first_by_tag},
    };

    #[cfg(feature = "build")]
    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(24))]
        #[test]
        fn cem_and_declarations_agree_on_typed_members(
            suffix in "[a-z]{2,6}",
            ty in proptest::sample::select(vec!["boolean", "string", "number", "'one' | 'two'"])
        ) {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("index.d.ts");
            let declaration = format!(
                "interface Item {{ value: {ty} }} interface HTMLElementTagNameMap {{ 'ui-{suffix}': Item }}"
            );
            sofi_test_common::fixture::write(&path, declaration).unwrap();
            let cem = serde_json::json!({"modules":[{"path":"index.js","declarations":[{
                "name":"Item", "customElement":true,"tagName":format!("ui-{suffix}"),
                "attributes":[{"name":"value","type":{"text":ty}}]
            }]}]});
            let explicit = maud::Elements::from_manifest_json(&cem.to_string()).generate().unwrap();
            let plan = maud::Elements::new(path);
            let inferred = plan.generate().unwrap();
            let [expected] = explicit.elements() else { return Err(proptest::test_runner::TestCaseError::fail("missing CEM element")) };
            let [actual] = inferred.elements() else { return Err(proptest::test_runner::TestCaseError::fail("missing declaration element")) };
            proptest::prop_assert_eq!(&expected.tag, &actual.tag);
            proptest::prop_assert_eq!(&expected.attributes, &actual.attributes);
            proptest::prop_assert_eq!(inferred.to_string(), plan.generate().unwrap().to_string());
        }
    }

    #[test]
    fn an_explicit_declaration_entry_ignores_unrelated_package_types() {
        use sofi_test_common::fixture;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture::write(root.join("package.json"), r#"{"name":"kit","types":"unrelated.d.ts"}"#)
            .unwrap();
        fixture::write(
            root.join("unrelated.d.ts"),
            "interface Unrelated {} interface HTMLElementTagNameMap { 'x-unrelated': Unrelated }",
        )
        .unwrap();
        let entry = root.join("index.d.ts");
        fixture::write(&entry, "export type Value = string").unwrap();
        let message = maud::Elements::new(entry).generate().unwrap_err().to_string();
        assert!(
            message.contains("HTMLElementTagNameMap") && message.contains("index.d.ts"),
            "{message}"
        );
    }

    #[test]
    fn declaration_graph_stays_inside_the_package() {
        use sofi_test_common::fixture;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("kit");
        fixture::create_dir(&root).unwrap();
        fixture::write(root.join("package.json"), r#"{"name":"kit"}"#).unwrap();
        let outside = dir.path().join("outside.d.ts");
        fixture::write(
            &outside,
            "interface HTMLElementTagNameMap { 'x-leaked': Leak } interface Leak {}",
        )
        .unwrap();
        #[cfg(unix)]
        fixture::symlink(&outside, root.join("linked.d.ts")).unwrap();
        let entry = root.join("index.d.ts");
        fixture::write(&entry, "import '../outside.js'; import './linked.js';").unwrap();
        let error = maud::Elements::new(entry).generate().unwrap_err().to_string();
        assert!(
            error.contains("custom-elements.json")
                && error.contains("HTMLElementTagNameMap")
                && error.contains("index.d.ts"),
            "{error}"
        );
    }

    #[cfg(feature = "build")]
    #[test]
    fn declaration_bindings_keep_writable_members_and_default_children() {
        use sofi_test_common::fixture;
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("index.d.ts");
        fixture::write(dir.path().join("package.json"), r#"{"name":"kit"}"#).unwrap();
        fixture::write(
            dir.path().join("base.d.ts"),
            "export class Base extends HTMLElement { inherited: boolean; locked: string; }
             export interface Options { label: string; }",
        )
        .unwrap();
        fixture::write(
            &entry,
            "import * as ns from './base.js';
             interface Shared extends ns.Options { shared: number; }
             type Props = Shared & ({ variant?: 'primary' | 'ghost' } & { active: boolean });
             declare class Widget extends ns.Base implements Props {
                 get locked(): string;
                 get checked(): boolean;
                 set checked(value: boolean);
                 set inferred(value);
                 get inferred(): string;
                 set level(value: number);
                 accessor open: boolean;
                 protected accessor secret: number;
                 private set internal(value: string);
                 static get version(): number;
                 static set version(value: number);
             }
             interface HTMLElementTagNameMap { 'x-widget': Widget; }",
        )
        .unwrap();
        let bindings = maud::Elements::new(entry).generate().unwrap();
        let widget = bindings.elements().first().unwrap();
        assert_eq!(widget.slots, [sofi_codegen::ir::Slot::Default]);
        assert_eq!(
            widget.attributes.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            [
                "active",
                "checked",
                "inferred",
                "inherited",
                "label",
                "level",
                "open",
                "shared",
                "variant"
            ],
        );
    }

    #[cfg(feature = "build")]
    #[test]
    fn declaration_heritage_follows_import_expressions_and_local_namespaces() {
        use sofi_test_common::fixture;
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("index.d.ts");
        fixture::write(dir.path().join("package.json"), r#"{"name":"kit"}"#).unwrap();
        fixture::write(
            dir.path().join("base.d.ts"),
            "class Base { hidden: string; }
             class Parent { label: string; }
             export { Parent as Base };
             export interface Props { rank: number; }",
        )
        .unwrap();
        fixture::write(
            &entry,
            "declare namespace UI { interface Options { enabled: boolean; } }
             type Props = import('./base.js').Props & UI.Options;
             declare class Widget extends import('./base.js').Base implements Props {}
             interface HTMLElementTagNameMap { 'x-widget': Widget; }",
        )
        .unwrap();
        let bindings = maud::Elements::new(entry).generate().unwrap();
        let widget = bindings.elements().first().unwrap();
        assert_eq!(
            widget.attributes.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            ["enabled", "label", "rank"],
        );
    }

    #[cfg(feature = "build")]
    #[test]
    fn tag_maps_merge_global_augmentations_and_handle_inheritance_cycles() {
        use sofi_test_common::fixture;
        let dir = tempfile::tempdir().unwrap();
        fixture::write(dir.path().join("package.json"), r#"{"name":"kit"}"#).unwrap();
        let entry = dir.path().join("index.d.ts");
        fixture::write(
            dir.path().join("events.d.ts"),
            "export {}; declare global {
                interface ParentEventMap { 'x-pick': CustomEvent<{ index: number }> }
            }",
        )
        .unwrap();
        fixture::write(
            &entry,
            "
            import './events.js';
            interface Parent extends Card { readonly id: number; label: string }
            interface Card extends Parent { active: boolean }
            declare global {
                interface HTMLElementTagNameMap { 'x-card': Card; 'div': Parent }
                interface HTMLElementTagNameMap { 'x-parent': Parent }
            }
        ",
        )
        .unwrap();
        let plan = maud::Elements::new(entry);
        let result = plan.generate().unwrap();
        assert_eq!(plan.only(globs(["x-card"])).selected_module_specifiers().unwrap(), ["kit"]);
        assert_eq!(result.elements().len(), 2);
        assert!(
            matches!(result.diagnostics.as_slice(), [Diagnostic::InvalidTag { tag, .. }] if tag == "div"),
            "{:?}",
            result.diagnostics
        );
        let card = result.elements().first().unwrap();
        assert_eq!(card.tag.as_str(), "x-card");
        assert_eq!(
            card.attributes.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            ["active", "label"]
        );
        assert!(matches!(card.events.as_slice(), [event] if event.name == "x-pick" &&
            matches!(event.detail, sofi_codegen::ir::Detail::Mapped(_))));
    }

    #[test]
    fn generates_valid_rust_for_button_fixture() {
        let generated =
            maud::Elements::new("../../tests/fixtures/button.json").generate().unwrap().to_string();
        assert!(generated.contains("pub struct SlButton"), "{generated}");
        assert!(generated.contains("dead_code"), "{generated}");
        syn::parse_file(&generated).unwrap();
    }

    fn element(tag: &str, dependencies: &[&str]) -> Element {
        let tag: TagName = tag.parse().unwrap();
        Element {
            tag,
            summary: None,
            description: None,
            deprecated: None,
            methods: Vec::new(),
            attributes: Vec::new(),
            properties: Vec::new(),
            reflected_properties: Vec::new(),
            events: Vec::new(),
            slots: Vec::new(),
            style: Style::default(),
            module: Module::Specifier(ModuleSpecifier::new("pkg", "el.js")),
            dependency_tags: dependencies.iter().map(|name| name.parse().unwrap()).collect(),
        }
    }

    #[rstest]
    #[case::small(0)]
    #[case::larger_manifest(32)]
    fn dependencies_keep_first_definition_and_last_parent_at_shallowest_depth(
        #[case] extra: usize,
    ) {
        let kept = [element("x-z", &["x-c", "x-y"]), element("x-r", &["x-y", "x-b", "x-b"])];
        let others = [
            element("x-c", &["x-m", "x-r", "x-y"]),
            element("x-b", &["x-m", "x-a", "x-d"]),
            element("x-b", &["x-wrong"]),
            element("x-a", &["x-b", "x-m", "x-e"]),
        ]
        .into_iter()
        .chain((0..extra).map(|i| element(&format!("x-{i}"), &[])))
        .collect::<Vec<_>>();
        let (found, missing) = collect_dependencies(kept.iter(), &others);
        assert_eq!(found.iter().map(|e| e.tag.as_str()).collect::<Vec<_>>(), ["x-a", "x-b", "x-c"]);
        assert_eq!(
            missing.iter().map(|(p, d)| (p.as_str(), d.as_str())).collect::<Vec<_>>(),
            [("x-r", "x-y"), ("x-b", "x-d"), ("x-c", "x-m"), ("x-a", "x-e")]
        );
    }

    #[test]
    fn long_dependency_chain_closes_back_to_root() {
        let root = element("x-0", &["x-1"]);
        let others: Vec<_> = (1..=8192)
            .zip((2..=8192).chain([0]))
            .map(|(i, next)| element(&format!("x-{i}"), &[&format!("x-{next}")]))
            .collect();
        let (found, missing) = collect_dependencies(std::iter::once(&root), &others);
        assert_eq!(found.len(), others.len());
        assert_eq!(missing, []);
    }

    fn globs<const N: usize>(texts: [&str; N]) -> [TagGlob; N] {
        texts.map(|text| text.parse().unwrap())
    }

    #[test]
    fn selection_reports_missing_dependencies() {
        let plan = maud::Elements::from_manifest_json(
            r#"{"modules":[{"path":"x.js","declarations":[
            {"name":"Root","customElement":true,"tagName":"x-root","dependencies":["x-child"]},
            {"name":"Child","customElement":true,"tagName":"x-child","dependencies":["x-missing"]}
        ]}]}"#,
        )
        .only(globs(["x-root"]));
        let selected = plan.generate().unwrap();
        assert_eq!(
            selected.diagnostics,
            [Diagnostic::UnknownDependency {
                tag: "x-child".parse().unwrap(),
                dependency: "x-missing".parse().unwrap(),
            }]
        );
    }

    #[test]
    fn first_of_equal_tags_is_kept() {
        let tag = |text: &str| text.parse::<TagName>().unwrap();
        let items = vec![(tag("b-x"), 1), (tag("a-x"), 2), (tag("b-x"), 3)];
        let kept: Vec<i32> =
            first_by_tag(items, |(name, _)| name).into_iter().map(|i| i.1).collect();
        assert_eq!(kept, [2, 1]);
    }

    #[cfg(feature = "build")]
    #[test]
    fn selected_specifiers_resolve_package_exports_and_script_dependencies() {
        let expected = ["@acme/kit/dist/button.js", "@acme/kit/dist/spinner.js"];
        let plan = maud::Elements::new("../../tests/fixtures/sync-kit/dist/custom-elements.json")
            .only(globs(["x-button"]));
        assert_eq!(plan.selected_module_specifiers().unwrap(), expected);
    }

    #[cfg(feature = "build")]
    #[rstest]
    #[case::named_slot("Sized", &[])]
    #[case::property("Property", &["property.js"])]
    fn used_specifiers_respect_reserved_builder_names(
        #[case] ident: &str,
        #[case] expected: &[&str],
    ) {
        use crate::used::{SourceFile, SourceKind, UsedMentions};

        let used = UsedMentions::scan(&[SourceFile {
            kind: SourceKind::Rust,
            text: format!("{ident}::new();"),
        }]);
        let plan = maud::Elements::from_manifest_json(
            r#"{"modules":[
                {"path":"sized.js","declarations":[
                    {"name":"Base","slots":[{"name":"title"}]},
                    {"name":"Panel","customElement":true,"tagName":"x-sized","superclass":{"name":"Base"}}
                ]},
                {"path":"property.js","declarations":[
                    {"name":"Prop","customElement":true,"tagName":"x-property","members":[{"kind":"field","name":"value"}]}
                ]}
            ]}"#,
        )
        .strip_prefix("x-")
        .used_in(Some(used.into()));
        assert_eq!(plan.selected_module_specifiers().unwrap(), expected);
    }

    #[cfg(feature = "build")]
    #[test]
    fn selected_specifiers_respect_empty_selection_and_typo_hints() {
        let plan =
            maud::Elements::new("../../tests/fixtures/button.json").only(globs(["sl-buton"]));
        assert_eq!(
            plan.selected_module_specifiers().unwrap_err().to_string(),
            plan.generate().unwrap_err().to_string()
        );
        assert_eq!(
            plan.allow_empty(true).selected_module_specifiers().unwrap(),
            Vec::<String>::new()
        );
    }

    #[cfg(feature = "build")]
    #[test]
    fn nothing_selected_by_a_typo_hints_the_closest_tag() {
        let text = maud::Elements::new("../../tests/fixtures/button.json")
            .only(globs(["sl-buton"]))
            .generate()
            .map(|_| String::new())
            .map_err(|errors| errors.to_string());
        assert_eq!(
            text,
            Err(
                r#"nothing to generate, no element of "../../tests/fixtures/button.json" is left after only and except, did you mean "sl-button"?"#
                    .to_owned()
            )
        );
    }

    #[rstest]
    #[case::only_then_except_keeps(SelectionGlobs::default().only(globs(["sl-*"])).except(globs(["sl-icon*"])), "sl-button", true)]
    #[case::except_drops(SelectionGlobs::default().only(globs(["sl-*"])).except(globs(["sl-icon*"])), "sl-icon-button", false)]
    #[case::only_drops_the_rest(SelectionGlobs::default().only(globs(["sl-*"])).except(globs(["sl-icon*"])), "md-button", false)]
    #[case::an_empty_only_keeps_all(SelectionGlobs::default().only([]), "sl-button", true)]
    #[case::no_filter_keeps_all(SelectionGlobs::default(), "sl-button", true)]
    fn tags_only_then_except(#[case] tags: SelectionGlobs, #[case] tag: &str, #[case] kept: bool) {
        assert_eq!(tags.keeps(tag), kept);
    }

    #[cfg(feature = "build")]
    #[test]
    fn pruning_by_short_builder_name_keeps_the_manifest_tag() {
        use crate::used::{SourceFile, SourceKind, UsedMentions};

        let used = UsedMentions::scan(&[SourceFile {
            kind: SourceKind::Rust,
            text: "Kept::new();".to_owned(),
        }]);
        let json = r#"{"modules":[{"path":"x.js","declarations":[
            {"name":"Kept","customElement":true,"tagName":"x-kept"},
            {"name":"Pruned","customElement":true,"tagName":"x-pruned"}
        ]}]}"#;
        let generated = maud::Elements::from_manifest_json(json)
            .strip_prefix("x-")
            .used_in(Some(used.into()))
            .generate()
            .unwrap();
        assert_eq!(generated.diagnostics, []);
        let tags: Vec<_> = generated.elements().iter().map(|el| el.tag.as_str()).collect();
        assert_eq!(tags, ["x-kept"]);
    }
}
