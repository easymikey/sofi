use sofi_codegen::OutputMode;
use sofi_core::codegen::Backend;
use sofi_test_common::fixture;

use crate::{
    build::{
        error::BuildError,
        project::{ToolIdentity, default_build_backend, load, safe_url},
    },
    packages::Cache,
};

#[test]
fn embedded_characters_preserve_exactly_the_url_alphabet() {
    for c in (0..=127).map(char::from).chain(['é']) {
        let allowed = c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | '@' | '~');
        let path = format!("/@scope/a{c}z/bundle.js");
        assert_eq!(safe_url(&path), allowed, "{path:?}");
    }
}

#[rstest::rstest]
#[case(".")]
#[case("..")]
fn inserting_a_dot_segment_invalidates_a_safe_path(#[case] dot: &str) {
    for path in ["kit", "@scope/ui", "assets//v1.2/kit.js"] {
        assert!(safe_url(path));
        assert!(!safe_url(&format!("{dot}/{path}")));
        assert!(!safe_url(&format!("{path}/{dot}/asset")));
        assert!(!safe_url(&format!("{path}/{dot}")));
    }
}

#[test]
fn default_build_backend_follows_maud_feature() {
    #[cfg(feature = "maud")]
    let expected = Backend::Maud;
    #[cfg(not(feature = "maud"))]
    let expected = Backend::Html;
    assert_eq!(default_build_backend(), expected);
}

#[test]
fn sofi_lock_loads_pins_infers_assets_and_invalidates_fingerprint() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let out = root.join("out");
    fixture::create_dir(&out).unwrap();
    let cache = Cache::new(root.join("cache"));
    let tokens_a = crate::test_support::integrity(b"tokens-1.7.0");
    let tokens_b = crate::test_support::integrity(b"tokens-1.7.1");
    let htmx_hash = crate::test_support::integrity(b"htmx-2.0.11");
    cache
        .package(&tokens_a)
        .store(|dir| {
            fixture::create_dir(dir.join("dist"))?;
            fixture::write(dir.join("dist/index.css"), ":root{--c:1}")?;
            fixture::write(
                dir.join("package.json"),
                r#"{"name":"@acme/tokens","version":"1.7.0","style":"dist/index.css"}"#,
            )
        })
        .unwrap();
    cache
        .package(&tokens_b)
        .store(|dir| {
            fixture::create_dir(dir.join("dist"))?;
            fixture::write(dir.join("dist/index.css"), ":root{--c:2}")?;
            fixture::write(
                dir.join("package.json"),
                r#"{"name":"@acme/tokens","version":"1.7.1","style":"dist/index.css"}"#,
            )
        })
        .unwrap();
    cache
        .package(&htmx_hash)
        .store(|dir| {
            fixture::create_dir(dir.join("dist"))?;
            fixture::write(dir.join("dist/htmx.min.js"), "window.htmx={};")?;
            fixture::write(
                dir.join("package.json"),
                r#"{"name":"htmx.org","version":"2.0.11","unpkg":"dist/htmx.min.js"}"#,
            )
        })
        .unwrap();

    fixture::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"docs-app\"\nversion = \"0.1.0\"\n\n[package.metadata.sofi.dependencies]\n\"@acme/tokens\" = \"^1.7\"\n\"htmx.org\" = \"^2.0\"\n",
    )
    .unwrap();
    let lock_a = format!(
        "[pins]\n\"@acme/tokens\" = {{ version = \"1.7.0\", integrity = \"{tokens_a}\" }}\n\"htmx.org\" = {{ version = \"2.0.11\", integrity = \"{htmx_hash}\" }}\n"
    );
    fixture::write(root.join("sofi.lock"), lock_a).unwrap();

    let tool = ToolIdentity::current(OutputMode::Plain).unwrap();
    let (project_a, fp_a) = load(root, &out, Some(&cache), &tool).unwrap();
    assert_eq!(project_a.backend, default_build_backend());
    assert!(project_a.assets.contains_key("@acme/tokens@1.7.0/dist/index.css"));
    assert!(project_a.assets.contains_key("htmx.org@2.0.11/dist/htmx.min.js"));
    assert_eq!(project_a.styles.len(), 1);
    assert!(
        fp_a.watches.contains(&std::path::Path::new(root).join("sofi.lock"))
            || fp_a.watches.iter().any(|p| p.ends_with("sofi.lock"))
    );

    let lock_b = format!(
        "[pins]\n\"@acme/tokens\" = {{ version = \"1.7.1\", integrity = \"{tokens_b}\" }}\n\"htmx.org\" = {{ version = \"2.0.11\", integrity = \"{htmx_hash}\" }}\n"
    );
    fixture::write(root.join("sofi.lock"), lock_b).unwrap();
    let (_, fp_b) = load(root, &out, Some(&cache), &tool).unwrap();
    assert_ne!(fp_a.key, fp_b.key);
}

#[test]
fn sofi_lock_and_inline_pins_together_fail_to_load() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let out = root.join("out");
    fixture::create_dir(&out).unwrap();
    fixture::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[package.metadata.sofi.dependencies]\nlit = \"^3\"\n\n[package.metadata.sofi.pins]\nlit = { version = \"3.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n",
    )
    .unwrap();
    fixture::write(
        root.join("sofi.lock"),
        "[pins]\nlit = { version = \"3.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n",
    )
    .unwrap();
    let tool = ToolIdentity::current(OutputMode::Plain).unwrap();
    let err = load(root, &out, None, &tool).err().unwrap();
    assert!(
        matches!(err, BuildError::InvalidInput(ref msg) if msg == "pins cannot be configured in both config and sofi.lock")
    );
}
