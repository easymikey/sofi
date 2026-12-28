use std::path::PathBuf;

use clap::{CommandFactory, Parser};
use sofi_core::{Responses, Round, codegen::Backend};

use crate::cli::{Cli, Subcommand};

#[test]
fn the_command_line_has_no_flag_twice() {
    Cli::command().debug_assert();
}

#[rstest::rstest]
#[case("add")]
#[case("init")]
fn registry_errors_explain_the_problem_without_echoing_the_input(#[case] command: &str) {
    let error = Cli::try_parse_from([
        "sofi",
        command,
        "@acme/kit",
        "--registry",
        "https://fixture-user:fixture-password@registry.example",
    ])
    .unwrap_err();
    let message = error.to_string();
    assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
    assert!(message.contains("--registry <URL>") && message.contains("remove the user name"));
    assert!(!message.contains("fixture-user") && !message.contains("fixture-password"));
}

#[test]
fn a_command_without_a_plan_is_left_to_the_caller() {
    let cli =
        Cli::try_parse_from(["sofi", "gen", "--output", "out.rs", "--manifest", "a.json"]).unwrap();
    let Subcommand::Generate(args) = cli.command else { panic!("expected gen") };
    assert!(!sofi_core::cli::Generate::from(*args).uses_config_jobs());
}

#[test]
fn init_without_a_spec_is_refused_by_clap() {
    let parsed = Cli::try_parse_from(["sofi", "init"]);
    assert_eq!(
        parsed.err().map(|error| error.kind()),
        Some(clap::error::ErrorKind::MissingRequiredArgument)
    );
}

#[test]
fn the_global_flags_come_before_or_after_the_command() {
    let before = Cli::try_parse_from(["sofi", "-v", "remove", "kit"]).unwrap();
    let after = Cli::try_parse_from(["sofi", "remove", "kit", "-v"]).unwrap();
    assert!(before.verbose && after.verbose);
    let both = Cli::try_parse_from(["sofi", "-q", "-v", "remove", "kit"]);
    assert_eq!(
        both.err().map(|error| error.kind()),
        Some(clap::error::ErrorKind::ArgumentConflict)
    );
}

#[rstest::rstest]
#[case(&["--color=auto", "gen", "--color=never"])]
#[case(&["registry", "-v", "set", "--verbose"])]
#[case(&["registry", "-q", "default", "-v"])]
fn duplicate_globals_are_rejected_across_command_levels(#[case] args: &[&str]) {
    let error = crate::cli::binary_command()
        .try_get_matches_from(std::iter::once("sofi").chain(args.iter().copied()))
        .unwrap_err();
    assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
}

#[test]
fn updating_a_parse_checks_flags_on_both_sides_of_the_command() {
    let mut cli = Cli::try_parse_from(["sofi", "gen"]).unwrap(); // mut: clap updates a parsed command in place
    let result = cli.try_update_from(["sofi", "-v", "generate", "--verbose"]);
    assert_eq!(result.unwrap_err().kind(), clap::error::ErrorKind::ArgumentConflict);
    assert!(!cli.verbose);
    cli.try_update_from(["sofi", "-v", "generate"]).unwrap();
    assert!(cli.verbose);
}

#[test]
fn guarantee_generate_update_cannot_add_config_to_explicit_manifests() {
    let mut cli =
        Cli::try_parse_from(["sofi", "gen", "--output", "ui.rs", "--manifest", "ui.json"]).unwrap();
    let error = cli.try_update_from(["sofi", "gen", "--config", "other.toml"]).unwrap_err();
    assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
    let Subcommand::Generate(args) = cli.command else { panic!("expected gen") };
    assert_eq!(args.config, PathBuf::from("sofi.toml"));
    assert_eq!(args.manifests, [PathBuf::from("ui.json")]);
}

#[test]
fn guarantee_init_update_cannot_combine_output_owners() {
    let mut cli = Cli::try_parse_from(["sofi", "init", "kit", "--output", "ui.rs"]).unwrap();
    let error = cli.try_update_from(["sofi", "init", "kit", "--build-rs"]).unwrap_err();
    assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
    let Subcommand::Init(init) = cli.command else { panic!("expected init") };
    assert!(!init.build_rs);
    assert_eq!(init.output, Some(PathBuf::from("ui.rs")));
}

#[test]
fn guarantee_generate_update_cannot_check_and_write_editor_data() {
    let mut cli = Cli::try_parse_from(["sofi", "gen", "--css-data", "data.json"]).unwrap();
    let error = cli.try_update_from(["sofi", "gen", "--check"]).unwrap_err();
    assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
    let Subcommand::Generate(args) = cli.command else { panic!("expected gen") };
    assert!(!args.check);
    assert_eq!(args.css_data, Some(PathBuf::from("data.json")));
}

#[rstest::rstest]
#[case::man(&["man", "gen"], &["man", "--dir", "docs"])]
#[case::lint(&["lint", "--manifest", "kit.json", "view.rs"], &["lint", "--config", "sofi.toml", "view.rs"])]
#[case::data(&["gen", "--vscode-data", "out.json"], &["gen", "--check"])]
fn guarantee_updates_reject_conflicts_with_retained_options(
    #[case] before: &[&str],
    #[case] after: &[&str],
) {
    let mut cli =
        Cli::try_parse_from(std::iter::once("sofi").chain(before.iter().copied())).unwrap();
    let result = cli.try_update_from(std::iter::once("sofi").chain(after.iter().copied()));
    assert_eq!(result.unwrap_err().kind(), clap::error::ErrorKind::ArgumentConflict);
}

#[test]
fn guarantee_global_defaults_replace_instead_of_retaining_quiet() {
    let mut cli = Cli::try_parse_from(["sofi", "-q", "gen"]).unwrap();
    cli.try_update_from(["sofi", "-v", "gen"]).unwrap();
    assert!(cli.verbose && !cli.quiet);
}

/// How many events the first round of `sofi <flag> remove kit` told.
fn event_count(flag: &str) -> usize {
    let cli = Cli::try_parse_from(["sofi", flag, "remove", "kit"]).unwrap();
    let Subcommand::Remove(args) = cli.command else { panic!("expected remove") };
    let round = sofi_core::execute(
        sofi_core::cli::Remove::from(args),
        &Responses::default(),
        (cli.quiet, cli.verbose).into(),
    );
    match round {
        Round::Requests { events, .. } => events.len(),
        Round::Done { .. } => panic!("expected requests"),
    }
}

#[test]
fn the_quiet_run_tells_less_than_the_verbose_one() {
    assert_eq!((event_count("-q"), event_count("-v")), (0, 3));
}

#[test]
fn add_accepts_short_output_flag() {
    let cli =
        Cli::try_parse_from(["sofi", "add", "@acme/ui", "--backend", "maud", "-o", "src/ui.rs"])
            .unwrap();
    assert!(matches!(
        cli.command,
        Subcommand::Add(ref add)
            if add.backend == Some(Backend::Maud)
                && add.output == Some(PathBuf::from("src/ui.rs"))
    ));
}
