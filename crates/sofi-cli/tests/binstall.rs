#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use toml_edit::DocumentMut;

    fn read_repo_file(relative: &str) -> String {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        fs::read_to_string(root.join(relative)).unwrap()
    }

    fn archive_extension(pkg_fmt: &str) -> &'static str {
        match pkg_fmt {
            "tgz" => "tar.gz",
            "zip" => "zip",
            other => panic!("unsupported binstall pkg-fmt: {other}"),
        }
    }

    fn assert_matrix_target(workflow: &str, target: &str, ext: &str) {
        assert!(
            workflow.contains(&format!("target: {target}")),
            "release workflow missing target {target}"
        );
        assert!(
            workflow.contains(&format!("archive: {ext}")),
            "release workflow missing archive format {ext} for {target}"
        );
    }

    #[test]
    fn binstall_metadata_matches_release_workflow() {
        let cli_manifest: DocumentMut =
            read_repo_file("crates/sofi-cli/Cargo.toml").parse().unwrap();
        let root_manifest: DocumentMut = read_repo_file("Cargo.toml").parse().unwrap();
        let release_workflow = read_repo_file(".github/workflows/release.yml");

        let repo = root_manifest["workspace"]["package"]["repository"].as_str().unwrap();
        assert!(repo.starts_with("https://github.com/"), "unexpected repository URL: {repo}");

        let bin_name = cli_manifest["bin"][0]["name"].as_str().unwrap();
        assert_eq!(bin_name, "sofi");

        let binstall = &cli_manifest["package"]["metadata"]["binstall"];
        let pkg_url = binstall["pkg-url"].as_str().unwrap();
        let bin_dir = binstall["bin-dir"].as_str().unwrap();
        let default_fmt = binstall["pkg-fmt"].as_str().unwrap();
        assert_eq!(default_fmt, "tgz");

        let windows_target = "x86_64-pc-windows-msvc";
        let windows_fmt = binstall["overrides"][windows_target]["pkg-fmt"].as_str().unwrap();
        assert_eq!(windows_fmt, "zip");

        let url_suffix = pkg_url
            .strip_prefix("{ repo }/releases/download/v{ version }/")
            .expect("pkg-url must point to versioned GitHub release assets");
        let archive_stem = url_suffix
            .strip_suffix(".{ archive-format }")
            .expect("pkg-url must end with .{ archive-format }");
        let bin_dir_prefix = bin_dir
            .strip_suffix("/{ bin }{ binary-ext }")
            .expect("bin-dir must end with /{ bin }{ binary-ext }");

        assert_eq!(archive_stem, bin_dir_prefix);
        assert_eq!(archive_stem, "sofi-v{ version }-{ target }");

        let default_ext = archive_extension(default_fmt);
        let windows_ext = archive_extension(windows_fmt);
        assert_matrix_target(&release_workflow, "x86_64-unknown-linux-gnu", default_ext);
        assert_matrix_target(&release_workflow, "x86_64-unknown-linux-musl", default_ext);
        assert_matrix_target(&release_workflow, "aarch64-unknown-linux-gnu", default_ext);
        assert_matrix_target(&release_workflow, "x86_64-apple-darwin", default_ext);
        assert_matrix_target(&release_workflow, "aarch64-apple-darwin", default_ext);
        assert_matrix_target(&release_workflow, windows_target, windows_ext);

        assert!(release_workflow.contains("dir=\"sofi-v${version}-${{ matrix.target }}\""));
        assert!(release_workflow.contains("tar -C dist -czf \"${dir}.tar.gz\" \"${dir}\""));
        assert!(
            release_workflow
                .contains("cp \"target/${{ matrix.target }}/release/sofi\" \"dist/${dir}/sofi\"")
        );
        assert!(release_workflow.contains("$dir = \"sofi-v$version-${{ matrix.target }}\""));
        assert!(
            release_workflow
                .contains("Compress-Archive -Path \"dist/$dir\" -DestinationPath \"$dir.zip\"")
        );
        assert!(
            release_workflow.contains(
                "\"target/${{ matrix.target }}/release/sofi.exe\" \"dist/$dir/sofi.exe\""
            )
        );
        assert!(release_workflow.contains("SHA256SUMS"));
    }
}
