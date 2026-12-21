use crate::diagnostics::Entry;

pub(in crate::diagnostics) static ENTRIES: &[Entry] = &[
    Entry {
        code: "SOFI0800",
        title: "Vendor destination missing",
        help: "pass <DIR> or set [vendor] dir = \"...\" in sofi.toml",
        explanation: "Without a configured destination Sofi needs a directory on the command line. \
            Choose a location your web server can serve.",
        incorrect: "sofi vendor",
        correct: "sofi vendor public/vendor",
        related: &["SOFI0809"],
    },
    Entry {
        code: "SOFI0801",
        title: "Invalid vendor package version",
        help: "Set version in package.json to a concrete semantic version.",
        explanation: "Sofi uses the package name and version to form a directory name. A dependency \
            range can select a release but cannot identify the release being published.",
        incorrect: r#"{"name":"kit","version":"^1.0.0"}"#,
        correct: r#"{"name":"kit","version":"1.0.0"}"#,
        related: &["SOFI0803"],
    },
    Entry {
        code: "SOFI0802",
        title: "Vendor asset not found",
        help: "Check each asset path against files shipped in the package.",
        explanation: "An asset must select a file or directory inside the actual package, not the \
            source repository. Use the published path, including any distribution directory.",
        incorrect: "[dependencies]\nkit = { path = 'kit', assets = ['icons'] }",
        correct: "[dependencies]\nkit = { path = 'kit', assets = ['dist/icons'] }",
        related: &["SOFI0804"],
    },
    Entry {
        code: "SOFI0803",
        title: "Bundle package identity missing",
        help: "Check the dependency name and supply both name and version in package.json.",
        explanation: "Publishing a bundle requires an identified package matching the configured \
            dependency. A local library without a version cannot supply its versioned destination.",
        incorrect: r#"{"name":"kit"}"#,
        correct: r#"{"name":"kit","version":"1.0.0"}"#,
        related: &["SOFI0801", "SOFI0804"],
    },
    Entry {
        code: "SOFI0804",
        title: "Configured vendor bundle missing",
        help: "Point bundle at a regular .min.js file shipped in this package version.",
        explanation: "A configured bundle is a prebuilt package file. Sofi does not create it or \
            substitute another entry if the specified path is absent.",
        incorrect: "[dependencies]\nkit = { path = 'kit', loader = 'bundle', bundle = 'kit.min.js' }",
        correct: "[dependencies]\nkit = { path = 'kit', loader = 'bundle', bundle = 'dist/kit.min.js' }",
        related: &["SOFI0802", "SOFI0803"],
    },
    Entry {
        code: "SOFI0805",
        title: "Unexpected file in vendor destination",
        help: "choose a fresh vendor directory or move the existing file before retrying",
        explanation: "An existing file outside the selected bundle would remain publicly available. \
            Inspect the destination and preserve any user files before switching to a clean directory.",
        incorrect: "sofi vendor public/old-vendor  # contains kit@1.0.0/index.js",
        correct: "sofi vendor public/new-vendor  # empty destination",
        related: &["SOFI0808"],
    },
    Entry {
        code: "SOFI0806",
        title: "Module dependency configured as bundle only",
        help: "Publish the required package as modules instead of selecting only its bundle.",
        explanation: "Another package imports modules from this dependency. A single prebuilt script \
            does not provide those module paths. Remove the bundle-only settings on the dependency.",
        incorrect: "[dependencies]\nkit = { version = '1', loader = 'bundle', bundle = 'kit.min.js' }",
        correct: "[dependencies]\nkit = { version = '1' }",
        related: &["SOFI0807", "SOFI0811"],
    },
    Entry {
        code: "SOFI0807",
        title: "Vendor dependency metadata unavailable",
        help: "Restore a readable, valid package.json for the required package.",
        explanation: "When some libraries publish only bundles, Sofi checks the dependency graph \
            before copying files. Missing or malformed metadata prevents a reliable selection.",
        incorrect: r#"{"dependencies":{"kit":"1"}"#,
        correct: r#"{"dependencies":{"kit":"1"}}"#,
        related: &["SOFI0806", "SOFI0810"],
    },
    Entry {
        code: "SOFI0808",
        title: "Vendor paths differ only in case",
        help: "remove or rename one of the colliding files before vendoring",
        explanation: "Two source files would overwrite one another on a case-insensitive filesystem. \
            Use distinct names even after case folding and update imports to match.",
        incorrect: "dist/Button.js and dist/button.js",
        correct: "dist/button-view.js and dist/button.js",
        related: &["SOFI0805"],
    },
    Entry {
        code: "SOFI0809",
        title: "Sync bundle destination missing",
        help: "add `[vendor]\ndir = \"public/vendor\"` to sofi.toml",
        explanation: "Sync uses the configured vendor directory to publish the generated JavaScript \
            bundle. Unlike vendor, sync has no positional destination argument.",
        incorrect: "[dependencies]\nkit = '1'",
        correct: "[dependencies]\nkit = '1'\n[vendor]\ndir = 'public/vendor'",
        related: &["SOFI0800"],
    },
    Entry {
        code: "SOFI0810",
        title: "Browser package registry construction failed",
        help: "Check local package names and the size of each package.json.",
        explanation: "Before tracing modules Sofi indexes local and cached packages by npm name. \
            Use a valid name for each local library and keep package manifests within 64 MiB.",
        incorrect: r#"{"name":"acme/kit"}"#,
        correct: r#"{"name":"@acme/kit"}"#,
        related: &["SOFI0807", "SOFI0811"],
    },
    Entry {
        code: "SOFI0811",
        title: "Browser module tracing failed",
        help: "Check the reported import against the package exports and shipped modules.",
        explanation: "To copy only used modules Sofi follows imports from selected entry points. \
            Import an exported path rather than a private subpath the package does not expose.",
        incorrect: "import 'kit/internal/button.js';",
        correct: "import 'kit/button';  // kit exports ./button",
        related: &["SOFI0810", "SOFI0822"],
    },
    Entry {
        code: "SOFI0812",
        title: "Vendor destination cannot be resolved",
        help: "Run the command from an accessible working directory or use an absolute destination.",
        explanation: "Sofi needs an absolute destination to exclude vendored output from the source \
            scan. A relative directory cannot be resolved after the working directory is removed.",
        incorrect: "sofi vendor public/vendor --used  # working directory was removed",
        correct: "cd /srv/app && sofi vendor public/vendor --used",
        related: &["SOFI0800"],
    },
    Entry {
        code: "SOFI0820",
        title: "Cargo build environment missing",
        help: "Call sync_used_bundle from build.rs under Cargo or pass explicit directories.",
        explanation: "The Cargo adapter reads CARGO_MANIFEST_DIR and OUT_DIR from the build script \
            environment. Outside Cargo use sync_used_bundle_to_out_dir with the project and output roots.",
        incorrect: "// Standalone tool\nsofi::build::sync_used_bundle()?;",
        correct: "// Standalone tool\nsofi::build::sync_used_bundle_to_out_dir(root, out, None)?;",
        related: &["SOFI0824"],
    },
    Entry {
        code: "SOFI0821",
        title: "Build library cannot be loaded",
        help: "Check the library root, package metadata and paths inside the package.",
        explanation: "The build must load the configured library before selecting components. \
            Point a path dependency at the package root, not its distribution subdirectory.",
        incorrect: "[dependencies]\nkit = { path = 'kit/dist' }  # package.json is in kit",
        correct: "[dependencies]\nkit = { path = 'kit' }",
        related: &["SOFI0822", "SOFI0824"],
    },
    Entry {
        code: "SOFI0822",
        title: "Browser module bundling failed",
        help: "Check the reported module, its imports and the browser exports of its dependencies.",
        explanation: "Bundling requires readable, valid modules and resolvable imports throughout \
            the selected graph. For example, a relative import must identify a shipped module.",
        incorrect: "import './missing.js';",
        correct: "import './button.js';  // button.js ships beside this module",
        related: &["SOFI0811", "SOFI0821"],
    },
    Entry {
        code: "SOFI0823",
        title: "Invalid bundle build inputs",
        help: "Check the build module filename, library module names and vendor URL prefix.",
        explanation: "The build writes one Rust file with distinct library modules and serves assets \
            under a static site-relative mount. Use a simple .rs filename without directory components.",
        incorrect: "[build]\nmodule = 'src/ui.rs'",
        correct: "[build]\nmodule = 'ui.rs'",
        related: &["SOFI0820", "SOFI0824"],
    },
    Entry {
        code: "SOFI0824",
        title: "Bundle build path inaccessible",
        help: "Check that the reported path exists or can be created by the build account.",
        explanation: "The build could not access a specific input or output path. For example, a \
            regular file cannot act as the output directory. Select a writable directory instead.",
        incorrect: "Output root: target/ui.rs (regular file)",
        correct: "Output root: target/sofi (writable directory)",
        related: &["SOFI0825"],
    },
    Entry {
        code: "SOFI0825",
        title: "Bundle build I/O failed",
        help: "Check the underlying error, build inputs, output permissions and available space.",
        explanation: "An I/O operation while preparing or publishing the bundle failed. For example, \
            the build must be able to replace generated assets in its output directory.",
        incorrect: "OUT_DIR is mounted read-only for the build account.",
        correct: "OUT_DIR is writable by the build account.",
        related: &["SOFI0824", "SOFI0826"],
    },
    Entry {
        code: "SOFI0826",
        title: "Bundle fingerprint serialization failed",
        help: "Check that paths in the build state can be represented as UTF-8 JSON strings.",
        explanation: "The build records its inputs and outputs in JSON to decide when to rebuild. \
            A path containing non-UTF-8 bytes cannot be saved as a JSON string. If valid paths \
            still fail, report the serialization error and Sofi version.",
        incorrect: "Asset filename bytes: 69 ff 2e 6a 73",
        correct: "Asset filename bytes: 69 78 2e 6a 73 (ix.js)",
        related: &["SOFI0825"],
    },
];
