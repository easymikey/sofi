//! [`Elements`]: a description of one generation run, interpreted by
//! [`Elements::generate`].

use std::{
    collections::{BTreeMap, BTreeSet},
    iter::once,
    path::{Path, PathBuf},
};

use wildmatch::WildMatch;

use crate::{
    Backend, Diagnostic, Error, Errors, Generated, GlobProblem, ImportBase, RenameProblem, Scripts,
    TagName,
    backend::Erased,
    codegen,
    error::{all, both},
    files::read,
    manifest::{cem::Manifest, declarations::Declarations, tag::is_tag_char},
    model,
    packages::exports::Packages,
    plan::placement::Parts,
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
/// let generated =
///     sofi_core::html::Elements::new("node_modules/x-kit/custom-elements.json")
///         .only(["x-*"])
///         .except(["x-icon"])
///         .rename("x-*", "acme-*")
///         .generate()?;
/// println!("{generated}");
/// # Ok::<(), sofi_core::Errors>(())
/// ```
#[derive(Debug, Clone)]
#[must_use]
pub struct Elements<B> {
    pub(crate) manifest: PathBuf,
    types: Option<PathBuf>,
    imports: ImportBase,
    cache: Option<PathBuf>,
    /// The packages pinned for the library, shaped as a package-lock.json.
    pins: Option<serde_json::Value>,
    tags: Tags,
    rename: Rename,
    backend: B,
}

/// [`Elements`] for the dependency-free HTML backend.
pub mod html {
    /// Generates the dependency-free HTML port.
    pub type Elements = super::Elements<crate::Html>;

    /// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
    /// `manifest` with the HTML port, and prints the cargo lines.
    ///
    /// ```no_run
    /// // build.rs
    /// fn main() -> Result<(), sofi_core::Errors> {
    ///     sofi_core::html::build("custom-elements.json")
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// Every failure of reading, generating or writing, together.
    pub fn build(manifest: impl Into<std::path::PathBuf>) -> Result<(), crate::Errors> {
        crate::Plan::file("elements.rs", Elements::new(manifest)).run()
    }
}

impl<B: Backend + Default> Elements<B> {
    /// A description of the elements of the `custom-elements.json` at
    /// `manifest`, all kept, tags unchanged, written for `B`.
    pub fn new(manifest: impl Into<PathBuf>) -> Self {
        Self {
            manifest: manifest.into(),
            types: None,
            imports: ImportBase::default(),
            cache: None,
            pins: None,
            tags: Tags::default(),
            rename: Rename::default(),
            backend: B::default(),
        }
    }

    /// Keeps only the elements whose tag matches one of `globs` (`*` stands
    /// for any run of characters), besides those already asked for. Without
    /// any such call every element is kept, and no globs change nothing.
    pub fn only(self, globs: impl IntoIterator<Item: Into<String>>) -> Self {
        Self { tags: self.tags.only(globs), ..self }
    }

    /// Drops the elements whose tag matches one of `globs`, besides those
    /// already dropped.
    pub fn except(self, globs: impl IntoIterator<Item: Into<String>>) -> Self {
        Self { tags: self.tags.except(globs), ..self }
    }

    /// Renames the tags that match the pattern `from` to `to`. Both hold the
    /// same number of `*`, zero (one exact tag) or one (the rest of the tag):
    /// `.rename("x-*", "acme-*")` swaps a prefix, `.rename("sl-*", "sl-*-v2")`
    /// adds a suffix. Rules are tried in call order, the first that matches
    /// renames the tag and a tag no rule matches keeps its name.
    ///
    /// Rust struct names keep the original tag: after `.rename("sl-*",
    /// "acme-*")`, `SlButton::new()` renders `<acme-button>`. `MODULE` and
    /// `script_tags` still register the element under the old tag, so register
    /// it under the new tag yourself.
    pub fn rename(self, from: impl Into<String>, to: impl Into<String>) -> Self {
        Self { rename: self.rename.rule(from.into(), to.into()), ..self }
    }

    /// The directory searched for `.d.ts` files; default: the directory of
    /// package.json `types` next to the manifest, else the manifest's
    /// directory.
    pub fn types(self, dir: impl Into<PathBuf>) -> Self {
        Self { types: Some(dir.into()), ..self }
    }

    /// Where the generated import map serves the library and its
    /// dependencies from; default: self-hosted at `/vendor`.
    pub fn import_base(self, base: ImportBase) -> Self {
        Self { imports: base, ..self }
    }

    /// The cache `sofi fetch` filled, which dependency types are read from;
    /// default: `$XDG_CACHE_HOME/sofi`, else `~/.cache/sofi`.
    pub fn cache(self, dir: impl Into<PathBuf>) -> Self {
        Self { cache: Some(dir.into()), ..self }
    }

    /// The `(name, exact version, sha512 integrity)` of every package of the
    /// library's tree, read instead of a package-lock.json when looking for
    /// the `.d.ts` files and import map entries of its dependencies.
    #[doc(hidden)]
    pub fn pins(self, pins: impl IntoIterator<Item = (String, String, String)>) -> Self {
        let packages: serde_json::Map<String, serde_json::Value> =
            pins.into_iter().map(lock_entry).collect();
        Self { pins: Some(serde_json::json!({ "packages": packages })), ..self }
    }

    /// Reads the manifest, package.json and `.d.ts` files, then generates
    /// the module. The header names the manifest path as given.
    ///
    /// # Errors
    ///
    /// Every problem the settings and the inputs have together: a glob that
    /// can match no tag, a `rename` whose patterns have different or too many
    /// `*`, a tag that renaming makes invalid, an unreadable or malformed
    /// manifest, a selection that keeps no element
    /// ([`Error::NothingSelected`]).
    pub fn generate(&self) -> Result<Generated, Errors> {
        self.generate_unchecked()
            .and_then(|generated| generated.nonempty(&self.manifest.display().to_string()))
    }

    /// As [`generate`](Self::generate), without the check that an element is
    /// kept.
    fn generate_unchecked(&self) -> Result<Generated, Errors> {
        let packages = Packages { cache: self.cache.as_deref(), pins: self.pins.as_ref() };
        let settings = |read| after_settings(both(self.tags.parse(), self.rename.parse()), read);
        let inputs = read::read(&self.manifest, self.types.as_deref(), &self.imports, packages)
            .map_err(settings)?;
        let source = self.manifest.display().to_string();
        let generation = Generation {
            source: &source,
            backend: &self.backend,
            tags: &self.tags,
            rename: &self.rename,
        };
        let generated = generate_core(&inputs, &generation)?;
        Ok(generated.also(inputs.missing).watching(inputs.package_json.map(|package| package.path)))
    }
}

/// The package-lock.json entry of the package `name` pinned at `version`
/// with the tarball digest `integrity`.
fn lock_entry((name, version, integrity): (String, String, String)) -> (String, serde_json::Value) {
    (
        format!("node_modules/{name}"),
        serde_json::json!({ "version": version, "integrity": integrity }),
    )
}

/// The error `read` of reading the inputs, after the errors of the
/// `settings`, which are checked as well.
fn after_settings<T>(settings: Result<T, Errors>, read: Error) -> Errors {
    match settings {
        Ok(_) => Errors::from(read),
        Err(settings) => settings.combine(Errors::from(read)),
    }
}

/// Which elements to keep, by tag glob. Globs are kept as given and parsed
/// once by [`Elements::generate`], which reports all bad ones together.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Tags {
    only: Vec<String>,
    except: Vec<String>,
}

impl Tags {
    /// `globs` added to the ones that select.
    fn only(self, globs: impl IntoIterator<Item: Into<String>>) -> Self {
        Self {
            only: self.only.into_iter().chain(globs.into_iter().map(Into::into)).collect(),
            ..self
        }
    }

    /// `globs` added to the ones that drop.
    fn except(self, globs: impl IntoIterator<Item: Into<String>>) -> Self {
        Self {
            except: self.except.into_iter().chain(globs.into_iter().map(Into::into)).collect(),
            ..self
        }
    }

    /// The globs parsed, or every bad one.
    pub(crate) fn parse(&self) -> Result<Selection, Errors> {
        self.parse_among(&[])
    }

    /// As [`parse`](Self::parse); a bad glob that is upper-case where the
    /// lower-case glob matches one of `tags` suggests that glob.
    pub(crate) fn parse_among(&self, tags: &[&str]) -> Result<Selection, Errors> {
        both(parse_globs(&self.only, tags), parse_globs(&self.except, tags))
            .map(|(only, except)| Selection { only, except })
    }
}

fn parse_globs(globs: &[String], tags: &[&str]) -> Result<Vec<Glob>, Errors> {
    all(globs.iter().map(|glob| Glob::parse(glob, tags).map_err(Errors::from)))
}

/// [`Tags`] with every glob parsed.
pub(crate) struct Selection {
    only: Vec<Glob>,
    except: Vec<Glob>,
}

impl Selection {
    /// Whether the element with the manifest tag `tag` is kept: no `only`
    /// glob was given or one matches, and no `except` glob matches.
    pub(crate) fn keeps(&self, tag: &str) -> bool {
        let matches = |globs: &[Glob]| globs.iter().any(|glob| glob.matches(tag));
        (self.only.is_empty() || matches(&self.only)) && !matches(&self.except)
    }

    /// A diagnostic for each `only` and `except` glob that matches none of
    /// `tags`.
    pub(crate) fn unused<'tag>(
        &self,
        tags: impl Iterator<Item = &'tag str> + Clone,
    ) -> impl Iterator<Item = Diagnostic> {
        let unmatched = tags.clone();
        self.only
            .iter()
            .chain(&self.except)
            .filter(move |glob| !unmatched.clone().any(|tag| glob.matches(tag)))
            .map(move |glob| Diagnostic::UnusedGlob {
                glob: glob.text.clone(),
                closest: glob.closest(tags.clone()),
            })
    }
}

/// A tag glob: `*` stands for any run of characters, `?` for one.
struct Glob {
    text: String,
    pattern: WildMatch,
}

impl Glob {
    /// The tag of `tags` within edit distance 2 of the glob text without its
    /// `*`s, the nearest first.
    fn closest<'tag>(&self, tags: impl Iterator<Item = &'tag str>) -> Option<TagName> {
        let text = self.text.replace('*', "");
        tags.map(|tag| (strsim::levenshtein(&text, tag), tag))
            .filter(|(d, _)| *d <= 2)
            .min()
            .and_then(|(_, tag)| tag.parse().ok())
    }

    /// The lower-case `text` when it is a glob that matches one of `tags`.
    fn lowered(text: &str, tags: &[&str]) -> Option<String> {
        let lower = text.to_lowercase();
        (lower != text)
            .then(|| Self::parse(&lower, &[]).ok())
            .flatten()
            .filter(|glob| tags.iter().any(|tag| glob.matches(tag)))
            .map(|_| lower)
    }

    /// The glob `text`. A bad one with an upper-case letter suggests the
    /// lower-case glob when that matches one of `tags`: the suggestion needs
    /// the manifest's tags, so the caller that has them passes them.
    fn parse(text: &str, tags: &[&str]) -> Result<Self, Error> {
        text.chars()
            .find(|&c| c != '*' && c != '?' && !is_tag_char(c))
            .map(GlobProblem::Character)
            .or_else(|| text.is_empty().then_some(GlobProblem::Empty))
            .map(|problem| Error::Glob {
                glob: text.to_owned(),
                problem,
                suggestion: Self::lowered(text, tags),
            })
            .map_or_else(|| Ok(Self { text: text.to_owned(), pattern: WildMatch::new(text) }), Err)
    }

    /// Whether `text` matches.
    fn matches(&self, text: &str) -> bool {
        self.pattern.matches(text)
    }
}

/// How tags are renamed in the generated code: pattern pairs, as given,
/// parsed once by [`Elements::generate`].
///
/// The default renames nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Rename {
    rules: Vec<(String, String)>,
}

impl Rename {
    /// `from` and `to` added as the last rule.
    fn rule(self, from: String, to: String) -> Self {
        Self { rules: self.rules.into_iter().chain(once((from, to))).collect() }
    }

    /// The rules parsed, or every bad one.
    pub(crate) fn parse(&self) -> Result<Rules, Errors> {
        all(self.rules.iter().map(|(from, to)| Rule::parse(from, to).map_err(Errors::from)))
            .map(Rules)
    }
}

/// [`Rename`] with every pattern parsed.
#[derive(Default)]
pub(crate) struct Rules(Vec<Rule>);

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

impl Rule {
    fn parse(from: &str, to: &str) -> Result<Self, Error> {
        let problem = |problem| Error::Rename { from: from.to_owned(), to: to.to_owned(), problem };
        let question = from.contains('?') || to.contains('?');
        match (question, from.matches('*').count(), to.matches('*').count()) {
            (true, ..) => Err(problem(RenameProblem::QuestionMark)),
            (false, 0, 0) => Ok(Self::Exact { from: from.to_owned(), to: to.to_owned() }),
            (false, 1, 1) => Ok(Self::Star { from: Affixes::split(from), to: Affixes::split(to) }),
            stars if stars.1.max(stars.2) > 1 => Err(problem(RenameProblem::MoreThanOneStar)),
            _ => Err(problem(RenameProblem::UnequalStars)),
        }
    }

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

impl Rules {
    /// The first rule that matches `tag`, its place, and the tag it makes.
    fn first(&self, tag: &str) -> Option<(usize, &Rule, String)> {
        self.0
            .iter()
            .enumerate()
            .find_map(|(at, rule)| rule.captures(tag).map(|rest| (at, rule, rule.rewrite(rest))))
    }

    /// `tag` renamed, `None` when no rule matches it.
    #[cfg(test)]
    fn renamed(&self, tag: &str) -> Option<String> {
        self.first(tag).map(|(.., renamed)| renamed)
    }

    /// `tag` as the generated code names it.
    #[cfg(test)]
    pub(crate) fn apply(&self, tag: &str) -> String {
        self.renamed(tag).unwrap_or_else(|| tag.to_owned())
    }

    /// `tag` renamed, `tag` itself when no rule matches it;
    /// [`Error::RenamedTag`] when the result is not a custom element name.
    pub(crate) fn rename(&self, tag: &TagName) -> Result<TagName, Error> {
        self.first(tag.as_str())
            .map_or_else(|| Ok(tag.clone()), |(_, rule, renamed)| rule.checked(tag, renamed))
    }

    /// [`Self::rename`], or `tag` itself when the result is no tag name: the
    /// modules that emit `tag` report that through `invalid_tags`.
    pub(crate) fn rename_or_keep(&self, tag: &TagName) -> TagName {
        self.rename(tag).unwrap_or_else(|_| tag.clone())
    }

    /// A diagnostic for each rule that is not the first match of any of
    /// `tags`.
    pub(crate) fn unused<'tag>(&self, tags: impl Iterator<Item = &'tag str>) -> Vec<Diagnostic> {
        let used: BTreeSet<usize> =
            tags.filter_map(|tag| self.first(tag).map(|(at, ..)| at)).collect();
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
pub(crate) fn invalid_tags<'a>(
    elements: impl Iterator<Item = &'a model::Element>,
    scripts: Scripts,
    rules: &Rules,
) -> Result<(), Errors> {
    let invalid: BTreeMap<TagName, Error> = elements
        .flat_map(|element| {
            once(element.tag.clone()).chain(dependencies(element, scripts).iter().cloned())
        })
        .filter_map(|tag| rules.rename(&tag).err().map(|error| (tag, error)))
        .collect();
    Errors::check(invalid.into_values().collect())
}

/// The dependencies of `element` that the module names: with `scripts`
/// omitted it names none.
fn dependencies(element: &model::Element, scripts: Scripts) -> &[TagName] {
    match scripts {
        Scripts::Included => &element.dependencies,
        Scripts::Omitted => &[],
    }
}

/// `elements` renamed, or every error of the ones that fail.
pub(crate) fn rename_all(
    elements: impl IntoIterator<Item = model::Element>,
    rules: &Rules,
) -> Result<Vec<model::Element>, Errors> {
    all(elements.into_iter().map(|element| rename_element(element, rules).map_err(Errors::from)))
}

/// `element` with its tag and dependencies renamed.
fn rename_element(element: model::Element, rules: &Rules) -> Result<model::Element, Error> {
    let tag = rules.rename(&element.tag)?;
    let dependencies =
        element.dependencies.iter().map(|dependency| rules.rename_or_keep(dependency)).collect();
    Ok(model::Element { tag, dependencies, ..element })
}

/// The manifest JSON parsed; `path` names it in the error.
fn parse_manifest(manifest_json: &str, path: &Path) -> Result<Manifest, Error> {
    serde_json::from_str(manifest_json)
        .map_err(|source| Error::Json { path: path.to_path_buf(), source })
}

/// Every element of the manifest JSON, which `path` names.
fn lowered(
    manifest_json: &str,
    path: &Path,
    package: Option<&Declarations>,
) -> Result<(Vec<model::Element>, Vec<Diagnostic>), Error> {
    let manifest = parse_manifest(manifest_json, path)?;
    Ok(model::elements(&manifest, package))
}

/// The settings of one generation besides its inputs: the manifest path as
/// given (`source`), the backend, the tag filter and the rename.
struct Generation<'a> {
    source: &'a str,
    backend: &'a dyn Erased,
    tags: &'a Tags,
    rename: &'a Rename,
}

/// The generation [`Elements::generate`] runs on what was read. A bad glob,
/// an invalid renamed tag and a malformed manifest are all reported
/// together.
fn generate_core(inputs: &read::Inputs, generation: &Generation<'_>) -> Result<Generated, Errors> {
    let Generation { source, backend, tags, rename } = *generation;
    let package = inputs.declarations.as_ref();
    let package_json = inputs.package_json.as_ref();
    let (all, lowering) = match lowered(&inputs.manifest, Path::new(source), package) {
        Ok((all, lowering)) => (Ok(all), lowering),
        Err(error) => (Err(Errors::from(error)), Vec::new()),
    };
    let rules = rename.parse();
    let known: Vec<&str> = all
        .as_ref()
        .map_or_else(|_| Vec::new(), |all| all.iter().map(|e| e.tag.as_str()).collect());
    let selection = tags.parse_among(&known);
    // Without a selection nothing says what the module emits: check every tag.
    let checked = match (&all, &selection, &rules) {
        (Ok(all), Err(_), Ok(rules)) => invalid_tags(all.iter(), backend.scripts(), rules),
        _ => Ok(()),
    };
    let (((all, selection), rules), ()) = both(both(both(all, selection), rules), checked)?;
    if all.is_empty() {
        return Err(Error::NoElements { manifest: PathBuf::from(source) }.into());
    }
    let (elements, dependencies, rename_diagnostics) =
        emitted(all, &selection, &rules, backend.scripts())?;
    let unresolved: Vec<Diagnostic> = elements.iter().filter_map(unresolved).collect();
    let (elements, dependencies, invalid_package_json) = match package_json {
        Some(read::PackageJson { value: Ok(value), .. }) => (
            model::with_specifiers(elements, value),
            model::with_specifiers(dependencies, value),
            None,
        ),
        Some(read::PackageJson { path, value: Err(problem), .. }) => (
            elements,
            dependencies,
            Some(Diagnostic::InvalidPackageJson { path: path.clone(), problem: problem.clone() }),
        ),
        None => (elements, dependencies, None),
    };
    let diagnostics: Vec<Diagnostic> = lowering
        .into_iter()
        .chain(rename_diagnostics)
        .chain(invalid_package_json)
        .chain(unresolved)
        .chain(backend.diagnostics(&elements))
        .collect();
    let imports = import_map(package_json, &elements, &dependencies);
    let origin = codegen::Origin { source, imports: &imports };
    let (printed, structs) =
        codegen::file(&elements, &dependencies.iter().collect::<Vec<_>>(), backend, origin)?;
    let read_files = package
        .map(Declarations::read_files)
        .unwrap_or_default()
        .into_iter()
        .chain(package_json.into_iter().flat_map(|found| found.imports.read_files.clone()))
        .collect();
    Ok(Generated { diagnostics, read_files, parts: Parts::new(printed, elements, &structs) })
}

/// [`Diagnostic::Unresolved`] for the attributes and writable properties of
/// `element` whose type is unknown, when there are any. Readonly properties
/// are left out: markup cannot set them.
fn unresolved(element: &model::Element) -> Option<Diagnostic> {
    let names: Vec<String> = element
        .attributes
        .iter()
        .filter(|attribute| matches!(attribute.ty.kind, model::AttributeKind::Unknown(_)))
        .map(|attribute| attribute.name.clone())
        .chain(
            element
                .properties
                .iter()
                .filter(|property| {
                    property.access == model::Access::ReadWrite
                        && matches!(property.kind, model::AttributeKind::Unknown(_))
                })
                .map(|property| property.name.clone()),
        )
        .collect();
    (!names.is_empty()).then(|| Diagnostic::Unresolved { tag: element.tag.clone(), names })
}

/// The JSON import map of the library whose package.json is `package_json`:
/// its dependencies, its name and the modules of `elements` and `dependencies`.
fn import_map(
    package_json: Option<&read::PackageJson>,
    elements: &[model::Element],
    dependencies: &[model::Element],
) -> String {
    package_json
        .and_then(|found| {
            let value = found.value.as_ref().ok()?;
            Some(found.imports.with_library(
                value,
                elements.iter().chain(dependencies).map(|element| element.module.as_str()),
            ))
        })
        .unwrap_or_default()
        .json()
}

/// The elements, the dependencies and the rename diagnostics of [`emitted`].
type Emitted = (Vec<model::Element>, Vec<model::Element>, Vec<Diagnostic>);

/// What the module emits of the `all` elements: those `selection` keeps and,
/// with `scripts` included, the dependencies reached from them, all renamed
/// by `rules`, the dependencies in tag order; with the diagnostics for globs
/// that match no tag of `all`, for rules that rename none of them and for
/// dependencies `all` lacks. A tag that `rules` make invalid is an error only
/// when the module emits it.
fn emitted(
    all: Vec<model::Element>,
    selection: &Selection,
    rules: &Rules,
    scripts: Scripts,
) -> Result<Emitted, Errors> {
    let unused_globs: Vec<_> =
        selection.unused(all.iter().map(|element| element.tag.as_str())).collect();
    let (kept, others): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|element| selection.keeps(element.tag.as_str()));
    let (reached, unknown) = match scripts {
        Scripts::Included => dependency_elements(kept.iter(), &others),
        Scripts::Omitted => (Vec::new(), Vec::new()),
    };
    let tags = || kept.iter().chain(reached.iter().copied());
    invalid_tags(tags(), scripts, rules)?;
    let diagnostics: Vec<Diagnostic> = unused_globs
        .into_iter()
        .chain(rules.unused(tags().map(|element| element.tag.as_str())))
        .chain(unknown.into_iter().map(|(tag, dependency)| Diagnostic::UnknownDependency {
            tag: rules.rename_or_keep(&tag),
            dependency: rules.rename_or_keep(&dependency),
        }))
        .collect();
    let reached: BTreeSet<String> = reached.iter().map(|element| element.tag.to_string()).collect();
    let dependencies = rename_all(
        others.into_iter().filter(|element| reached.contains(element.tag.as_str())),
        rules,
    )
    .map(|mut dependencies| {
        dependencies.sort_by(|a, b| a.tag.cmp(&b.tag));
        dependencies.dedup_by(|a, b| a.tag == b.tag);
        dependencies
    })?;
    let elements = rename_all(kept, rules)?;
    Ok((elements, dependencies, diagnostics))
}

/// An element tag and a dependency of it that the manifest lacks.
type Unknown = (TagName, TagName);

/// The elements of `all` that `kept` elements render, directly or through
/// each other, and are not kept themselves, by tag, and the
/// dependencies `all` lacks.
fn dependency_elements<'a>(
    kept: impl Iterator<Item = &'a model::Element> + Clone,
    all: &'a [model::Element],
) -> (Vec<&'a model::Element>, Vec<Unknown>) {
    let seen = kept.clone().map(|element| element.tag.clone()).collect();
    let (found, unknown) = reachable(edges(kept), seen, all);
    let found: BTreeMap<&str, &model::Element> =
        found.into_iter().map(|element| (element.tag.as_str(), element)).collect();
    (found.into_values().collect(), unknown)
}

/// Each dependency of `elements` keyed by the tag that renders it.
fn edges<'a>(elements: impl Iterator<Item = &'a model::Element>) -> BTreeMap<TagName, TagName> {
    elements
        .flat_map(|element| {
            element.dependencies.iter().map(|dependency| (dependency.clone(), element.tag.clone()))
        })
        .collect()
}

/// The elements of `all` reached from `pending` past the `seen` tags, and the
/// dependencies `all` lacks.
fn reachable(
    pending: BTreeMap<TagName, TagName>,
    seen: BTreeSet<TagName>,
    all: &[model::Element],
) -> (Vec<&model::Element>, Vec<Unknown>) {
    let fresh: Vec<(TagName, TagName)> =
        pending.into_iter().filter(|(dependency, _)| !seen.contains(dependency)).collect();
    if fresh.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let seen =
        seen.into_iter().chain(fresh.iter().map(|(dependency, _)| dependency.clone())).collect();
    let (found, unknown): (Vec<_>, Vec<_>) = fresh
        .into_iter()
        .map(|(dependency, tag)| {
            all.iter().find(|element| element.tag == dependency).ok_or((tag, dependency))
        })
        .partition(Result::is_ok);
    let found: Vec<&model::Element> = found.into_iter().filter_map(Result::ok).collect();
    let (more, more_unknown) = reachable(edges(found.iter().copied()), seen, all);
    (
        found.into_iter().chain(more).collect(),
        unknown.into_iter().filter_map(Result::err).chain(more_unknown).collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::{Glob, Rename, Rules, Tags};
    use crate::{Diagnostic, TagName};

    #[test]
    fn nothing_selected_by_a_typo_hints_the_closest_tag() {
        let text = crate::html::Elements::new("tests/fixtures/button.json")
            .only(["sl-buton"])
            .generate()
            .map(|_| String::new())
            .map_err(|errors| errors.to_string());
        assert_eq!(
            text,
            Err(
                r#"nothing to generate: no element of "tests/fixtures/button.json" is left after only and except; did you mean "sl-button"?"#
                    .to_owned()
            )
        );
    }

    #[test]
    fn glob_rejects_what_no_tag_has() {
        assert!(Glob::parse("X Y", &[]).is_err());
        assert!(Glob::parse("x-\"*", &[]).is_err());
        assert!(Glob::parse("", &[]).is_err());
        assert!(Glob::parse("*", &[]).err().is_none());
    }

    #[test]
    fn tags_only_then_except() {
        let keeps =
            |tags: Tags, tag: &str| tags.parse().is_ok_and(|selection| selection.keeps(tag));
        let tags = Tags::default().only(["sl-*"]).except(["sl-icon*"]);
        assert!(keeps(tags.clone(), "sl-button"));
        assert!(!keeps(tags.clone(), "sl-icon-button"));
        assert!(!keeps(tags, "md-button"));
        assert!(keeps(Tags::default().only(Vec::<String>::new()), "sl-button"));
        assert!(keeps(Tags::default(), "sl-button"));
    }

    /// `tag` through `rules`: `None` when `tag` is no tag, else the result or
    /// the error text.
    fn renamed(rules: &Rules, tag: &str) -> Option<Result<String, String>> {
        let tag = tag.parse::<TagName>().ok()?;
        Some(rules.rename(&tag).map(String::from).map_err(|error| error.to_string()))
    }

    fn rules(pairs: &[(&str, &str)]) -> Rules {
        pairs
            .iter()
            .map(|&(from, to)| (from.to_owned(), to.to_owned()))
            .fold(Rename::default(), |rename, (from, to)| rename.rule(from, to))
            .parse()
            .ok()
            .unwrap_or_default()
    }

    #[test]
    fn rename_keeps_tags_it_does_not_match() {
        let rules = rules(&[("sl-*", "acme-*-v2")]);
        assert_eq!(rules.apply("sl-button"), "acme-button-v2");
        assert_eq!(rules.apply("md-button"), "md-button");
        assert_eq!(renamed(&rules, "sl-button"), Some(Ok("acme-button-v2".to_owned())));
        assert_eq!(
            renamed(&self::rules(&[("sl-*", "*")]), "sl-button"),
            Some(Err(
                "renaming <sl-button> with \"sl-*\" = \"*\" gives \"button\", which is not a custom element name".to_owned()
            ))
        );
        assert_eq!(Rules::default().apply("button"), "button");
    }

    #[test]
    fn rename_exact_and_first_match() {
        let rules = rules(&[("sl-button", "acme-btn"), ("sl-*", "acme-*")]);
        assert_eq!(rules.apply("sl-button"), "acme-btn");
        assert_eq!(rules.apply("sl-buttons"), "acme-buttons");
        assert_eq!(rules.apply("sl-"), "acme-");
        assert_eq!(self::rules(&[("a-*-b", "*")]).apply("a-b"), "a-b");
    }

    #[test]
    fn rename_rejects_unequal_and_repeated_stars() {
        let parsed = |from: &str, to: &str| Rename::default().rule(from.into(), to.into()).parse();
        let parsed = |from: &str, to: &str| parsed(from, to).is_ok();
        assert!(parsed("a-*", "b-*"));
        assert!(parsed("a", "b"));
        assert!(!parsed("a-*", "b"));
        assert!(!parsed("a", "b-*"));
        assert!(!parsed("a-*-*", "b-*-*"));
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
