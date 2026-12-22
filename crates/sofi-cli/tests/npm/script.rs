use std::process::{Command, Output};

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
    use crate::{
        npm::script::{sofi, text},
        support::MiniRegistry,
    };

    #[test]
    fn a_script_dependency_is_pinned_skipped_by_gen_and_vendored() {
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&["lit"], None).unwrap();
        let dir = added.project.path();
        assert!(added.status.success(), "{}", text(&added.stderr));

        let config = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        assert!(config.contains("lit = \"^3.3.1\""), "{config}");
        assert!(!config.contains("output"), "{config}");
        assert!(text(&added.stdout).contains("pinned for vendoring, no Rust generated"));

        let generated = sofi(dir, &["gen"]).unwrap();
        let checked = sofi(dir, &["gen", "--check"]).unwrap();
        assert!(generated.status.success(), "{}", text(&generated.stderr));
        assert!(checked.status.success(), "{}", text(&checked.stderr));
        assert!(!dir.join("src").exists());

        let vendored = sofi(dir, &["vendor", "out"]).unwrap();
        assert!(vendored.status.success(), "{}", text(&vendored.stderr));
        assert!(dir.join("out/lit@3.3.1/package.json").is_file());

        let refused = sofi(dir, &["add", "lit", "--output", "src/lit.rs"]).unwrap();
        assert!(!refused.status.success());
        let stderr = text(&refused.stderr);
        assert!(stderr.contains("× lit has no customElements"), "{stderr}");
        assert!(stderr.contains("help: drop --backend and --output"), "{stderr}");
    }

    #[test]
    fn vendor_skips_a_type_only_package_and_keeps_its_pin() {
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&["lit", "@types/acme-tiny"], None).unwrap();
        let dir = added.project.path();
        assert!(added.status.success(), "{}", text(&added.stderr));

        let vendored = sofi(dir, &["vendor", "out"]).unwrap();
        assert!(vendored.status.success(), "{}", text(&vendored.stderr));

        assert!(dir.join("out/lit@3.3.1/index.js").is_file());
        assert!(!dir.join("out/@types").exists());
        let stdout = text(&vendored.stdout);
        assert_eq!(stdout.matches("skipped 1 type-only package").count(), 1, "{stdout}");
        assert!(stdout.contains("lit@3.3.1: 2 files written"), "{stdout}");

        let config = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        assert!(config.contains("\"@types/acme-tiny\" = { version = \"1.0.0\""), "{config}");
    }
}
