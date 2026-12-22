use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use crate::support::{KIT, MiniRegistry, TestResult};

fn ui_kit() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/ui-kit")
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
    let table: toml_edit::DocumentMut =
        std::fs::read_to_string(added.project.path().join("sofi.toml"))?.parse()?;
    Ok(table
        .get("pins")
        .and_then(toml_edit::Item::as_table_like)
        .into_iter()
        .flat_map(|pins| pins.iter())
        .filter_map(|(name, pin)| {
            Some((
                name.to_owned(),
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
    use std::{path::Path, process::Command};

    use rstest::rstest;

    use crate::{
        npm::registry_dependency::{pins_of, pins_text, project, sofi, ui_kit},
        support::{KIT, MiniRegistry, stderr},
    };

    /// The lines of the file `sofi gen` wrote in `dir`, without what the comparison ignores.
    fn body(dir: &Path) -> Vec<String> {
        let pinned_kit = format!("{KIT}@1.1.0");
        std::fs::read_to_string(dir.join("src/ui.rs"))
            .unwrap()
            .lines()
            .skip(1)
            .filter(|line| !line.starts_with("pub const IMPORT_MAP"))
            .map(|line| normalize_fixture_line(line, &pinned_kit))
            .collect::<Vec<String>>()
    }

    fn normalize_fixture_line(line: &str, pinned_kit: &str) -> String {
        line.replace("@sofi-fixtures/ui-kit@0.0.0", pinned_kit)
            .replace("@sofi-fixtures/ui-kit", KIT)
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
            .args(["gen", "--manifest"])
            .arg(ui_kit().join("dist/custom-elements.json"))
            .args(["-o", "src/ui.rs", "--backend", "maud", "--cache"])
            .arg(project.path().join("cache"))
            .current_dir(by_flag.path())
            .output()
            .unwrap();

        // then the output equals the one of the library read from disk, but for
        // the header that names the manifest and the import map, which names the
        // tree; the fixture library is renamed to the registry's name and version
        assert!(fetched.status.success(), "{}", stderr(&fetched));
        assert!(generated.status.success(), "{}", stderr(&generated));
        assert!(flagged.status.success(), "{}", stderr(&flagged));
        let generated_ui = std::fs::read_to_string(project.path().join("src/ui.rs")).unwrap();
        let mut lines = generated_ui.lines();
        let header = lines.next().unwrap();
        let second = lines.next().unwrap();
        assert!(header.contains(&format!("{KIT}@1.1.0")), "{header}");
        assert!(!header.contains("sha512"), "{header}");
        assert!(!header.contains(&project.path().display().to_string()), "{header}");
        assert!(!second.starts_with("#!["));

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

        let lit_path = lit.parse::<sofi_core::integrity::Integrity>().unwrap().cache_path();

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

    #[rstest]
    #[case::without_a_pin_says_how_to_pin_it(
        None,
        String::new(),
        vec![KIT.to_owned(), "  help: run sofi update".to_owned()]
    )]
    #[case::outside_the_range(
        None,
        format!("{KIT:?} = {{ version = \"2.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }}\n"),
        vec!["2.0.0".to_owned(), "^1.1.0".to_owned()]
    )]
    #[case::missing_from_the_cache_says_to_fetch(
        None,
        format!("{KIT:?} = {{ version = \"1.1.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }}\n"),
        vec!["sofi fetch".to_owned()]
    )]
    fn gen_with_a_bad_pin_names_the_problem_and_writes_nothing(
        #[case] registry: Option<&MiniRegistry>,
        #[case] pins: String,
        #[case] expected: Vec<String>,
    ) {
        let project = project(registry, &pins).unwrap();

        let output = sofi(project.path(), "gen", &[]).unwrap();

        let text = stderr(&output);
        let missing =
            expected.iter().filter(|part| !text.contains(part.as_str())).collect::<Vec<_>>();
        assert_eq!(output.status.code(), Some(2), "{text}");
        assert_eq!(missing, Vec::<&String>::new(), "{text}");
        assert!(!project.path().join("src/ui.rs").exists());
    }
}
