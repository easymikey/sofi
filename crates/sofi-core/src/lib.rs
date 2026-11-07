//! Rust types from a Custom Elements Manifest.
//!
//! [`generate_with`] reads a `custom-elements.json` and returns a Rust module
//! with a struct per element whose `Display` writes the element's HTML.
//!
//! ```
//! let manifest = r#"{
//!   "schemaVersion": "1.0.0",
//!   "modules": [{
//!     "kind": "javascript-module",
//!     "path": "greet.js",
//!     "declarations": [{
//!       "kind": "class",
//!       "name": "XGreet",
//!       "tagName": "x-greet",
//!       "customElement": true,
//!       "attributes": [{ "name": "name", "type": { "text": "string" } }]
//!     }]
//!   }]
//! }"#;
//! let generated = sofi_core::generate_with(
//!     manifest,
//!     "greet.json",
//!     &sofi_core::Options::default(),
//! )?;
//! assert!(generated.code.contains("pub struct XGreet"));
//! assert!(generated.diagnostics.is_empty());
//! # Ok::<(), sofi_core::Error>(())
//! ```

mod emit;
mod ir;
mod manifest;
mod named;

use std::path::{Path, PathBuf};

/// Everything that can stop a `sofi gen` run.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The manifest file could not be read.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        /// The manifest path.
        path: PathBuf,
        /// Why reading failed.
        source: std::io::Error,
    },
    /// The output file could not be written.
    #[error("cannot write {}: {source}", path.display())]
    Write {
        /// The output path.
        path: PathBuf,
        /// Why writing failed.
        source: std::io::Error,
    },
    /// The manifest is not valid JSON of the expected shape.
    #[error("invalid manifest: {0}")]
    Manifest(#[from] serde_json::Error),
    /// A name in the manifest produced Rust that does not parse.
    #[error("cannot emit Rust: {0}")]
    Emit(#[from] syn::Error),
}

/// Generates the Rust module for the manifest JSON; `source` names it in the
/// header. Named types are looked up in the `.d.ts` files under `package`, the
/// directory manifest module paths are relative to; unresolved names stay
/// `Unknown`.
///
/// # Errors
///
/// [`Error::Manifest`] for malformed JSON, [`Error::Emit`] when a name yields
/// invalid Rust.
pub fn generate(
    manifest_json: &str,
    source: &str,
    package: Option<&Path>,
) -> Result<String, Error> {
    let options = Options {
        package,
        ..Options::default()
    };
    generate_with(manifest_json, source, &options).map(|generated| generated.code)
}

/// What [`generate_with`] reads besides the manifest.
#[derive(Debug, Default)]
pub struct Options<'a> {
    /// As `package` in [`generate`].
    pub package: Option<&'a Path>,
    /// Keep only elements whose tag matches one of these `*` globs; empty
    /// keeps all.
    pub tags: &'a [String],
    /// Drop elements whose tag matches one of these `*` globs.
    pub exclude_tags: &'a [String],
    /// What the generated module plugs into.
    pub backend: Backend,
}

/// What the generated module plugs into besides `Display`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Backend {
    /// `Display` only; no dependencies.
    #[default]
    Core,
    /// Also `maud::Render` for each element; needs the `maud` crate.
    Maud,
    /// Also a Dioxus component for each element; needs the `dioxus` crate.
    Dioxus,
    /// Also a `components` module of leptos components for client-side
    /// rendering; needs `leptos`, `wasm-bindgen`, `js-sys` and `web-sys`.
    Leptos,
}

/// Something the person running sofi should hear about; the code is still
/// generated.
#[derive(Debug, PartialEq, Eq)]
pub enum Diagnostic {
    /// A later declaration of `tag` in `module`; it is skipped.
    DuplicateTag {
        /// The repeated tag.
        tag: String,
        /// The module path of the skipped declaration.
        module: String,
    },
    /// An attribute, property or event of `tag` whose name cannot appear in
    /// leptos `view!`; the component has no prop for it.
    SkippedName {
        /// The element's tag.
        tag: String,
        /// The skipped attribute, property or event name.
        name: String,
    },
    /// A tag that is not a token sequence, so `backend` markup omits it.
    InvalidTag {
        /// The invalid tag.
        tag: String,
        /// The backend whose markup omits it.
        backend: Backend,
    },
    /// Attributes and properties of the kept elements typed `Unknown`.
    Unresolved {
        /// How many there are.
        count: usize,
    },
}

/// The generated module and what the person running sofi should hear about.
#[derive(Debug)]
pub struct Generated {
    /// The Rust module.
    pub code: String,
    /// What went wrong without stopping generation.
    pub diagnostics: Vec<Diagnostic>,
}

/// [`generate`] with tag filters, returning diagnostics as data.
///
/// # Errors
///
/// As [`generate`].
pub fn generate_with(
    manifest_json: &str,
    source: &str,
    options: &Options<'_>,
) -> Result<Generated, Error> {
    let manifest: manifest::Manifest = serde_json::from_str(manifest_json)?;
    let package = options.package.map(named::Package::new);
    let mut diagnostics = Vec::new();
    let mut elements = ir::elements(&manifest, package.as_ref(), &mut diagnostics);
    elements.retain(|element| {
        let matches =
            |globs: &[String]| globs.iter().any(|glob| glob_match(glob, &element.tag));
        (options.tags.is_empty() || matches(options.tags))
            && !matches(options.exclude_tags)
    });
    let count = elements
        .iter()
        .map(|element| {
            element
                .attributes
                .iter()
                .filter(|attribute| matches!(attribute.ty.kind, ir::Kind::Unknown(_)))
                .count()
                + element
                    .properties
                    .iter()
                    .filter(|property| matches!(property.kind, ir::Kind::Unknown(_)))
                    .count()
        })
        .sum();
    if count > 0 {
        diagnostics.push(Diagnostic::Unresolved { count });
    }
    emit::diagnostics(&elements, options.backend, &mut diagnostics);
    let code = emit::file(&elements, source, options.backend)?;
    Ok(Generated { code, diagnostics })
}

/// Whether `text` matches `glob`, where `*` stands for any run of characters.
fn glob_match(glob: &str, text: &str) -> bool {
    let mut parts = glob.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = rest.get(at + part.len()..).unwrap_or_default(),
            None => return false,
        }
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::glob_match;

    #[test]
    fn glob_matches_stars() {
        assert!(glob_match("sl-*", "sl-button"));
        assert!(glob_match("*-button", "sl-button"));
        assert!(glob_match("sl-*-*", "sl-icon-button"));
        assert!(glob_match("sl-button", "sl-button"));
        assert!(!glob_match("sl-button", "sl-buttons"));
        assert!(!glob_match("md-*", "sl-button"));
        assert!(!glob_match("x-*-x", "x-x"));
    }
}

/// How many attributes the manifest has and which type texts fall back to
/// `Unknown`, with their use counts, most used first.
#[derive(Debug)]
pub struct TypeCoverage {
    /// All attributes of all elements.
    pub attributes: usize,
    /// Unmodelled type texts and how many attributes use each.
    pub unknown: Vec<(String, usize)>,
    /// All JS properties without an attribute of all elements.
    pub properties: usize,
    /// Properties whose type only exists in JS.
    pub host_properties: usize,
    /// Properties whose type is not modelled.
    pub unknown_properties: usize,
    /// All events of all elements, inherited ones included.
    pub events: usize,
    /// Events with a `detail` type sofi models.
    pub detail_events: usize,
    /// Events whose type only exists in JS.
    pub host_events: usize,
    /// Slots, CSS parts, CSS custom properties and custom states of all
    /// elements, inherited ones included.
    pub style: [usize; 4],
}

/// Counts the attribute type texts that map to `Unknown`; `package` as in
/// [`generate`].
///
/// # Errors
/// [`Error::Manifest`] for malformed JSON.
pub fn type_coverage(
    manifest_json: &str,
    package: Option<&Path>,
) -> Result<TypeCoverage, Error> {
    let manifest: manifest::Manifest = serde_json::from_str(manifest_json)?;
    let package = package.map(named::Package::new);
    let elements = ir::elements(&manifest, package.as_ref(), &mut Vec::new());
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    let mut attributes = 0;
    for attribute in elements.iter().flat_map(|element| &element.attributes) {
        attributes += 1;
        if let ir::Kind::Unknown(text) = &attribute.ty.kind {
            *counts.entry(text.clone()).or_default() += 1;
        }
    }
    let properties: Vec<&ir::Property> = elements
        .iter()
        .flat_map(|element| &element.properties)
        .collect();
    let host_properties = properties
        .iter()
        .filter(|property| matches!(property.kind, ir::Kind::Host(_)))
        .count();
    let unknown_properties = properties
        .iter()
        .filter(|property| matches!(property.kind, ir::Kind::Unknown(_)))
        .count();
    let events: Vec<&ir::Event> = elements
        .iter()
        .flat_map(|element| &element.events)
        .collect();
    let count = |want: fn(&ir::Detail) -> bool| {
        events.iter().filter(|event| want(&event.detail)).count()
    };
    let detail_events = count(|detail| matches!(detail, ir::Detail::Mapped(_)));
    let host_events = count(|detail| matches!(detail, ir::Detail::Host));
    let mut unknown: Vec<_> = counts.into_iter().collect();
    unknown.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(TypeCoverage {
        attributes,
        unknown,
        properties: properties.len(),
        host_properties,
        unknown_properties,
        events: events.len(),
        detail_events,
        host_events,
        style: elements.iter().fold([0; 4], |[a, b, c, d], element| {
            let style = &element.style;
            [
                a + style.slots.len(),
                b + style.parts.len(),
                c + style.css_properties.len(),
                d + style.states.len(),
            ]
        }),
    })
}
