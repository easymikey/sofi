//! Configures and runs code generation for a single manifest via [`Elements`].

#[cfg(feature = "tooling")]
use std::sync::Arc;
use std::{
    collections::{BTreeMap, BTreeSet},
    iter::once,
    path::PathBuf,
};

use sofi_codegen::{
    Backend,
    engine::{self, PreparedModule, Scripts},
    ir::Element,
};
use sofi_types::{
    codegen::{Diagnostic, Error, Errors, Input, Loader, RenameRule, TagGlob},
    element::TagName,
    import_base::ImportBase,
    pin::Pins,
};
use wildmatch::WildMatch;

#[cfg(feature = "packages")]
use crate::packages::Cache;
use crate::{
    GeneratedModule,
    error::{all, check},
    files::read,
    model::{
        from_manifest::{self, Projection},
        specifier::with_specifiers,
    },
    packages::exports::Packages,
    plan::{
        import_map::ImportMap,
        placement::{Codegen, ModuleParts},
    },
};

/// Configures element selection, tag renaming, type resolution, and backend options for one manifest.
///
/// Combinators match original manifest tags in any order and perform no I/O until [`Self::generate`].
///
/// # Examples
///
/// ```no_run
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let module = sofi::html::Elements::new("custom-elements.json")
///     .only(["x-*".parse()?])
///     .rename(["x-*=acme-*".parse()?])
///     .generate()?;
/// # let _ = module;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
#[must_use]
pub struct Elements<B> {
    pub(crate) manifest: PathBuf,
    #[cfg(test)]
    fixture: Option<String>,
    types: Option<PathBuf>,
    import_base: ImportBase,
    bundle_url: Option<String>,
    stylesheet_urls: Vec<String>,
    loader: Loader,
    #[cfg(feature = "packages")]
    cache: Option<Cache>,
    /// The packages pinned for the library, given instead of the `sofi.toml`
    /// ones.
    pins: Option<Pins>,
    selection_globs: SelectionGlobs,
    rename: Rename,
    strip_prefix: Option<String>,
    meta: bool,
    serde: bool,
    tokens: Vec<PathBuf>,
    #[cfg(feature = "tooling")]
    selection: UsageSelection,
    backend: B,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum EmptySelection {
    #[default]
    Reject,
    #[cfg(feature = "tooling")]
    Allow,
}

#[cfg(feature = "tooling")]
#[derive(Debug, Clone)]
enum UsageSelection {
    All(EmptySelection),
    Pruned(Arc<crate::used::UsedMentions>),
}

/// Generates dependency-free [`Html`](crate::Html) element builders.
pub mod html {
    /// Selects and generates manifest elements with [`crate::Html`].
    pub type Elements = crate::plan::elements::Elements<crate::Html>;

    /// Writes `$OUT_DIR/elements.rs` from `manifest` with [`crate::Html`] and prints Cargo watch directives.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Errors`] if reading, generating, or writing fails.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// fn main() -> Result<(), sofi::Errors> {
    ///     sofi::html::build("custom-elements.json")
    /// }
    /// ```
    pub fn build(manifest: impl Into<std::path::PathBuf>) -> Result<(), crate::Errors> {
        Elements::build(manifest)
    }
}

impl<B: Backend + Default> Elements<B> {
    /// Creates an [`Elements`] plan for `manifest` keeping all tags unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::html::Elements::new("custom-elements.json");
    /// # let _ = plan;
    /// ```
    pub fn new(manifest: impl Into<PathBuf>) -> Self {
        Self {
            manifest: manifest.into(),
            #[cfg(test)]
            fixture: None,
            types: None,
            import_base: ImportBase::default(),
            bundle_url: None,
            stylesheet_urls: Vec::new(),
            loader: Loader::default(),
            #[cfg(feature = "packages")]
            cache: None,
            pins: None,
            selection_globs: SelectionGlobs::default(),
            rename: Rename::default(),
            strip_prefix: None,
            meta: false,
            serde: false,
            tokens: Vec::new(),
            #[cfg(feature = "tooling")]
            selection: UsageSelection::All(EmptySelection::Reject),
            backend: B::default(),
        }
    }

    /// Keeps only elements whose manifest tag matches any of `globs`.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), sofi::GlobProblem> {
    /// let plan = sofi::html::Elements::new("kit.json").only(["x-*".parse()?]);
    /// # let _ = plan;
    /// # Ok(())
    /// # }
    /// ```
    pub fn only(self, globs: impl IntoIterator<Item = TagGlob>) -> Self {
        Self { selection_globs: self.selection_globs.only(globs), ..self }
    }

    /// Excludes elements whose manifest tag matches any of `globs`.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), sofi::GlobProblem> {
    /// let plan = sofi::html::Elements::new("kit.json").except(["x-icon".parse()?]);
    /// # let _ = plan;
    /// # Ok(())
    /// # }
    /// ```
    pub fn except(self, globs: impl IntoIterator<Item = TagGlob>) -> Self {
        Self { selection_globs: self.selection_globs.except(globs), ..self }
    }

    /// Rewrites rendered HTML tags using the first matching rule in `rules` while keeping Rust names from the original tag.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), sofi::RuleError> {
    /// let plan = sofi::html::Elements::new("kit.json").rename(["x-*=acme-*".parse()?]);
    /// # let _ = plan;
    /// # Ok(())
    /// # }
    /// ```
    pub fn rename(self, rules: impl IntoIterator<Item = RenameRule>) -> Self {
        Self { rename: self.rename.rules(rules), ..self }
    }

    /// Strips a literal manifest tag `prefix` from generated Rust builder names while preserving HTML tag names.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::html::Elements::new("kit.json").strip_prefix("sl-");
    /// # let _ = plan;
    /// ```
    pub fn strip_prefix(self, prefix: impl Into<String>) -> Self {
        Self { strip_prefix: Some(prefix.into()), ..self }
    }

    /// Enables or disables reflection metadata constants on server backends (default `false`).
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::html::Elements::new("kit.json").meta(true);
    /// # let _ = plan;
    /// ```
    pub fn meta(self, meta: bool) -> Self {
        Self { meta, ..self }
    }

    /// Enables or disables `serde::Serialize` and `Deserialize` impls on literal-union enums (default `false`).
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::html::Elements::new("kit.json").serde(true);
    /// # let _ = plan;
    /// ```
    pub fn serde(self, serde: bool) -> Self {
        Self { serde, ..self }
    }

    /// Scans `--*` CSS custom property declarations from `path` into `pub mod tokens`.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::html::Elements::new("kit.json").tokens_from("theme.css");
    /// # let _ = plan;
    /// ```
    pub fn tokens_from(self, path: impl Into<PathBuf>) -> Self {
        let tokens = self.tokens.into_iter().chain([path.into()]).collect();
        Self { tokens, ..self }
    }

    /// Overrides the directory searched for `.d.ts` declaration files.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::html::Elements::new("kit.json").types("dist/types");
    /// # let _ = plan;
    /// ```
    pub fn types(self, dir: impl Into<PathBuf>) -> Self {
        Self { types: Some(dir.into()), ..self }
    }

    /// Selects how the page loads custom elements ([`Loader::ImportMap`] by default, or [`Loader::Bundle`]).
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::html::Elements::new("kit.json").loader(sofi::Loader::Bundle);
    /// # let _ = plan;
    /// ```
    pub fn loader(self, loader: Loader) -> Self {
        Self { loader, ..self }
    }

    /// Sets the URL or root path prefix used by the generated import map (default `/vendor`).
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), sofi::ImportBaseProblem> {
    /// let plan = sofi::html::Elements::new("kit.json").import_base("/static/ui".parse::<sofi::ImportBase>()?);
    /// # let _ = plan;
    /// # Ok(())
    /// # }
    /// ```
    pub fn import_base(self, base: impl Into<Option<ImportBase>>) -> Self {
        Self { import_base: base.into().unwrap_or(self.import_base), ..self }
    }

    /// Points every import-map specifier at `url` and emits `bundle_head_markup()` on Maud.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::html::Elements::new("kit.json").bundle_url(Some("/vendor/bundle.js".into()));
    /// # let _ = plan;
    /// ```
    #[cfg(feature = "tooling")]
    pub fn bundle_url(self, url: Option<String>) -> Self {
        Self { bundle_url: url.or(self.bundle_url), ..self }
    }

    /// Sets ordered public stylesheet URLs for `STYLESHEET_URLS`, `STYLESHEET_TAGS`, and head helpers.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::html::Elements::new("kit.json").stylesheet_urls(["/vendor/theme.css".into()]);
    /// # let _ = plan;
    /// ```
    pub fn stylesheet_urls(self, urls: impl IntoIterator<Item = String>) -> Self {
        Self { stylesheet_urls: urls.into_iter().collect(), ..self }
    }

    /// Prunes generated elements to tags and identifiers in `mentions` plus transitive dependencies.
    ///
    /// # Examples
    ///
    /// ```
    /// let mentions = sofi::used::UsedMentions::default();
    /// let plan = sofi::html::Elements::new("kit.json").used_in(Some(mentions.into()));
    /// # let _ = plan;
    /// ```
    #[cfg(feature = "tooling")]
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
    /// let plan = sofi::html::Elements::new("kit.json").allow_empty(true);
    /// # let _ = plan;
    /// ```
    #[cfg(feature = "tooling")]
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
    /// let specs = sofi::html::Elements::new("kit.json").selected_module_specifiers()?;
    /// # let _ = specs;
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "tooling")]
    pub fn selected_module_specifiers(&self) -> Result<Vec<String>, Errors> {
        // Metadata reserves names from properties, events and styles for `--used`.
        let projection = match &self.selection {
            UsageSelection::Pruned(_) if self.meta => Projection::Bindings,
            UsageSelection::Pruned(_) | UsageSelection::All(_) => Projection::Specifiers,
        };
        let selected = self.select_for_loader(projection)?;
        Ok(selected
            .elements
            .into_iter()
            .chain(selected.dependencies)
            .map(|element| element.module.as_str().to_owned())
            .collect())
    }

    /// Overrides the [`Cache`] used to resolve dependency types and import maps (default [`Cache::user`]).
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::html::Elements::new("kit.json").cache(sofi::Cache::new("/tmp/sofi"));
    /// # let _ = plan;
    /// ```
    #[cfg(feature = "packages")]
    pub fn cache(self, cache: impl Into<Option<Cache>>) -> Self {
        Self { cache: cache.into().or(self.cache), ..self }
    }

    /// Supplies explicit package [`Pins`] for dependency `.d.ts` files and import maps.
    ///
    /// # Examples
    ///
    /// ```
    /// let plan = sofi::html::Elements::new("kit.json").pins(sofi::Pins::default());
    /// # let _ = plan;
    /// ```
    pub fn pins(self, pins: impl Into<Option<Pins>>) -> Self {
        Self { pins: pins.into().or(self.pins), ..self }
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
    /// sofi::html::Elements::build("custom-elements.json")
    /// # }
    /// ```
    pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors>
    where
        B: 'static,
    {
        Codegen::file("elements.rs", Self::new(manifest)).run()
    }

    /// Reads manifest and type inputs and generates a [`GeneratedModule`] in memory.
    ///
    /// # Errors
    ///
    /// Returns [`Errors`] if inputs are unreadable or invalid, renaming fails, or nothing is selected.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// let module = sofi::html::Elements::new("custom-elements.json").generate()?;
    /// # let _ = module;
    /// # Ok(())
    /// # }
    /// ```
    pub fn generate(&self) -> Result<GeneratedModule, Errors> {
        let source = self.generate_source(
            #[cfg(feature = "pretty")]
            None,
        )?;
        Ok(GeneratedModule {
            diagnostics: source.output.diagnostics,
            inputs: source.inputs,
            parts: ModuleParts {
                module_source: source.output.root.included(),
                #[cfg(feature = "tooling")]
                elements: source.elements,
            },
        })
    }

    /// Generates all files while leaving the choice of formatter to placement.
    pub(crate) fn generate_source(
        &self,
        #[cfg(feature = "pretty")] split: Option<engine::ModuleLayout<'_>>,
    ) -> Result<GeneratedSource, Errors> {
        let selected = self.select_for_loader(Projection::Bindings)?;
        let generated = self.emit(
            &selected,
            #[cfg(feature = "pretty")]
            split,
            #[cfg(feature = "maud")]
            None,
        )?;
        let diagnostics = selected
            .diagnostics
            .into_iter()
            .chain(generated.diagnostics)
            .chain(selected.cache_diagnostics)
            .collect();
        Ok(GeneratedSource {
            output: engine::Generated { diagnostics, ..generated },
            #[cfg(feature = "tooling")]
            elements: selected.elements,
            inputs: selected.tracked.into_iter().collect(),
            package_json: selected.package_json.map(|package| package.path),
        })
    }

    /// Includes the manifest's script dependencies even for a client-only or prebundled backend.
    #[cfg(feature = "build")]
    pub(crate) fn bundle_source(
        &self,
        #[cfg(feature = "maud")] data_attributes: Option<&DataAttributes>,
    ) -> Result<BundleSource, Errors> {
        let selected =
            self.select(Scripts::Included, Projection::Bindings, EmptySelection::Reject)?;
        let generated = self.emit(
            &selected,
            #[cfg(feature = "pretty")]
            None,
            #[cfg(feature = "maud")]
            data_attributes,
        )?;
        Ok(BundleSource {
            code: generated.root.included(),
            names: generated.names,
            elements: selected.elements,
            dependencies: selected.dependencies,
        })
    }

    fn select_for_loader(&self, projection: Projection) -> Result<Selection, Errors> {
        let scripts = match self.loader {
            Loader::ImportMap => Scripts::for_backend(&self.backend),
            Loader::Bundle => Scripts::Omitted,
        };
        #[cfg(feature = "tooling")]
        let empty_selection = match &self.selection {
            UsageSelection::All(empty) => *empty,
            UsageSelection::Pruned(_) => EmptySelection::Allow,
        };
        #[cfg(not(feature = "tooling"))]
        let empty_selection = EmptySelection::Reject;
        self.select(scripts, projection, empty_selection)
    }

    #[cfg(test)]
    pub(crate) fn from_manifest_json(json: &str) -> Self {
        Self { fixture: Some(json.to_owned()), ..Self::new("custom-elements.json") }
    }

    fn select(
        &self,
        scripts: Scripts,
        projection: Projection,
        empty_selection: EmptySelection,
    ) -> Result<Selection, Errors> {
        let allocator = oxc_allocator::Allocator::default();
        let inputs = load_inputs(self, &allocator)?;
        let read::Inputs { source, manifest, package_json, tokens_css, tracked } = inputs;
        let read::LoadedManifest { manifest, declarations, cache_diagnostics } = manifest?;
        let (all, manifest_diagnostics) =
            from_manifest::project(&manifest, Some(&declarations), projection);
        let all = (!all.is_empty())
            .then_some(all)
            .ok_or_else(|| Error::NoElements { manifest: PathBuf::from(&source) })?;
        #[cfg(feature = "tooling")]
        let settings = (self.loader, self.strip_prefix.as_deref(), self.meta);
        #[cfg(feature = "tooling")]
        let names = |items: &[_]| engine::tooling::builder_names(&self.backend, items, settings);
        #[cfg(feature = "tooling")]
        let mut context = Vec::new();
        #[cfg(feature = "tooling")]
        let used = match &self.selection {
            UsageSelection::Pruned(mentions) => Some(mentions.as_ref()),
            UsageSelection::All(_) => None,
        };
        let (elements, dependencies, selection_diagnostics) = select_elements(
            all,
            (&self.selection_globs.compile(), &self.rename.compile()),
            scripts,
            #[cfg(feature = "tooling")]
            used.map(|mentions| UsageFilter { mentions, names, context: &mut context }),
        )?;
        ensure_nonempty_selection(
            empty_selection,
            &elements,
            &selection_diagnostics,
            &self.manifest,
        )?;
        let (elements, dependencies, invalid_package_json) =
            apply_package_json(package_json.as_ref(), elements, dependencies);
        let diagnostics = manifest_diagnostics
            .into_iter()
            .chain(selection_diagnostics)
            .chain(invalid_package_json)
            .collect();
        Ok(Selection {
            #[cfg(feature = "tooling")]
            context,
            elements,
            dependencies,
            diagnostics,
            cache_diagnostics,
            source,
            package_json,
            tokens_css,
            tracked,
        })
    }

    fn emit(
        &self,
        selected: &Selection,
        #[cfg(feature = "pretty")] split: Option<engine::ModuleLayout<'_>>,
        #[cfg(feature = "maud")] data_attributes: Option<&DataAttributes>,
    ) -> Result<engine::Generated, Errors> {
        let bundle_url = self.bundle_url.as_deref();
        let scripts = Scripts::for_backend(&self.backend);
        let prepared = PreparedModule {
            dependencies: &selected.dependencies,
            imports: module_imports(self.loader, bundle_url, scripts, selected),
            stylesheets: &self.stylesheet_urls,
            #[cfg(feature = "maud")]
            bundle_url,
            #[cfg(feature = "maud")]
            data_attributes,
            strip_prefix: self.strip_prefix.as_deref(),
            meta: self.meta,
            serde: self.serde,
            tokens_css: &selected.tokens_css,
            #[cfg(feature = "pretty")]
            split,
            ..PreparedModule::new(&selected.source, &selected.elements)
        };
        #[cfg(feature = "tooling")]
        let output = engine::tooling::emit_pruned(&prepared, &self.backend, &selected.context);
        #[cfg(not(feature = "tooling"))]
        let output = prepared.emit(&self.backend);
        output.map_err(Errors::from)
    }
}

fn load_inputs<'a, B>(
    elements: &Elements<B>,
    allocator: &'a oxc_allocator::Allocator,
) -> Result<read::Inputs<'a>, Error> {
    #[cfg(test)]
    if let Some(json) = &elements.fixture {
        return read::fixture(json);
    }

    let packages = Packages {
        #[cfg(feature = "packages")]
        cache: elements.cache.as_ref(),
        pins: elements.pins.as_ref(),
    };
    let import_base = (elements.loader == Loader::ImportMap).then_some(&elements.import_base);
    read::inputs(
        (allocator, &elements.manifest),
        (elements.types.as_deref(), &elements.tokens),
        import_base,
        packages,
    )
}

/// Validated, renamed elements with package specifiers, before Rust code generation.
struct Selection {
    #[cfg(feature = "tooling")]
    context: Vec<TagName>,
    elements: Vec<Element>,
    dependencies: Vec<Element>,
    diagnostics: Vec<Diagnostic>,
    cache_diagnostics: Vec<Diagnostic>,
    source: String,
    package_json: Option<read::PackageJson>,
    tokens_css: Vec<String>,
    tracked: Vec<Input>,
}

/// Generated files and the inputs that the build script must track.
pub(crate) struct GeneratedSource {
    pub(crate) output: engine::Generated,
    #[cfg(feature = "tooling")]
    pub(crate) elements: Vec<Element>,
    pub(crate) inputs: BTreeSet<Input>,
    pub(crate) package_json: Option<PathBuf>,
}

#[cfg(feature = "maud")]
pub(crate) type DataAttributes = BTreeSet<sofi_types::codegen::DataAttributeName>;

/// The selected elements and their generated names for the persisted build catalog.
#[cfg(feature = "build")]
pub(crate) struct BundleSource {
    pub(crate) code: String,
    pub(crate) names: Vec<(String, String)>,
    pub(crate) elements: Vec<Element>,
    pub(crate) dependencies: Vec<Element>,
}

fn closest_glob(diagnostic: &Diagnostic) -> Option<String> {
    let Diagnostic::UnusedGlob { closest, .. } = diagnostic else {
        return None;
    };
    closest.as_ref().map(ToString::to_string)
}

/// Which elements to keep, by tag glob.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SelectionGlobs {
    only: Vec<TagGlob>,
    except: Vec<TagGlob>,
}

impl SelectionGlobs {
    /// `globs` added to the ones that select.
    fn only(self, globs: impl IntoIterator<Item = TagGlob>) -> Self {
        Self { only: self.only.into_iter().chain(globs).collect(), ..self }
    }

    /// `globs` added to the ones that drop.
    fn except(self, globs: impl IntoIterator<Item = TagGlob>) -> Self {
        Self { except: self.except.into_iter().chain(globs).collect(), ..self }
    }

    /// The globs ready to match tags.
    fn compile<'a>(&'a self) -> TagFilter<'a> {
        let compile = |globs: &'a [TagGlob]| globs.iter().map(CompiledGlob::new).collect();
        TagFilter { only: compile(&self.only), except: compile(&self.except) }
    }
}

/// [`SelectionGlobs`] ready to match tags.
struct TagFilter<'a> {
    only: Vec<CompiledGlob<'a>>,
    except: Vec<CompiledGlob<'a>>,
}

impl TagFilter<'_> {
    /// Whether the element with the manifest tag `tag` is kept: no `only`
    /// glob was given or one matches, and no `except` glob matches.
    fn keeps(&self, tag: &str) -> bool {
        let matches =
            |globs: &[CompiledGlob<'_>]| globs.iter().any(|glob| glob.pattern.matches(tag));
        (self.only.is_empty() || matches(&self.only)) && !matches(&self.except)
    }

    /// A diagnostic for each `only` and `except` glob that matches none of
    /// `tags`.
    fn unused<'tag>(
        &self,
        tags: impl Iterator<Item = &'tag TagName> + Clone,
    ) -> impl Iterator<Item = Diagnostic> {
        #[cfg(feature = "tooling")]
        let candidates = tags.clone();
        self.only
            .iter()
            .chain(&self.except)
            .filter(move |glob| !tags.clone().any(|tag| glob.pattern.matches(tag.as_str())))
            .map(move |glob| Diagnostic::UnusedGlob {
                glob: glob.source.to_string(),
                #[cfg(feature = "tooling")]
                closest: glob.closest(candidates.clone()),
                #[cfg(not(feature = "tooling"))]
                closest: None,
            })
    }
}

/// A tag glob: `*` stands for any run of characters, `?` for one.
struct CompiledGlob<'a> {
    source: &'a TagGlob,
    pattern: WildMatch,
}

impl<'a> CompiledGlob<'a> {
    /// The tag of `tags` within edit distance 2 of the glob text without its
    /// `*`s, the nearest first.
    #[cfg(feature = "tooling")]
    fn closest<'tag>(&self, tags: impl Iterator<Item = &'tag TagName>) -> Option<TagName> {
        let text = self.source.as_str().replace('*', "");
        crate::lint::closest(&text, tags).cloned()
    }

    fn new(source: &'a TagGlob) -> Self {
        Self { pattern: WildMatch::new(source.as_str()), source }
    }
}

/// How tags are renamed in the generated code: the rules, in call order.
///
/// The default renames nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Rename {
    rules: Vec<RenameRule>,
}

impl Rename {
    /// `rules` added after the ones given so far.
    fn rules(self, rules: impl IntoIterator<Item = RenameRule>) -> Self {
        Self { rules: self.rules.into_iter().chain(rules).collect() }
    }

    /// The rules split around their `*`.
    fn compile(&self) -> Renamer<'_> {
        Renamer(self.rules.iter().map(Rule::new).collect())
    }
}

/// [`Rename`] ready to rename tags.
struct Renamer<'a>(Vec<Rule<'a>>);

struct Rule<'a> {
    source: &'a RenameRule,
    affixes: Option<(&'a str, &'a str)>,
}

impl<'a> Rule<'a> {
    fn new(source: &'a RenameRule) -> Self {
        Self { source, affixes: source.from().split_once('*') }
    }

    fn captures<'tag>(&self, tag: &'tag str) -> Option<&'tag str> {
        match self.affixes {
            Some((before, after)) => tag.strip_prefix(before)?.strip_suffix(after),
            None => (tag == self.source.from().as_str()).then_some(""),
        }
    }

    fn rewrite(&self, rest: &str) -> String {
        // Exact rules capture an empty string; otherwise both sides have one star.
        let target = self.source.to().as_str();
        let (before, after) = target.split_once('*').unwrap_or((target, ""));
        [before, rest, after].concat()
    }
}

struct MatchedRename<'a> {
    rule_index: usize,
    rule: &'a RenameRule,
    renamed: Result<TagName, String>,
}

struct RenamedTags<'a> {
    rules: &'a Renamer<'a>,
    entries: BTreeMap<TagName, Option<MatchedRename<'a>>>,
}

fn invalid_rename_error(tag: &TagName, rule: &RenameRule, bad: &str) -> Error {
    Error::RenamedTag {
        tag: tag.clone(),
        from: rule.from().as_str().into(),
        to: rule.to().as_str().into(),
        renamed: bad.to_owned(),
    }
}

fn ensure_nonempty_selection(
    empty_selection: EmptySelection,
    elements: &[Element],
    diagnostics: &[Diagnostic],
    manifest: &std::path::Path,
) -> Result<(), Errors> {
    if empty_selection == EmptySelection::Reject && elements.is_empty() {
        let hint = diagnostics.iter().find_map(closest_glob);
        return Err(Error::NothingSelected { manifest: manifest.to_path_buf(), hint }.into());
    }
    Ok(())
}

impl<'a> RenamedTags<'a> {
    fn new(rules: &'a Renamer<'a>) -> Self {
        Self { rules, entries: BTreeMap::new() }
    }

    fn is_empty(&self) -> bool {
        self.rules.0.is_empty()
    }

    fn lookup(&mut self, tag: &TagName) -> Option<&MatchedRename<'a>> {
        lookup_rename(self, tag)
    }

    fn rename(&mut self, tag: &TagName) -> Result<TagName, Error> {
        rename_tag(self, tag)
    }

    fn rename_or_keep(&mut self, tag: &TagName) -> TagName {
        match self.lookup(tag) {
            Some(MatchedRename { renamed: Ok(renamed), .. }) => renamed.clone(),
            Some(MatchedRename { renamed: Err(_), .. }) | None => tag.clone(),
        }
    }

    fn rename_error(&mut self, tag: &TagName) -> Option<Error> {
        find_rename_error(self, tag)
    }

    fn matched_rule(&mut self, tag: &TagName) -> Option<&'a RenameRule> {
        self.lookup(tag).map(|matched| matched.rule)
    }

    fn unused<'t>(&mut self, tags: impl Iterator<Item = &'t TagName>) -> Vec<Diagnostic> {
        collect_unused_renames(self, tags)
    }
}

fn lookup_rename<'m, 'a>(
    renamed: &'m mut RenamedTags<'a>,
    tag: &TagName,
) -> Option<&'m MatchedRename<'a>> {
    if renamed.rules.0.is_empty() {
        return None;
    }
    let rules = renamed.rules;
    renamed.entries.entry(tag.clone()).or_insert_with(|| rules.match_tag(tag)).as_ref()
}

fn rename_tag(renamed: &mut RenamedTags<'_>, tag: &TagName) -> Result<TagName, Error> {
    match renamed.lookup(tag) {
        Some(MatchedRename { renamed: Ok(next), .. }) => Ok(next.clone()),
        Some(MatchedRename { rule, renamed: Err(bad), .. }) => {
            Err(invalid_rename_error(tag, rule, bad))
        }
        None => Ok(tag.clone()),
    }
}

fn find_rename_error(renamed: &mut RenamedTags<'_>, tag: &TagName) -> Option<Error> {
    let MatchedRename { rule, renamed: Err(bad), .. } = renamed.lookup(tag)? else {
        return None;
    };
    Some(invalid_rename_error(tag, rule, bad))
}

fn collect_unused_renames<'t>(
    renamed: &mut RenamedTags<'_>,
    tags: impl Iterator<Item = &'t TagName>,
) -> Vec<Diagnostic> {
    if renamed.rules.0.is_empty() {
        return Vec::new();
    }
    let used: BTreeSet<usize> =
        tags.filter_map(|tag| renamed.lookup(tag).map(|matched| matched.rule_index)).collect();
    renamed
        .rules
        .0
        .iter()
        .enumerate()
        .filter(|(at, _)| !used.contains(at))
        .map(|(_, rule)| Diagnostic::UnusedRename { from: rule.source.from().as_str().into() })
        .collect()
}

impl Renamer<'_> {
    /// Captures the first match without rewriting tags for unused-rule checks.
    fn first_match<'tag>(&self, tag: &'tag str) -> Option<(usize, &Rule<'_>, &'tag str)> {
        self.0.iter().enumerate().find_map(|(at, rule)| Some((at, rule, rule.captures(tag)?)))
    }

    fn match_tag(&self, tag: &TagName) -> Option<MatchedRename<'_>> {
        let (rule_index, rule, rest) = self.first_match(tag.as_str())?;
        let text = rule.rewrite(rest);
        let renamed = text.parse::<TagName>().map_err(|_| text);
        Some(MatchedRename { rule_index, rule: rule.source, renamed })
    }

    #[cfg(test)]
    fn apply(&self, tag: &str) -> String {
        self.first_match(tag)
            .map(|(_, rule, rest)| rule.rewrite(rest))
            .unwrap_or_else(|| tag.to_owned())
    }

    /// `tag` renamed, `tag` itself when no rule matches it;
    /// [`Error::RenamedTag`] when the result is not a custom element name.
    #[cfg(test)]
    fn rename(&self, tag: &TagName) -> Result<TagName, Error> {
        RenamedTags::new(self).rename(tag)
    }

    /// A diagnostic for each rule that is not the first match of any of
    /// `tags`.
    #[cfg(test)]
    fn unused<'tag>(&self, tags: impl Iterator<Item = &'tag str>) -> Vec<Diagnostic> {
        let parsed: Vec<TagName> = tags.filter_map(|tag| tag.parse().ok()).collect();
        RenamedTags::new(self).unused(parsed.iter())
    }
}

/// Every renamed tag among the tags and dependencies of `elements` that is
/// invalid, once each, in order.
fn validate_renames<'e>(
    elements: impl Iterator<Item = &'e Element>,
    scripts: Scripts,
    renamed: &mut RenamedTags<'_>,
) -> Result<(), Errors> {
    let invalid: BTreeMap<&TagName, Error> = elements
        .flat_map(|element| once(&element.tag).chain(script_dependencies(element, scripts)))
        .filter_map(|tag| renamed.rename_error(tag).map(|error| (tag, error)))
        .collect();
    check(invalid.into_values().collect())
}

/// The dependencies of `element` that the module names: with `scripts`
/// omitted it names none.
fn script_dependencies(element: &Element, scripts: Scripts) -> &[TagName] {
    match scripts {
        Scripts::Included => &element.dependency_tags,
        Scripts::Omitted => &[],
    }
}

/// `elements` renamed, or every error of the ones that fail.
fn rename_all(
    elements: impl IntoIterator<Item = Element>,
    renamed: &mut RenamedTags<'_>,
) -> Result<Vec<Element>, Errors> {
    if renamed.is_empty() {
        return Ok(elements.into_iter().collect());
    }
    all(elements.into_iter().map(|element| rename_element(element, renamed)))
}

/// `element` with its tag and dependencies renamed.
fn rename_element(element: Element, renamed: &mut RenamedTags<'_>) -> Result<Element, Error> {
    let tag = renamed.rename(&element.tag)?;
    let dependency_tags = element
        .dependency_tags
        .iter()
        .map(|dependency| renamed.rename_or_keep(dependency))
        .collect();
    Ok(Element { tag, dependency_tags, ..element })
}

fn apply_package_json(
    package_json: Option<&read::PackageJson>,
    elements: Vec<Element>,
    dependencies: Vec<Element>,
) -> (Vec<Element>, Vec<Element>, Option<Diagnostic>) {
    match package_json {
        Some(read::PackageJson { value: Ok(value), .. }) => {
            (with_specifiers(elements, value), with_specifiers(dependencies, value), None)
        }
        Some(read::PackageJson { path, value: Err(problem), .. }) => (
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

fn module_imports<'a>(
    loader: Loader,
    bundle_url: Option<&str>,
    scripts: Scripts,
    selected: &'a Selection,
) -> Option<engine::ModuleImports<'a>> {
    if loader != Loader::ImportMap {
        return None;
    }
    let specifiers =
        || selected.elements.iter().chain(&selected.dependencies).map(|el| el.module.as_str());
    let map = match bundle_url {
        Some(url) => ImportMap::bundle(url, specifiers()),
        None => selected
            .package_json
            .as_ref()
            .and_then(|found| {
                let value = found.value.as_ref().ok()?;
                Some(found.imports.with_library(value, specifiers()))
            })
            .unwrap_or_default(),
    };
    let preload_urls = match scripts {
        Scripts::Included => {
            specifiers().filter_map(|module| Some((module, map.resolve_url(module)?))).collect()
        }
        Scripts::Omitted => BTreeMap::new(),
    };
    Some(engine::ModuleImports { json: map.json(), preload_urls })
}

/// The elements, their dependencies and the selection diagnostics of [`select_elements`].
type SelectedElements = (Vec<Element>, Vec<Element>, Vec<Diagnostic>);

#[cfg(feature = "tooling")]
struct UsageFilter<'a, F> {
    context: &'a mut Vec<TagName>,
    mentions: &'a crate::used::UsedMentions,
    names: F,
}

/// What the module emits of the `all` elements: those `selection` keeps and,
/// with `scripts` included, the dependencies reached from them, all renamed
/// by `rules`, the dependencies in tag order; with the diagnostics for globs
/// that match no tag of `all`, for rules that rename none of them and for
/// dependencies `all` lacks. A tag that `rules` make invalid is an error only
/// when the module emits it.
fn select_elements(
    all: Vec<Element>,
    (selection, rules): (&TagFilter<'_>, &Renamer<'_>),
    scripts: Scripts,
    #[cfg(feature = "tooling")] used: Option<UsageFilter<'_, impl Fn(&[Element]) -> Vec<String>>>,
) -> Result<SelectedElements, Errors> {
    let unused_globs: Vec<_> = selection.unused(all.iter().map(|element| &element.tag)).collect();
    let (kept, others): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|element| selection.keeps(element.tag.as_str()));
    let mut renamed = RenamedTags::new(rules);
    #[cfg(feature = "tooling")]
    let unused_before_pruning =
        used.is_some().then(|| renamed.unused(kept.iter().map(|element| &element.tag)));
    #[cfg(feature = "tooling")]
    let (kept, others) = match used {
        Some(mut filter) => prune_unused(kept, others, &mut renamed, &mut filter),
        None => (kept, others),
    };
    let (reached, unknown) = match scripts {
        Scripts::Included => collect_dependencies(kept.iter(), &others),
        Scripts::Omitted => (Vec::new(), Vec::new()),
    };
    let emitted = || kept.iter().chain(reached.iter().copied());
    if !renamed.is_empty() {
        validate_renames(emitted(), scripts, &mut renamed)?;
        check_collisions(emitted(), &mut renamed)?;
    }
    #[cfg(feature = "tooling")]
    let unused_renames = unused_before_pruning
        .unwrap_or_else(|| renamed.unused(emitted().map(|element| &element.tag)));
    #[cfg(not(feature = "tooling"))]
    let unused_renames = renamed.unused(emitted().map(|element| &element.tag));
    let diagnostics: Vec<Diagnostic> = unused_globs
        .into_iter()
        .chain(unused_renames)
        .chain(unknown.into_iter().map(|(tag, dependency)| Diagnostic::UnknownDependency {
            tag: renamed.rename_or_keep(tag),
            dependency: renamed.rename_or_keep(dependency),
        }))
        .collect();
    let reached: BTreeSet<TagName> = reached.iter().map(|element| element.tag.clone()).collect();
    let dependencies = rename_all(
        others.into_iter().filter(|element| reached.contains(&element.tag)),
        &mut renamed,
    )
    .map(|dependencies| first_by_tag(dependencies, |element| &element.tag))?;
    let elements = rename_all(kept, &mut renamed)?;
    Ok((elements, dependencies, diagnostics))
}

#[cfg(feature = "tooling")]
fn prune_unused(
    kept: Vec<Element>,
    others: Vec<Element>,
    renamed: &mut RenamedTags<'_>,
    filter: &mut UsageFilter<'_, impl Fn(&[Element]) -> Vec<String>>,
) -> (Vec<Element>, Vec<Element>) {
    let names = (filter.names)(&kept);
    let renamed_tags: Vec<_> =
        kept.iter().map(|element| renamed.rename_or_keep(&element.tag)).collect();
    *filter.context = kept.iter().map(|element| element.manifest_tag.clone()).collect();
    let reachable = crate::used::reachable_tags(
        &kept,
        renamed_tags.iter().map(TagName::as_str),
        names.into_iter().zip(engine::tooling::variant_names(filter.context)),
        filter.mentions,
    );
    let (used_kept, pruned): (Vec<_>, Vec<_>) =
        kept.into_iter().partition(|element| reachable.contains(element.tag.as_str()));
    (used_kept, others.into_iter().chain(pruned).collect())
}

/// Checks each emitted tag against the first element with its final name.
fn check_collisions<'e>(
    elements: impl Iterator<Item = &'e Element>,
    renamed: &mut RenamedTags<'_>,
) -> Result<(), Errors> {
    let errors = elements
        .scan(BTreeMap::new(), |seen, element| Some(record_tag(seen, &element.tag, renamed)))
        .flatten()
        .collect();
    check(errors)
}

fn record_tag<'e>(
    seen: &mut BTreeMap<TagName, &'e TagName>,
    tag: &'e TagName,
    renamed: &mut RenamedTags<'_>,
) -> Option<Error> {
    match seen.entry(renamed.rename_or_keep(tag)) {
        std::collections::btree_map::Entry::Vacant(entry) => {
            entry.insert(tag);
            None
        }
        std::collections::btree_map::Entry::Occupied(entry) => {
            rename_collision(entry.get(), tag, entry.key(), renamed)
        }
    }
}

/// [`Error::RenameCollision`] of the elements `first` and `second`, which
/// `renamed` both map to `target`.
fn rename_collision(
    first: &TagName,
    second: &TagName,
    target: &TagName,
    renamed: &mut RenamedTags<'_>,
) -> Option<Error> {
    let rule = renamed.matched_rule(first).or_else(|| renamed.matched_rule(second))?;
    Some(Error::RenameCollision {
        first: first.clone(),
        second: second.clone(),
        renamed: target.clone(),
        from: rule.from().as_str().into(),
        to: rule.to().as_str().into(),
    })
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
        codegen::{Diagnostic, Error, Loader, RenameRule, TagGlob},
        element::TagName,
    };

    use crate::plan::elements::{
        Rename, Renamer, SelectionGlobs, collect_dependencies, first_by_tag, html,
    };

    #[test]
    fn generates_valid_rust_for_button_fixture() {
        let generated =
            html::Elements::new("../../tests/fixtures/button.json").generate().unwrap().to_string();
        assert!(generated.contains("pub struct SlButton"), "{generated}");
        assert!(generated.contains("dead_code"), "{generated}");
        syn::parse_file(&generated).unwrap();
    }

    fn element(tag: &str, dependencies: &[&str]) -> Element {
        let tag: TagName = tag.parse().unwrap();
        Element {
            tag: tag.clone(),
            manifest_tag: tag,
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
    fn missing_dependency_uses_renamed_parent_and_child() {
        let plan = html::Elements::from_manifest_json(
            r#"{"modules":[{"path":"x.js","declarations":[
            {"name":"Root","customElement":true,"tagName":"x-root","dependencies":["x-child"]},
            {"name":"Child","customElement":true,"tagName":"x-child","dependencies":["x-missing"]}
        ]}]}"#,
        )
        .only(globs(["x-root"]))
        .rename(["x-*=app-*".parse().unwrap()]);
        let selected = plan.generate().unwrap();
        assert_eq!(
            selected.diagnostics,
            [Diagnostic::UnknownDependency {
                tag: "app-child".parse().unwrap(),
                dependency: "app-missing".parse().unwrap(),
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

    #[cfg(feature = "tooling")]
    #[rstest]
    #[case::imports(Loader::ImportMap, &["@acme/kit/dist/button.js", "@acme/kit/dist/spinner.js"])]
    #[case::bundle(Loader::Bundle, &["@acme/kit/dist/button.js"])]
    fn selected_specifiers_resolve_package_exports_and_script_dependencies(
        #[case] loader: Loader,
        #[case] expected: &[&str],
    ) {
        let plan = html::Elements::new("../../tests/fixtures/sync-kit/dist/custom-elements.json")
            .only(globs(["x-button"]))
            .rename(["x-*=app-*".parse().unwrap()])
            .loader(loader);
        assert_eq!(plan.selected_module_specifiers().unwrap(), expected);
    }

    #[cfg(feature = "tooling")]
    #[rstest]
    #[case::named_slot("Sized", false, &[])]
    #[case::metadata("Property", true, &[])]
    #[case::without_metadata("Property", false, &["property.js"])]
    fn used_specifiers_respect_reserved_builder_names(
        #[case] ident: &str,
        #[case] meta: bool,
        #[case] expected: &[&str],
    ) {
        use crate::used::{SourceFile, SourceKind, UsedMentions};

        let used = UsedMentions::scan(&[SourceFile {
            kind: SourceKind::Rust,
            text: format!("{ident}::new();"),
        }]);
        let plan = html::Elements::from_manifest_json(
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
        .meta(meta)
        .used_in(Some(used.into()));
        assert_eq!(plan.selected_module_specifiers().unwrap(), expected);
    }

    #[cfg(feature = "tooling")]
    #[test]
    fn selected_specifiers_respect_empty_selection_and_typo_hints() {
        let plan =
            html::Elements::new("../../tests/fixtures/button.json").only(globs(["sl-buton"]));
        assert_eq!(
            plan.selected_module_specifiers().unwrap_err().to_string(),
            plan.generate().unwrap_err().to_string()
        );
        assert_eq!(
            plan.allow_empty(true).selected_module_specifiers().unwrap(),
            Vec::<String>::new()
        );
    }

    #[cfg(feature = "tooling")]
    #[test]
    fn nothing_selected_by_a_typo_hints_the_closest_tag() {
        let text = html::Elements::new("../../tests/fixtures/button.json")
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
        assert_eq!(tags.compile().keeps(tag), kept);
    }

    /// `tag` through `rules`: `None` when `tag` is no tag, else the result or
    /// the error text.
    fn renamed(rules: &Renamer<'_>, tag: &str) -> Option<Result<String, String>> {
        let tag = tag.parse::<TagName>().ok()?;
        Some(rules.rename(&tag).map(String::from).map_err(|error| error.to_string()))
    }

    fn rules(pairs: &[(&str, &str)]) -> Rename {
        let rules = pairs.iter().map(|(from, to)| format!("{from}={to}").parse::<RenameRule>());
        Rename::default().rules(rules.collect::<Result<Vec<_>, _>>().unwrap())
    }

    #[rstest]
    #[case::wildcard(rules(&[("sl-*", "acme-*-v2")]), "sl-button", "acme-button-v2")]
    #[case::a_tag_it_does_not_match(rules(&[("sl-*", "acme-*-v2")]), "md-button", "md-button")]
    #[case::no_rules(Rename::default(), "button", "button")]
    #[case::exact_first(rules(&[("sl-button", "acme-btn"), ("sl-*", "acme-*")]), "sl-button", "acme-btn")]
    #[case::then_wildcard(rules(&[("sl-button", "acme-btn"), ("sl-*", "acme-*")]), "sl-buttons", "acme-buttons")]
    #[case::an_empty_star(rules(&[("sl-button", "acme-btn"), ("sl-*", "acme-*")]), "sl-", "acme-")]
    #[case::a_middle_star_misses_a_short_tag(rules(&[("a-*-b", "*")]), "a-b", "a-b")]
    fn rename_applies_the_first_match(
        #[case] rules: Rename,
        #[case] tag: &str,
        #[case] expected: &str,
    ) {
        assert_eq!(rules.compile().apply(tag), expected);
    }

    #[rstest]
    #[case::renamed(rules(&[("sl-*", "acme-*-v2")]), Some(Ok("acme-button-v2".to_owned())))]
    #[case::to_no_element_name(
        rules(&[("sl-*", "*")]),
        Some(Err(
            "renaming <sl-button> with \"sl-*\" = \"*\" gives \"button\", which is not a custom element name".to_owned()
        ))
    )]
    fn rename_result_of_a_tag(
        #[case] rules: Rename,
        #[case] expected: Option<Result<String, String>>,
    ) {
        assert_eq!(renamed(&rules.compile(), "sl-button"), expected);
    }

    #[rstest]
    #[case::onto_a_kept_tag(
        "x-a=x-b",
        "<x-a> and <x-b> both become <x-b> by the rename \"x-a\" = \"x-b\""
    )]
    fn a_rename_onto_another_tag_fails(#[case] rule: &str, #[case] text: &str) {
        let result = html::Elements::new("../../tests/fixtures/dependent.json")
            .rename(rule.parse::<RenameRule>())
            .generate()
            .map(|_| String::new())
            .map_err(|errors| errors.to_string());
        assert_eq!(result, Err(text.to_owned()));
    }

    #[test]
    fn a_shadowed_rule_is_unused() {
        let rules = rules(&[("sl-*", "a-*"), ("sl-button", "b"), ("md-*", "c-*")]);
        let unused = rules.compile().unused(["sl-button", "sl-badge"].into_iter());
        assert_eq!(
            unused,
            ["sl-button", "md-*"].map(|from| Diagnostic::UnusedRename { from: from.to_owned() })
        );
    }

    #[test]
    fn invalid_rename_on_bundle_non_script_dependency_is_not_fatal() {
        let json = r#"{"modules":[{"path":"x.js","declarations":[
            {"name":"Root","customElement":true,"tagName":"x-root","dependencies":["x-dep"]},
            {"name":"Dep","customElement":true,"tagName":"x-dep"}
        ]}]}"#;
        let bundle = html::Elements::from_manifest_json(json)
            .only(globs(["x-root"]))
            .rename(["x-dep=bad".parse().unwrap()])
            .loader(Loader::Bundle)
            .generate()
            .unwrap();
        assert_eq!(bundle.diagnostics, [Diagnostic::UnusedRename { from: "x-dep".into() }]);

        let errors: Vec<_> = html::Elements::from_manifest_json(json)
            .only(globs(["x-root"]))
            .rename(["x-dep=bad".parse().unwrap()])
            .loader(Loader::ImportMap)
            .generate()
            .unwrap_err()
            .into_iter()
            .collect();
        assert!(
            matches!(
                errors.as_slice(),
                [Error::RenamedTag { tag, from, to, renamed }]
                    if tag.as_str() == "x-dep"
                        && from == "x-dep"
                        && to == "bad"
                        && renamed == "bad"
            ),
            "{errors:?}"
        );
    }

    #[cfg(feature = "tooling")]
    #[test]
    fn invalid_rename_on_pruned_element_is_not_fatal() {
        use crate::used::{SourceFile, SourceKind, UsedMentions};

        let used = UsedMentions::scan(&[SourceFile {
            kind: SourceKind::Rust,
            text: "XKept::new();".to_owned(),
        }]);
        let json = r#"{"modules":[{"path":"x.js","declarations":[
            {"name":"Kept","customElement":true,"tagName":"x-kept"},
            {"name":"Pruned","customElement":true,"tagName":"x-pruned"}
        ]}]}"#;
        let generated = html::Elements::from_manifest_json(json)
            .rename(["x-pruned=bad".parse().unwrap()])
            .used_in(Some(used.into()))
            .generate()
            .unwrap();
        assert_eq!(generated.diagnostics, []);
        let tags: Vec<_> = generated.elements().iter().map(|el| el.tag.as_str()).collect();
        assert_eq!(tags, ["x-kept"]);
    }
}
