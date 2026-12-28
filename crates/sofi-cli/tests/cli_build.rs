//! End-to-end tests for `sofi build` and `sofi::cli_build`.

#[cfg(test)]
mod tests {
    use std::{fs, path::Path, process::Command};

    use rstest::rstest;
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
        assert!(!out_text.contains("cargo:rerun-if-env-changed=HOME\n"), "{out_text}");
        assert!(!out_text.contains("cargo:rerun-if-env-changed=LOCALAPPDATA\n"), "{out_text}");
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

    fn build_with_warnings(root: &Path, out: &Path, args: &[&str]) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(["build", "--emit-cargo-rerun"])
            .args(args)
            .current_dir(root)
            .env("OUT_DIR", out)
            .env("SOFI_BUILD_VERSION", "0.0.1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let directives = stdout(&output);
        assert!(directives.contains("cargo:warning=[SOFI0701]"), "{directives}");
        assert!(directives.contains("differs from CLI generator"), "{directives}");
        let module = fs::read_to_string(out.join("bindings.rs")).unwrap();
        assert_eq!(module.contains("fn assets_router"), args.contains(&"--axum"));
        directives
    }

    #[test]
    fn changing_modes_invalidates_the_bundle_and_warnings_survive_reuse() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        let out = tmp.path().join("out");
        fs::create_dir(&root).unwrap();
        write_project(&root).unwrap();
        fs::write(root.join("src/fragment.rs"), "fn page() { html! { other-notice {} } }").unwrap();
        let root = fs::canonicalize(&root).unwrap();
        let run = |args: &[&str]| build_with_warnings(&root, &out, args);
        let watch = |path: &Path| format!("cargo:rerun-if-changed={}\n", path.display());
        let templates = root.join("templates");
        let cold = run(&[]);
        assert!(!cold.contains(&watch(&templates)));
        assert!(cold.contains(&watch(&root)));
        assert_eq!(run(&[]), cold);
        fs::create_dir(&templates).unwrap();
        let axum = run(&["--axum"]);
        assert!(axum.contains(&watch(&templates)));
        assert!(!axum.contains(&watch(&root)));
        assert_eq!(run(&[]), axum);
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
            .args(["--exact", "--ignored", "cli_build::tests::run_sync_out_dir_axum_child"])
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
        assert!(out_text.contains("cargo:rerun-if-env-changed=SOFI_BIN\n"), "{out_text}");
        assert!(
            out_text.contains(&format!("cargo:rerun-if-changed={}\n", env!("CARGO_BIN_EXE_sofi"))),
            "{out_text}"
        );
        assert!(fs::read_to_string(out.join("bindings.rs")).unwrap().contains("fn assets_router"));
    }

    #[test]
    #[ignore = "invoked by cli_build_sync_out_dir_end_to_end_with_sofi_binary"]
    fn run_sync_out_dir_axum_child() {
        sofi::cli_build::sync_out_dir_axum(Path::new(".")).unwrap();
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "invoked by cli_build_sync_out_dir_passes_expected_flags_and_forwards_stdout"]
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

    fn append_tar_file(
        builder: &mut tar::Builder<flate2::write::GzEncoder<Vec<u8>>>,
        path: &str,
        data: &[u8],
    ) -> TestResult {
        let mut header = tar::Header::new_gnu();
        header.set_size(u64::try_from(data.len())?);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        builder.append_data(&mut header, path, data)?;
        Ok(())
    }

    fn tokens_tarball() -> TestResult<(Vec<u8>, String)> {
        use sha2::Digest as _;

        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut builder = tar::Builder::new(gzip);
        append_tar_file(
            &mut builder,
            "package/package.json",
            br#"{"name":"@acme/tokens","version":"1.0.0","style":"tokens.css"}"#,
        )?;
        append_tar_file(&mut builder, "package/tokens.css", b":root { --brand: #000; }\n")?;
        let bytes = builder.into_inner()?.finish()?;
        let integrity =
            format!("sha512-{}", data_encoding::BASE64.encode(&sha2::Sha512::digest(&bytes)));
        Ok((bytes, integrity))
    }

    fn serve_tokens_registry() -> TestResult<(String, String)> {
        let (tarball, integrity) = tokens_tarball()?;
        let lock_integrity = integrity.clone();
        let url = sofi_test_common::serve_registry(move |base, path, _| match path {
            "/@acme%2ftokens" | "/@acme%2Ftokens" => (
                "200 OK",
                serde_json::json!({
                    "name": "@acme/tokens",
                    "dist-tags": { "latest": "1.0.0" },
                    "versions": {
                        "1.0.0": {
                            "name": "@acme/tokens",
                            "version": "1.0.0",
                            "dependencies": {},
                            "dist": {
                                "tarball": format!("{base}/tarballs/tokens-1.0.0.tgz"),
                                "integrity": integrity
                            }
                        }
                    }
                })
                .to_string()
                .into_bytes(),
            ),
            "/tarballs/tokens-1.0.0.tgz" => ("200 OK", tarball.clone()),
            _ => ("404 Not Found", Vec::new()),
        })?;
        Ok((url, lock_integrity))
    }

    fn write_pinned_tokens_project(root: &Path, registry: &str, integrity: &str) -> TestResult {
        fs::create_dir_all(root.join("src"))?;
        fs::write(
            root.join("Cargo.toml"),
            format!(
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n\
                 [package.metadata.sofi]\nregistry = {registry:?}\n\n\
                 [package.metadata.sofi.dependencies]\n\"@acme/tokens\" = \"1.0.0\"\n"
            ),
        )?;
        fs::write(
            root.join("sofi.lock"),
            format!(
                "[pins]\n\"@acme/tokens\" = {{ version = \"1.0.0\", integrity = {integrity:?} }}\n"
            ),
        )?;
        fs::write(root.join("src/lib.rs"), "")?;
        Ok(())
    }

    #[rstest]
    #[case::online(false, true)]
    #[case::offline_env(true, false)]
    fn build_fetches_missing_pins_unless_offline(#[case] offline: bool, #[case] succeeds: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        let out = tmp.path().join("out");
        let home = tmp.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let (registry, integrity) = serve_tokens_registry().unwrap();
        write_pinned_tokens_project(&root, &registry, &integrity).unwrap();

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sofi"));
        cmd.args(["build", "--workspace"])
            .arg(&root)
            .arg("--out-dir")
            .arg(&out)
            .arg("--axum")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", &home)
            .env_remove("CARGO_NET_OFFLINE");
        if offline {
            cmd.env("SOFI_OFFLINE", "1");
        } else {
            cmd.env_remove("SOFI_OFFLINE");
        }
        let output = cmd.output().unwrap();

        assert_eq!(output.status.success(), succeeds, "{}", stderr(&output));
        if succeeds {
            assert!(stdout(&output).is_empty(), "{}", stdout(&output));
            assert!(out.join("ui.rs").is_file());
        } else {
            assert!(stderr(&output).contains("SOFI0109"), "{}", stderr(&output));
        }
    }

    #[test]
    fn sync_used_bundle_axum_auto_fetches_missing_pins_via_sofi_bin() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        let out = tmp.path().join("out");
        let home = tmp.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let (registry, integrity) = serve_tokens_registry().unwrap();
        write_pinned_tokens_project(&root, &registry, &integrity).unwrap();

        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--ignored", "cli_build::tests::run_sync_used_bundle_axum_child"])
            .env("CARGO_MANIFEST_DIR", &root)
            .env("OUT_DIR", &out)
            .env("SOFI_BIN", env!("CARGO_BIN_EXE_sofi"))
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", &home)
            .env_remove("SOFI_OFFLINE")
            .env_remove("CARGO_NET_OFFLINE")
            .output()
            .unwrap();

        assert!(output.status.success(), "{}", stderr(&output));
        assert!(out.join("ui.rs").is_file());
    }

    #[test]
    #[ignore = "invoked by sync_used_bundle_axum_auto_fetches_missing_pins_via_sofi_bin"]
    fn run_sync_used_bundle_axum_child() {
        sofi::build::sync_used_bundle_axum().unwrap();
    }

    #[test]
    fn emit_axum_bundle_requires_out_dir() {
        let temp = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "--ignored",
                "cli_build::tests::run_emit_axum_bundle_missing_out_dir",
            ])
            .env_remove("OUT_DIR")
            .current_dir(temp.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
    }

    #[test]
    #[ignore = "invoked by emit_axum_bundle_requires_out_dir"]
    fn run_emit_axum_bundle_missing_out_dir() {
        let err = sofi::build::emit_axum_bundle(Path::new(".")).unwrap_err();
        assert!(matches!(err, sofi::build::BuildError::Environment("OUT_DIR")), "{err}");
    }
}
