#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::Path,
        process::{Command, Output},
    };

    use rstest::{fixture, rstest};

    use crate::support::{MiniRegistry, stderr, stdout};

    const SOURCE: &str = "@import \"theme.css\"; body { background: url(../img/bg.png) }\n";
    const ASSET: &str = "dist/app.65ee294b7a15.css";

    #[fixture]
    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("styles")).unwrap();
        fs::write(dir.path().join("styles/app.css"), SOURCE).unwrap();
        dir
    }

    fn css(root: &Path, out: &str, extra: &[&str]) -> Output {
        // Only the optional test executable is on PATH, not Node or package managers.
        Command::new(env!("CARGO_BIN_EXE_sofi"))
            .current_dir(root)
            .env("PATH", root)
            .args(["css", "styles/app.css", "--out-dir", out])
            .args(extra)
            .output()
            .unwrap()
    }

    fn generate(root: &Path) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sofi"))
            .current_dir(root)
            .args(["gen", "--cache", "cache"])
            .output()
            .unwrap()
    }

    fn configure_project(root: &Path, dependency: &str) {
        let kit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sync-kit");
        let config = format!(
            "[vendor]\ndir='vendor'\n[dependencies]\n'@acme/kit'={{path='{}',output='ui.rs'}}\n{dependency}\n",
            kit.display()
        );
        fs::write(root.join("sofi.toml"), config).unwrap();
    }

    fn run_with_cache(root: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sofi"))
            .current_dir(root)
            .args(args)
            .args(["--cache", "cache"])
            .output()
            .unwrap()
    }

    #[rstest]
    fn standalone_preserves_references_and_checks_the_final_file_without_writes(
        project: tempfile::TempDir,
    ) {
        let root = project.path();
        let missing = css(root, "dist", &["--check"]);
        assert_eq!(missing.status.code(), Some(1), "{}", stderr(&missing));
        assert!(!root.join("dist").exists());
        let written = css(root, "dist", &["--max-bytes", "61"]);
        assert!(written.status.success(), "{}", stderr(&written));
        assert!(stdout(&written).contains("61 bytes output"));
        assert_eq!(fs::read_dir(root.join("dist")).unwrap().count(), 1);
        let path = root.join(ASSET);
        assert_eq!(fs::read_to_string(&path).unwrap(), SOURCE);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        assert!(css(root, "dist", &["--check"]).status.success());
        assert!(css(root, "dist", &[]).status.success());
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
        fs::write(&path, "stale").unwrap();
        assert_eq!(css(root, "dist", &["--check"]).status.code(), Some(1));
        assert_eq!(fs::read_to_string(path).unwrap(), "stale");
    }

    #[rstest]
    fn ignores_project_config_and_never_fetches_remote_references(project: tempfile::TempDir) {
        let root = project.path();
        let server = MiniRegistry::start(None).unwrap();
        fs::write(root.join("sofi.toml"), "not valid TOML").unwrap();
        fs::write(root.join(".npmrc"), format!("registry={}\n", server.url)).unwrap();
        let source = format!(
            "@import url({0}/theme.css); body {{ background: url({0}/image.png) }}",
            server.url
        );
        fs::write(root.join("styles/app.css"), source).unwrap();
        let output = css(root, "dist", &[]);
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(server.authorizations().len(), 0);
    }

    #[rstest]
    fn rejects_unsafe_output_and_over_budget_before_creating_directories(
        project: tempfile::TempDir,
    ) {
        let root = project.path();
        assert_eq!(css(root, "dist/../other", &[]).status.code(), Some(2));
        let failed = css(root, "dist", &["--max-bytes", "60"]);
        assert_eq!(failed.status.code(), Some(2));
        assert!(stderr(&failed).contains("61 bytes"));
        assert!(stderr(&failed).contains("--max-bytes 60"));
        assert!(!root.join("dist").exists());
        assert!(!root.join("other").exists());
    }

    #[cfg(unix)]
    #[rstest]
    fn symlinks_are_refused_including_an_output_link_to_matching_bytes(project: tempfile::TempDir) {
        use std::os::unix::fs::symlink;
        let root = project.path();
        symlink("styles", root.join("redirect")).unwrap();
        assert_eq!(css(root, "redirect/nested", &[]).status.code(), Some(2));
        assert!(!root.join("styles/nested").exists());
        fs::create_dir(root.join("dist")).unwrap();
        symlink("../styles/app.css", root.join(ASSET)).unwrap();
        assert_eq!(css(root, "dist", &["--check"]).status.code(), Some(2));
        assert_eq!(css(root, "dist", &[]).status.code(), Some(2));
        fs::remove_file(root.join("styles/app.css")).unwrap();
        fs::write(root.join("real.css"), SOURCE).unwrap();
        symlink("../real.css", root.join("styles/app.css")).unwrap();
        assert_eq!(css(root, "safe", &[]).status.code(), Some(2));
        assert!(!root.join("safe").exists());
    }

    #[cfg(unix)]
    #[rstest]
    fn minification_is_explicit_and_both_hash_and_budget_use_stdout(project: tempfile::TempDir) {
        use std::os::unix::fs::PermissionsExt as _;
        let root = project.path();
        let missing = css(root, "dist", &["--minify"]);
        assert_eq!(missing.status.code(), Some(2));
        assert!(stderr(&missing).contains("lightningcss CLI on PATH"));
        let tool = root.join("lightningcss");
        fs::write(&tool, "#!/bin/sh\n[ \"$*\" = --minify ] || exit 3\nIFS= read -r line || exit 4\n[ \"$line\" = 'body { color: red; }' ] || exit 5\nprintf 'body{color:red}'\n").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        let failed = css(root, "dist", &["--minify"]);
        assert_eq!(failed.status.code(), Some(2));
        assert!(stderr(&failed).contains("lightningcss failed"));
        assert!(css(root, "plain", &[]).status.success());
        fs::write(root.join("styles/app.css"), "body { color: red; }\n").unwrap();
        let over = css(root, "dist", &["--minify", "--max-bytes", "14"]);
        assert_eq!(over.status.code(), Some(2));
        assert!(!root.join("dist").exists());
        let result = css(root, "dist", &["--minify", "--max-bytes", "15"]);
        assert!(result.status.success(), "{}", stderr(&result));
        assert!(stdout(&result).contains("21 bytes input, 15 bytes output"));
        assert_eq!(fs::read(root.join("dist/app.15c42ab7768d.css")).unwrap(), b"body{color:red}");
    }

    #[rstest]
    #[case::metadata("{", "app.css", "package.json")]
    #[case::version(r#"{"name":"styles","version":"invalid"}"#, "app.css", "package.json")]
    #[case::missing_file(r#"{"name":"styles"}"#, "missing.css", "missing.css")]
    #[case::missing_directory(r#"{"name":"styles"}"#, "missing", "missing")]
    fn gen_rejects_broken_local_stylesheets(
        project: tempfile::TempDir,
        #[case] json: &str,
        #[case] asset: &str,
        #[case] path: &str,
    ) {
        let root = project.path();
        configure_project(root, &format!("styles={{path='styles',assets=['{asset}']}}"));
        fs::write(root.join("styles/package.json"), json).unwrap();
        let output = generate(root);
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains(path), "{}", stderr(&output));
        assert!(!root.join("ui.rs").exists());
        drop(project);
    }

    #[rstest]
    fn gen_falls_back_only_for_absent_cache(project: tempfile::TempDir) {
        let root = project.path();
        let integrity = "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
        configure_project(
            root,
            &format!(
                "styles={{version='^1',assets=['app.css']}}\n[pins]\nstyles={{version='1.0.0',integrity='{integrity}'}}"
            ),
        );
        let cold = generate(root);
        assert!(cold.status.success(), "{}", stderr(&cold));
        let bytes = fs::read_to_string(root.join("ui.rs")).unwrap();
        assert!(bytes.contains("/vendor/styles@1.0.0/app.css"));
        let pkg = root
            .join("cache/npm")
            .join(integrity.parse::<sofi_core::integrity::Integrity>().unwrap().cache_path());
        fs::create_dir_all(pkg.parent().unwrap()).unwrap();
        fs::write(pkg, "not a directory").unwrap();
        let broken = generate(root);
        assert_eq!(broken.status.code(), Some(2), "{}", stderr(&broken));
        assert_eq!(fs::read_to_string(root.join("ui.rs")).unwrap(), bytes);
    }

    #[rstest]
    #[case::vendor(&["vendor", "--bundle"], "{")]
    #[case::sync(&["sync", "--offline", "--bundle"], "{")]
    #[case::unbundled(&["sync", "--offline"], "{}")]
    #[case::invalid_version(&["sync", "--offline", "--bundle"], r#"{"name":"@acme/helper","version":1}"#)]
    fn vendor_bundle_does_not_skip_an_unidentifiable_asset_package(
        project: tempfile::TempDir,
        #[case] args: &[&str],
        #[case] malformed: &str,
    ) {
        let root = project.path();
        configure_project(root, "'@acme/helper'={path='styles',assets=['app.css']}");
        let metadata = root.join("styles/package.json");
        let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sync-helper");
        fs::create_dir(root.join("styles/dist")).unwrap();
        fs::copy(helper.join("dist/cem.json"), root.join("styles/dist/cem.json")).unwrap();
        fs::copy(helper.join("dist/h.js"), root.join("styles/dist/h.js")).unwrap();
        let run = || run_with_cache(root, args);
        fs::write(&metadata, malformed).unwrap();
        let output = run();
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains("package.json"), "{}", stderr(&output));
        assert!(!root.join("vendor").exists());
        assert!(!root.join("ui.rs").exists());

        fs::copy(helper.join("package.json"), metadata).unwrap();
        let valid = run();
        assert!(valid.status.success(), "{}", stderr(&valid));
        assert_eq!(
            fs::read_to_string(root.join("vendor/@acme/helper@1.0.0/app.css")).unwrap(),
            SOURCE
        );
        drop(project);
    }
}
