use std::{
    fs,
    io::{self, Write as _},
    path::Path,
};

pub(super) fn run(name: &str, quiet: bool) -> Result<Vec<u8>, clap::Error> {
    create(name).map_err(|error| {
        clap::Error::raw(clap::error::ErrorKind::Io, format!("cannot create {name:?}: {error}\n"))
    })?;
    Ok(if quiet {
        Vec::new()
    } else {
        format!("Created {name}. Run: cd {name} && cargo run\n").into_bytes()
    })
}

fn create(name: &str) -> io::Result<()> {
    if !name.starts_with(|c: char| c.is_ascii_lowercase())
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
        || matches!(
            name,
            "test" | "build" | "deps" | "examples" | "incremental" | "build-script-build"
        )
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a lowercase package name, not a path or reserved target name",
        ));
    }
    let root = Path::new(name);
    fs::create_dir(root)?;
    fs::create_dir(root.join("src"))?;
    fs::create_dir(root.join("kit"))?;
    let manifest = include_str!("../starter/Cargo.toml.in")
        .replace("APP_NAME", name)
        .replace("SOFI_SOURCE", &dependency_source(env!("CARGO_PKG_VERSION")));
    let files: &[(&str, &[u8])] = &[
        ("Cargo.toml", manifest.as_bytes()),
        (".gitignore", b"/target\n"),
        ("build.rs", include_bytes!("../starter/build.rs")),
        ("src/main.rs", include_bytes!("../starter/src/main.rs")),
        ("kit/custom-elements.json", include_bytes!("../starter/kit/custom-elements.json")),
        ("kit/HTMX-LICENSE", include_bytes!("../starter/kit/HTMX-LICENSE")),
        ("kit/htmx.min.js", include_bytes!("../starter/kit/htmx.min.js")),
        ("kit/theme.css", include_bytes!("../starter/kit/theme.css")),
        ("kit/package.json", include_bytes!("../starter/kit/package.json")),
        ("kit/starter-notice.js", include_bytes!("../starter/kit/starter-notice.js")),
    ];
    files
        .iter()
        .try_for_each(|(file, bytes)| fs::File::create_new(root.join(file))?.write_all(bytes))
}

fn dependency_source(cli_version: &str) -> String {
    // This development CLI shares a version with a release that predates the build API.
    if cli_version == "0.3.0" {
        return r#"git = "https://github.com/easymikey/sofi", rev = "0d3e08a293696d74bc172818dafc13312ddb8e18""#.to_owned();
    }
    format!("version = {cli_version:?}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn released_starters_use_the_cli_version_from_crates_io() {
        assert_eq!(super::dependency_source("1.2.3"), r#"version = "1.2.3""#);
    }
}
