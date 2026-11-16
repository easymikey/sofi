//! `sofi pins` on the built binary, over the `sofi.toml` that `sofi add` wrote
//! against a local registry: what it lists, and that it writes nothing.

use std::{
    io,
    path::Path,
    process::{Command, Output},
};

use crate::support::{ICONS, KIT, MiniRegistry};

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

/// `sofi pins <args>` in `dir` with an empty home.
fn pins(dir: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg("pins")
        .args(args)
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .output()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_lists_each_pin_by_name_in_either_format_and_writes_nothing() {
        // given the icons and the kit added
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&[ICONS, KIT], None).unwrap();
        let dir = added.project.path();
        let before = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();

        // when the pins are listed in both formats, the registry out of reach
        std::fs::write(dir.join(".npmrc"), "registry=http://127.0.0.1:9/\n").unwrap();
        let text = pins(dir, &[]).unwrap();
        let json = pins(dir, &["--format", "json"]).unwrap();

        // then each pin is a line, and the file is as it was
        assert!(added.status.success(), "{}", stderr(&added));
        assert!(text.status.success(), "{}", stderr(&text));
        assert!(json.status.success(), "{}", stderr(&json));
        assert_eq!(stdout(&text), "@acme/icons 1.2.0\n@acme/ui-kit 1.1.0\nlit 3.3.1\n");
        assert_eq!(
            stdout(&json),
            concat!(
                r#"{"kind":"pin","name":"@acme/icons","version":"1.2.0"}"#,
                "\n",
                r#"{"kind":"pin","name":"@acme/ui-kit","version":"1.1.0"}"#,
                "\n",
                r#"{"kind":"pin","name":"lit","version":"3.3.1"}"#,
                "\n",
            )
        );
        assert_eq!(std::fs::read_to_string(dir.join("sofi.toml")).unwrap(), before);
    }

    #[test]
    fn pins_without_a_config_fails() {
        // given an empty folder
        let dir = tempfile::tempdir().unwrap();

        // when the pins are listed
        let run = pins(dir.path(), &[]).unwrap();

        // then it fails naming the file
        let text = stderr(&run);
        assert_eq!(run.status.code(), Some(2), "{text}");
        assert!(text.contains("sofi.toml does not exist"), "{text}");
    }
}
