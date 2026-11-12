//! Resolving a library's dependency tree from an npm registry, on the built
//! binary against a static registry.
#![expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]

mod support;

use std::process::Output;

use support::{MiniRegistry, debug_resolve};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The `name@version` of each line of a resolution.
fn pinned(output: &Output) -> Vec<String> {
    stdout(output)
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_range_pins_the_highest_matching_version_and_its_transitive_packages() -> TestResult
{
    // given a registry with several versions of the kit and of lit
    let registry = MiniRegistry::start(None)?;

    // when the kit is asked for with a tilde range
    let output = registry.resolve(&["@acme/ui-kit@~1.0.0"], None)?;

    // then the kit stays on 1.0.0 and its packages are pinned at their highest
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        pinned(&output),
        ["@acme/icons@1.2.0", "@acme/ui-kit@1.0.0", "lit@3.3.1"]
    );
    Ok(())
}

#[test]
fn every_pinned_package_comes_with_its_tarball_and_integrity() -> TestResult {
    // given a registry
    let registry = MiniRegistry::start(None)?;

    // when the kit is resolved
    let output = registry.resolve(&["@acme/ui-kit@^1"], None)?;

    // then each line says where to download the package and how to verify it
    let lit = stdout(&output)
        .lines()
        .find(|line| line.starts_with("lit@"))
        .map(str::to_owned)
        .ok_or("lit is not pinned")?;
    assert_eq!(
        pinned(&output).get(1).map(String::as_str),
        Some("@acme/ui-kit@1.1.0")
    );
    assert!(lit.starts_with(&format!(
        "lit@3.3.1 {}/tarballs/lit/lit-3.3.1.tgz sha512-",
        registry.url
    )));
    Ok(())
}

#[test]
fn two_libraries_that_need_different_lit_majors_conflict_naming_both() -> TestResult {
    // given a kit that needs lit 3.1 and a legacy library that needs lit 2
    let registry = MiniRegistry::start(None)?;

    // when both are asked for
    let output = registry.resolve(&["@acme/ui-kit@^1", "@acme/legacy"], None)?;

    // then nothing is pinned and the error names lit and both requesters
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains(
        "no version of lit satisfies ^2.0.0 (asked by @acme/legacy@1.0.0) and ^3.1.0 (asked by @acme/ui-kit@1.1.0)"
    ));
    Ok(())
}

#[test]
fn a_registry_that_wants_a_token_is_named_when_there_is_none_or_it_is_wrong()
-> TestResult {
    // given a registry that requires a token
    let registry = MiniRegistry::start(Some("s3cret"))?;

    // when a library is resolved without a token or with a wrong one
    let without = registry.resolve(&["lit"], None)?;
    let wrong = registry.resolve(&["lit"], Some("nope"))?;
    let right = registry.resolve(&["lit"], Some("s3cret"))?;

    // then the first two fail naming the registry host, the last one resolves
    let refusal = format!("{} needs a token for lit", registry.host());
    assert_eq!(without.status.code(), Some(2));
    assert!(stderr(&without).contains(&refusal));
    assert!(stderr(&wrong).contains(&refusal));
    assert_eq!(pinned(&right), ["lit@3.3.1"]);
    Ok(())
}

#[test]
fn an_unknown_package_is_reported_by_name() -> TestResult {
    // given a registry without a package called nope
    let registry = MiniRegistry::start(None)?;

    // when it is asked for
    let output = registry.resolve(&["nope@^1"], None)?;

    // then the error names the package and the registry
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains(&format!(
        "package nope was not found on {}",
        registry.host()
    )));
    Ok(())
}

/// The tarball origin of each pinned package: `(name@version, registry url)`.
fn origins(output: &Output) -> Vec<(String, String)> {
    stdout(output)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some((
                fields.next()?.to_owned(),
                fields.next()?.split("/tarballs/").next()?.to_owned(),
            ))
        })
        .collect()
}

#[test]
fn a_scope_goes_to_its_registry_with_the_token_and_the_rest_to_the_public_one()
-> TestResult {
    // given a private registry for @acme that wants a token, a public one for
    // the rest, and the token in the environment
    let public = MiniRegistry::start(None)?;
    let private = MiniRegistry::start(Some("s3cret"))?;
    let npmrc = format!(
        "registry={}\n@acme:registry={}\n//{}/:_authToken=${{ACME_TOKEN}}\n",
        public.url,
        private.url,
        private.host()
    );

    // when the kit and, through it, its icons and lit are resolved
    let output = debug_resolve(
        &npmrc,
        "",
        &[("ACME_TOKEN", "s3cret")],
        &["@acme/ui-kit@^1"],
    )?;

    // then the scoped packages come from the private registry, lit from the
    // public one, and only the private one ever saw the token
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        origins(&output),
        [
            ("@acme/icons@1.2.0".to_owned(), private.url.clone()),
            ("@acme/ui-kit@1.1.0".to_owned(), private.url.clone()),
            ("lit@3.3.1".to_owned(), public.url.clone()),
        ]
    );
    let bearer = Some("Bearer s3cret".to_owned());
    assert_eq!(private.authorizations(), [bearer.clone(), bearer]);
    assert_eq!(public.authorizations(), [None]);
    Ok(())
}

#[test]
fn a_scope_without_a_token_line_says_which_line_to_add() -> TestResult {
    // given a private registry for @acme and an .npmrc without its token
    let private = MiniRegistry::start(Some("s3cret"))?;
    let npmrc = format!("@acme:registry={}\n", private.url);

    // when the kit is resolved
    let output = debug_resolve(&npmrc, "", &[], &["@acme/ui-kit"])?;

    // then the error names the host and package, and the help the exact line
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        stderr(&output),
        format!(
            "sofi: {host} needs a token for @acme/ui-kit\nsofi: help: add this line to .npmrc: //{host}/:_authToken=${{NPM_TOKEN}}\n",
            host = private.host()
        )
    );
    Ok(())
}

#[test]
fn a_token_variable_that_is_not_set_is_named() -> TestResult {
    // given a token line that reads ACME_TOKEN, which the environment lacks
    let public = MiniRegistry::start(None)?;
    let npmrc = format!(
        "registry={}\n//{}/:_authToken=${{ACME_TOKEN}}\n",
        public.url,
        public.host()
    );

    // when anything is resolved
    let output = debug_resolve(&npmrc, "", &[], &["lit"])?;

    // then the error names the variable and nothing was requested
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("ACME_TOKEN"));
    assert_eq!(public.authorizations(), Vec::<Option<String>>::new());
    Ok(())
}

#[test]
fn the_project_npmrc_wins_over_home_and_home_fills_in_what_it_lacks() -> TestResult {
    // given a project that sets the registry only and a home that sets a dead
    // registry and the token
    let private = MiniRegistry::start(Some("s3cret"))?;
    let project = format!("registry={}\n", private.url);
    let home = format!(
        "registry=http://127.0.0.1:1\n//{}/:_authToken=s3cret\n",
        private.host()
    );

    // when lit is resolved
    let output = debug_resolve(&project, &home, &[], &["lit"])?;

    // then the project's registry is asked with the home's token
    assert_eq!(pinned(&output), ["lit@3.3.1"]);
    Ok(())
}

#[test]
fn an_unknown_scoped_package_on_the_default_registry_hints_at_a_scope_line()
-> TestResult {
    // given a default registry that does not know @nope/pkg and has no line
    // for the @nope scope
    let public = MiniRegistry::start(None)?;
    let npmrc = format!("registry={}\n", public.url);

    // when it is asked for
    let output = debug_resolve(&npmrc, "", &[], &["@nope/pkg"])?;

    // then the help gives the line to add
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains(
        "sofi: help: if @nope is a private scope, add this line to .npmrc: @nope:registry=https://…"
    ));
    Ok(())
}
