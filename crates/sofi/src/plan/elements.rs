//! [`Elements`]: a description of one generation run, interpreted by
//! [`Elements::generate`].

#[cfg(feature = "tooling")]
use std::sync::Arc;
use std::{
    collections::{BTreeMap, BTreeSet},
    iter::once,
    path::{Path, PathBuf},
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
    model::{from_manifest, specifier::with_specifiers},
    packages::exports::Packages,
    plan::{
        import_map::ImportMap,
        placement::{Codegen, ModuleParts},
    },
};

/// What to generate: the manifest, which elements to keep, how to rename
/// their tags and what the code plugs into. A value, not a procedure: every
/// combinator returns a new description and nothing is read until
/// [`generate`](Self::generate).
///
/// Every setting matches the tags of the manifest, so [`only`](Self::only),
/// [`except`](Self::except) and [`rename`](Self::rename) can be called in any
/// order.
///
/// ```no_run
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let generated =
///     sofi::html::Elements::new("node_modules/x-kit/custom-elements.json")
///         .only(["x-*".parse()?])
///         .except(["x-icon".parse()?])
///         .rename(["x-*=acme-*".parse()?])
///         .generate()?;
/// println!("{generated}");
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
    used: Option<Arc<crate::used::UsedMentions>>,
    #[cfg(feature = "tooling")]
    allow_empty: bool,
    backend: B,
}

/// [`Elements`] for the dependency-free HTML backend.
pub mod html {
    /// Generates the dependency-free HTML port.
    pub type Elements = crate::plan::elements::Elements<crate::Html>;

    /// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
    /// `manifest` with the HTML port, and prints the cargo lines.
    ///
    /// ```no_run
    /// // build.rs
    /// fn main() -> Result<(), sofi::Errors> {
    ///     sofi::html::build("custom-elements.json")
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Every failure of reading, generating or writing, together.
    pub fn build(manifest: impl Into<std::path::PathBuf>) -> Result<(), crate::Errors> {
        Elements::build(manifest)
    }
}

impl<B: Backend + Default> Elements<B> {
    /// A description of the elements of the `custom-elements.json` at
    /// `manifest`, all kept, tags unchanged, written for `B`.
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
            used: None,
            #[cfg(feature = "tooling")]
            allow_empty: false,
            backend: B::default(),
        }
    }

    /// Keeps only the elements whose tag matches one of `globs` (`*` stands
    /// for any run of characters), besides those already asked for. Without
    /// any such call every element is kept, and no globs change nothing.
    pub fn only(self, globs: impl IntoIterator<Item = TagGlob>) -> Self {
        Self { selection_globs: self.selection_globs.only(globs), ..self }
    }

    /// Drops the elements whose tag matches one of `globs`, besides those
    /// already dropped.
    pub fn except(self, globs: impl IntoIterator<Item = TagGlob>) -> Self {
        Self { selection_globs: self.selection_globs.except(globs), ..self }
    }

    /// Renames the tags that match the `from` side of a rule to its `to`
    /// side. Both sides hold the same number of `*`, zero (one exact tag) or
    /// one (the rest of the tag): `"x-*=acme-*"` swaps a prefix,
    /// `"sl-*=sl-*-v2"` adds a suffix. Rules are tried in call order, the
    /// first that matches renames the tag and a tag no rule matches keeps its
    /// name.
    ///
    /// Rust struct names keep the original tag: after `"sl-*=acme-*"`,
    /// `SlButton::new()` renders `<acme-button>`. `MODULE` and `script_tags`
    /// still register the element under the old tag, so register it under the
    /// new tag yourself.
    pub fn rename(self, rules: impl IntoIterator<Item = RenameRule>) -> Self {
        Self { rename: self.rename.rules(rules), ..self }
    }

    /// Removes a literal manifest tag prefix from generated Rust element names.
    /// HTML tags keep their spelling. When a short name is unavailable, the
    /// element keeps its full Rust name and generation reports a diagnostic.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// let generated = sofi::html::Elements::new("custom-elements.json")
    ///     .strip_prefix("sl-")
    ///     .generate()?;
    /// // The generated Button renders <sl-button>.
    /// # Ok(())
    /// # }
    /// ```
    pub fn strip_prefix(self, prefix: impl Into<String>) -> Self {
        Self { strip_prefix: Some(prefix.into()), ..self }
    }

    /// Emits reflection metadata (`PROPERTIES`, `EVENTS`, `SLOTS`, `PARTS`,
    /// `STATES`, `CSS_PROPERTIES`) on server backends (default `false`).
    pub fn meta(self, meta: bool) -> Self {
        Self { meta, ..self }
    }

    /// Emits manual `serde::Serialize` and `serde::Deserialize` impls on
    /// generated literal-union attribute enums (default `false`).
    pub fn serde(self, serde: bool) -> Self {
        Self { serde, ..self }
    }

    /// Scans `--*` CSS custom property declarations from `path` and emits
    /// `pub mod tokens` constants (default none).
    pub fn tokens_from(self, path: impl Into<PathBuf>) -> Self {
        let tokens = self.tokens.into_iter().chain([path.into()]).collect();
        Self { tokens, ..self }
    }

    /// The directory searched for `.d.ts` files; default: the directory of
    /// package.json `types` next to the manifest, else the manifest's
    /// directory.
    pub fn types(self, dir: impl Into<PathBuf>) -> Self {
        Self { types: Some(dir.into()), ..self }
    }

    /// Selects how the page registers its custom elements. The default emits
    /// the import map. Choose [`Loader::Bundle`] when the page loads the
    /// library's own bundle.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn main() -> Result<(), sofi::Errors> {
    /// let module = sofi::html::Elements::new("custom-elements.json")
    ///     .loader(sofi::Loader::Bundle)
    ///     .generate()?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn loader(self, loader: Loader) -> Self {
        Self { loader, ..self }
    }

    /// Where the generated import map serves the library and its
    /// dependencies from; default: self-hosted at `/vendor`.
    pub fn import_base(self, base: impl Into<Option<ImportBase>>) -> Self {
        Self { import_base: base.into().unwrap_or(self.import_base), ..self }
    }

    /// Overrides the generated import map so every component specifier maps to
    /// `url`. For Maud it also generates `bundle_head_markup()` to load this
    /// single module directly. `sofi sync --bundle` supplies the published URL.
    #[cfg(feature = "tooling")]
    pub fn bundle_url(self, url: Option<String>) -> Self {
        Self { bundle_url: url.or(self.bundle_url), ..self }
    }

    /// Sets the ordered public stylesheet URLs emitted into `STYLESHEET_URLS`,
    /// `STYLESHEET_TAGS`, and `<head>` helpers.
    pub fn stylesheet_urls(self, urls: impl IntoIterator<Item = String>) -> Self {
        Self { stylesheet_urls: urls.into_iter().collect(), ..self }
    }

    /// Prunes generated elements to tags/idents referenced in `mentions` plus
    /// transitive manifest `dependency_tags`.
    #[cfg(feature = "tooling")]
    pub fn used_in(self, mentions: Option<Arc<crate::used::UsedMentions>>) -> Self {
        match mentions {
            Some(used) => Self { used: Some(used), allow_empty: true, ..self },
            None => self,
        }
    }

    /// Permits zero selected elements without returning [`Error::NothingSelected`].
    #[cfg(feature = "tooling")]
    pub fn allow_empty(self, allow_empty: bool) -> Self {
        Self { allow_empty, ..self }
    }

    /// Returns the component module specifiers selected by this plan (after
    /// `only`/`except`/`used_in` filtering and transitive dependencies).
    ///
    /// # Errors
    ///
    /// Returns any errors from reading or validating the manifest.
    #[cfg(feature = "tooling")]
    pub fn selected_module_specifiers(&self) -> Result<Vec<String>, Errors> {
        let ValidatedSelection(selected) = self.select_for_loader()?;
        Ok(selected
            .elements
            .into_iter()
            .chain(selected.dependencies)
            .map(|element| element.module.as_str().to_owned())
            .collect())
    }

    /// The cache `sofi fetch` filled, which dependency types are read from;
    /// default: [`Cache::user`].
    #[cfg(feature = "packages")]
    pub fn cache(self, cache: impl Into<Option<Cache>>) -> Self {
        Self { cache: cache.into().or(self.cache), ..self }
    }

    /// Every package of the library's tree, used when looking for the `.d.ts`
    /// files and import map entries of its dependencies. Default: the
    /// `[pins]` of the `sofi.toml` in `$CARGO_MANIFEST_DIR` (a build script
    /// runs there); without `CARGO_MANIFEST_DIR`, or without a file, no pins.
    pub fn pins(self, pins: impl Into<Option<Pins>>) -> Self {
        Self { pins: pins.into().or(self.pins), ..self }
    }

    /// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
    /// `manifest`, and prints the cargo lines.
    ///
    /// # Errors
    ///
    /// Every failure of reading, generating or writing, together.
    pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors>
    where
        B: 'static,
    {
        Codegen::file("elements.rs", Self::new(manifest)).run()
    }

    /// Reads the manifest, package.json and `.d.ts` files, then generates
    /// the module. The header names the manifest path as given.
    ///
    /// # Errors
    ///
    /// Every problem the inputs have together: a tag that renaming makes
    /// invalid, an unreadable or malformed manifest, a selection that keeps no
    /// element ([`Error::NothingSelected`]).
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
        let ValidatedSelection(selected) = self.select_for_loader()?;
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
        let ValidatedSelection(selected) =
            validate_selection(self.select(Scripts::Included)?, &self.manifest, false)?;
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

    fn select_for_loader(&self) -> Result<ValidatedSelection, Errors> {
        let scripts = match self.loader {
            Loader::ImportMap => Scripts::for_backend(&self.backend),
            Loader::Bundle => Scripts::Omitted,
        };
        #[cfg(feature = "tooling")]
        let allow_empty = self.allow_empty || self.used.is_some();
        #[cfg(not(feature = "tooling"))]
        let allow_empty = false;
        validate_selection(self.select(scripts)?, &self.manifest, allow_empty)
    }

    #[cfg(test)]
    pub(crate) fn from_manifest_json(json: &str) -> Self {
        Self { fixture: Some(json.to_owned()), ..Self::new("custom-elements.json") }
    }

    fn select(&self, scripts: Scripts) -> Result<Selection, Errors> {
        let allocator = oxc_allocator::Allocator::default();
        let inputs = load_inputs(self, &allocator).map_err(Errors::from)?;
        let read::Inputs { source, manifest, package_json, tokens_css, tracked } = inputs;
        let read::LoadedManifest { manifest, declarations, cache_diagnostics } = manifest?;
        let (all, manifest_diagnostics) = from_manifest::elements(&manifest, Some(&declarations));
        let all = (!all.is_empty())
            .then_some(all)
            .ok_or_else(|| Error::NoElements { manifest: PathBuf::from(&source) })?;
        #[cfg(feature = "tooling")]
        let settings = (self.loader, self.strip_prefix.as_deref(), self.meta);
        #[cfg(feature = "tooling")]
        let names = |items: &[_]| engine::tooling::builder_names(&self.backend, items, settings);
        let (elements, dependencies, selection_diagnostics) = select_elements(
            all,
            (&self.selection_globs.compile(), &self.rename.compile()),
            scripts,
            #[cfg(feature = "tooling")]
            self.used.as_deref().map(|mentions| UsageFilter { mentions, names: &names }),
        )?;
        let (elements, dependencies, invalid_package_json) =
            apply_package_json(package_json.as_ref(), elements, dependencies);
        let diagnostics = manifest_diagnostics
            .into_iter()
            .chain(selection_diagnostics)
            .chain(invalid_package_json)
            .collect();
        Ok(Selection {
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
        prepared.emit(&self.backend).map_err(Errors::from)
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

/// Renamed elements with package specifiers, before Rust code generation.
struct Selection {
    elements: Vec<Element>,
    dependencies: Vec<Element>,
    diagnostics: Vec<Diagnostic>,
    cache_diagnostics: Vec<Diagnostic>,
    source: String,
    package_json: Option<read::PackageJson>,
    tokens_css: Vec<String>,
    tracked: Vec<Input>,
}

/// A selection accepted by the loader's empty-selection policy.
struct ValidatedSelection(Selection);

fn validate_selection(
    selected: Selection,
    manifest: &Path,
    allow_empty: bool,
) -> Result<ValidatedSelection, Errors> {
    if !allow_empty && selected.elements.is_empty() {
        let hint = selected.diagnostics.iter().find_map(closest_glob);
        return Err(Error::NothingSelected { manifest: manifest.to_path_buf(), hint }.into());
    }
    Ok(ValidatedSelection(selected))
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
    fn compile(&self) -> TagFilter {
        let compile = |globs: &[TagGlob]| globs.iter().cloned().map(CompiledGlob::new).collect();
        TagFilter { only: compile(&self.only), except: compile(&self.except) }
    }
}

/// [`SelectionGlobs`] ready to match tags.
struct TagFilter {
    only: Vec<CompiledGlob>,
    except: Vec<CompiledGlob>,
}

impl TagFilter {
    /// Whether the element with the manifest tag `tag` is kept: no `only`
    /// glob was given or one matches, and no `except` glob matches.
    fn keeps(&self, tag: &str) -> bool {
        let matches = |globs: &[CompiledGlob]| globs.iter().any(|glob| glob.matches(tag));
        (self.only.is_empty() || matches(&self.only)) && !matches(&self.except)
    }

    /// A diagnostic for each `only` and `except` glob that matches none of
    /// `tags`.
    fn unused<'tag>(
        &self,
        tags: impl Iterator<Item = &'tag str> + Clone,
    ) -> impl Iterator<Item = Diagnostic> {
        #[cfg(feature = "tooling")]
        let candidates = tags.clone();
        self.only
            .iter()
            .chain(&self.except)
            .filter(move |glob| !tags.clone().any(|tag| glob.matches(tag)))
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
struct CompiledGlob {
    source: TagGlob,
    pattern: WildMatch,
}

impl CompiledGlob {
    /// The tag of `tags` within edit distance 2 of the glob text without its
    /// `*`s, the nearest first.
    #[cfg(feature = "tooling")]
    fn closest<'tag>(&self, tags: impl Iterator<Item = &'tag str>) -> Option<TagName> {
        let text = self.source.as_str().replace('*', "");
        crate::lint::closest(&text, tags).and_then(|tag| tag.parse().ok())
    }

    fn new(glob: TagGlob) -> Self {
        Self { pattern: WildMatch::new(glob.as_str()), source: glob }
    }

    /// Whether `text` matches.
    fn matches(&self, text: &str) -> bool {
        self.pattern.matches(text)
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
    fn compile(&self) -> Renamer {
        Renamer(self.rules.iter().map(compile_rule).collect())
    }
}

/// [`Rename`] ready to rename tags.
#[derive(Default)]
struct Renamer(Vec<Rule>);

/// One parsed rule.
enum Rule {
    /// `from` is one tag, which becomes `to`.
    Exact { from: String, to: String },
    /// Tags that start with `from.before` and end with `from.after` keep what
    /// is between, inside `to.before` and `to.after`.
    Star { from: Affixes, to: Affixes },
}

/// What surrounds the `*` of a pattern.
struct Affixes {
    before: String,
    after: String,
}

impl Affixes {
    fn split(pattern: &str) -> Self {
        let (before, after) = pattern.split_once('*').unwrap_or((pattern, ""));
        Self { before: before.to_owned(), after: after.to_owned() }
    }

    /// The part of `tag` between the affixes, `None` when `tag` lacks one.
    fn between<'tag>(&self, tag: &'tag str) -> Option<&'tag str> {
        tag.strip_prefix(self.before.as_str())?.strip_suffix(self.after.as_str())
    }
}

/// `RenameRule` guarantees that both patterns are exact or both contain one `*`.
fn compile_rule(rule: &RenameRule) -> Rule {
    let (from, to) = (rule.from().as_str(), rule.to().as_str());
    if from.contains('*') {
        Rule::Star { from: Affixes::split(from), to: Affixes::split(to) }
    } else {
        Rule::Exact { from: from.to_owned(), to: to.to_owned() }
    }
}

impl Rule {
    /// The part of `tag` that the `*` of `from` covers, `None` when `tag`
    /// does not match.
    fn captures<'tag>(&self, tag: &'tag str) -> Option<&'tag str> {
        match self {
            Self::Exact { from, .. } => (tag == from).then_some(""),
            Self::Star { from, .. } => from.between(tag),
        }
    }

    /// `renamed`, the result of this rule on `tag`, as a tag name.
    fn checked(&self, tag: &TagName, renamed: String) -> Result<TagName, Error> {
        renamed.parse().map_err(|_| Error::RenamedTag {
            tag: tag.clone(),
            from: self.pattern_text(),
            to: self.target_text(),
            renamed,
        })
    }

    /// The new tag when `rest` stood for the `*`.
    fn rewrite(&self, rest: &str) -> String {
        match self {
            Self::Exact { to, .. } => to.clone(),
            Self::Star { to, .. } => format!("{}{rest}{}", to.before, to.after),
        }
    }

    /// The `to` pattern as given.
    fn target_text(&self) -> String {
        match self {
            Self::Exact { to, .. } => to.clone(),
            Self::Star { to, .. } => format!("{}*{}", to.before, to.after),
        }
    }

    /// The `from` pattern as given.
    fn pattern_text(&self) -> String {
        match self {
            Self::Exact { from, .. } => from.clone(),
            Self::Star { from, .. } => format!("{}*{}", from.before, from.after),
        }
    }
}

impl Renamer {
    /// The first rule that matches `tag`, its place, and the tag it makes.
    fn first_match(&self, tag: &str) -> Option<(usize, &Rule, String)> {
        self.0
            .iter()
            .enumerate()
            .find_map(|(at, rule)| rule.captures(tag).map(|rest| (at, rule, rule.rewrite(rest))))
    }

    /// `tag` renamed, `None` when no rule matches it.
    #[cfg(test)]
    fn renamed(&self, tag: &str) -> Option<String> {
        self.first_match(tag).map(|(.., renamed)| renamed)
    }

    /// `tag` as the generated code names it.
    #[cfg(test)]
    fn apply(&self, tag: &str) -> String {
        self.renamed(tag).unwrap_or_else(|| tag.to_owned())
    }

    /// `tag` renamed, `tag` itself when no rule matches it;
    /// [`Error::RenamedTag`] when the result is not a custom element name.
    fn rename(&self, tag: &TagName) -> Result<TagName, Error> {
        self.first_match(tag.as_str())
            .map(|(_, rule, renamed)| rule.checked(tag, renamed))
            .unwrap_or_else(|| Ok(tag.clone()))
    }

    /// [`Self::rename`], or `tag` itself when the result is no tag name: the
    /// modules that emit `tag` report that through `validate_renames`.
    fn rename_or_keep(&self, tag: &TagName) -> TagName {
        self.rename(tag).unwrap_or_else(|_| tag.clone())
    }

    /// A diagnostic for each rule that is not the first match of any of
    /// `tags`.
    fn unused<'tag>(&self, tags: impl Iterator<Item = &'tag str>) -> Vec<Diagnostic> {
        let used: BTreeSet<usize> =
            tags.filter_map(|tag| self.first_match(tag)).map(|(at, ..)| at).collect();
        self.0
            .iter()
            .enumerate()
            .filter(|(at, _)| !used.contains(at))
            .map(|(_, rule)| Diagnostic::UnusedRename { from: rule.pattern_text() })
            .collect()
    }
}

/// Every renamed tag among the tags and dependencies of `elements` that is
/// invalid, once each, in order.
fn validate_renames<'a>(
    elements: impl Iterator<Item = &'a Element>,
    scripts: Scripts,
    rules: &Renamer,
) -> Result<(), Errors> {
    let invalid: BTreeMap<&TagName, Error> = elements
        .flat_map(|element| once(&element.tag).chain(script_dependencies(element, scripts)))
        .filter_map(|tag| {
            let (_, rule, renamed) = rules.first_match(tag.as_str())?;
            rule.checked(tag, renamed).err().map(|error| (tag, error))
        })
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
    rules: &Renamer,
) -> Result<Vec<Element>, Errors> {
    if rules.0.is_empty() {
        return Ok(elements.into_iter().collect());
    }
    all(elements.into_iter().map(|element| rename_element(element, rules)))
}

/// `element` with its tag and dependencies renamed.
fn rename_element(element: Element, rules: &Renamer) -> Result<Element, Error> {
    let tag = rules.rename(&element.tag)?;
    let dependency_tags =
        element.dependency_tags.iter().map(|dependency| rules.rename_or_keep(dependency)).collect();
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
struct UsageFilter<'a> {
    mentions: &'a crate::used::UsedMentions,
    names: &'a dyn Fn(&[Element]) -> Vec<String>,
}

/// What the module emits of the `all` elements: those `selection` keeps and,
/// with `scripts` included, the dependencies reached from them, all renamed
/// by `rules`, the dependencies in tag order; with the diagnostics for globs
/// that match no tag of `all`, for rules that rename none of them and for
/// dependencies `all` lacks. A tag that `rules` make invalid is an error only
/// when the module emits it.
fn select_elements(
    all: Vec<Element>,
    (selection, rules): (&TagFilter, &Renamer),
    scripts: Scripts,
    #[cfg(feature = "tooling")] used: Option<UsageFilter<'_>>,
) -> Result<SelectedElements, Errors> {
    let unused_globs: Vec<_> =
        selection.unused(all.iter().map(|element| element.tag.as_str())).collect();
    let (kept, others): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|element| selection.keeps(element.tag.as_str()));
    #[cfg(feature = "tooling")]
    let unused_before_pruning =
        used.is_some().then(|| rules.unused(kept.iter().map(|element| element.tag.as_str())));
    #[cfg(feature = "tooling")]
    let (kept, others) = match used {
        Some(filter) => prune_unused(kept, others, rules, &filter),
        None => (kept, others),
    };
    let (reached, unknown) = match scripts {
        Scripts::Included => collect_dependencies(kept.iter(), &others),
        Scripts::Omitted => (Vec::new(), Vec::new()),
    };
    let emitted = || kept.iter().chain(reached.iter().copied());
    if !rules.0.is_empty() {
        validate_renames(emitted(), scripts, rules)?;
        check_collisions(emitted(), rules)?;
    }
    let unused_renames = || rules.unused(emitted().map(|element| element.tag.as_str()));
    #[cfg(feature = "tooling")]
    let unused_renames = unused_before_pruning.unwrap_or_else(unused_renames);
    #[cfg(not(feature = "tooling"))]
    let unused_renames = unused_renames();
    let diagnostics: Vec<Diagnostic> = unused_globs
        .into_iter()
        .chain(unused_renames)
        .chain(unknown.into_iter().map(|(tag, dependency)| Diagnostic::UnknownDependency {
            tag: rules.rename_or_keep(tag),
            dependency: rules.rename_or_keep(dependency),
        }))
        .collect();
    let reached: BTreeSet<String> = reached.iter().map(|element| element.tag.to_string()).collect();
    let dependencies = rename_all(
        others.into_iter().filter(|element| reached.contains(element.tag.as_str())),
        rules,
    )
    .map(|dependencies| first_by_tag(dependencies, |element| &element.tag))?;
    let elements = rename_all(kept, rules)?;
    Ok((elements, dependencies, diagnostics))
}

#[cfg(feature = "tooling")]
fn prune_unused(
    kept: Vec<Element>,
    others: Vec<Element>,
    rules: &Renamer,
    filter: &UsageFilter<'_>,
) -> (Vec<Element>, Vec<Element>) {
    let names = (filter.names)(&kept);
    let renamed_tags: Vec<_> =
        kept.iter().map(|element| rules.rename_or_keep(&element.tag)).collect();
    let reachable = crate::used::reachable_tags(
        &kept,
        renamed_tags.iter().map(TagName::as_str),
        &names,
        filter.mentions,
    );
    let (used_kept, pruned): (Vec<_>, Vec<_>) =
        kept.into_iter().partition(|element| reachable.contains(element.tag.as_str()));
    (used_kept, others.into_iter().chain(pruned).collect())
}

/// Checks each emitted tag against the first element with its final name.
fn check_collisions<'a>(
    elements: impl Iterator<Item = &'a Element>,
    rules: &Renamer,
) -> Result<(), Errors> {
    let errors = elements
        .scan(BTreeMap::new(), |seen, element| Some(record_tag(seen, &element.tag, rules)))
        .flatten()
        .collect();
    check(errors)
}

fn record_tag<'a>(
    seen: &mut BTreeMap<TagName, &'a TagName>,
    tag: &'a TagName,
    rules: &Renamer,
) -> Option<Error> {
    match seen.entry(rules.rename_or_keep(tag)) {
        std::collections::btree_map::Entry::Vacant(entry) => {
            entry.insert(tag);
            None
        }
        std::collections::btree_map::Entry::Occupied(entry) => {
            rename_collision(entry.get(), tag, entry.key(), rules)
        }
    }
}

/// [`Error::RenameCollision`] of the elements `first` and `second`, which
/// `rules` both rename to `renamed`.
fn rename_collision(
    first: &TagName,
    second: &TagName,
    renamed: &TagName,
    rules: &Renamer,
) -> Option<Error> {
    let matching_rule = |tag: &TagName| {
        rules
            .first_match(tag.as_str())
            .map(|(_, rule, _)| (rule.pattern_text(), rule.target_text()))
    };
    matching_rule(first).or_else(|| matching_rule(second)).map(|(from, to)| {
        Error::RenameCollision {
            first: first.clone(),
            second: second.clone(),
            renamed: renamed.clone(),
            from,
            to,
        }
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

/// Avoid building an index for tiny manifests and for a lone initial lookup.
fn first_definition<'a>(
    traversal: &mut DependencyWalk<'a>,
    dependency: &TagName,
    single_lookup: bool,
) -> Option<&'a Element> {
    let candidates = traversal.candidates;
    if single_lookup || candidates.len() <= 8 {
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
    single_lookup: bool,
) -> Option<MissingDependency<'a>> {
    if !traversal.seen.record(dependency) {
        return None;
    }
    let Some(element) = first_definition(traversal, dependency, single_lookup) else {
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
    let single_lookup = traversal.reached.is_empty() && current.len() == 1;
    let missing = current
        .into_iter()
        .filter_map(|(dependency, parent)| {
            visit_dependency(traversal, dependency, parent, single_lookup)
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

    use crate::plan::elements::{
        Rename, Renamer, SelectionGlobs, collect_dependencies, first_by_tag, html,
    };
    #[cfg(feature = "tooling")]
    use sofi_types::codegen::Loader;
    use sofi_types::{
        codegen::{Diagnostic, RenameRule, TagGlob},
        element::TagName,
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
    fn renamed(rules: &Renamer, tag: &str) -> Option<Result<String, String>> {
        let tag = tag.parse::<TagName>().ok()?;
        Some(rules.rename(&tag).map(String::from).map_err(|error| error.to_string()))
    }

    fn rules(pairs: &[(&str, &str)]) -> Renamer {
        let rules = pairs.iter().map(|(from, to)| format!("{from}={to}").parse::<RenameRule>());
        Rename::default().rules(rules.collect::<Result<Vec<_>, _>>().unwrap()).compile()
    }

    #[rstest]
    #[case::wildcard(rules(&[("sl-*", "acme-*-v2")]), "sl-button", "acme-button-v2")]
    #[case::a_tag_it_does_not_match(rules(&[("sl-*", "acme-*-v2")]), "md-button", "md-button")]
    #[case::no_rules(Renamer::default(), "button", "button")]
    #[case::exact_first(rules(&[("sl-button", "acme-btn"), ("sl-*", "acme-*")]), "sl-button", "acme-btn")]
    #[case::then_wildcard(rules(&[("sl-button", "acme-btn"), ("sl-*", "acme-*")]), "sl-buttons", "acme-buttons")]
    #[case::an_empty_star(rules(&[("sl-button", "acme-btn"), ("sl-*", "acme-*")]), "sl-", "acme-")]
    #[case::a_middle_star_misses_a_short_tag(rules(&[("a-*-b", "*")]), "a-b", "a-b")]
    fn rename_applies_the_first_match(
        #[case] rules: Renamer,
        #[case] tag: &str,
        #[case] expected: &str,
    ) {
        assert_eq!(rules.apply(tag), expected);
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
        #[case] rules: Renamer,
        #[case] expected: Option<Result<String, String>>,
    ) {
        assert_eq!(renamed(&rules, "sl-button"), expected);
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
        let unused = rules.unused(["sl-button", "sl-badge"].into_iter());
        assert_eq!(
            unused,
            ["sl-button", "md-*"].map(|from| Diagnostic::UnusedRename { from: from.to_owned() })
        );
    }
}
