use crate::diagnostics::Entry;

pub(crate) const NETWORK: &str = "check the network and run again";
pub(crate) const ISSUER: &str = "check the certificate chain; for a corporate registry, check your organization's CA in the system certificate store";
pub(crate) const CERTIFICATE: &str = "Check the hostname, certificate dates and system certificate store with the registry administrator.";
pub(crate) const PACKUMENT: &str = "a proxy or a login page may answer in place of the registry";
pub(crate) const VERSION: &str = "the release may be unpublished: pin another one with sofi update";
pub(crate) const SHASUM: &str =
    "use a version or registry that provides SHA-256, SHA-384 or SHA-512 in dist.integrity";
pub(crate) const ARCHIVE: &str = "run again; if it stays, the registry serves a damaged file";
pub(crate) const STORE: &str = "check that the cache directory is writable and the disk has room";
pub(crate) const CACHE: &str = "set XDG_CACHE_HOME or HOME";
pub(crate) const CHANGED: &str = "check it, then run again with --accept-tarball-change";

pub(in crate::diagnostics) static ENTRIES: &[Entry] = &[
    Entry {
        code: "SOFI0300",
        title: "Missing .npmrc variable",
        help: "Set the named environment variable or remove the setting that uses it.",
        explanation: "A reference in .npmrc has no value in the environment of the Sofi process. If CI defines \
            NPM_TOKEN, use that exact name and keep the token itself out of the file.",
        incorrect: "//packages.example/:_authToken=${PUBLISH_TOKEN}",
        correct: "//packages.example/:_authToken=${NPM_TOKEN}",
        related: &["SOFI0301", "SOFI0315"],
    },
    Entry {
        code: "SOFI0301",
        title: "Unclosed .npmrc variable",
        help: "Close each variable reference with } on the same line.",
        explanation: "A reference beginning with ${ must end before the line ends. Check the braces even when \
            the variable is already set.",
        incorrect: "registry=https://${REGISTRY_HOST/",
        correct: "registry=https://${REGISTRY_HOST}/",
        related: &["SOFI0300"],
    },
    Entry {
        code: "SOFI0302",
        title: "Invalid expanded registry URL",
        help: "Check how the variables in .npmrc combine into an absolute HTTPS URL.",
        explanation: "Sofi hides the expanded setting because it may contain private values. If REGISTRY_URL \
            already contains a full URL, use it directly rather than adding a second scheme or port.",
        incorrect: "registry=https://packages.example:${REGISTRY_URL}/",
        correct: "registry=${REGISTRY_URL}",
        related: &["SOFI0300", "SOFI0303"],
    },
    Entry {
        code: "SOFI0303",
        title: "Invalid .npmrc registry URL",
        help: "Use an absolute HTTPS registry URL without embedded credentials.",
        explanation: "The registry setting must identify a registry endpoint, not just a hostname. Keep \
            authentication in a separate token setting scoped to the registry.",
        incorrect: "@acme:registry=packages.example/npm/",
        correct: "@acme:registry=https://packages.example/npm/",
        related: &["SOFI0302", "SOFI0315"],
    },
    Entry {
        code: "SOFI0304",
        title: "Multiple .npmrc problems",
        help: "Fix each listed setting and check the variables available to Sofi.",
        explanation: "Several independent settings failed validation. Correcting only the default registry \
            will not repair an invalid scope route.",
        incorrect: "registry=npmjs.org\n@acme:registry=packages.example",
        correct: "registry=https://registry.npmjs.org/\n@acme:registry=https://packages.example/",
        related: &["SOFI0300", "SOFI0303"],
    },
    Entry {
        code: "SOFI0310",
        title: "Registry unreachable",
        help: NETWORK,
        explanation: "Sofi could not get a usable response. Check the registry hostname, network access and \
            proxy settings. A stale mirror address can send every request to the wrong host.",
        incorrect: "registry=https://registry.invalid/",
        correct: "registry=https://registry.npmjs.org/",
        related: &["SOFI0311", "SOFI0316"],
    },
    Entry {
        code: "SOFI0311",
        title: "Unknown registry certificate issuer",
        help: ISSUER,
        explanation: "The client could not chain the server certificate to a trusted issuer. Have the \
            administrator serve the required intermediate certificates and verify the trust anchor \
            independently.",
        incorrect: "Server chain: packages.example leaf only; intermediate missing",
        correct: "Server chain: packages.example leaf and issuing intermediate; root trusted locally",
        related: &["SOFI0312"],
    },
    Entry {
        code: "SOFI0312",
        title: "Registry certificate rejected",
        help: CERTIFICATE,
        explanation: "TLS verification failed. The certificate may be expired or issued for a different \
            hostname. Use the documented endpoint and have the server certificate corrected rather \
            than disabling verification.",
        incorrect: "Registry host: mirror.example; certificate valid only for packages.example",
        correct: "Registry host: packages.example; certificate valid for packages.example",
        related: &["SOFI0311"],
    },
    Entry {
        code: "SOFI0313",
        title: "Package not found",
        help: "Check the package spelling and the registry that serves it.",
        explanation: "The registry did not find the requested package. Check its published name first, then \
            verify the route if it is available only on a private registry. Here the publisher \
            lists only @acme/button.",
        incorrect: "sofi add @acme/buttons",
        correct: "sofi add @acme/button",
        related: &["SOFI0314", "SOFI0317"],
    },
    Entry {
        code: "SOFI0314",
        title: "Scoped package missing without a registry route",
        help: "Check the scope and add its private registry to .npmrc if needed.",
        explanation: "The package was not found and its scope has no registry route. If the publisher hosts \
            @acme packages separately, add a route for that scope rather than changing the default \
            for all packages.",
        incorrect: "registry=https://registry.npmjs.org/",
        correct: "registry=https://registry.npmjs.org/\n@acme:registry=https://packages.example/",
        related: &["SOFI0313", "SOFI0315"],
    },
    Entry {
        code: "SOFI0315",
        title: "Registry access denied",
        help: "Check read permission and the token scope for the responding server.",
        explanation: "The server refused access. Confirm that the token is valid and covers the intended host, \
            port and path. For a registry under /npm/, a token scoped to /other/ will not be sent. Do \
            not send credentials to an unverified redirect target.",
        incorrect: "//packages.example/other/:_authToken=${NPM_TOKEN}",
        correct: "//packages.example/npm/:_authToken=${NPM_TOKEN}",
        related: &["SOFI0300", "SOFI0314"],
    },
    Entry {
        code: "SOFI0316",
        title: "Invalid registry package metadata",
        help: PACKUMENT,
        explanation: "The response was not a readable npm package metadata document (packument). Check that \
            the endpoint returns JSON rather than an HTML sign-in page and that versions is an object \
            keyed by version.",
        incorrect: "{\"versions\":[]}",
        correct: "{\"versions\":{}}",
        related: &["SOFI0310", "SOFI0315"],
    },
    Entry {
        code: "SOFI0317",
        title: "Pinned release unavailable",
        help: VERSION,
        explanation: "The registry metadata contains no usable entry for the pinned version. Check the mirror \
            and requested range. If a release was removed, choose an available compatible version and \
            refresh the pins.",
        incorrect: "Mirror serves lit 3.3.1; project requires lit 3.3.0",
        correct: "Mirror serves lit 3.3.1; project requires lit ^3.3.0",
        related: &["SOFI0318", "SOFI0400"],
    },
    Entry {
        code: "SOFI0318",
        title: "Legacy shasum without supported integrity",
        help: SHASUM,
        explanation: "A legacy SHA-1 shasum alone cannot establish a trusted pin. Use a release with a \
            supported digest generated from the actual archive. These examples show the digest fields \
            of dist.",
        incorrect: "{\"shasum\":\"99e6da15afff85964b3a5b02fe0baa19677517a0\"}",
        correct: "{\"integrity\":\"sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=\"}",
        related: &["SOFI0317", "SOFI0319"],
    },
    Entry {
        code: "SOFI0319",
        title: "Tarball integrity mismatch",
        help: "Stop and verify the download source against the trusted pin before retrying.",
        explanation: "The downloaded bytes did not hash to the pinned digest. A corrupt mirror or an \
            unexpected replacement can cause this. Restore the verified archive at the source rather \
            than changing the pin to match an untrusted download.",
        incorrect: "Mirror serves ui-1.1.0.tgz bytes at /ui-1.0.0.tgz",
        correct: "Mirror serves the verified ui-1.0.0.tgz bytes at /ui-1.0.0.tgz",
        related: &["SOFI0320", "SOFI0323"],
    },
    Entry {
        code: "SOFI0320",
        title: "Unreadable package archive",
        help: ARCHIVE,
        explanation: "The archive could not be unpacked, for example because the gzip stream ended \
            prematurely. Check the reported cause and ask the publisher for a valid npm archive.",
        incorrect: "ui-1.0.0.tgz contains a plain JSON file",
        correct: "ui-1.0.1.tgz contains a gzip-compressed tar archive with package/package.json",
        related: &["SOFI0319"],
    },
    Entry {
        code: "SOFI0321",
        title: "Cache write failed",
        help: STORE,
        explanation: "Sofi could not store the package at the reported path. Check available space and \
            directory permissions for the account running Sofi. On systems using XDG, choose a \
            writable cache location.",
        incorrect: "XDG_CACHE_HOME=/mnt/read-only/cache",
        correct: "XDG_CACHE_HOME=/home/dev/.cache",
        related: &["SOFI0322"],
    },
    Entry {
        code: "SOFI0322",
        title: "Cache directory unavailable",
        help: CACHE,
        explanation: "Sofi could not determine where to cache downloads. In a minimal build environment, \
            supply an absolute writable cache directory for the build account.",
        incorrect: "Build environment: HOME and XDG_CACHE_HOME unset",
        correct: "Build environment: XDG_CACHE_HOME=/home/build/.cache",
        related: &["SOFI0321"],
    },
    Entry {
        code: "SOFI0323",
        title: "Tarball changed for a pinned version",
        help: CHANGED,
        explanation: "Resolution found a new integrity for the same version. Investigate with the publisher \
            first. Only after independently verifying an intentional repack should you accept the new \
            digest and review the resulting pin change.",
        incorrect: "Accept an unexplained repack without verifying it with the publisher.",
        correct: "After verifying the new archive: sofi update @acme/ui --accept-tarball-change",
        related: &["SOFI0319", "SOFI0318"],
    },
    Entry {
        code: "SOFI0400",
        title: "No matching package version",
        help: "Check available versions and align the ranges requested by the listed dependents.",
        explanation: "Sofi selects one version of each package for the whole tree. If two requirements do not \
            overlap, change a direct range or upgrade the dependent that still needs the old major \
            version. Also check that a matching release exists.",
        incorrect: "Project requires lit ^2; component requires lit ^3",
        correct: "Project requires lit ^3; component requires lit ^3",
        related: &["SOFI0401", "SOFI0402", "SOFI0317"],
    },
    Entry {
        code: "SOFI0401",
        title: "Unreadable dependency requirement",
        help: "Check the dependency name and npm range in the reported package or select a corrected \
            release.",
        explanation: "The resolver reached a dependency with an invalid package name or an unsupported version \
            expression. For example, a workspace reference left in a published package should be \
            replaced by an npm range before publication.",
        incorrect: "{\"dependencies\":{\"lit\":\"workspace:*\"}}",
        correct: "{\"dependencies\":{\"lit\":\"^3\"}}",
        related: &["SOFI0400"],
    },
    Entry {
        code: "SOFI0402",
        title: "Resolution search limit reached",
        help: "Narrow broad version ranges or reduce conflicting requirements and retry.",
        explanation: "Sofi stopped after exhausting its search budget. This does not prove that no solution \
            exists. If many releases are candidates, constrain the search to a known compatible \
            series.",
        incorrect: "{\"dependencies\":{\"lit\":\"*\",\"@acme/ui\":\"*\"}}",
        correct: "{\"dependencies\":{\"lit\":\"^3.3.0\",\"@acme/ui\":\"^2.1.0\"}}",
        related: &["SOFI0400"],
    },
    Entry {
        code: "SOFI0410",
        title: "Malformed advisory line",
        help: "Provide an advisory identifier, a space and a nonempty title on each line.",
        explanation: "An advisory line was missing the separator between its identifier and title. Blank lines \
            are ignored, but an identifier alone is not a complete record.",
        incorrect: "GHSA-2345-6789-cfgh",
        correct: "GHSA-2345-6789-cfgh Incorrect input validation",
        related: &["SOFI0411"],
    },
    Entry {
        code: "SOFI0411",
        title: "Security advisory for a resolved release",
        help: "Read the advisory and update the affected dependency to a verified fixed version.",
        explanation: "The registry reported an advisory for a version in the resolved tree. Check the affected \
            range and remediation with the publisher. For a transitive package, update its dependent \
            if necessary, then run sofi audit again.",
        incorrect: "Advisory affects @acme/ui before 2.1.1; resolved version 2.1.0",
        correct: "Advisory affects @acme/ui before 2.1.1; resolved version 2.1.1",
        related: &["SOFI0410", "SOFI0400"],
    },
];
