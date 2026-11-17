//! A library from a registry, named in `[dependencies]` and held by `[pins]`,
//! generates what the same library on disk generates once `sofi fetch` has
//! filled the cache.

use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use crate::support::{KIT, MiniRegistry};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn ui_kit() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ui-kit")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

/// `sofi <command>` in `dir` with the cache `dir/cache` and an empty home.
fn sofi(dir: &Path, command: &str, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg(command)
        .args(args)
        .arg("--cache")
        .arg(dir.join("cache"))
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .output()
}

/// The `[pins]` of the `sofi.toml` that `sofi add` writes for the kit `^1.1.0`
/// on `registry`: (name, version, integrity) each.
fn pins_of(registry: &MiniRegistry) -> TestResult<Vec<(String, String, String)>> {
    let added = registry.add(&[&format!("{KIT}@^1.1.0")], None)?;
    let table: toml::Table =
        std::fs::read_to_string(added.project.path().join("sofi.toml"))?.parse()?;
    Ok(table
        .get("pins")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flatten()
        .filter_map(|(name, pin)| {
            Some((
                name.clone(),
                pin.get("version")?.as_str()?.to_owned(),
                pin.get("integrity")?.as_str()?.to_owned(),
            ))
        })
        .collect())
}

fn pins_text(pins: &[(String, String, String)]) -> String {
    pins.iter()
        .map(|(name, version, integrity)| {
            format!("{name:?} = {{ version = {version:?}, integrity = {integrity:?} }}\n")
        })
        .collect::<Vec<_>>()
        .concat()
}

/// A project whose `sofi.toml` depends on the kit `^1.1.0` and holds `pins`,
/// and whose `.npmrc` routes every package to `registry`.
fn project(registry: Option<&MiniRegistry>, pins: &str) -> TestResult<tempfile::TempDir> {
    let tmp = tempfile::tempdir()?;
    std::fs::write(
        tmp.path().join("sofi.toml"),
        format!(
            "[dependencies]\n{KIT:?} = {{ version = \"^1.1.0\", backend = \"maud\", output = \"src/ui.rs\" }}\n\n[pins]\n{pins}"
        ),
    )?;
    registry.iter().try_for_each(|registry| {
        std::fs::write(tmp.path().join(".npmrc"), format!("registry={}\n", registry.url))
    })?;
    Ok(tmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines of the file `sofi gen` wrote in `dir`, without what the comparison ignores.
    fn body(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("src/ui.rs"))
            .unwrap()
            .lines()
            .skip(1)
            .filter(|line| !line.starts_with("pub const IMPORT_MAP"))
            .map(|line| line.replace("@sofi-fixtures/ui-kit", KIT))
            .collect::<Vec<String>>()
    }

    #[test]
    fn a_registry_dependency_generates_what_the_library_on_disk_generates() {
        // given pins of the kit's tree and a registry serving it
        let registry = MiniRegistry::start(None).unwrap();
        let project = project(Some(&registry), &pins_text(&pins_of(&registry).unwrap())).unwrap();

        // when sofi fetch fills the cache and sofi gen runs
        let fetched = sofi(project.path(), "fetch", &[]).unwrap();
        let generated = sofi(project.path(), "gen", &[]).unwrap();
        let by_flag = tempfile::tempdir().unwrap();
        let flagged = Command::new(env!("CARGO_BIN_EXE_sofi"))
            .arg("gen")
            .arg(ui_kit().join("dist/custom-elements.json"))
            .args(["-o", "src/ui.rs", "--backend", "maud", "--cache"])
            .arg(project.path().join("cache"))
            .current_dir(by_flag.path())
            .output()
            .unwrap();

        // then the output equals the one of the library read from disk, but for
        // the header that names the manifest and the import map, which names the
        // tree; the fixture library is renamed to the registry's name
        assert!(fetched.status.success(), "{}", stderr(&fetched));
        assert!(generated.status.success(), "{}", stderr(&generated));
        assert!(flagged.status.success(), "{}", stderr(&flagged));
        let (registry_body, disk_body) = (body(project.path()), body(by_flag.path()));
        let first = registry_body.iter().zip(&disk_body).find(|(a, b)| a != b);
        assert_eq!(first, None);
        assert_eq!(registry_body.len(), disk_body.len());
    }

    #[test]
    fn a_tarball_that_does_not_match_its_pin_is_refused_and_not_installed() {
        // given a pin of the kit whose integrity is that of another package
        let registry = MiniRegistry::start(None).unwrap();
        let pins = pins_of(&registry).unwrap();
        let lit = pins
            .iter()
            .find(|(name, ..)| name == "lit")
            .map(|(.., integrity)| integrity.as_str())
            .ok_or("lit is not pinned")
            .unwrap();
        let project = project(
            Some(&registry),
            &format!("{KIT:?} = {{ version = \"1.1.0\", integrity = {lit:?} }}\n"),
        )
        .unwrap();

        let lit_path = lit.parse::<sofi_core::package::Integrity>().unwrap().cache_path();

        // when sofi fetch runs
        let fetched = sofi(project.path(), "fetch", &[]).unwrap();

        // then it fails naming the package and the cache holds nothing of it
        let text = stderr(&fetched);
        assert_eq!(fetched.status.code(), Some(2), "{text}");
        assert!(
            text.contains(
                "  × cannot download @acme/ui-kit@1.1.0\n  ╰─▶   × the tarball does not match its pinned integrity\n"
            ),
            "{text}"
        );
        assert!(!project.path().join("cache/npm").join(lit_path).exists());
    }

    #[test]
    fn a_cached_pin_generates_without_any_registry() {
        // given the kit's tree in the cache, and a project that has no registry
        let registry = MiniRegistry::start(None).unwrap();
        let pins = pins_text(&pins_of(&registry).unwrap());
        let project = project(Some(&registry), &pins).unwrap();
        let fetched = sofi(project.path(), "fetch", &[]).unwrap();
        std::fs::write(project.path().join(".npmrc"), "registry=http://127.0.0.1:1\n").unwrap();

        // when sofi gen and sofi fetch run
        let generated = sofi(project.path(), "gen", &[]).unwrap();
        let again = sofi(project.path(), "fetch", &[]).unwrap();

        // then both succeed without reaching the registry
        assert!(fetched.status.success(), "{}", stderr(&fetched));
        assert!(generated.status.success(), "{}", stderr(&generated));
        assert!(again.status.success(), "{}", stderr(&again));
        assert!(project.path().join("src/ui.rs").is_file());
    }

    #[test]
    fn a_registry_dependency_without_a_pin_says_how_to_pin_it() {
        // given a dependency with a version and no pins
        let project = project(None, "").unwrap();

        // when sofi gen runs
        let output = sofi(project.path(), "gen", &[]).unwrap();

        // then the problem names the dependency and the command that pins it
        let text = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{text}");
        assert!(text.contains(KIT) && text.contains("  help: run sofi update"), "{text}");
    }

    #[test]
    fn a_pin_outside_the_range_is_a_problem() {
        // given a pin of 2.0.0 for a dependency on ^1.1.0
        let project = project(
            None,
            &format!("{KIT:?} = {{ version = \"2.0.0\", integrity = \"sha512-eA==\" }}\n"),
        )
        .unwrap();

        // when sofi gen runs
        let output = sofi(project.path(), "gen", &[]).unwrap();

        // then the problem names the pin and the range
        let text = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{text}");
        assert!(text.contains("2.0.0") && text.contains("^1.1.0"), "{text}");
    }

    #[test]
    fn a_pin_missing_from_the_cache_says_to_fetch() {
        // given a pin whose package was never fetched
        let project = project(
            None,
            &format!("{KIT:?} = {{ version = \"1.1.0\", integrity = \"sha512-eA==\" }}\n"),
        )
        .unwrap();

        // when sofi gen runs
        let output = sofi(project.path(), "gen", &[]).unwrap();

        // then the problem says to run sofi fetch, and nothing is written
        let text = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{text}");
        assert!(text.contains("sofi fetch"), "{text}");
        assert!(!project.path().join("src/ui.rs").exists());
    }
}
