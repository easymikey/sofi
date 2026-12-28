//! Standalone stylesheet delivery and the opt-in Lightning CSS process boundary.

use std::{
    fs,
    io::{self, Write as _},
    path::Path,
    process::{Command, ExitCode, ExitStatus, Stdio},
    thread,
};

use sha2::{Digest as _, Sha256};

use crate::cli::Css;

#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub(crate) enum MinifyError {
    #[error(
        "cannot start lightningcss: {0}; put the native lightningcss CLI on PATH or disable CSS minification"
    )]
    #[diagnostic(code(SOFI0003))]
    Start(#[source] io::Error),
    #[error("cannot exchange CSS with lightningcss: {0}")]
    #[diagnostic(code(SOFI0003))]
    Pipe(#[from] io::Error),
    #[error(
        "lightningcss failed ({0}); check the stylesheet with `lightningcss --minify` on stdin"
    )]
    #[diagnostic(code(SOFI0003))]
    Failed(ExitStatus),
}

// No input filename or bundling: relative asset references belong to the serving URL.
pub(crate) fn minify(input: &[u8]) -> Result<Vec<u8>, MinifyError> {
    let mut child = Command::new("lightningcss")
        .arg("--minify")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(MinifyError::Start)?;
    // Drain stdout while writing so a full pipe cannot block either side. Wait even
    // if starting the writer or feeding stdin fails, and prefer the tool's failure.
    let (output, sent) = thread::scope(|scope| {
        let stdin = child.stdin.take();
        let writer = thread::Builder::new()
            .spawn_scoped(scope, move || stdin.ok_or(io::ErrorKind::BrokenPipe)?.write_all(input));
        let output = child.wait_with_output()?;
        let sent = writer?.join().map_err(|_| io::Error::other("CSS writer failed"))?;
        io::Result::Ok((output, sent))
    })?;
    if !output.status.success() {
        return Err(MinifyError::Failed(output.status));
    }
    sent?;
    Ok(output.stdout)
}

#[derive(Debug, thiserror::Error, miette::Diagnostic)]
enum Error {
    #[error("use relative paths without `..`, control characters or symbolic links")]
    #[diagnostic(code(SOFI0003))]
    UnsafePath,
    #[error("expected a regular .css input file with a UTF-8 name")]
    #[diagnostic(code(SOFI0003))]
    Input,
    #[error("CSS output must be a regular file")]
    #[diagnostic(code(SOFI0003))]
    Output,
    #[error("CSS output is {size} bytes, exceeding --max-bytes {limit}; nothing written")]
    #[diagnostic(code(SOFI0003))]
    Budget { size: usize, limit: usize },
    #[error(transparent)]
    #[diagnostic(transparent)]
    Minify(#[from] MinifyError),
    #[error("CSS file error: {0}")]
    #[diagnostic(code(SOFI0003))]
    File(#[from] io::Error),
}

fn guard(path: &Path) -> Result<(), Error> {
    let text = path.to_str().ok_or(Error::UnsafePath)?;
    if text.is_empty()
        || text.chars().any(char::is_control)
        || text.contains(':')
        || (!cfg!(windows) && text.contains('\\'))
        || path.has_root()
        || path.components().any(|part| part == std::path::Component::ParentDir)
    {
        return Err(Error::UnsafePath);
    }
    if sofi::link_under(Path::new(""), path)?.is_some() {
        return Err(Error::UnsafePath);
    }
    Ok(())
}

enum CssOutputState {
    Unchanged,
    NeedsWrite,
}

fn matches_output(path: &Path, bytes: &[u8]) -> Result<CssOutputState, Error> {
    guard(path)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(if sofi::cli_files::unchanged(path, bytes)? {
            CssOutputState::Unchanged
        } else {
            CssOutputState::NeedsWrite
        }),
        Ok(_) => Err(Error::Output),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(CssOutputState::NeedsWrite),
        Err(error) => Err(error.into()),
    }
}

fn publish(path: &Path, dir: &Path, bytes: &[u8]) -> Result<(), Error> {
    fs::create_dir_all(dir)?;
    let mut staged = tempfile::Builder::new().make_in(dir, |name| fs::File::create_new(name))?;
    staged.write_all(bytes)?;
    guard(path)?;
    staged.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn process(args: &Css) -> Result<ExitCode, Error> {
    guard(&args.input)?;
    guard(&args.out_dir)?;
    if !args.input.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("css"))
        || !fs::symlink_metadata(&args.input)?.is_file()
    {
        return Err(Error::Input);
    }
    let stem = args.input.file_stem().and_then(|name| name.to_str()).ok_or(Error::Input)?;
    let input = sofi::cli_files::read_text_bytes(&args.input)?;
    let original = input.len();
    let bytes = if args.minify { minify(&input)? } else { input };
    let size = bytes.len();
    if let Some(limit) = args.max_bytes.filter(|&limit| size > limit) {
        return Err(Error::Budget { size, limit });
    }
    let full_hash = format!("{:x}", Sha256::digest(&bytes));
    let path = args.out_dir.join(format!("{stem}.{full_hash:.12}.css"));
    let (action, code) = match matches_output(&path, &bytes)? {
        CssOutputState::Unchanged => ("unchanged", ExitCode::SUCCESS),
        CssOutputState::NeedsWrite if args.check => ("would write", ExitCode::FAILURE),
        CssOutputState::NeedsWrite => {
            publish(&path, &args.out_dir, &bytes)?;
            ("wrote", ExitCode::SUCCESS)
        }
    };
    drop(writeln!(
        io::stdout(),
        "{action} {}: {original} bytes input, {size} bytes output",
        path.display()
    ));
    Ok(code)
}

pub(crate) fn run(args: &Css) -> ExitCode {
    process(args).unwrap_or_else(|error| {
        let lines = crate::render::render(&error, sofi_core::report::Format::Text);
        drop(writeln!(io::stderr(), "sofi css: {}", lines.join("\n")));
        ExitCode::from(2)
    })
}
