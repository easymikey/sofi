//! A package without `customElements` (the fixture `lit`) is a script
//! dependency: `sofi add` pins it as a bare range, `sofi gen` skips it and
//! `sofi vendor` copies it.

use std::process::{Command, Output};

use crate::support::MiniRegistry;

/// `sofi <args>` in `dir` with the cache `dir/cache` and an empty home.
fn sofi(dir: &std::path::Path, args: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .args(args)
        .arg("--cache")
        .arg(dir.join("cache"))
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .output()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_dependency_is_pinned_skipped_by_gen_and_vendored() {
        // given lit added from a registry
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&["lit"], None).unwrap();
        let dir = added.project.path();
        assert!(added.status.success(), "{}", text(&added.stderr));

        // then the entry is a bare range with no output, and the add says so
        let config = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        assert!(config.contains("lit = \"^3.3.1\""), "{config}");
        assert!(!config.contains("output"), "{config}");
        assert!(text(&added.stdout).contains("pinned for vendoring, no Rust generated"));

        // when gen and gen --check run, they succeed and write nothing
        let generated = sofi(dir, &["gen"]).unwrap();
        let checked = sofi(dir, &["gen", "--check"]).unwrap();
        assert!(generated.status.success(), "{}", text(&generated.stderr));
        assert!(checked.status.success(), "{}", text(&checked.stderr));
        assert!(!dir.join("src").exists());

        // and vendor copies the pinned package
        let vendored = sofi(dir, &["vendor", "out"]).unwrap();
        assert!(vendored.status.success(), "{}", text(&vendored.stderr));
        assert!(dir.join("out/lit@3.3.1/package.json").is_file());

        // while a code flag on it is refused with a help line
        let refused = sofi(dir, &["add", "lit", "--output", "src/lit.rs"]).unwrap();
        assert!(!refused.status.success());
        let said = text(&refused.stderr);
        assert!(said.contains("× lit has no customElements"), "{said}");
        assert!(said.contains("help: drop --backend and --output"), "{said}");
    }

    #[test]
    fn vendor_skips_a_type_only_package_and_keeps_its_pin() {
        // given lit and a declarations-only package pinned from a registry
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&["lit", "@types/acme-tiny"], None).unwrap();
        let dir = added.project.path();
        assert!(added.status.success(), "{}", text(&added.stderr));

        // when vendor runs
        let vendored = sofi(dir, &["vendor", "out"]).unwrap();
        assert!(vendored.status.success(), "{}", text(&vendored.stderr));

        // then lit is copied, the declarations are not, and the summary says so once
        assert!(dir.join("out/lit@3.3.1/index.js").is_file());
        assert!(!dir.join("out/@types").exists());
        let said = text(&vendored.stdout);
        assert_eq!(said.matches("skipped 1 type-only package").count(), 1, "{said}");
        assert!(said.contains("lit@3.3.1: 2 files written"), "{said}");

        // and the pin stays for the resolver
        let config = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        assert!(config.contains("\"@types/acme-tiny\" = { version = \"1.0.0\""), "{config}");
    }
}
