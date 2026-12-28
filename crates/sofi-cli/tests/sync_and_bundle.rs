use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

use sofi_core::integrity::Integrity;

use crate::support::TestResult;

fn sofi_in(dir: &Path, args: &[&str]) -> TestResult<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_sofi")).args(args).current_dir(dir).output()?)
}

fn sofi_in_with_home(dir: &Path, home: &Path, args: &[&str]) -> TestResult<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_sofi"))
        .args(args)
        .current_dir(dir)
        .env("HOME", home)
        .env("XDG_CACHE_HOME", home)
        .output()?)
}

pub(crate) fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures").join(name)
}

pub(crate) fn copy_dir_all(src: &Path, dst: &Path) -> TestResult {
    std::fs::create_dir_all(dst)?;
    std::fs::read_dir(src)?.try_for_each(|entry| copy_entry(dst, &entry?))
}

fn copy_entry(dst: &Path, entry: &std::fs::DirEntry) -> TestResult {
    let target = dst.join(entry.file_name());
    if entry.file_type()?.is_dir() {
        return copy_dir_all(&entry.path(), &target);
    }
    let _: u64 = std::fs::copy(entry.path(), &target)?;
    Ok(())
}

fn enable_lit_dep(kit: &Path) -> TestResult {
    let pkg = std::fs::read_to_string(kit.join("package.json"))?;
    std::fs::write(
        kit.join("package.json"),
        pkg.replace(r#""dependencies": {}"#, r#""dependencies": {"lit": "3.3.1"}"#),
    )?;
    let button = std::fs::read_to_string(kit.join("dist/button.js"))?;
    std::fs::write(
        kit.join("dist/button.js"),
        format!("import {{ html }} from 'lit';\n{button}")
            .replace("'x-button-v1'", "html('x-button-v1')"),
    )?;
    Ok(())
}

pub(crate) fn setup_cached_lit(project: &Path) -> TestResult<String> {
    let integrity = crate::support::tarball_integrity("lit/lit-3.3.1.tgz")?.parse::<Integrity>()?;
    let pkg = project.join("cache/npm").join(integrity.cache_path());
    std::fs::create_dir_all(&pkg)?;
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"lit","version":"3.3.1","exports":{".":"./index.js"}}"#,
    )?;
    std::fs::write(pkg.join("index.js"), "export function html(s) { return s; }\n")?;
    Ok(integrity.to_string())
}

pub(crate) fn find_bundle_file(vendor_dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(vendor_dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| is_bundle_path(path))
}

fn is_bundle_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("bundle."))
        .and_then(|s| s.strip_suffix(".js"))
        .is_some()
}

pub(crate) fn find_css_bundle_file(vendor_dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(vendor_dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| is_css_bundle_path(path))
}

fn is_css_bundle_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("bundle."))
        .and_then(|s| s.strip_suffix(".css"))
        .is_some_and(|hash| hash.len() == 12 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;
    #[cfg(unix)]
    use std::process::Output;
    use std::{
        path::{Path, PathBuf},
        process::Command,
    };

    use sofi_core::integrity::Integrity;
    use sofi_test_common::fixture::{create_dir, read_text, write};

    use crate::{
        support::{stderr, stdout},
        sync_and_bundle::{
            copy_dir_all, enable_lit_dep, find_bundle_file, fixture, setup_cached_lit, sofi_in,
            sofi_in_with_home,
        },
    };

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::config_alias("alias/sofi.toml", "project/vendor")]
    #[case::vendor_alias("project/sofi.toml", "alias/vendor")]
    fn vendor_used_excludes_cli_output_across_aliases(#[case] config: &str, #[case] out: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let project = dir.join("project");
        copy_dir_all(&fixture("sync-kit"), &project.join("kit")).unwrap();
        std::os::unix::fs::symlink(&project, dir.join("alias")).unwrap();
        std::fs::write(
            project.join("sofi.toml"),
            r#"[dependencies]
"@acme/kit" = { path = "kit", output = "src/ui.rs" }
[pins]
"#,
        )
        .unwrap();
        std::fs::create_dir(project.join("vendor")).unwrap();
        std::fs::write(project.join("vendor/old.html"), "<x-unused>").unwrap();
        std::fs::write(project.join("index.html"), "<x-button>").unwrap();
        let result =
            sofi_in(dir, &["vendor", out, "--config", config, "--used", "--cache", "cache"])
                .unwrap();
        assert!(result.status.success(), "{}", stderr(&result));
        let dist = project.join("vendor/@acme/kit@1.0.0/dist");
        assert!(dist.join("button.js").is_file());
        assert!(!dist.join("unused.js").exists());
    }

    #[test]
    fn vendor_used_selects_modules_from_cargo_metadata_without_sofi_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        copy_dir_all(&fixture("sync-kit"), &dir.join("kit")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package.metadata.sofi.dependencies]\n\
             '@acme/kit' = { path = 'kit', output = 'src/ui.rs', backend = 'maud', strip-prefix = 'x-' }\n\
             [package.metadata.sofi.vendor]\ndir = 'public'\n",
        )
        .unwrap();
        std::fs::create_dir(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() { Button::new(); }").unwrap();

        let result = sofi_in(dir, &["vendor", "--used", "--cache", "cache"]).unwrap();
        assert!(result.status.success(), "{}", stderr(&result));
        let dist = dir.join("public/@acme/kit@1.0.0/dist");
        assert!(dist.join("button.js").is_file());
        assert!(!dist.join("unused.js").exists());
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::vendor(&["vendor", "--used"])]
    #[case::sync(&["sync", "--offline", "--used"])]
    #[case::check(&["sync", "--offline", "--used", "--check"])]
    fn boundary_used_does_not_publish_a_dangling_import(#[case] args: &[&str]) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        copy_dir_all(&fixture("sync-kit"), &kit).unwrap();
        write(
            dir.join("sofi.toml"),
            "[vendor]\ndir='vendor'\n[dependencies]\n'@acme/kit'={path='kit', output='ui.rs'}\n",
        )
        .unwrap();
        write(dir.join("index.html"), "<x-button>").unwrap();
        write(kit.join("dist/button.js"), "import './z-link.js';").unwrap();
        std::os::unix::fs::symlink("shared.js", kit.join("dist/z-link.js")).unwrap();

        let result = sofi_in(dir, args).unwrap();
        assert_eq!(result.status.code(), Some(2), "{}", stderr(&result));
        assert!(stderr(&result).contains("z-link.js"), "{}", stderr(&result));
        assert!(!dir.join("vendor").exists());
        assert!(!dir.join("ui.rs").exists());
    }

    #[test]
    fn vendor_used_keeps_both_import_routes_into_a_nested_library() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        let nested = kit.join("dist/nested");
        copy_dir_all(&fixture("sync-kit"), &kit).unwrap();
        copy_dir_all(&fixture("sync-helper"), &nested).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[dependencies]\n'@acme/kit' = { path = 'kit', output = 'src/ui.rs' }\n'@acme/helper' = { path = 'kit/dist/nested' }\n",
        )
        .unwrap();
        std::fs::write(dir.join("index.html"), "<x-button>").unwrap();
        std::fs::write(
            kit.join("dist/button.js"),
            "import './nested/dist/h.js'; import '@acme/helper/dist/h.js';",
        )
        .unwrap();
        std::fs::write(nested.join("dist/h.js"), "import './leaf.js';").unwrap();
        std::fs::write(nested.join("dist/leaf.js"), "export {};").unwrap();
        let run = sofi_in(dir, &["vendor", "vendor", "--used", "--cache", "cache"]).unwrap();
        assert!(run.status.success(), "{}", stderr(&run));
        let via_kit = dir.join("vendor/@acme/kit@1.0.0/dist/nested/dist");
        let via_helper = dir.join("vendor/@acme/helper@1.0.0/dist");
        assert!(via_kit.join("h.js").is_file());
        assert!(via_kit.join("leaf.js").is_file());
        assert!(via_helper.join("h.js").is_file());
        assert!(via_helper.join("leaf.js").is_file());
    }

    #[test]
    fn inline_edit_init_scaffolds_a_build_backend_in_cargo_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        copy_dir_all(&fixture("sync-kit"), &dir.join("kit")).unwrap();
        let cargo = dir.join("Cargo.toml");
        let package = "[package]\nname = 'app'\nversion = '0.1.0'\n";
        let metadata = "[package.metadata]\nsofi = { dependencies = {}, }\n";
        std::fs::write(&cargo, format!("{package}{metadata}")).unwrap();

        let result = sofi_in(
            dir,
            &[
                "init",
                "./kit",
                "--build-rs",
                "--backend",
                "maud",
                "--config",
                "Cargo.toml",
                "--cache",
                "cache",
            ],
        )
        .unwrap();
        assert!(result.status.success(), "{}", stderr(&result));
        let text = std::fs::read_to_string(&cargo).unwrap();
        let (_, config) = sofi_core::config::read_file(&cargo, &text).unwrap();
        assert_eq!(config.build.backend, Some(sofi_core::codegen::Backend::Maud));
        assert!(config.dependencies.contains_key("@acme/kit"));
        assert!(text.starts_with(package));
        assert!(dir.join("build.rs").is_file());
        assert!(!dir.join("sofi.toml").exists());
    }

    #[test]
    fn init_vendor_writes_vendor_config_and_vendor_reads_default_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        copy_dir_all(&fixture("sync-kit"), &kit).unwrap();
        let cache = dir.join("cache");

        // Without [vendor] and without <DIR>, `sofi vendor` fails with helpful diagnostic.
        std::fs::write(
            dir.join("sofi.toml"),
            "[dependencies]\n\"@acme/kit\" = { path = \"kit\" }\n[pins]\n",
        )
        .unwrap();
        let missing_dir = sofi_in(dir, &["vendor", "--cache", cache.to_str().unwrap()]).unwrap();
        assert_eq!(missing_dir.status.code(), Some(2));
        assert!(
            stderr(&missing_dir).contains("no vendor directory given"),
            "{}",
            stderr(&missing_dir)
        );
        assert!(stderr(&missing_dir).contains("set [vendor] dir ="), "{}", stderr(&missing_dir));

        // `sofi init --vendor public/vendor` writes `[vendor]` table and `sofi vendor` reads it.
        std::fs::remove_file(dir.join("sofi.toml")).unwrap();
        let init = sofi_in(
            dir,
            &["init", "./kit", "--vendor", "public/vendor", "--cache", cache.to_str().unwrap()],
        )
        .unwrap();
        assert!(init.status.success(), "{}", stderr(&init));
        let config = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        assert!(config.contains("[vendor]"), "{config}");
        assert!(config.contains("dir = \"public/vendor\""), "{config}");

        let vendor = sofi_in(dir, &["vendor", "--cache", cache.to_str().unwrap()]).unwrap();
        assert!(vendor.status.success(), "{}", stderr(&vendor));
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/button.js").is_file());
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/unused.js").is_file());
    }

    #[cfg(unix)]
    fn sync_used(dir: &Path, cache: &Path, extra: &[&str]) -> Output {
        let args = [&["sync", "--used"], extra, &["--cache", cache.to_str().unwrap()]].concat();
        sofi_in(dir, &args).unwrap()
    }

    #[cfg(unix)]
    fn assert_executable_source_vendors_as_0644(dir: &Path, kit: &Path, cache: &Path) {
        let source = kit.join("dist/button.js");
        std::fs::set_permissions(source, std::fs::Permissions::from_mode(0o755)).unwrap();
        let sync_out = sync_used(dir, cache, &[]);
        assert!(sync_out.status.success(), "{}", stderr(&sync_out));
        let vendored = dir.join("public/vendor/@acme/kit@1.0.0/dist/button.js");
        let mode = std::fs::metadata(vendored).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);
        let check_out = sync_used(dir, cache, &["--check"]);
        assert!(check_out.status.success(), "{}", stderr(&check_out));
    }

    #[test]
    fn used_keeps_components_on_incomplete_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        copy_dir_all(&fixture("sync-kit"), &root.join("kit")).unwrap();
        write(
            root.join("sofi.toml"),
            "[vendor]\ndir = 'public/vendor'\n[dependencies]\n'@acme/kit' = { path = 'kit', output = 'src/ui.rs' }\n",
        )
        .unwrap();
        create_dir(root.join("src")).unwrap();
        write(root.join("src/main.rs"), "use ui::XButton;").unwrap();
        write(root.join("src/page.rs"), b"use ui::XCard;\n\xff").unwrap();

        let sync = sofi_in(root, &["sync", "--used", "--offline", "--cache", "cache"]).unwrap();
        assert!(sync.status.success(), "{}", stderr(&sync));
        let bindings = read_text(root.join("src/ui.rs")).unwrap();
        assert!(bindings.contains("pub struct XCard"));
        assert!(bindings.contains("pub struct XUnused"));
        assert!(root.join("public/vendor/@acme/kit@1.0.0/dist/card.js").is_file());
    }

    #[test]
    fn used_prunes_unused_components_and_js_and_handles_zero_matches() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        copy_dir_all(&fixture("sync-kit"), &kit).unwrap();
        enable_lit_dep(&kit).unwrap();
        let lit_integrity = setup_cached_lit(dir).unwrap();
        let cache = dir.join("cache");

        std::fs::write(
            dir.join("sofi.toml"),
            format!(
                "[vendor]\n\
                 dir = \"public/vendor\"\n\
                 \n\
                 [dependencies]\n\
                 \"@acme/kit\" = {{ path = \"kit\", output = \"src/ui.rs\", assets = [\"dist/theme.css\"] }}\n\
                 \n\
                 [pins]\n\
                 lit = {{ version = \"3.3.1\", integrity = \"{lit_integrity}\" }}\n"
            ),
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("templates")).unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "// XUnused and <x-unused> in comments are ignored\n\
             use ui::XButton;\n\
             fn view() { let _ = html! { x-card { \"hi\" } }; }\n",
        )
        .unwrap();

        let gen_out = sofi_in(dir, &["gen", "--used", "--cache", cache.to_str().unwrap()]).unwrap();
        assert!(gen_out.status.success(), "{}", stderr(&gen_out));
        let ui = std::fs::read_to_string(dir.join("src/ui.rs")).unwrap();
        assert!(ui.contains("pub struct XButton"), "{ui}");
        assert!(ui.contains("pub struct XSpinner"), "transitive dep should remain: {ui}");
        assert!(ui.contains("pub struct XCard"), "{ui}");
        assert!(!ui.contains("XUnused"), "unused component should be pruned: {ui}");

        let vendor_out =
            sofi_in(dir, &["vendor", "--used", "--cache", cache.to_str().unwrap()]).unwrap();
        assert!(vendor_out.status.success(), "{}", stderr(&vendor_out));
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/button.js").is_file());
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/spinner.js").is_file());
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/card.js").is_file());
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/shared.js").is_file());
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/theme.css").is_file());
        assert!(dir.join("public/vendor/lit@3.3.1/index.js").is_file());
        assert!(!dir.join("public/vendor/@acme/kit@1.0.0/package.json").exists());
        assert!(!dir.join("public/vendor/lit@3.3.1/package.json").exists());
        assert!(!dir.join("public/vendor/@acme/kit@1.0.0/dist/unused.js").exists());
        assert!(!dir.join("public/vendor/@acme/kit@1.0.0/dist/unused_dep.js").exists());

        // A source file with the execute bit is vendored as 0644, and `--check` agrees.
        #[cfg(unix)]
        assert_executable_source_vendors_as_0644(dir, &kit, &cache);

        // Zero used components emits a valid empty Rust module without NothingSelected.
        std::fs::write(dir.join("src/main.rs"), "fn empty() {}\n").unwrap();
        let zero_out =
            sofi_in(dir, &["gen", "--used", "--cache", cache.to_str().unwrap()]).unwrap();
        assert!(zero_out.status.success(), "{}", stderr(&zero_out));
        let zero_ui = std::fs::read_to_string(dir.join("src/ui.rs")).unwrap();
        assert!(!zero_ui.contains("pub struct XButton"), "{zero_ui}");
        assert!(zero_ui.contains("pub enum Tag"), "{zero_ui}");
    }

    #[rstest::rstest]
    #[case::directory(|path: &Path, _: &Path| std::fs::create_dir(path).unwrap())]
    #[cfg(unix)]
    #[case::symlink(|path: &Path, original: &Path| std::os::unix::fs::symlink(original, path).unwrap())]
    fn bundle_check_distinguishes_an_unreadable_destination_from_drift(
        #[case] block: fn(&Path, &Path),
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        copy_dir_all(&fixture("sync-helper"), &dir.join("helper")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[vendor]\ndir = 'vendor'\n[dependencies]\n'@acme/helper' = { path = 'helper' }\n",
        )
        .unwrap();
        let run = sofi_in(dir, &["sync", "--bundle", "--cache", "cache"]).unwrap();
        assert!(run.status.success(), "{}", stderr(&run));
        let bundle = find_bundle_file(&dir.join("vendor")).unwrap();
        let original = dir.join("original");
        let _bytes = std::fs::copy(&bundle, &original).unwrap();
        std::fs::remove_file(&bundle).unwrap();
        block(&bundle, &original);
        let kind = std::fs::symlink_metadata(&bundle).unwrap().file_type();
        let check = sofi_in(dir, &["sync", "--bundle", "--check", "--cache", "cache"]).unwrap();
        assert_eq!(check.status.code(), Some(2), "{}", stderr(&check));
        assert!(stderr(&check).contains(bundle.file_name().unwrap().to_str().unwrap()));
        assert_eq!(std::fs::symlink_metadata(&bundle).unwrap().file_type(), kind);
    }

    #[rstest::rstest]
    #[case::relative_extensionless_esm("esm", "js mjs index")]
    #[case::commonjs_default_and_named_imports("cjs", "commonjs js")]
    fn sync_bundle_runs_module_graph(#[case] graph: &str, #[case] expected: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let helper = dir.join("helper");
        copy_dir_all(&fixture("sync-helper"), &helper).unwrap();
        copy_dir_all(&fixture("bundle-modules").join(graph), &helper.join("dist")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[vendor]\ndir = \"vendor\"\n[dependencies]\n\"@acme/helper\" = { path = \"helper\" }\n",
        )
        .unwrap();
        let sync = sofi_in(dir, &["sync", "--bundle", "--cache", "cache"]).unwrap();
        assert!(sync.status.success(), "{}", stderr(&sync));

        let bundle = find_bundle_file(&dir.join("vendor")).expect("bundle.<hash>.js");
        let run = match Command::new("node")
            .arg("--input-type=module")
            .stdin(std::fs::File::open(bundle).unwrap())
            .current_dir(dir)
            .output()
        {
            Ok(output) => output,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => panic!("failed to run node: {error}"),
        };
        assert!(run.status.success(), "{}", stderr(&run));
        assert_eq!(stdout(&run).trim_end(), expected);
    }

    macro_rules! fragment {
        ($builder:ident) => {
            stringify!(
                pub fn response() -> maud::Markup {
                    maud::html! { (crate::ui::$builder::new()) }
                }
            )
        };
    }

    #[test]
    fn maud_bundle_head_tracks_components_used_only_in_fragments() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        copy_dir_all(&fixture("sync-kit"), &dir.join("kit")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[vendor]\ndir = 'static'\nurl-prefix = '/site/js'\n[dependencies]\n\
             '@acme/kit' = { path = 'kit', backend = 'maud', output = 'src/ui.rs' }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\n[package]\nname = 'page'\nversion = '0.0.0'\nedition = '2024'\n\
             [dependencies]\nmaud = '=0.27.0'\n",
        )
        .unwrap();
        std::fs::create_dir(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            r#"mod ui;
mod fragment;
fn main() {
    let page = maud::html! { head { (ui::bundle_head_markup()) } };
    print!("{}", page.into_string());
}"#,
        )
        .unwrap();

        let old = render_synced_fragment(dir, fragment!(XButton), &["x-button", "x-spinner"]);
        let new = render_synced_fragment(dir, fragment!(XCard), &["x-card"]);
        assert_ne!(old, new);
        assert!(!old.exists(), "stale entry after fragment change");

        let unbundled = sofi_in(dir, &["sync", "--used", "--cache", "cache"]).unwrap();
        assert!(unbundled.status.success(), "{}", stderr(&unbundled));
        let bindings = std::fs::read_to_string(dir.join("src/ui.rs")).unwrap();
        assert!(bindings.contains("pub fn head_markup("));
        assert!(!bindings.contains("pub fn bundle_head_markup("));
    }

    fn render_synced_fragment(dir: &Path, source: &str, tags: &[&str]) -> PathBuf {
        std::fs::write(dir.join("src/fragment.rs"), source).unwrap();
        let sync = sofi_in(dir, &["sync", "--used", "--bundle", "--cache", "cache"]).unwrap();
        assert!(sync.status.success(), "{}", stderr(&sync));
        let bundle = find_bundle_file(&dir.join("static")).unwrap();
        assert!(std::fs::read_to_string(&bundle).unwrap().contains(tags[0]));
        let url = format!("/site/js/{}", bundle.file_name().unwrap().to_str().unwrap());
        let page = Command::new(env!("CARGO"))
            .args(["run", "--offline", "--quiet", "--target-dir", "target"])
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(page.status.success(), "{}", stderr(&page));
        let expected_css = tags
            .iter()
            .map(|tag| format!("html:not([data-sofi-ready]) {tag}:is(:not(:defined),[defer-hydration]){{visibility:hidden}}"))
            .collect::<Vec<_>>()
            .concat();
        let quoted_tags = tags.iter().map(|tag| format!("\"{tag}\"")).collect::<Vec<_>>().join(",");
        let expected_js = format!(
            "(()=>{{const r=document.documentElement,d=()=>r.setAttribute(\"data-sofi-ready\",\"\"),t=setTimeout(d,120);if(!window.customElements){{d();return}}Promise.all([{quoted_tags}].map(n=>customElements.whenDefined(n))).then(()=>{{clearTimeout(t);d()}})}})()"
        );
        let url = maud::Render::render(&url).into_string();
        assert_eq!(
            stdout(&page),
            format!(
                r#"<head><link rel="modulepreload" href="{url}"><style>{expected_css}</style><script>{expected_js}</script><script type="module" src="{url}"></script></head>"#
            )
        );
        bundle
    }

    #[test]
    fn sync_bundle_produces_hashed_minified_bundle_rewrites_import_map_and_checks_drift() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        copy_dir_all(&fixture("sync-kit"), &kit).unwrap();
        enable_lit_dep(&kit).unwrap();
        let lit_integrity = setup_cached_lit(dir).unwrap();
        let cache = dir.join("cache");

        std::fs::write(
            dir.join("sofi.toml"),
            format!(
                "[vendor]\n\
                 dir = \"public/vendor\"\n\
                 url-prefix = \"/assets/vendor\"\n\
                 \n\
                 [dependencies]\n\
                 \"@acme/kit\" = {{ path = \"kit\", output = \"src/ui.rs\", assets = [\"dist/theme.css\"] }}\n\
                 \n\
                 [pins]\n\
                 lit = {{ version = \"3.3.1\", integrity = \"{lit_integrity}\" }}\n"
            ),
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/app.rs"), "use ui::XButton;\n").unwrap();

        // An earlier unbundled run leaves modules the bundle run must clear.
        let unbundled =
            sofi_in(dir, &["sync", "--used", "--cache", cache.to_str().unwrap()]).unwrap();
        assert!(unbundled.status.success(), "{}", stderr(&unbundled));
        let old_module = dir.join("public/vendor/@acme/kit@1.0.0/dist/button.js");
        assert!(old_module.is_file());

        let sync =
            sofi_in(dir, &["sync", "--used", "--bundle", "--cache", cache.to_str().unwrap()])
                .unwrap();
        assert!(sync.status.success(), "{}\n{}", stdout(&sync), stderr(&sync));

        let bundle_path = find_bundle_file(&dir.join("public/vendor")).expect("bundle.<hash>.js");
        let bundle_name = bundle_path.file_name().unwrap().to_str().unwrap().to_owned();
        let bundle_js = std::fs::read_to_string(&bundle_path).unwrap();
        assert!(bundle_js.contains("x-button-v1"), "{bundle_js}");
        assert!(bundle_js.contains("x-spinner"), "{bundle_js}");
        assert!(!bundle_js.contains("NEVER_REACHED"), "{bundle_js}");
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/theme.css").is_file());
        assert!(!old_module.exists(), "unbundled module should be removed");

        let ui = std::fs::read_to_string(dir.join("src/ui.rs")).unwrap();
        let expected_url = format!("/assets/vendor/{bundle_name}");
        assert!(ui.contains(&expected_url), "expected bundle URL in IMPORT_MAP: {ui}");
        assert!(ui.contains("preload_tags"), "{ui}");
        assert!(!ui.contains("lit/"), "dependency specifiers stay out of the import map: {ui}");

        // Clean check exits 0.
        let clean = sofi_in(
            dir,
            &["sync", "--used", "--bundle", "--check", "--cache", cache.to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(clean.status.code(), Some(0), "{}", stderr(&clean));

        // Corrupting generated Rust (preserving sofi header) causes `--check` to exit 1.
        std::fs::write(dir.join("src/ui.rs"), "// Generated by sofi\n// drifted\n").unwrap();
        let drifted = sofi_in(
            dir,
            &["sync", "--used", "--bundle", "--check", "--cache", cache.to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(drifted.status.code(), Some(1), "{}", stderr(&drifted));

        // Deleting the bundle file also causes `--check` to exit 1.
        std::fs::remove_file(&bundle_path).unwrap();
        let missing_bundle = sofi_in(
            dir,
            &["sync", "--used", "--bundle", "--check", "--cache", cache.to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(missing_bundle.status.code(), Some(1), "{}", stderr(&missing_bundle));

        // Re-syncing after JS edits produces a new hashed bundle and removes the stale one.
        let button = std::fs::read_to_string(kit.join("dist/button.js")).unwrap();
        std::fs::write(kit.join("dist/button.js"), button.replace("x-button-v1", "x-button-v2"))
            .unwrap();
        let resync =
            sofi_in(dir, &["sync", "--used", "--bundle", "--cache", cache.to_str().unwrap()])
                .unwrap();
        assert!(resync.status.success(), "{}", stderr(&resync));
        let new_bundle = find_bundle_file(&dir.join("public/vendor")).expect("new bundle");
        assert_ne!(new_bundle, bundle_path);
        assert!(!bundle_path.exists(), "stale bundle should be removed");
    }

    #[test]
    fn sync_expands_directory_assets_and_rejects_bad_library_version_and_aborts_on_error() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        copy_dir_all(&fixture("sync-kit"), &kit).unwrap();
        let helper = dir.join("helper");
        copy_dir_all(&fixture("sync-helper"), &helper).unwrap();
        let cache = dir.join("cache");

        // Directory assets are expanded when bundling (`sync --bundle`), and vendor-only customElements packages are included.
        std::fs::write(
            dir.join("sofi.toml"),
            "[vendor]\n\
             dir = \"public/vendor\"\n\
             \n\
             [dependencies]\n\
             \"@acme/kit\" = { path = \"kit\", output = \"src/ui.rs\", assets = [\"dist/icons\"] }\n\
             \"@acme/helper\" = { path = \"helper\" }\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let sync = sofi_in(dir, &["sync", "--bundle", "--cache", cache.to_str().unwrap()]).unwrap();
        assert!(sync.status.success(), "{}\n{}", stdout(&sync), stderr(&sync));
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/icons/star.svg").is_file());
        let bundle_path = find_bundle_file(&dir.join("public/vendor")).expect("bundle.<hash>.js");
        let bundle_js = std::fs::read_to_string(bundle_path).unwrap();
        assert!(bundle_js.contains("HELPER_LOADED"), "{bundle_js}");

        // Invalid `version` in a library `package.json` (path traversal attempt) is rejected cleanly.
        let fresh = tempfile::tempdir().unwrap();
        let bad = fresh.path();
        let evil = bad.join("evil");
        copy_dir_all(&fixture("sync-kit"), &evil).unwrap();
        std::fs::write(
            evil.join("package.json"),
            r#"{"name":"evil","version":"../../escaped","customElements":"dist/custom-elements.json"}"#,
        )
        .unwrap();
        std::fs::write(
            bad.join("sofi.toml"),
            "[vendor]\ndir = \"vendor\"\n[dependencies]\nevil = { path = \"evil\", output = \"src/evil.rs\" }\n",
        )
        .unwrap();
        let bad_sync = sofi_in(bad, &["sync", "--bundle"]).unwrap();
        assert_eq!(bad_sync.status.code(), Some(2));
        assert!(stderr(&bad_sync).contains("package.json"), "{}", stderr(&bad_sync));
        assert!(!bad.join("vendor").exists());

        // Missing asset path fails explicitly before writing outputs.
        std::fs::copy(fixture("sync-kit").join("package.json"), evil.join("package.json")).unwrap();
        std::fs::write(
            bad.join("sofi.toml"),
            "[vendor]\ndir = \"vendor\"\n[dependencies]\n\"@acme/kit\" = { path = \"evil\", output = \"src/evil.rs\", assets = [\"dist/no-such-asset\"] }\n",
        )
        .unwrap();
        let no_asset = sofi_in(bad, &["sync", "--bundle"]).unwrap();
        assert_eq!(no_asset.status.code(), Some(2));
        assert!(stderr(&no_asset).contains("lists the asset"), "{}", stderr(&no_asset));
        assert!(!bad.join("vendor").exists());

        // When vendor succeeds (produces bundle effects) but codegen fails (`missing.css`),
        // `sync_report` discards vendor effects so no partial bundle directory is created.
        std::fs::write(
            bad.join("sofi.toml"),
            "[vendor]\ndir = \"vendor\"\n[dependencies]\n\"@acme/kit\" = { path = \"evil\", output = \"src/evil.rs\", tokens = [\"missing.css\"] }\n",
        )
        .unwrap();
        let failed_sync = sofi_in(bad, &["sync", "--bundle"]).unwrap();
        assert_eq!(failed_sync.status.code(), Some(2));
        assert!(!bad.join("vendor").exists(), "failed gen should leave no vendor directory");
    }

    #[test]
    fn sync_uses_explicit_cache_and_offline_skips_network() {
        let registry = crate::support::MiniRegistry::start(None).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let home = dir.join("empty-home");
        let custom_cache = dir.join("custom-cache");
        let empty_cache = dir.join("empty-cache");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();

        let kit = dir.join("kit");
        copy_dir_all(&fixture("sync-kit"), &kit).unwrap();
        enable_lit_dep(&kit).unwrap();
        let lit_integrity = crate::support::tarball_integrity("lit/lit-3.3.1.tgz").unwrap();

        std::fs::write(dir.join(".npmrc"), format!("registry={}\n", registry.url)).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            format!(
                "[vendor]\n\
                 dir = \"public/vendor\"\n\
                 \n\
                 [dependencies]\n\
                 \"@acme/kit\" = {{ path = \"kit\", output = \"src/ui.rs\" }}\n\
                 \n\
                 [pins]\n\
                 lit = {{ version = \"3.3.1\", integrity = \"{lit_integrity}\" }}\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("src/main.rs"), "use ui::XButton;\n").unwrap();

        // 1. Online sync with `--cache` populates `custom_cache` (and not `$HOME`).
        let online = sofi_in_with_home(
            dir,
            &home,
            &["sync", "--used", "--cache", custom_cache.to_str().unwrap()],
        )
        .unwrap();
        assert!(online.status.success(), "{}\n{}", stdout(&online), stderr(&online));
        assert!(
            !registry.authorizations().is_empty(),
            "online sync should fetch missing pin into --cache"
        );
        let parsed_integrity: Integrity = lit_integrity.parse().unwrap();
        assert!(custom_cache.join("npm").join(parsed_integrity.cache_path()).is_dir());
        assert!(!home.join("sofi/npm").exists(), "user cache should not be touched");
        assert!(
            dir.join("public/vendor/lit@3.3.1/package/index.js").is_file()
                || dir.join("public/vendor/lit@3.3.1/index.js").is_file()
        );

        // 2. Offline sync uses `custom_cache` without making any network requests.
        std::fs::remove_dir_all(dir.join("public/vendor")).unwrap();
        std::fs::remove_file(dir.join("src/ui.rs")).unwrap();
        let offline = sofi_in_with_home(
            dir,
            &home,
            &["sync", "--used", "--offline", "--cache", custom_cache.to_str().unwrap()],
        )
        .unwrap();
        assert!(offline.status.success(), "{}\n{}", stdout(&offline), stderr(&offline));
        assert!(registry.authorizations().is_empty(), "offline sync must not contact the registry");
        assert!(dir.join("src/ui.rs").is_file());
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/button.js").is_file());

        // 3. Offline sync with an uncached package fails without touching the network.
        let uncached = sofi_in_with_home(
            dir,
            &home,
            &["sync", "--offline", "--cache", empty_cache.to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(uncached.status.code(), Some(2));
        assert!(stderr(&uncached).contains("not in the cache"), "{}", stderr(&uncached));
        assert!(
            registry.authorizations().is_empty(),
            "offline sync failure must not contact the registry"
        );
    }

    #[test]
    fn sync_used_respects_vendor_scan_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        copy_dir_all(&fixture("sync-kit"), &kit).unwrap();

        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("crates/pages/src")).unwrap();
        std::fs::create_dir_all(dir.join("crates/ignored/src")).unwrap();
        std::fs::create_dir_all(dir.join("views")).unwrap();

        // `src/main.rs` is outside `scan`, so `XUnused` must not be picked up.
        std::fs::write(dir.join("src/main.rs"), "use ui::XUnused;\n").unwrap();
        std::fs::write(dir.join("crates/ignored/src/lib.rs"), "use ui::XUnused;\n").unwrap();
        std::fs::write(dir.join("crates/pages/src/lib.rs"), "use ui::XButton;\n").unwrap();
        std::fs::write(dir.join("views/home.html"), "<x-card></x-card>\n").unwrap();

        std::fs::write(
            dir.join("sofi.toml"),
            "[vendor]\n\
             dir = \"public/vendor\"\n\
             used = true\n\
             scan = [\"crates/pages/src\", \"views\"]\n\
             \n\
             [dependencies]\n\
             \"@acme/kit\" = { path = \"kit\", output = \"src/ui.rs\" }\n",
        )
        .unwrap();

        let sync = sofi_in(dir, &["sync", "--offline"]).unwrap();
        assert!(sync.status.success(), "{}\n{}", stdout(&sync), stderr(&sync));
        let ui = std::fs::read_to_string(dir.join("src/ui.rs")).unwrap();
        assert!(ui.contains("pub struct XButton"), "{ui}");
        assert!(ui.contains("pub struct XSpinner"), "{ui}");
        assert!(ui.contains("pub struct XCard"), "{ui}");
        assert!(!ui.contains("XUnused"), "{ui}");
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/button.js").is_file());
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/card.js").is_file());
        assert!(!dir.join("public/vendor/@acme/kit@1.0.0/dist/unused.js").exists());
    }

    #[rstest::rstest]
    #[case::generate(&["gen"])]
    #[case::sync(&["sync", "--offline"])]
    fn boundary_stylesheet_urls_encode_names_not_paths(#[case] args: &[&str]) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        copy_dir_all(&fixture("sync-kit"), &kit).unwrap();
        write(
            dir.join("sofi.toml"),
            "[vendor]\ndir='vendor'\nurl-prefix='/site%20assets'\n[dependencies]\n\
             '@acme/kit'={path='kit', output='ui.rs', assets=['dist/layers #1']}\n",
        )
        .unwrap();
        let name = "dist/layers #1/theme%20red.css";
        write_pkg_css(&kit, name, "body{}").unwrap();
        let result = sofi_in(dir, args).unwrap();
        assert!(result.status.success(), "{}", stderr(&result));
        let generated = read_text(dir.join("ui.rs")).unwrap();
        assert!(
            generated.contains(
                "\"/site%20assets/@acme/kit@1.0.0/dist/layers%20%231/theme%2520red.css\""
            )
        );
        if args.contains(&"sync") {
            assert_eq!(read_text(dir.join("vendor/@acme/kit@1.0.0").join(name)).unwrap(), "body{}");
        }
    }

    fn write_pkg_css(pkg: &Path, rel: &str, body: &str) -> std::io::Result<()> {
        let file = pkg.join(rel);
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(file, body)
    }

    fn write_cached_css_package(
        cache: &Path,
        (name, version): (&str, &str),
        integrity: &str,
        css_files: &[(&str, &str)],
    ) {
        let parsed: Integrity = integrity.parse().unwrap();
        let pkg = cache.join("npm").join(parsed.cache_path());
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("package.json"),
            format!(r#"{{"name":"{name}","version":"{version}"}}"#),
        )
        .unwrap();
        css_files.iter().try_fold((), |(), &(rel, body)| write_pkg_css(&pkg, rel, body)).unwrap();
    }

    #[rstest::rstest]
    #[cfg(unix)]
    #[case::algorithm_link(|pkg: &Path, old: &Path| sofi_test_common::fixture::redirect(pkg.parent().unwrap(), old))]
    #[cfg(unix)]
    #[case::digest_link(sofi_test_common::fixture::redirect)]
    #[cfg(unix)]
    #[case::manifest_link(|pkg: &Path, old: &Path| sofi_test_common::fixture::redirect(&pkg.join("package.json"), old))]
    #[case::missing_manifest(|pkg: &Path, _: &Path| std::fs::remove_file(pkg.join("package.json")))]
    #[case::directory_manifest(|pkg: &Path, _: &Path| {
        let manifest = pkg.join("package.json");
        std::fs::remove_file(&manifest)?;
        create_dir(manifest)
    })]
    fn boundary_css_requires_a_complete_cache_entry(
        #[case] damage: fn(&Path, &Path) -> std::io::Result<()>,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let integrity = "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
        copy_dir_all(&fixture("sync-kit"), &dir.join("kit")).unwrap();
        write(
            dir.join("sofi.toml"),
            format!(
                "[dependencies]\n'@acme/kit'={{path='kit', output='ui.rs'}}\n\
             styles={{version='^1', assets=['theme.css']}}\n[pins]\n\
             styles={{version='1.0.0', integrity='{integrity}'}}\n"
            ),
        )
        .unwrap();
        let cache = dir.join("cache");
        write_cached_css_package(
            &cache,
            ("styles", "1.0.0"),
            integrity,
            &[("theme.css", "body{}")],
        );
        let package = cache.join("npm").join(integrity.parse::<Integrity>().unwrap().cache_path());
        damage(&package, &dir.join("original")).unwrap();
        let result = sofi_in(dir, &["gen", "--cache", "cache"]).unwrap();
        assert_eq!(result.status.code(), Some(2), "{}", stderr(&result));
        assert!(stderr(&result).contains("sha256"), "{}", stderr(&result));
        assert!(!dir.join("ui.rs").exists());
    }

    fn run_cargo_head_probe(dir: &Path) -> String {
        let out = Command::new(env!("CARGO"))
            .args(["run", "--offline", "--quiet", "--target-dir", "target"])
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}\n{}", stdout(&out), stderr(&out));
        stdout(&out)
    }

    fn init_maud_head_crate(dir: &Path, main_body: &str) {
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\n[package]\nname = 'head-probe'\nversion = '0.0.0'\nedition = '2024'\n\
             [dependencies]\nmaud = '=0.27.0'\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), main_body).unwrap();
    }

    const PIN_DIGEST_V1: &str = "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    const PIN_DIGEST_V2: &str = "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";

    const HEAD_PROBE_MAIN: &str = r#"mod ui;
fn main() {
    let urls = ui::STYLESHEET_URLS.join(",");
    let tags = ui::STYLESHEET_TAGS;
    let empty_head = ui::head_tags(&[]);
    let button_head = ui::head_markup(&[ui::Tag::XButton]).into_string();
    let (_, rendered) = ui::render_page(|| ui::XButton::new().to_string());
    let (_, rendered_markup) = ui::render_page_markup(|| maud::html! { (ui::XButton::new()) });
    println!("URLS={urls}");
    println!("TAGS={tags}");
    println!("EMPTY_HEAD={empty_head}");
    println!("BUTTON_HEAD={button_head}");
    println!("RENDERED={rendered}");
    println!("RENDERED_MARKUP={}", rendered_markup.into_string());
}"#;

    fn write_pin_upgrade_project(dir: &Path) -> PathBuf {
        let cache = dir.join("cache");
        let kit = dir.join("kit");
        copy_dir_all(&fixture("sync-kit"), &kit).unwrap();
        std::fs::create_dir_all(kit.join("dist/layers")).unwrap();
        std::fs::write(kit.join("dist/z-override.css"), ".override { color: red; }\n").unwrap();
        std::fs::write(kit.join("dist/layers/02-comp.css"), ".comp { padding: 1px; }\n").unwrap();
        std::fs::write(kit.join("dist/layers/01-base.css"), ".base { margin: 0; }\n").unwrap();
        std::fs::write(kit.join("dist/layers/readme.txt"), "ignored non-css\n").unwrap();

        write_cached_css_package(
            &cache,
            ("@zeta/tokens", "1.0.0"),
            PIN_DIGEST_V1,
            &[("dist/tokens.css", ":root { --tone: v1; }\n")],
        );
        write_cached_css_package(
            &cache,
            ("@zeta/tokens", "2.0.0"),
            PIN_DIGEST_V2,
            &[("dist/tokens.css", ":root { --tone: v2; }\n")],
        );
        init_maud_head_crate(dir, HEAD_PROBE_MAIN);
        kit
    }

    fn write_pin_upgrade_config(dir: &Path, pin_version: &str, integrity: &str) {
        std::fs::write(
            dir.join("sofi.toml"),
            format!(
                "[vendor]\n\
                 dir = \"public/vendor\"\n\
                 url-prefix = \"/static/ui\"\n\
                 \n\
                 [dependencies]\n\
                 \"@zeta/tokens\" = {{ version = \"^1.0.0 || ^2.0.0\", assets = [\"dist/tokens.css\"] }}\n\
                 \"@acme/kit\" = {{ path = \"kit\", backend = \"maud\", output = \"src/ui.rs\", assets = [\"dist/z-override.css\", \"dist/layers\"] }}\n\
                 \n\
                 [pins]\n\
                 \"@zeta/tokens\" = {{ version = \"{pin_version}\", integrity = \"{integrity}\" }}\n"
            ),
        )
        .unwrap();
    }

    fn assert_probe_lines(probe: &str, prefixes: &[&str], expected: &str) {
        assert!(
            prefixes.iter().all(|prefix| probe
                .lines()
                .find(|line| line.starts_with(prefix))
                .is_some_and(|line| line.contains(expected))),
            "missing {expected} in:\n{probe}"
        );
    }

    fn assert_probe_matches_urls(probe: &str, expected_urls: &[&str]) {
        let expected_tags = expected_urls
            .iter()
            .map(|url| format!(r#"<link rel="stylesheet" href="{url}">"#))
            .collect::<Vec<_>>()
            .concat();
        assert!(probe.contains(&format!("URLS={}", expected_urls.join(","))), "{probe}");
        assert!(probe.contains(&format!("TAGS={expected_tags}")), "{probe}");
        assert_probe_lines(
            probe,
            &["EMPTY_HEAD=", "BUTTON_HEAD=", "RENDERED=", "RENDERED_MARKUP="],
            &expected_tags,
        );
    }

    #[test]
    fn pin_update_advances_stylesheet_urls_tags_and_head_helpers_without_template_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let _kit = write_pin_upgrade_project(dir);
        write_pin_upgrade_config(dir, "1.0.0", PIN_DIGEST_V1);

        let sync1 = sofi_in(dir, &["sync", "--offline", "--cache", "cache"]).unwrap();
        assert!(sync1.status.success(), "{}\n{}", stdout(&sync1), stderr(&sync1));

        let v1_urls = [
            "/static/ui/@zeta/tokens@1.0.0/dist/tokens.css",
            "/static/ui/@acme/kit@1.0.0/dist/z-override.css",
            "/static/ui/@acme/kit@1.0.0/dist/layers/01-base.css",
            "/static/ui/@acme/kit@1.0.0/dist/layers/02-comp.css",
        ];
        assert_probe_matches_urls(&run_cargo_head_probe(dir), &v1_urls);

        write_pin_upgrade_config(dir, "2.0.0", PIN_DIGEST_V2);
        let gen2 = sofi_in(dir, &["gen", "--cache", "cache"]).unwrap();
        assert!(gen2.status.success(), "{}\n{}", stdout(&gen2), stderr(&gen2));
        let ui_after_gen = std::fs::read_to_string(dir.join("src/ui.rs")).unwrap();
        assert!(
            ui_after_gen.contains("/static/ui/@zeta/tokens@2.0.0/dist/tokens.css"),
            "{ui_after_gen}"
        );

        let sync2 = sofi_in(dir, &["sync", "--offline", "--cache", "cache"]).unwrap();
        assert!(sync2.status.success(), "{}\n{}", stdout(&sync2), stderr(&sync2));
        let probe2 = run_cargo_head_probe(dir);
        let v2_urls = [
            "/static/ui/@zeta/tokens@2.0.0/dist/tokens.css",
            "/static/ui/@acme/kit@1.0.0/dist/z-override.css",
            "/static/ui/@acme/kit@1.0.0/dist/layers/01-base.css",
            "/static/ui/@acme/kit@1.0.0/dist/layers/02-comp.css",
        ];
        assert_probe_matches_urls(&probe2, &v2_urls);
        assert!(!probe2.contains("@zeta/tokens@1.0.0"), "{probe2}");
    }

    const BUNDLE_HEAD_PROBE_MAIN: &str = r#"mod ui;
fn main() {
    println!("URLS={}", ui::STYLESHEET_URLS.join(","));
    println!("TAGS={}", ui::STYLESHEET_TAGS);
    println!("HEAD_TAGS={}", ui::head_tags(&[]));
    println!("HEAD_MARKUP={}", ui::head_markup(&[ui::Tag::XButton]).into_string());
    println!("BUNDLE_HEAD={}", ui::bundle_head_markup().0);
    println!("RENDER_PAGE={}", ui::render_page(|| ui::XButton::new().to_string()).1);
}"#;

    fn write_bundle_stylesheet_project(dir: &Path) -> PathBuf {
        let cache = dir.join("cache");
        let kit = dir.join("kit");
        copy_dir_all(&fixture("sync-kit"), &kit).unwrap();
        write_cached_css_package(
            &cache,
            ("@zeta/tokens", "1.0.0"),
            PIN_DIGEST_V1,
            &[("dist/tokens.css", "/* first */\n:root { --bg: white; }\n")],
        );
        std::fs::write(
            dir.join("sofi.toml"),
            format!(
                "[vendor]\n\
                 dir = \"public/vendor\"\n\
                 url-prefix = \"/assets/ui\"\n\
                 bundle = true\n\
                 \n\
                 [dependencies]\n\
                 \"@zeta/tokens\" = {{ version = \"^1\", assets = [\"dist/tokens.css\"] }}\n\
                 \"@acme/kit\" = {{ path = \"kit\", backend = \"maud\", output = \"src/ui.rs\", assets = [\"dist/theme.css\"] }}\n\
                 \n\
                 [pins]\n\
                 \"@zeta/tokens\" = {{ version = \"1.0.0\", integrity = \"{PIN_DIGEST_V1}\" }}\n"
            ),
        )
        .unwrap();
        init_maud_head_crate(dir, BUNDLE_HEAD_PROBE_MAIN);
        kit
    }

    fn assert_bundle_head_and_drift(dir: &Path, vendor_dir: &Path, css_bundle: &Path) {
        let css_name = css_bundle.file_name().unwrap().to_str().unwrap();
        let bundled_css = std::fs::read_to_string(css_bundle).unwrap();
        let expected_url = format!("/assets/ui/{css_name}");
        let expected_tag = format!(r#"<link rel="stylesheet" href="{expected_url}">"#);
        let probe = run_cargo_head_probe(dir);
        assert!(probe.contains(&format!("URLS={expected_url}\n")), "{probe}");
        assert!(probe.contains(&format!("TAGS={expected_tag}\n")), "{probe}");
        assert_probe_lines(
            &probe,
            &["HEAD_TAGS=", "HEAD_MARKUP=", "BUNDLE_HEAD=", "RENDER_PAGE="],
            &expected_tag,
        );

        let clean = sofi_in(dir, &["sync", "--check", "--offline", "--cache", "cache"]).unwrap();
        assert_eq!(clean.status.code(), Some(0), "{}", stderr(&clean));

        let disk_theme = vendor_dir.join("@acme/kit@1.0.0/dist/theme.css");
        let original_theme = std::fs::read(&disk_theme).unwrap();
        std::fs::write(&disk_theme, b"/* drifted */\n").unwrap();
        let asset_drift =
            sofi_in(dir, &["sync", "--check", "--offline", "--cache", "cache"]).unwrap();
        assert_eq!(asset_drift.status.code(), Some(1), "{}", stderr(&asset_drift));
        assert!(stderr(&asset_drift).contains("theme.css"), "{}", stderr(&asset_drift));
        std::fs::write(&disk_theme, original_theme).unwrap();

        std::fs::write(css_bundle, "/* tampered */\n").unwrap();
        let bundle_drift =
            sofi_in(dir, &["sync", "--check", "--offline", "--cache", "cache"]).unwrap();
        assert_eq!(bundle_drift.status.code(), Some(1), "{}", stderr(&bundle_drift));
        assert!(stderr(&bundle_drift).contains(css_name), "{}", stderr(&bundle_drift));
        std::fs::write(css_bundle, &bundled_css).unwrap();
    }

    const BUDGET_PROJECT: &str = "[vendor]\ndir = 'vendor'\n[dependencies]\n'@acme/kit' = { path = 'kit', output = 'ui.rs', assets = ['dist/theme.css'] }\n";

    #[rstest::rstest]
    #[case::vendor(&["vendor", "--bundle"], "js")]
    #[case::sync(&["sync", "--bundle", "--offline"], "css")]
    #[case::check(&["sync", "--bundle", "--offline", "--check"], "total")]
    fn bundle_budget_error_prevents_writes_and_stale_removal(
        #[case] args: &[&str],
        #[case] key: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        copy_dir_all(&fixture("sync-kit"), &dir.join("kit")).unwrap();
        write(dir.join("sofi.toml"), format!("{BUDGET_PROJECT}[build.budget]\n{key} = 0\n"))
            .unwrap();
        let vendor = dir.join("vendor");
        std::fs::create_dir(&vendor).unwrap();
        let stale = vendor.join("bundle.deadbeefcafe.css");
        write(&stale, "keep").unwrap();
        let result = sofi_in(dir, args).unwrap();
        assert_eq!(result.status.code(), Some(2), "{}", stderr(&result));
        assert!(stderr(&result).contains(&format!("build.budget.{key}")), "{}", stderr(&result));
        assert_eq!(std::fs::read_to_string(stale).unwrap(), "keep");
        assert_eq!(std::fs::read_dir(vendor).unwrap().count(), 1);
        assert!(!dir.join("ui.rs").exists());
    }

    #[cfg(unix)]
    #[test]
    fn bundle_budget_and_hash_use_minifier_output_in_sync_and_check() {
        use sha2::{Digest as _, Sha256};

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        copy_dir_all(&fixture("sync-kit"), &dir.join("kit")).unwrap();
        let input = "a { color: red; }\n";
        let output = "a{color:red}";
        write(dir.join("kit/dist/theme.css"), input).unwrap();
        let tool = dir.join("lightningcss");
        write(&tool, "#!/bin/sh\nread -r line || exit 1\nprintf 'a{color:red}'\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = dir.join("sofi.toml");
        let options = format!(
            "{BUDGET_PROJECT}[build]\nminify_css = true\n[build.budget]\ncss = {}\n",
            output.len()
        );
        write(&config, &options).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_sofi"));
        command.args(["sync", "--bundle", "--offline"]).current_dir(dir).env("PATH", dir);
        let sync = command.output().unwrap();
        assert!(sync.status.success(), "{}", stderr(&sync));
        let vendor = dir.join("vendor");
        let mut digest = format!("{:x}", Sha256::digest(output.as_bytes()));
        digest.truncate(12);
        assert_eq!(
            std::fs::read_to_string(vendor.join(format!("bundle.{digest}.css"))).unwrap(),
            output
        );
        let js = std::fs::read(find_bundle_file(&vendor).unwrap()).unwrap().len();
        let total = js + output.len();
        let sizes = format!("CSS {} bytes input, {} bytes output", input.len(), output.len());
        let report = stdout(&sync);
        assert!(report.contains(&format!("JS {js} bytes")), "{report}");
        assert!(report.contains(&sizes), "{report}");
        assert!(report.contains(&format!("total {total} bytes")), "{report}");
        write(&config, format!("{options}js = {js}\ntotal = {total}\n")).unwrap();
        let check = command.arg("--check").output().unwrap();
        assert!(check.status.success(), "{}", stderr(&check));
        assert!(stdout(&check).contains(&sizes), "{}", stdout(&check));
        write(&config, format!("{options}total = 0\n")).unwrap();
        let rejected = command.output().unwrap();
        assert_eq!(rejected.status.code(), Some(2));
        assert!(stderr(&rejected).contains("build.budget.total"));
        assert!(!stderr(&rejected).contains("ui.rs"), "{}", stderr(&rejected));
        write(&config, options).unwrap();
        std::fs::remove_file(tool).unwrap();
        let missing = command.output().unwrap();
        assert_eq!(missing.status.code(), Some(2));
        assert!(stderr(&missing).contains("lightningcss"), "{}", stderr(&missing));
    }

    #[test]
    fn bundle_config_emits_hashed_css_updates_head_prunes_stale_preserves_foreign_and_checks_drift()
    {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = write_bundle_stylesheet_project(dir);

        let sync = sofi_in(dir, &["sync", "--offline", "--cache", "cache"]).unwrap();
        assert!(sync.status.success(), "{}\n{}", stdout(&sync), stderr(&sync));

        let vendor_dir = dir.join("public/vendor");
        let css_bundle =
            crate::sync_and_bundle::find_css_bundle_file(&vendor_dir).expect("bundle.<hash>.css");
        let bundled_css = std::fs::read_to_string(&css_bundle).unwrap();
        let tokens_pos = bundled_css.find("--bg: white").expect("tokens css missing");
        let kit_pos = bundled_css.find("--x-color: red").expect("kit css missing");
        assert!(tokens_pos < kit_pos, "declaration order violated: {bundled_css}");

        let foreign_css = vendor_dir.join("foreign.css");
        let foreign_notes = vendor_dir.join("notes.txt");
        let foreign_bundle_name = vendor_dir.join("bundle.custom.css");
        std::fs::write(&foreign_css, "/* keep */\n").unwrap();
        std::fs::write(&foreign_notes, "keep me\n").unwrap();
        std::fs::write(&foreign_bundle_name, "/* foreign */\n").unwrap();
        assert_bundle_head_and_drift(dir, &vendor_dir, &css_bundle);

        let stale_css = vendor_dir.join("bundle.deadbeefcafe.css");
        std::fs::write(&stale_css, "/* stale */\n").unwrap();
        let stale_drift =
            sofi_in(dir, &["sync", "--check", "--offline", "--cache", "cache"]).unwrap();
        assert_eq!(stale_drift.status.code(), Some(1), "{}", stderr(&stale_drift));
        assert!(
            stderr(&stale_drift).contains("bundle.deadbeefcafe.css"),
            "{}",
            stderr(&stale_drift)
        );

        // A plausible hash in a filename isn't evidence of an earlier publication.
        let blocked = sofi_in(dir, &["sync", "--offline", "--cache", "cache"]).unwrap();
        assert_eq!(blocked.status.code(), Some(2), "{}", stderr(&blocked));
        assert!(stderr(&blocked).contains("unexpected existing vendor file"));
        assert_eq!(std::fs::read(&stale_css).unwrap(), b"/* stale */\n");
        assert_eq!(std::fs::read_to_string(&css_bundle).unwrap(), bundled_css);
        std::fs::remove_file(&stale_css).unwrap();

        let src_theme = kit.join("dist/theme.css");
        let theme_text = std::fs::read_to_string(&src_theme).unwrap();
        std::fs::write(&src_theme, format!("{theme_text}:root {{ --updated: 1; }}\n")).unwrap();

        let outdated = sofi_in(dir, &["sync", "--offline", "--check", "--cache", "cache"]).unwrap();
        assert_eq!(outdated.status.code(), Some(1));
        assert!(stderr(&outdated).contains(css_bundle.file_name().unwrap().to_str().unwrap()));
        assert_eq!(std::fs::read_to_string(&css_bundle).unwrap(), bundled_css);
        let resync = sofi_in(dir, &["sync", "--offline", "--cache", "cache"]).unwrap();
        assert!(resync.status.success(), "{}\n{}", stdout(&resync), stderr(&resync));
        let new_css_bundle =
            crate::sync_and_bundle::find_css_bundle_file(&vendor_dir).expect("new css bundle");
        assert_ne!(new_css_bundle, css_bundle);
        assert!(!css_bundle.exists(), "previous hashed CSS bundle must be pruned");
        let remaining_css = std::fs::read_dir(&vendor_dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("css")))
            .collect::<std::collections::BTreeSet<_>>();
        let expected = [new_css_bundle.clone(), foreign_css.clone(), foreign_bundle_name.clone()];
        assert_eq!(remaining_css, expected.into());
        assert_eq!(std::fs::read_to_string(&foreign_css).unwrap(), "/* keep */\n");
        assert_eq!(std::fs::read_to_string(&foreign_notes).unwrap(), "keep me\n");
        assert_eq!(std::fs::read_to_string(&foreign_bundle_name).unwrap(), "/* foreign */\n");

        let new_css_name = new_css_bundle.file_name().unwrap().to_str().unwrap();
        let updated_probe = run_cargo_head_probe(dir);
        assert!(updated_probe.contains(&format!("/assets/ui/{new_css_name}")), "{updated_probe}");
    }

    #[test]
    fn no_stylesheet_assets_leaves_head_helpers_unchanged_and_omits_css_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        copy_dir_all(&fixture("sync-kit"), &kit).unwrap();

        std::fs::write(
            dir.join("sofi.toml"),
            "[vendor]\n\
             dir = \"public/vendor\"\n\
             bundle = true\n\
             \n\
             [dependencies]\n\
             \"@acme/kit\" = { path = \"kit\", backend = \"maud\", output = \"src/ui.rs\", assets = [\"dist/icons/star.svg\"] }\n",
        )
        .unwrap();
        init_maud_head_crate(
            dir,
            r#"mod ui;
fn main() {
    assert!(ui::STYLESHEET_URLS.is_empty());
    assert!(ui::STYLESHEET_TAGS.is_empty());
    assert_eq!(ui::head_tags(&[]), ui::IMPORT_MAP_TAG);
    assert_eq!(ui::head_markup(&[]).into_string(), ui::IMPORT_MAP_TAG);
    assert_eq!(ui::render_page(|| "ok").1, ui::IMPORT_MAP_TAG);
    assert!(!ui::bundle_head_markup().0.contains("stylesheet"));
    println!("OK");
}"#,
        );

        let sync = sofi_in(dir, &["sync", "--offline"]).unwrap();
        assert!(sync.status.success(), "{}\n{}", stdout(&sync), stderr(&sync));
        assert!(
            crate::sync_and_bundle::find_css_bundle_file(&dir.join("public/vendor")).is_none(),
            "no CSS bundle should exist when no stylesheets are configured"
        );
        assert_eq!(run_cargo_head_probe(dir).trim(), "OK");
    }

    #[test]
    fn sync_check_and_gen_report_unused_data_attributes_when_scan_is_configured() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        copy_dir_all(&fixture("sync-kit"), &dir.join("kit")).unwrap();
        std::fs::create_dir_all(dir.join("views")).unwrap();
        std::fs::write(
            dir.join("views/page.rs"),
            "fn view() { kit::html! { x-button data-id=\"1\"; } }\n",
        )
        .unwrap();

        // Without [vendor].scan, declared data-attributes do not produce unused warnings.
        std::fs::write(
            dir.join("sofi.toml"),
            "[build]\ndata-attributes = [\"data-id\", \"data-stale\"]\n\
             [dependencies]\n\"@acme/kit\" = { path = \"kit\", output = \"src/ui.rs\" }\n",
        )
        .unwrap();
        let gen_without_scan = sofi_in(dir, &["gen"]).unwrap();
        assert!(gen_without_scan.status.success(), "{}", stderr(&gen_without_scan));
        assert!(!stderr(&gen_without_scan).contains("SOFI0622"), "{}", stderr(&gen_without_scan));

        // With [vendor].scan, unused entries emit an advisory warning without failing clean checks.
        std::fs::write(
            dir.join("sofi.toml"),
            "[build]\ndata-attributes = [\"data-id\", \"data-stale\"]\n\
             [vendor]\ndir = \"public/vendor\"\nscan = [\"views\"]\n\
             [dependencies]\n\"@acme/kit\" = { path = \"kit\", output = \"src/ui.rs\" }\n",
        )
        .unwrap();
        let sync = sofi_in(dir, &["sync", "--offline"]).unwrap();
        assert!(sync.status.success(), "{}", stderr(&sync));
        let err = stderr(&sync);
        assert!(err.contains("SOFI0622") && err.contains("data-stale"), "{err}");
        assert!(!err.contains("data-id"), "{err}");

        let check = sofi_in(dir, &["sync", "--offline", "--check"]).unwrap();
        assert!(check.status.success(), "{}", stderr(&check));
        let check_err = stderr(&check);
        assert!(check_err.contains("SOFI0622") && check_err.contains("data-stale"), "{check_err}");
    }
}
