//! Resolving a library's dependency tree from an npm registry, on the built
//! binary against a static registry.

use std::process::Output;

use crate::support::{MiniRegistry, add, cached_dir};

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

/// The `name@version` of each pin `sofi add` says is new.
fn pinned(output: &Output) -> Vec<String> {
    stdout(output)
        .lines()
        .filter_map(|line| line.strip_prefix("+ "))
        .filter_map(|line| line.split_once(' '))
        .map(|(name, version)| format!("{name}@{version}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_pins_the_highest_matching_version_and_its_transitive_packages() {
        // given a registry with several versions of the kit and of lit
        let registry = MiniRegistry::start(None).unwrap();

        // when the kit is asked for with a tilde range
        let output = registry.add(&["@acme/ui-kit@~1.0.0"], None).unwrap();

        // then the kit stays on 1.0.0 and its packages are pinned at their highest
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(pinned(&output), ["@acme/icons@1.2.0", "@acme/ui-kit@1.0.0", "lit@3.3.1"]);
    }

    #[test]
    fn every_pinned_package_comes_with_its_integrity_and_is_downloaded() {
        // given a registry
        let registry = MiniRegistry::start(None).unwrap();

        // when the kit is added
        let added = registry.add(&["@acme/ui-kit@^1"], None).unwrap();

        // then lit is pinned with a sha512 integrity and its tarball is in the
        // cache
        let config = std::fs::read_to_string(added.project.path().join("sofi.toml")).unwrap();
        assert!(config.contains("lit = { version = \"3.3.1\", integrity = \"sha512-"), "{config}");
        assert_eq!(pinned(&added).get(1).map(String::as_str), Some("@acme/ui-kit@1.1.0"));
        assert!(cached_dir(added.project.path(), "lit").unwrap().is_dir());
    }

    #[test]
    fn two_libraries_that_need_different_lit_majors_conflict_naming_both() {
        // given a kit that needs lit 3.1 and a legacy library that needs lit 2
        let registry = MiniRegistry::start(None).unwrap();

        // when both are asked for
        let output = registry.add(&["@acme/ui-kit@^1", "@acme/legacy"], None).unwrap();

        // then nothing is pinned and the error names lit and both requesters
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains(
            "no version of lit satisfies ^2.0.0 asked by @acme/legacy@1.0.0 and ^3.1.0 asked by @acme/ui-kit@1.1.0"
        ));
    }

    #[test]
    fn a_registry_that_wants_a_token_is_named_when_there_is_none_or_it_is_wrong() {
        // given a registry that requires a token
        let registry = MiniRegistry::start(Some("s3cret")).unwrap();

        // when a library is resolved without a token or with a wrong one
        let without = registry.add(&["lit"], None).unwrap();
        let wrong = registry.add(&["lit"], Some("nope")).unwrap();
        let right = registry.add(&["lit"], Some("s3cret")).unwrap();

        // then the first two fail naming the registry host, the last one resolves
        let refusal =
            format!("the registry {} refused to send lit without a token", registry.host());
        assert_eq!(without.status.code(), Some(2));
        assert!(stderr(&without).contains(&refusal));
        assert!(stderr(&wrong).contains(&refusal));
        assert_eq!(pinned(&right), ["lit@3.3.1"]);
    }

    #[test]
    fn an_unknown_package_is_reported_by_name() {
        // given a registry without a package called nope
        let registry = MiniRegistry::start(None).unwrap();

        // when it is asked for
        let output = registry.add(&["nope@^1"], None).unwrap();

        // then the error names the package and the registry
        assert_eq!(output.status.code(), Some(2));
        assert!(
            stderr(&output).contains(&format!("package nope was not found on {}", registry.host()))
        );
    }

    #[test]
    fn a_scope_goes_to_its_registry_with_the_token_and_the_rest_to_the_public_one() {
        // given a private registry for @acme that wants a token, a public one for
        // the rest, and the token in the environment
        let public = MiniRegistry::start(None).unwrap();
        let private = MiniRegistry::start(Some("s3cret")).unwrap();
        let npmrc = format!(
            "registry={}\n@acme:registry={}\n//{}/:_authToken=${{ACME_TOKEN}}\n",
            public.url,
            private.url,
            private.host()
        );

        // when the kit and, through it, its icons and lit are added
        let output = add(&npmrc, "", &[("ACME_TOKEN", "s3cret")], &["@acme/ui-kit@^1"]).unwrap();

        // then the three packages are pinned, the private registry was asked with
        // the token, and the public one, asked for lit only, never saw the token
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(pinned(&output), ["@acme/icons@1.2.0", "@acme/ui-kit@1.1.0", "lit@3.3.1"]);
        let bearer = Some("Bearer s3cret".to_owned());
        let (asked_private, asked_public) = (private.authorizations(), public.authorizations());
        assert!(!asked_private.is_empty() && asked_private.iter().all(|seen| *seen == bearer));
        assert!(!asked_public.is_empty() && asked_public.iter().all(Option::is_none));
    }

    #[test]
    fn a_scope_without_a_token_line_says_which_line_to_add() {
        // given a private registry for @acme and an .npmrc without its token
        let private = MiniRegistry::start(Some("s3cret")).unwrap();
        let npmrc = format!("@acme:registry={}\n", private.url);

        // when the kit is resolved
        let output = add(&npmrc, "", &[], &["@acme/ui-kit"]).unwrap();

        // then the error names the host and package, and the help the exact line
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(
            stderr(&output),
            format!(
                "looking up @acme/ui-kit from {url}\n  × cannot ask the registry\n  ╰─▶   × the registry {host} refused to send @acme/ui-kit without a token\n        help: add the line //{host}/:_authToken=${{NPM_TOKEN}} to .npmrc\n\n",
                url = private.url,
                host = private.host()
            )
        );
    }

    #[test]
    fn a_plain_http_registry_in_npmrc_says_to_use_https() {
        // given an .npmrc whose registry is another machine over plain http
        let npmrc = "registry=http://npm.acme.dev\n";

        // when anything is resolved
        let output = add(npmrc, "", &[], &["lit"]).unwrap();

        // then the help of the error two levels down is printed
        assert_eq!(output.status.code(), Some(2));
        assert!(
            stderr(&output)
                .contains("help: use https, or http only for localhost, 127.0.0.1 or [::1]"),
            "{}",
            stderr(&output)
        );
    }

    #[test]
    fn a_token_variable_that_is_not_set_is_named() {
        // given a token line that reads ACME_TOKEN, which the environment lacks
        let public = MiniRegistry::start(None).unwrap();
        let npmrc =
            format!("registry={}\n//{}/:_authToken=${{ACME_TOKEN}}\n", public.url, public.host());

        // when anything is resolved
        let output = add(&npmrc, "", &[], &["lit"]).unwrap();

        // then the error names the variable and nothing was requested
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("ACME_TOKEN"));
        assert!(
            stderr(&output)
                .contains("  help: set ACME_TOKEN, or remove the .npmrc line that uses it")
        );
        assert_eq!(public.authorizations(), Vec::<Option<String>>::new());
    }

    #[test]
    fn the_project_npmrc_wins_over_home_and_home_fills_in_what_it_lacks() {
        // given a project that sets the registry only and a home that sets a dead
        // registry and the token
        let private = MiniRegistry::start(Some("s3cret")).unwrap();
        let project = format!("registry={}\n", private.url);
        let home =
            format!("registry=http://127.0.0.1:1\n//{}/:_authToken=s3cret\n", private.host());

        // when lit is resolved
        let output = add(&project, &home, &[], &["lit"]).unwrap();

        // then the project's registry is asked with the home's token
        assert_eq!(pinned(&output), ["lit@3.3.1"]);
    }

    #[test]
    fn an_unknown_scoped_package_on_the_default_registry_hints_at_a_scope_line() {
        // given a default registry that does not know @nope/pkg and has no line
        // for the @nope scope
        let public = MiniRegistry::start(None).unwrap();
        let npmrc = format!("registry={}\n", public.url);

        // when it is asked for
        let output = add(&npmrc, "", &[], &["@nope/pkg"]).unwrap();

        // then the help gives the line to add
        assert_eq!(output.status.code(), Some(2));
        assert!(
            stderr(&output)
                .contains("help: if @nope is private, add the line @nope:registry=<URL> to .npmrc")
        );
    }

    #[test]
    fn a_token_is_never_shown_on_stderr() {
        // given a private registry and a wrong token for it
        let registry = MiniRegistry::start(Some("s3cret")).unwrap();

        // when a package is added with the wrong token and with the right one
        let wrong = registry.add(&["lit"], Some("hunter2")).unwrap();
        let right = registry.add(&["@acme/ui-kit"], Some("s3cret")).unwrap();

        // then neither run shows its token on stderr
        assert!(!stderr(&wrong).contains("hunter2"), "{}", stderr(&wrong));
        assert!(!stderr(&right).contains("s3cret"), "{}", stderr(&right));
    }
}
