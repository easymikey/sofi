//! End-to-end tests for `sofi build` and `sofi::cli_build`.

#[cfg(test)]
mod tests {
    use std::{fs, path::Path, process::Command};

    use sofi::cli_build::CliBuildError;

    use crate::{
        support::{TestResult, stderr, stdout},
        sync_and_bundle::{copy_dir_all, find_bundle_file, fixture},
    };

    fn write_project(root: &Path) -> TestResult {
        copy_dir_all(&fixture("sync-kit"), &root.join("kit"))?;
        fs::create_dir(root.join("src"))?;
        fs::write(
            root.join("Cargo.toml"),
            "[package.metadata.sofi.build]\nmodule='bindings.rs'\n[package.metadata.sofi.dependencies]\n'@acme/kit'={path='kit', output='src/ui.rs', backend='maud', strip-prefix='x-', assets=['dist/theme.css']}\n",
        )?;
        fs::write(root.join("src/fragment.rs"), "fn fragment() { Button::new(); }")?;
        Ok(())
    }

    #[test]
    fn sofi_build_syncs_bundle_and_emits_cargo_rerun_directives() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        let out = tmp.path().join("out");
        let home = tmp.path().join("home");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&home).unwrap();
        write_project(&root).unwrap();

        let output = Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(["build", "--workspace"])
            .arg(&root)
            .arg("--out-dir")
            .arg(&out)
            .arg("--emit-cargo-rerun")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", &home)
            .output()
            .unwrap();

        assert!(output.status.success(), "{}", stderr(&output));
        assert!(out.join("bindings.rs").is_file());
        let bundle = find_bundle_file(&out.join("sofi-assets")).expect("bundle js");
        let bundle_js = fs::read_to_string(bundle).unwrap();
        assert!(bundle_js.contains("x-button"), "{bundle_js}");
        assert!(!bundle_js.contains("x-card"), "{bundle_js}");

        let out_text = stdout(&output);
        assert!(out_text.contains("cargo:rerun-if-env-changed=XDG_CACHE_HOME\n"), "{out_text}");
        assert!(out_text.contains("cargo:rerun-if-env-changed=HOME\n"), "{out_text}");
        assert!(out_text.contains("cargo:rerun-if-env-changed=LOCALAPPDATA\n"), "{out_text}");
        let canonical_root = fs::canonicalize(&root).unwrap();
        assert!(
            out_text.contains(&format!(
                "cargo:rerun-if-changed={}\n",
                canonical_root.join("Cargo.toml").display()
            )),
            "{out_text}"
        );
        assert!(
            out_text.contains(&format!(
                "cargo:rerun-if-changed={}\n",
                canonical_root.join("src").display()
            )),
            "{out_text}"
        );
    }

    #[test]
    fn sofi_build_defaults_workspace_and_out_dir_and_omits_rerun_without_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        let out = tmp.path().join("out");
        let home = tmp.path().join("home");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&home).unwrap();
        write_project(&root).unwrap();

        let output = Command::new(env!("CARGO_BIN_EXE_sofi"))
            .arg("build")
            .current_dir(&root)
            .env("OUT_DIR", &out)
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", &home)
            .output()
            .unwrap();

        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(stdout(&output), "");
        assert!(out.join("bindings.rs").is_file());
    }

    #[test]
    fn sofi_build_fails_when_out_dir_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_project(root).unwrap();

        let output = Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(["build", "--workspace"])
            .arg(root)
            .env_remove("OUT_DIR")
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains("OUT_DIR"), "{}", stderr(&output));
    }

    #[test]
    fn cli_build_sync_out_dir_end_to_end_with_sofi_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        let out = tmp.path().join("out");
        let home = tmp.path().join("home");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&home).unwrap();
        write_project(&root).unwrap();

        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--ignored", "cli_build::tests::run_sync_out_dir_child"])
            .current_dir(&root)
            .env("OUT_DIR", &out)
            .env("SOFI_BIN", env!("CARGO_BIN_EXE_sofi"))
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", &home)
            .output()
            .unwrap();

        assert!(output.status.success(), "{}", stderr(&output));
        assert!(out.join("bindings.rs").is_file());
        let out_text = stdout(&output);
        assert!(out_text.contains("cargo:rerun-if-env-changed=XDG_CACHE_HOME\n"), "{out_text}");
        assert!(out_text.contains("cargo:rerun-if-changed="), "{out_text}");
    }

    #[test]
    #[ignore = "invoked by cli_build_sync_out_dir_end_to_end_with_sofi_binary"]
    fn run_sync_out_dir_child() {
        sofi::cli_build::sync_out_dir(Path::new(".")).unwrap();
    }

    #[test]
    fn cli_build_sync_out_dir_surfaces_sofi_build_failures() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("bad-app");
        let out = tmp.path().join("out");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("sofi.toml"), "invalid = [").unwrap();

        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--ignored", "cli_build::tests::run_sync_out_dir_fail_child"])
            .current_dir(&root)
            .env("OUT_DIR", &out)
            .env("SOFI_BIN", env!("CARGO_BIN_EXE_sofi"))
            .output()
            .unwrap();

        assert!(output.status.success(), "{}", stderr(&output));
    }

    #[test]
    #[ignore = "invoked by cli_build_sync_out_dir_surfaces_sofi_build_failures"]
    fn run_sync_out_dir_fail_child() {
        let err = sofi::cli_build::sync_out_dir(Path::new(".")).unwrap_err();
        assert!(matches!(err, CliBuildError::Failed { .. }), "{err}");
        assert!(err.to_string().contains("build failed"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn cli_build_sync_out_dir_passes_expected_flags_and_forwards_stdout() {
        use std::os::unix::fs::PermissionsExt as _;

        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("out");
        let fake_bin = tmp.path().join("fake-sofi");
        fs::write(
            &fake_bin,
            "#!/bin/sh\nprintf 'args:%s\\n' \"$*\"\nprintf 'cargo:rerun-if-changed=sofi.toml\\n'\n",
        )
        .unwrap();
        fs::set_permissions(&fake_bin, fs::Permissions::from_mode(0o700)).unwrap();

        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--ignored", "cli_build::tests::run_sync_out_dir_child"])
            .current_dir(tmp.path())
            .env("OUT_DIR", &out)
            .env("SOFI_BIN", &fake_bin)
            .output()
            .unwrap();

        assert!(output.status.success(), "{}", stderr(&output));
        let forwarded = stdout(&output);
        assert!(
            forwarded.contains(&format!(
                "args:build --workspace . --out-dir {} --emit-cargo-rerun",
                out.display()
            )),
            "{forwarded}"
        );
        assert!(forwarded.contains("cargo:rerun-if-changed=sofi.toml"), "{forwarded}");
    }
}
