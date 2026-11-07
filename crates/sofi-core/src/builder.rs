// style: legacy
//! [`Builder`]: generation from a build script.

use std::path::{Path, PathBuf};

use crate::{Backend, Error, HtmlBackend, Options};

/// Generates a module from a build script into `OUT_DIR` and tells cargo
/// which files to watch. It writes the dependency-free HTML port; the other
/// ports live in their crates (`sofi-maud`, `sofi-leptos`,
/// `sofi-dioxus`), which offer a preset builder.
///
/// ```no_run
/// // build.rs
/// fn main() -> Result<(), sofi_core::Error> {
///     sofi_core::Builder::new("node_modules/x-kit/custom-elements.json")
///         .tags(["x-*"])
///         .run()?;
///     Ok(())
/// }
/// ```
///
/// The crate then includes the module:
///
/// ```ignore
/// include!(concat!(env!("OUT_DIR"), "/elements.rs"));
/// ```
#[derive(Debug)]
#[must_use]
pub struct Builder {
    manifest: PathBuf,
    package: Option<PathBuf>,
    tags: Vec<String>,
    exclude_tags: Vec<String>,
    tag_prefix: (String, String),
    tag_suffix: String,
    backend: Box<dyn Backend>,
    split: bool,
    out_dir: Option<PathBuf>,
    out_file: PathBuf,
}

impl Builder {
    /// A builder for the `custom-elements.json` at `manifest`, writing
    /// `elements.rs`.
    pub fn new(manifest: impl Into<PathBuf>) -> Self {
        Self {
            manifest: manifest.into(),
            package: None,
            tags: Vec::new(),
            exclude_tags: Vec::new(),
            tag_prefix: (String::new(), String::new()),
            tag_suffix: String::new(),
            backend: Box::new(HtmlBackend),
            split: false,
            out_dir: None,
            out_file: PathBuf::from("elements.rs"),
        }
    }

    /// The directory searched for `.d.ts` files; default: the directory of
    /// package.json `types` next to the manifest, else the manifest's
    /// directory.
    pub fn package(mut self, dir: impl Into<PathBuf>) -> Self {
        self.package = Some(dir.into());
        self
    }

    /// Keep only elements whose tag matches one of these `*` globs.
    pub fn tags<S: Into<String>>(mut self, globs: impl IntoIterator<Item = S>) -> Self {
        self.tags = globs.into_iter().map(Into::into).collect();
        self
    }

    /// Drop elements whose tag matches one of these `*` globs.
    pub fn exclude_tags<S: Into<String>>(
        mut self,
        globs: impl IntoIterator<Item = S>,
    ) -> Self {
        self.exclude_tags = globs.into_iter().map(Into::into).collect();
        self
    }

    /// Emit tags starting with `from` (empty: every tag) with `to` instead;
    /// Rust names keep the original tag.
    pub fn tag_prefix(
        mut self,
        from: impl Into<String>,
        to: impl Into<String>,
    ) -> Self {
        self.tag_prefix = (from.into(), to.into());
        self
    }

    /// Append `suffix` to every renamed tag; see [`Self::tag_prefix`].
    pub fn tag_suffix(mut self, suffix: impl Into<String>) -> Self {
        self.tag_suffix = suffix.into();
        self
    }

    /// What the generated module plugs into.
    pub fn backend(mut self, backend: impl Backend + 'static) -> Self {
        self.backend = Box::new(backend);
        self
    }

    /// With `true`, `out_file` names a directory that gets `mod.rs` and a
    /// file per element; see [`Split::Modules`](crate::Split::Modules).
    pub const fn split(mut self, split: bool) -> Self {
        self.split = split;
        self
    }

    /// The directory written to; default: the `OUT_DIR` environment variable.
    pub fn out_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.out_dir = Some(dir.into());
        self
    }

    /// The file name written in the output directory.
    pub fn out_file(mut self, name: impl Into<PathBuf>) -> Self {
        self.out_file = name.into();
        self
    }

    /// Writes the module and prints `cargo::rerun-if-changed=` for every file
    /// read and `cargo::warning=` for every diagnostic; returns the written
    /// path.
    ///
    /// # Errors
    ///
    /// [`Error::Read`] for a missing manifest, [`Error::Write`] when `OUT_DIR`
    /// is unset or the file cannot be written, else as
    /// [`generate_with`](crate::generate_with).
    pub fn run(self) -> Result<PathBuf, Error> {
        let (path, lines) = self.generate()?;
        std::io::Write::write_all(&mut std::io::stdout().lock(), lines.as_bytes())
            .map_err(|source| Error::Write {
                path: PathBuf::from("<stdout>"),
                source,
            })?;
        Ok(path)
    }

    /// Writes the module; returns its path and the lines for cargo.
    fn generate(&self) -> Result<(PathBuf, String), Error> {
        let out_dir = match &self.out_dir {
            Some(dir) => dir.clone(),
            None => {
                std::env::var_os("OUT_DIR")
                    .map(PathBuf::from)
                    .ok_or_else(|| Error::Write {
                        path: self.out_file.clone(),
                        source: std::io::Error::new(
                            std::io::ErrorKind::NotFound,
                            "OUT_DIR is not set",
                        ),
                    })?
            }
        };
        let json =
            std::fs::read_to_string(&self.manifest).map_err(|source| Error::Read {
                path: self.manifest.clone(),
                source,
            })?;
        let dir = self
            .manifest
            .parent()
            .map_or_else(PathBuf::new, Path::to_path_buf);
        let package_json_path = dir.join("package.json");
        let package_json = std::fs::read_to_string(&package_json_path).ok();
        let package = self.package.clone().unwrap_or_else(|| {
            package_json
                .as_deref()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
                .and_then(|value| {
                    let types = ["types", "typings"]
                        .iter()
                        .find_map(|key| value.get(key)?.as_str().map(str::to_owned))?;
                    dir.join(types).parent().map(Path::to_path_buf)
                })
                .unwrap_or_else(|| dir.clone())
        });
        let options = Options {
            package: Some(&package),
            tags: &self.tags,
            exclude_tags: &self.exclude_tags,
            backend: &*self.backend,
            package_json: package_json.as_deref(),
            tag_prefix_from: &self.tag_prefix.0,
            tag_prefix_to: &self.tag_prefix.1,
            tag_suffix: &self.tag_suffix,
            split: if self.split {
                crate::Split::Modules
            } else {
                crate::Split::Off
            },
        };
        let manifest = self.manifest.display().to_string();
        let generated = crate::generate_with(&json, &manifest, &options)?;
        let path = out_dir.join(&self.out_file);
        let write = |file: PathBuf, text: &str| {
            std::fs::write(&file, text)
                .map_err(|source| Error::Write { path: file, source })
        };
        if self.split {
            std::fs::create_dir_all(&path).map_err(|source| Error::Write {
                path: path.clone(),
                source,
            })?;
            write(path.join("mod.rs"), &generated.code)?;
            for (name, text) in &generated.files {
                write(path.join(name), text)?;
            }
        } else {
            write(path.clone(), &generated.code)?;
        }
        let mut lines = format!("cargo::rerun-if-changed={manifest}\n");
        let read = package_json
            .is_some()
            .then_some(&package_json_path)
            .into_iter()
            .chain(&generated.read_files);
        lines.extend(
            read.map(|file| format!("cargo::rerun-if-changed={}\n", file.display())),
        );
        lines.extend(
            generated
                .diagnostics
                .iter()
                .map(|diagnostic| format!("cargo::warning={manifest}: {diagnostic}\n")),
        );
        Ok((path, lines))
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "a failed setup step should fail the test"
)]
mod tests {
    use super::Builder;

    #[test]
    fn writes_into_out_dir_and_lists_read_files() {
        let out =
            std::env::temp_dir().join(format!("sofi-builder-{}", std::process::id()));
        std::fs::create_dir_all(&out).unwrap();
        let (path, lines) = Builder::new("tests/fixtures/named.json")
            .package("tests/fixtures/named")
            .out_dir(&out)
            .out_file("named.rs")
            .generate()
            .unwrap();
        assert_eq!(path, out.join("named.rs"));
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("pub struct")
        );
        assert!(
            lines.starts_with("cargo::rerun-if-changed=tests/fixtures/named.json\n"),
            "{lines}"
        );
        assert!(
            lines
                .lines()
                .any(|line| line.starts_with("cargo::rerun-if-changed=")
                    && line.ends_with(".d.ts")),
            "{lines}"
        );
        drop(std::fs::remove_dir_all(&out));
    }
}
