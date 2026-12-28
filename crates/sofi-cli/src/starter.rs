use std::{
    fs,
    io::{self, Write as _},
    path::Path,
};

#[derive(Debug, thiserror::Error, miette::Diagnostic)]
#[error("expected a lowercase package name, not a path or reserved target name")]
#[diagnostic(code(SOFI0958))]
struct InvalidName;

fn invalid_name(name: &str) -> clap::Error {
    let name = crate::safe_argument(name);
    let mut failure = clap::Error::raw(
        clap::error::ErrorKind::Io,
        format!("cannot create {name:?}: {InvalidName}\n"),
    );
    if let Some(code) = miette::Diagnostic::code(&InvalidName) {
        failure.insert(
            clap::error::ContextKind::Custom,
            clap::error::ContextValue::String(code.to_string()),
        );
    }
    failure
}

#[derive(Clone, Copy, Default)]
pub(crate) enum StarterOutput {
    #[default]
    Summary,
    Quiet,
}

pub(crate) fn run(name: &str, output: StarterOutput) -> Result<Vec<u8>, clap::Error> {
    if !name.starts_with(|c: char| c.is_ascii_lowercase())
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
        || matches!(
            name,
            "test" | "build" | "deps" | "examples" | "incremental" | "build-script-build"
        )
    {
        return Err(invalid_name(name));
    }
    create(name).map_err(|error| {
        clap::Error::raw(clap::error::ErrorKind::Io, format!("cannot create {name:?}: {error}\n"))
    })?;
    Ok(match output {
        StarterOutput::Quiet => Vec::new(),
        StarterOutput::Summary => {
            format!("Created {name}. Run: cd {name} && cargo run\n").into_bytes()
        }
    })
}

fn create(name: &str) -> io::Result<()> {
    let root = Path::new(name);
    fs::create_dir(root)?;
    fs::create_dir(root.join("src"))?;
    fs::create_dir(root.join("kit"))?;
    let manifest = include_str!("../starter/Cargo.toml.in")
        .replace("APP_NAME", name)
        .replace("SOFI_VERSION", sofi::VERSION);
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
