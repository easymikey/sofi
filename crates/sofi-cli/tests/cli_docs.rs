use std::{fs, path::Path};

fn write_reference(page: &str) -> std::io::Result<()> {
    if std::env::var_os("SOFI_BLESS").is_some() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/cli.md");
        fs::write(path, page)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    #[test]
    fn the_cli_reference() {
        let page = sofi_cli::cli::reference();
        assert!(
            sofi_cli::Cli::command()
                .get_subcommands()
                .all(|command| page.contains(&format!("## `sofi {}`", command.get_name())))
        );
        crate::cli_docs::write_reference(&page).unwrap();
    }
}
