//! Registry endpoints share connection pools, TLS policy and credential-safe errors.

use std::{io::ErrorKind, time::Duration};

use sofi_core::{
    advisory::AdvisoryRecord,
    exchange::{PackumentResponse, Registry},
    fetch::{self, RegistryError},
    file::Cause,
    package_name::{PackageId, PackageName},
    registry_url::TarballUrl,
};
use ureq::ResponseExt as _;

/// Keep-alive HTTP connection pools for verified TLS and per-registry strict-ssl opt-outs.
pub(crate) struct HttpPool {
    verified: ureq::Agent,
    unverified: ureq::Agent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CertPolicy {
    Verify,
    SkipNoRedirect,
}

impl HttpPool {
    /// Builds keep-alive HTTP agents with verified platform roots and a no-redirect strict-ssl bypass.
    pub(crate) fn new() -> Self {
        Self {
            verified: build_agent(CertPolicy::Verify),
            unverified: build_agent(CertPolicy::SkipNoRedirect),
        }
    }
}

fn select_agent<'a>(pool: &'a HttpPool, url: &str, registry: &Registry) -> &'a ureq::Agent {
    let exempt =
        url.parse::<ureq::http::Uri>().is_ok_and(|uri| allows_unverified_https(&uri, registry));
    if exempt { &pool.unverified } else { &pool.verified }
}

fn build_agent(policy: CertPolicy) -> ureq::Agent {
    let skip_verification = policy == CertPolicy::SkipNoRedirect;
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .disable_verification(skip_verification)
        .build();
    let builder = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .save_redirect_history(true)
        .tls_config(tls);
    let config = match policy {
        CertPolicy::Verify => builder,
        CertPolicy::SkipNoRedirect => builder.max_redirects(0),
    };
    ureq::Agent::new_with_config(config.build())
}

/// The largest tarball taken from the registry, so one response cannot fill memory.
const MAX_TARBALL: u64 = 256 * 1024 * 1024;

/// The largest packument or advisory response taken from a registry, so one response cannot fill memory.
const MAX_REGISTRY_JSON: u64 = 64 * 1024 * 1024;

/// The abbreviated packument is enough, and far smaller; npm asks the same way.
const PACKUMENT_ACCEPT: &str =
    "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8";

/// The registry did not answer `name`, for `kind`.
fn no_answer(name: &PackageName, registry: &Registry, kind: ErrorKind) -> RegistryError {
    RegistryError::NoAnswer {
        name: name.clone(),
        registry: registry.url.clone(),
        cause: Cause::from(kind),
    }
}

/// Add the token, scheme rule, and request timeout while preserving `HttpPool` connection sharing.
fn registry_request<B>(
    builder: ureq::RequestBuilder<B>,
    registry: &Registry,
    timeout_seconds: u64,
) -> ureq::RequestBuilder<B> {
    let uri = builder.uri_ref();
    let https_only = uri.and_then(ureq::http::Uri::scheme_str) == Some("https");
    let request = match uri.and_then(|target| registry.tokens.for_url(&target.to_string())) {
        Some(token) => builder.header("Authorization", token.expose()),
        None => builder,
    };
    request
        .config()
        .https_only(https_only)
        .timeout_global(Some(Duration::from_secs(timeout_seconds)))
        .build()
}

/// Checks the concrete request before allowing a registry's TLS exception.
fn allows_unverified_https(uri: &ureq::http::Uri, registry: &Registry) -> bool {
    uri.scheme_str() == Some("https")
        && uri.authority().is_some_and(|authority| {
            registry.allows_unverified_https(authority.as_str(), uri.path())
        })
}

/// Reports only the final host. Signed URLs and credentials must stay out of diagnostics.
fn access_denied(
    response: &ureq::http::Response<ureq::Body>,
    name: &PackageName,
    registry: &Registry,
) -> RegistryError {
    let uri = response.get_uri();
    let authority = uri
        .authority()
        .and_then(|authority| authority.as_str().rsplit('@').next())
        .unwrap_or_default();
    let status = response.status().as_u16();
    let help = if response.get_redirect_history().is_some_and(|history| history.len() > 1) {
        "no token was forwarded after the redirect; check access to the redirect destination"
            .to_owned()
    } else if registry.tokens.for_url(&uri.to_string()).is_some() {
        match status {
            401 => "a token was sent; check whether it is valid for this endpoint",
            _ => "a token was sent; check whether it has read access to this package",
        }
        .to_owned()
    } else if uri.to_string().starts_with(&format!("{}/", registry.url.as_str())) {
        "no token was sent; set SOFI_REGISTRY_TOKEN / SOFI_REGISTRY_AUTH (default) or SOFI_REGISTRIES_<NAME>_TOKEN / SOFI_REGISTRIES_<NAME>_AUTH".to_owned()
    } else {
        "no token was sent; the download endpoint does not match a configured registry credential scope".to_owned()
    };
    RegistryError::Unauthorized {
        name: name.clone(),
        authority: authority.into(),
        status,
        help: help.into_boxed_str(),
    }
}

/// The body of a successful answer; a missing `name` is `not_found`, which the
/// three requests word each their own way.
fn response_body(
    sent: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    name: &PackageName,
    registry: &Registry,
    not_found: RegistryError,
) -> Result<ureq::Body, RegistryError> {
    let response = sent.map_err(|error| request_error(name, registry, &error))?;
    match response.status().as_u16() {
        200..=299 => Ok(response.into_body()),
        401 | 403 => Err(access_denied(&response, name, registry)),
        404 => Err(not_found),
        _ => Err(no_answer(name, registry, ErrorKind::Other)),
    }
}

/// The tarball at `tarball` of `package`; it gets the configured credential whose
/// host, port, and path prefix match its URL, so no other host sees a token.
/// A redirect goes without the token: ureq drops `Authorization` when it follows one.
pub(in crate::shell) fn download_tarball(
    http: &HttpPool,
    package: &fetch::Package,
    tarball: &TarballUrl,
) -> Result<Vec<u8>, RegistryError> {
    let (name, registry) = (&package.id.name, &package.registry);
    let request = select_agent(http, tarball.as_str(), registry).get(tarball.as_str());
    response_body(
        registry_request(request, registry, 300).call(),
        name,
        registry,
        no_answer(name, registry, ErrorKind::NotFound),
    )?
    .with_config()
    .limit(MAX_TARBALL)
    .read_to_vec()
    .map_err(|error| no_answer(name, registry, io_error_kind(&error)))
}

/// Fetch and parse the packument of `name`.
pub(crate) fn fetch_packument(
    http: &HttpPool,
    name: &PackageName,
    registry: &Registry,
) -> Result<PackumentResponse, RegistryError> {
    let url = registry.url.packument_url(name);
    let request = select_agent(http, url.as_str(), registry)
        .get(url.as_str())
        .header("Accept", PACKUMENT_ACCEPT);
    let missing = RegistryError::NotFound { name: name.clone(), registry: registry.url.clone() };
    response_body(registry_request(request, registry, 60).call(), name, registry, missing)?
        .with_config()
        .limit(MAX_REGISTRY_JSON)
        .read_to_string()
        .map(|text| PackumentResponse::from(text.as_str()))
        .map_err(|error| no_answer(name, registry, io_error_kind(&error)))
}

/// Fetches the npm bulk advisories for one release.
pub(crate) fn fetch_advisories(
    http: &HttpPool,
    id: &PackageId,
    registry: &Registry,
) -> Result<Vec<AdvisoryRecord>, RegistryError> {
    let PackageId { name, version } = id;
    let request_body = serde_json::json!({ name.as_str(): [version.to_string()] }).to_string();
    let url = format!("{}/-/npm/v1/security/advisories/bulk", registry.url.as_str());
    let request =
        select_agent(http, &url, registry).post(&url).header("Content-Type", "application/json");
    let sent = registry_request(request, registry, 60).send(request_body.as_str());
    response_body(sent, name, registry, no_answer(name, registry, ErrorKind::NotFound))?
        .with_config()
        .limit(MAX_REGISTRY_JSON)
        .read_to_string()
        .map_err(|error| no_answer(name, registry, io_error_kind(&error)))
        .and_then(|body| {
            serde_json::from_str(&body)
                .ok()
                .and_then(|answer| parse_advisories(name, &answer))
                .ok_or_else(|| no_answer(name, registry, ErrorKind::InvalidData))
        })
}

fn advisory_record(advisory: &serde_json::Value) -> Option<AdvisoryRecord> {
    let id = advisory.get("url")?.as_str()?.rsplit('/').next()?;
    let title = advisory.get("title")?.as_str()?.split_whitespace().collect::<Vec<_>>();
    (!id.is_empty() && !id.contains(char::is_whitespace) && !title.is_empty())
        .then(|| AdvisoryRecord { id: id.to_owned(), title: title.join(" ") })
}

/// Reads npm's advisory identifiers and normalizes titles for single-line output.
fn parse_advisories(name: &PackageName, answer: &serde_json::Value) -> Option<Vec<AdvisoryRecord>> {
    let found = answer.as_object()?.iter().try_fold(None, |found, (package, records)| {
        let lines = records.as_array()?.iter().map(advisory_record).collect::<Option<Vec<_>>>()?;
        Some((package == name.as_str()).then_some(lines).or(found))
    })?;
    Some(found.unwrap_or_default())
}

/// The kind of IO failure `error` is the closest to.
fn io_error_kind(error: &ureq::Error) -> ErrorKind {
    if let ureq::Error::Io(source) = error {
        source.kind()
    } else if matches!(error, ureq::Error::Timeout(_)) {
        ErrorKind::TimedOut
    } else {
        ErrorKind::Other
    }
}

/// Separates certificate verification failures from ordinary network and I/O errors.
fn request_error(name: &PackageName, registry: &Registry, error: &ureq::Error) -> RegistryError {
    let tls = if let ureq::Error::Rustls(tls) = error {
        Some(tls)
    } else if let ureq::Error::Io(io) = error {
        io.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>())
    } else {
        None
    };
    let Some(rustls::Error::InvalidCertificate(certificate)) = tls else {
        return no_answer(name, registry, io_error_kind(error));
    };
    let reason = if matches!(certificate, rustls::CertificateError::UnknownIssuer) {
        fetch::CertificateError::UnknownIssuer
    } else {
        fetch::CertificateError::Rejected
    };
    RegistryError::Certificate { name: name.clone(), registry: registry.url.clone(), reason }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{self, ErrorKind},
        path::Path,
    };

    use rstest::rstest;
    use sofi_core::{
        fetch::{self, RegistryError},
        registries::Registries,
        registry_url::TarballUrl,
    };
    use sofi_test_common::serve_once;

    use crate::shell::{
        http::{
            HttpPool, allows_unverified_https, download_tarball, fetch_advisories, response_body,
        },
        tiny, tiny_with_env,
    };

    #[rstest]
    #[case("https://packages.example:8443/npm/@acme%2fui", true)]
    #[case("https://PACKAGES.example:8443/npm/ui.tgz", true)]
    #[case("https://packages.example:8443/npm-other/ui.tgz", false)]
    #[case("https://packages.example.other:8443/npm/ui.tgz", false)]
    #[case("https://packages.example/npm/ui.tgz", false)]
    #[case("http://packages.example:8443/npm/ui.tgz", false)]
    fn tls_exception_matches_only_the_registry_endpoint(#[case] url: &str, #[case] matches: bool) {
        let config = sofi_core::config::Config::read(
            Path::new("sofi.toml"),
            "[registries.corp]\nurl='https://packages.example:8443/npm/'\nscopes=['@corp']\nstrict-ssl=false",
            Registries::default(),
        ).unwrap();
        let registry = config.registries().of(&"@corp/ui".parse().unwrap());
        assert_eq!(allows_unverified_https(&url.parse().unwrap(), &registry), matches);
    }

    #[rstest]
    #[case("@corp/ui", "/team-mirror/ui.tgz", true)]
    #[case("@corp/ui", "/team/ui.tgz", false)]
    #[case("@corp/ui", "/team", false)]
    #[case("@corp/ui", "/private/ui.tgz", false)]
    #[case("@corp/ui", "/default/ui.tgz", false)]
    #[case("@corp/ui", "/previous/ui.tgz", false)]
    #[case("@corp/ui", "/team/test/ui.tgz", true)]
    #[case("@team/ui", "/team/test/ui.tgz", false)]
    #[case("@test/ui", "/other/ui.tgz", false)]
    fn a_tarball_under_a_nested_registry_uses_both_origin_and_destination_tls_policy(
        #[case] package: &str,
        #[case] path: &str,
        #[case] unverified: bool,
    ) {
        let config = sofi_core::config::Config::read(
            Path::new("sofi.toml"),
            r#"registry = "https://packages.example/default"
[registries.private]
url = "https://packages.example/private"
scopes = ["@private"]
[registries.previous]
url = "https://packages.example/previous"
scopes = ["@previous"]
[registries.corp]
url = "https://packages.example"
scopes = ["@corp"]
strict-ssl = false
[registries.verified]
url = "https://packages.example/team"
scopes = ["@team"]
[registries.test]
url = "https://packages.example/team/test"
scopes = ["@test"]
strict-ssl = false"#,
            Registries::default(),
        )
        .unwrap();
        let registry = config.registries().of(&package.parse().unwrap());
        let target = format!("https://packages.example{path}").parse().unwrap();
        assert_eq!(allows_unverified_https(&target, &registry), unverified);
    }

    #[rstest]
    #[case::unknown_issuer(
        true,
        Some(rustls::CertificateError::UnknownIssuer),
        Some(fetch::CertificateError::UnknownIssuer)
    )]
    #[case::unknown_issuer_direct(
        false,
        Some(rustls::CertificateError::UnknownIssuer),
        Some(fetch::CertificateError::UnknownIssuer)
    )]
    #[case::expired_certificate(
        true,
        Some(rustls::CertificateError::Expired),
        Some(fetch::CertificateError::Rejected)
    )]
    #[case::invalid_data(true, None, None)]
    fn a_registry_certificate_failure_has_a_trust_hint(
        #[case] wrapped: bool,
        #[case] rejected: Option<rustls::CertificateError>,
        #[case] expected: Option<fetch::CertificateError>,
    ) {
        let package = tiny("registry = \"https://packages.example/\"\n");
        let (name, registry) = (&package.id.name, &package.registry);
        let wire_error = match (wrapped, rejected) {
            (true, Some(reason)) => ureq::Error::Io(io::Error::new(
                ErrorKind::InvalidData,
                rustls::Error::InvalidCertificate(reason),
            )),
            (false, Some(reason)) => ureq::Error::Rustls(rustls::Error::InvalidCertificate(reason)),
            (_, None) => ureq::Error::Io(io::Error::from(ErrorKind::InvalidData)),
        };
        let missing =
            RegistryError::NotFound { name: name.clone(), registry: registry.url.clone() };
        let error = response_body(Err(wire_error), name, registry, missing).unwrap_err();
        if let Some(reason) = expected {
            assert_eq!(
                error,
                RegistryError::Certificate {
                    name: name.clone(),
                    registry: registry.url.clone(),
                    reason,
                }
            );
            let help = sofi_core::diagnostics::Diagnostic::help(&error).unwrap().to_string();
            assert!(help.contains("system certificate store"));
        } else {
            assert!(matches!(error, RegistryError::NoAnswer { .. }));
        }
    }

    const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";

    fn redirect(to: &str) -> String {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    }

    #[test]
    fn an_advisory_uses_the_token_for_its_request_path() {
        let response = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
        let (port, head) = serve_once(response.to_owned()).unwrap();
        let package = tiny_with_env(
            &format!(
                "registry = \"http://127.0.0.1:{port}/api\"\n\
                 [registries.audit]\n\
                 url = \"http://127.0.0.1:{port}/api/-/npm/v1/security\"\n\
                 scopes = [\"@audit\"]\n"
            ),
            &[("SOFI_REGISTRY_TOKEN", "metadata"), ("SOFI_REGISTRIES_AUDIT_TOKEN", "audit")],
        );
        fetch_advisories(&HttpPool::new(), &package.id, &package.registry).unwrap();
        let request = head.recv().unwrap();
        assert!(request.contains("authorization: bearer audit"));
        assert!(!request.contains("bearer metadata"));
    }

    #[test]
    fn a_tarball_goes_with_the_token_of_the_key_that_prefixes_its_url() {
        let (port, head) = serve_once(OK.to_owned()).unwrap();
        let package = tiny_with_env(
            &format!(
                "registry = \"http://127.0.0.1:{port}/api\"\n\
                 [registries.proj]\n\
                 url = \"http://127.0.0.1:{port}/projects/42\"\n\
                 scopes = [\"@proj\"]\n"
            ),
            &[("SOFI_REGISTRIES_PROJ_TOKEN", "project")],
        );
        let url =
            TarballUrl::try_from(format!("http://127.0.0.1:{port}/projects/42/tiny.tgz").as_str())
                .unwrap();

        let bytes = download_tarball(&HttpPool::new(), &package, &url).unwrap();

        assert_eq!(bytes, b"ok");
        assert!(head.recv().unwrap().contains("authorization: bearer project"));
    }

    #[rstest]
    #[case::direct(false, "a token was sent")]
    #[case::redirected(true, "no token was forwarded")]
    fn a_forbidden_tarball_names_the_download_host_and_its_credentials(
        #[case] redirected: bool,
        #[case] advice: &str,
    ) {
        let denied = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (download, seen) = serve_once(denied.to_owned()).unwrap();
        let target = format!("http://127.0.0.1:{download}/tiny.tgz?signature=hidden");
        let registry = if redirected { serve_once(redirect(&target)).unwrap().0 } else { 1 };
        let package = tiny_with_env(
            &format!(
                "registry = \"http://127.0.0.1:{registry}\"\n\
                 [registries.dl]\n\
                 url = \"http://127.0.0.1:{download}\"\n\
                 scopes = [\"@dl\"]\n"
            ),
            &[("SOFI_REGISTRIES_DL_TOKEN", "secret")],
        );
        let origin =
            if redirected { format!("http://127.0.0.1:{registry}/tiny.tgz") } else { target };
        let url = TarballUrl::try_from(origin.as_str()).unwrap();
        let error = download_tarball(&HttpPool::new(), &package, &url).unwrap_err();
        assert_eq!(error.to_string(), format!("127.0.0.1:{download} returned HTTP 403 for tiny"));
        assert!(matches!(error, RegistryError::Unauthorized { help, .. } if help.contains(advice)));
        assert_eq!(seen.recv().unwrap().contains("authorization: bearer secret"), !redirected);
    }

    #[test]
    fn a_redirect_to_another_host_does_not_carry_the_token() {
        let (other, seen_by_other) = serve_once(OK.to_owned()).unwrap();
        let (own, seen_by_own) =
            serve_once(redirect(&format!("http://127.0.0.1:{other}/tiny.tgz"))).unwrap();
        let package = tiny_with_env(
            &format!("registry = \"http://127.0.0.1:{own}\"\n"),
            &[("SOFI_REGISTRY_TOKEN", "s3cret")],
        );
        let url =
            TarballUrl::try_from(format!("http://127.0.0.1:{own}/tiny.tgz").as_str()).unwrap();

        let bytes = download_tarball(&HttpPool::new(), &package, &url).unwrap();

        assert_eq!(bytes, b"ok");
        assert!(seen_by_own.recv().unwrap().contains("bearer s3cret"));
        assert!(!seen_by_other.recv().unwrap().contains("authorization"));
    }
}
