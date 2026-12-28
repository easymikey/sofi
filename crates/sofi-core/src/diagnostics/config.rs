use crate::diagnostics::Entry;

pub(in crate::diagnostics) static ENTRIES: &[Entry] = &[
    Entry {
        code: "SOFI0100",
        title: "File read failed",
        help: "Check that the path names a readable file and that you can enter its parent \
            directories.",
        explanation: "The operating system refused a read. Check the reported cause before changing \
            permissions. For example, a config path must name the file, not just its \
            directory.",
        incorrect: "sofi pins --config app",
        correct: "sofi pins --config app/sofi.toml",
        related: &["SOFI0105"],
    },
    Entry {
        code: "SOFI0101",
        title: "File write failed",
        help: "Check the destination, write permissions and free space.",
        explanation: "Sofi could not save a file. Even when the file is writable, creating a \
            temporary file beside it requires write access to the directory. Choose a \
            writable project directory instead of a read-only mount.",
        incorrect: "output = \"readonly/ui.rs\"",
        correct: "output = \"src/ui.rs\"",
        related: &["SOFI0104"],
    },
    Entry {
        code: "SOFI0102",
        title: "Configuration changed during edit",
        help: "Review the latest file and rerun the command if the edit is still needed.",
        explanation: "The on-disk configuration no longer matches the copy Sofi read. Applying the \
            old edit could overwrite another change. Let the other writer finish before \
            starting a new edit.",
        incorrect: "Save sofi.toml while sofi add lit is running.",
        correct: "Save sofi.toml first, then run sofi add lit.",
        related: &["SOFI0103"],
    },
    Entry {
        code: "SOFI0103",
        title: "Configuration edit locked",
        help: "Wait for the other command to finish. Remove a stale lock only after \
            confirming no writer is active.",
        explanation: "Sofi found the staging file used to protect a project edit. Concurrent \
            commands must not share it. A command that stopped unexpectedly may have left \
            it behind.",
        incorrect: "Run sofi add lit and sofi add preact concurrently.",
        correct: "sofi add lit && sofi add preact",
        related: &["SOFI0102"],
    },
    Entry {
        code: "SOFI0104",
        title: "Symbolic link in output path",
        help: "Choose a destination with no symbolic links in the file or its parent \
            directories.",
        explanation: "Writing through a link could replace a file outside the selected destination. \
            If generated links elsewhere, point output at a real directory instead.",
        incorrect: "output = \"generated/ui.rs\"  # generated is a symlink",
        correct: "output = \"src/ui.rs\"  # src is a regular directory",
        related: &["SOFI0101"],
    },
    Entry {
        code: "SOFI0105",
        title: "Required file missing",
        help: "Correct the path or restore the missing file before retrying.",
        explanation: "The requested input does not exist. Relative paths depend on where the \
            command starts. For a project in app, include that directory in the config \
            path when running from its parent.",
        incorrect: "sofi pins --config sofi.toml",
        correct: "sofi pins --config app/sofi.toml",
        related: &["SOFI0100"],
    },
    Entry {
        code: "SOFI0106",
        title: "Input is not UTF-8",
        help: "Save the input as UTF-8 text or select the intended text file.",
        explanation: "Sofi needs to decode the input before parsing it. A file saved in another \
            encoding can look right in an editor but contain invalid UTF-8 bytes.",
        incorrect: "sofi.toml saved as UTF-16",
        correct: "sofi.toml saved as UTF-8",
        related: &["SOFI0107"],
    },
    Entry {
        code: "SOFI0107",
        title: "Invalid Cargo manifest during config selection",
        help: "Fix the TOML in the adjacent Cargo.toml before retrying.",
        explanation: "Sofi checks the manifest for package metadata even when sofi.toml exists. A \
            syntax error anywhere in the manifest prevents Sofi from choosing a \
            configuration.",
        incorrect: "[package\nname = \"app\"",
        correct: "[package]\nname = \"app\"",
        related: &["SOFI0108"],
    },
    Entry {
        code: "SOFI0108",
        title: "Two configuration files found",
        help: "Keep Sofi settings in either sofi.toml or package.metadata.sofi, not both.",
        explanation: "Sofi does not merge a standalone file with Cargo metadata. Move any settings \
            you need into one place before removing the redundant configuration.",
        incorrect: "sofi.toml and [package.metadata.sofi] in Cargo.toml",
        correct: "sofi.toml and no Sofi table in Cargo.toml",
        related: &["SOFI0107"],
    },
    Entry {
        code: "SOFI0109",
        title: "Package missing from cache",
        help: "Run sofi fetch to populate the cache.",
        explanation: "The command needs the unpacked files for a particular package version. A pin \
            identifies the archive but does not put its contents on disk. Fetch the pinned \
            packages before working offline.",
        incorrect: "Run sofi vendor static/vendor with an empty cache.",
        correct: "Run sofi fetch, then sofi vendor static/vendor.",
        related: &["SOFI0105"],
    },
    Entry {
        code: "SOFI0200",
        title: "Invalid TOML configuration",
        help: "Check the reported location for invalid TOML, unknown keys or a value of the \
            wrong type.",
        explanation: "Sofi could not decode the configuration. Check table headings and key \
            spelling, then check the type of the indicated value. Dependency versions, for \
            example, must be strings even for a single major version.",
        incorrect: "[dependencies]\nlit = 3",
        correct: "[dependencies]\nlit = \"3\"",
        related: &["SOFI0201"],
    },
    Entry {
        code: "SOFI0201",
        title: "Cannot parse TOML for editing",
        help: "Fix the TOML syntax before asking Sofi to edit the file.",
        explanation: "Sofi parses the entire document to retain comments and formatting during an \
            edit. Even a syntax error outside the table being changed can prevent that \
            edit.",
        incorrect: "[dependencies\nlit = \"^3\"",
        correct: "[dependencies]\nlit = \"^3\"",
        related: &["SOFI0200"],
    },
    Entry {
        code: "SOFI0202",
        title: "Missing dependencies table",
        help: "Run sofi add <package> to add a library.",
        explanation: "The project has no dependency list. Add a dependencies table in sofi.toml or \
            a package.metadata.sofi.dependencies table in Cargo.toml. An empty table is \
            valid for a project with no packages yet.",
        incorrect: "# sofi.toml with no settings",
        correct: "[dependencies]\nlit = \"^3\"",
        related: &["SOFI0219"],
    },
    Entry {
        code: "SOFI0203",
        title: "Generation setting without output",
        help: "Set output to generate code or remove the generation-only setting.",
        explanation: "A dependency can supply scripts without producing Rust bindings. Settings \
            such as layout need an output path to describe how to generate those \
            bindings.",
        incorrect: "ui = { version = \"^1\", layout = \"modules\" }",
        correct: "ui = { version = \"^1\", layout = \"modules\", output = \"src/ui\" }",
        related: &["SOFI0206"],
    },
    Entry {
        code: "SOFI0204",
        title: "Incompatible bundle settings",
        help: "Set loader to \"bundle\" and list only the optional matching source map in \
            assets.",
        explanation: "A selected bundle replaces the normal module tree. Its only supported extra \
            file is the same path with .map appended, not arbitrary package assets.",
        incorrect: "ui = { version = \"^1\", bundle = \"ui.min.js\" }",
        correct: "ui = { version = \"^1\", bundle = \"ui.min.js\", loader = \"bundle\" }",
        related: &["SOFI0205"],
    },
    Entry {
        code: "SOFI0205",
        title: "Invalid bundle filename",
        help: "Select an existing minified JavaScript file ending in .min.js.",
        explanation: "The bundle option selects a prebuilt minified file, not a module entry point. \
            Check which bundle the package publishes instead of renaming an unminified \
            file.",
        incorrect: "bundle = \"dist/ui.js\"",
        correct: "bundle = \"dist/ui.min.js\"",
        related: &["SOFI0204"],
    },
    Entry {
        code: "SOFI0206",
        title: "Output path is not UTF-8",
        help: "Choose a UTF-8 filename for the generated Rust file.",
        explanation: "The operating system can represent paths that TOML strings cannot store. \
            Rename the affected output path before recording it in the project \
            configuration.",
        incorrect: "Output filename bytes: 75 69 ff 2e 72 73",
        correct: "Output filename bytes: 75 69 2e 72 73 (ui.rs)",
        related: &["SOFI0208"],
    },
    Entry {
        code: "SOFI0207",
        title: "Empty vendor directory",
        help: "Set vendor.dir to a non-empty directory such as public/vendor.",
        explanation: "A blank or whitespace-only directory does not specify where to copy packages. \
            Use a filesystem directory, not the URL prefix served by the site.",
        incorrect: "[vendor]\ndir = \"\"",
        correct: "[vendor]\ndir = \"public/vendor\"",
        related: &["SOFI0209"],
    },
    Entry {
        code: "SOFI0208",
        title: "Vendor directory path is not UTF-8",
        help: "Choose a vendor directory whose entire path is UTF-8.",
        explanation: "Sofi cannot record a directory with non-UTF-8 path components as a TOML \
            string. Rename the affected component or select a different directory.",
        incorrect: "Directory name bytes: 6c 69 62 ff",
        correct: "Directory name bytes: 6c 69 62 (lib)",
        related: &["SOFI0206"],
    },
    Entry {
        code: "SOFI0209",
        title: "Vendor settings are not a table",
        help: "Replace the vendor value with a table containing dir.",
        explanation: "Sofi needs a table to write vendor settings. Put the destination under dir \
            rather than assigning the directory directly to vendor.",
        incorrect: "vendor = \"public/vendor\"",
        correct: "[vendor]\ndir = \"public/vendor\"",
        related: &["SOFI0207"],
    },
    Entry {
        code: "SOFI0210",
        title: "Invalid vendor scan pattern",
        help: "Use a non-empty relative path or glob for each scan entry.",
        explanation: "Scan patterns select project files. An absolute path anchors the search to \
            one machine, and a blank pattern does not select a useful location.",
        incorrect: "scan = [\"/src/**/*.rs\"]",
        correct: "scan = [\"src/**/*.rs\"]",
        related: &["SOFI0207"],
    },
    Entry {
        code: "SOFI0211",
        title: "Dependency source missing",
        help: "Set path to a library directory or version to an npm range.",
        explanation: "A table with generation settings still needs to identify the library. Use a \
            local path for a checkout or a version for a published package.",
        incorrect: "ui = { output = \"src/ui.rs\" }",
        correct: "ui = { path = \"../ui\", output = \"src/ui.rs\" }",
        related: &["SOFI0213"],
    },
    Entry {
        code: "SOFI0212",
        title: "Expected a string setting",
        help: "Quote the indicated value as a TOML string.",
        explanation: "Sofi needs text to interpret a path, version or registry address during an \
            edit. An unquoted number is a TOML number rather than an npm range.",
        incorrect: "lit = { version = 3 }",
        correct: "lit = { version = \"3\" }",
        related: &["SOFI0211"],
    },
    Entry {
        code: "SOFI0213",
        title: "Conflicting dependency sources",
        help: "Keep path for a local library or version for an npm package.",
        explanation: "A dependency cannot come from both a local checkout and a registry. Choose \
            the source you intend to use and remove the other key.",
        incorrect: "ui = { path = \"../ui\", version = \"^1\" }",
        correct: "ui = { path = \"../ui\" }",
        related: &["SOFI0211"],
    },
    Entry {
        code: "SOFI0214",
        title: "Registry override without scoped version",
        help: "Remove the entry registry or use a scoped npm name with a version.",
        explanation: "An entry-level registry routes a whole npm scope. Local dependencies and \
            unscoped packages cannot define this route. For an unscoped package use the \
            default registry.",
        incorrect: "lit = { version = \"^3\", registry = \"https://registry.npmjs.org\" }",
        correct: "lit = \"^3\"",
        related: &["SOFI0215"],
    },
    Entry {
        code: "SOFI0215",
        title: "Conflicting registry routes",
        help: "Use one registry URL for all packages in the same scope.",
        explanation: "Two settings send packages with the same scope to different endpoints. Keep \
            one route for the scope; other entries in it inherit that route.",
        incorrect: "\"@acme/a\" = { version = \"1\", registry = \"https://a.example\" }\n\"@acme/b\" = { version = \"1\", registry = \"https://b.example\" }",
        correct: "\"@acme/a\" = { version = \"1\", registry = \"https://a.example\" }\n\"@acme/b\" = \"1\"",
        related: &["SOFI0214"],
    },
    Entry {
        code: "SOFI0216",
        title: "Invalid named registry scope",
        help: "List lowercase scopes beginning with @ and omit package names.",
        explanation: "The scopes array routes all packages under each scope to the named registry. \
            A full package name is not a scope.",
        incorrect: "scopes = [\"@acme/ui\"]",
        correct: "scopes = [\"@acme\"]",
        related: &["SOFI0217"],
    },
    Entry {
        code: "SOFI0217",
        title: "Invalid package scope argument",
        help: "Supply a lowercase npm scope such as @acme, without a package name.",
        explanation: "A scope assignment needs the scope itself, including its leading @. Check \
            that the argument contains no slash, spaces or uppercase letters.",
        incorrect: "acme",
        correct: "@acme",
        related: &["SOFI0216"],
    },
    Entry {
        code: "SOFI0218",
        title: "Conflicting registry TLS policies",
        help: "Use one strict-ssl setting for each URL, preferably true.",
        explanation: "Named registries share the TLS policy for a given endpoint. Two names for the \
            same URL cannot disagree about certificate verification. Keep verification \
            enabled for both.",
        incorrect: "[registries.a]\nurl = \"https://npm.example\"\nstrict-ssl = true\n[registries.b]\nurl = \"https://npm.example\"\nstrict-ssl = false",
        correct: "[registries.a]\nurl = \"https://npm.example\"\nstrict-ssl = true\n[registries.b]\nurl = \"https://npm.example\"\nstrict-ssl = true",
        related: &["SOFI0215"],
    },
    Entry {
        code: "SOFI0219",
        title: "Dependencies value is not a table",
        help: "Use a dependencies table keyed by package name.",
        explanation: "Sofi must be able to add and remove package keys. An array or string cannot \
            hold these entries. Use package.metadata.sofi.dependencies for embedded \
            settings.",
        incorrect: "dependencies = [\"lit\"]",
        correct: "[dependencies]\nlit = \"^3\"",
        related: &["SOFI0202"],
    },
    Entry {
        code: "SOFI0220",
        title: "Settings path blocked by a value",
        help: "Replace the indicated scalar or array with a TOML table.",
        explanation: "An edit needs a table at every level of the settings path. For example, a \
            string at package.metadata.sofi prevents creation of a nested dependencies \
            table.",
        incorrect: "[package.metadata]\nsofi = \"enabled\"",
        correct: "[package.metadata.sofi.dependencies]\nlit = \"^3\"",
        related: &["SOFI0219"],
    },
    Entry {
        code: "SOFI0221",
        title: "Configuration validation failed",
        help: "Fix the reported configuration problems together, then rerun the command.",
        explanation: "Sofi checks independent settings in one pass. Each related diagnostic \
            identifies a problem in the file or a named entry. For example, a dependency \
            may need a source while another has two competing sources.",
        incorrect: "[dependencies]\nui = {}\nicons = { path = '../icons', version = '1' }",
        correct: "[dependencies]\nui = { version = '1' }\nicons = { path = '../icons' }",
        related: &["SOFI0211", "SOFI0213"],
    },
    Entry {
        code: "SOFI0230",
        title: "Empty asset path",
        help: "Name a file or directory inside the package.",
        explanation: "An empty path or a lone dot does not select a package asset. Specify the \
            package-relative directory or file you need.",
        incorrect: "assets = [\".\"]",
        correct: "assets = [\"dist/icons\"]",
        related: &["SOFI0231"],
    },
    Entry {
        code: "SOFI0231",
        title: "Absolute asset path",
        help: "Remove the root or drive prefix and start at the package directory.",
        explanation: "An asset must come from inside the installed package. A leading slash refers \
            to the filesystem root, not to the start of the package.",
        incorrect: "assets = [\"/dist/icons\"]",
        correct: "assets = [\"dist/icons\"]",
        related: &["SOFI0232"],
    },
    Entry {
        code: "SOFI0232",
        title: "Parent step in asset path",
        help: "Write a direct path inside the package without any .. segments.",
        explanation: "Sofi rejects parent components even if the final path appears to stay inside \
            the package. Start at the package root and name the desired asset directly.",
        incorrect: "assets = [\"dist/../icons\"]",
        correct: "assets = [\"icons\"]",
        related: &["SOFI0231"],
    },
    Entry {
        code: "SOFI0240",
        title: "Empty import base",
        help: "Set a non-empty URL prefix or omit the setting to use the default.",
        explanation: "An empty import-base or vendor url-prefix gives no location for the served \
            packages. Choose the directory as seen by a browser.",
        incorrect: "import-base = \"\"",
        correct: "import-base = \"/vendor\"",
        related: &["SOFI0242"],
    },
    Entry {
        code: "SOFI0241",
        title: "Relative or malformed import base",
        help: "Use a root-relative path or an absolute HTTP or HTTPS URL with a valid host.",
        explanation: "The browser must resolve package imports independently of the current page. \
            Start a site path with a single slash, or include the scheme and host of a \
            CDN.",
        incorrect: "import-base = \"vendor\"",
        correct: "import-base = \"/vendor\"",
        related: &["SOFI0243"],
    },
    Entry {
        code: "SOFI0242",
        title: "Import base is the site root",
        help: "Choose a directory below the site root such as /vendor.",
        explanation: "A bare slash would place package paths beside top-level pages. Use a \
            dedicated directory and serve the vendored packages there.",
        incorrect: "url-prefix = \"/\"",
        correct: "url-prefix = \"/vendor\"",
        related: &["SOFI0240"],
    },
    Entry {
        code: "SOFI0243",
        title: "Invalid import base character",
        help: "Remove whitespace, control characters, backslashes, queries and fragments.",
        explanation: "Sofi appends package paths to the base. A query or fragment would swallow the \
            appended path rather than extend it. Use a plain URL prefix.",
        incorrect: "import-base = \"/vendor?v=1\"",
        correct: "import-base = \"/vendor\"",
        related: &["SOFI0241"],
    },
    Entry {
        code: "SOFI0250",
        title: "Invalid npm package name",
        help: "Use a package name or a scoped name like @acme/ui.",
        explanation: "A package name must have a non-empty name part and at most one optional \
            scope. Neither part may start with a dot or underscore. The full name must fit \
            in 214 bytes.",
        incorrect: "acme/ui",
        correct: "@acme/ui",
        related: &["SOFI0251"],
    },
    Entry {
        code: "SOFI0251",
        title: "Invalid npm version range",
        help: "Replace the version with a semver range or exact version.",
        explanation: "Sofi resolves versions against npm semver ranges. A distribution tag such as \
            latest is not a range. Choose a supported major version or an exact release.",
        incorrect: "lit = \"latest\"",
        correct: "lit = \"^3\"",
        related: &["SOFI0250"],
    },
    Entry {
        code: "SOFI0252",
        title: "No supported integrity digest",
        help: "Obtain a trusted integrity string using sha256, sha384 or sha512 and base64.",
        explanation: "A package integrity value must include at least one supported algorithm and a \
            decodable digest. Older sha1 hashes are not enough. Get the value for the \
            exact archive from a trusted source rather than changing the algorithm label.",
        incorrect: "sha1-2jmj7l5rSw0yVb/vlWAYkK/YBwk=",
        correct: "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=",
        related: &["SOFI0253"],
    },
    Entry {
        code: "SOFI0253",
        title: "Incorrect integrity digest length",
        help: "Restore the complete base64 digest for the stated algorithm.",
        explanation: "The digest decoded successfully but has the wrong number of bytes. SHA-256 \
            requires 32 bytes, SHA-384 requires 48 and SHA-512 requires 64. Check for \
            truncation against trusted package metadata.",
        incorrect: "sha256-47DE",
        correct: "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=",
        related: &["SOFI0252"],
    },
    Entry {
        code: "SOFI0254",
        title: "Conflicting integrity digests",
        help: "Verify the archive against trusted metadata and retain only the matching \
            digest.",
        explanation: "Sofi found different hashes for the strongest algorithm in one integrity \
            value. A single archive has only one digest for that algorithm. Do not select \
            one arbitrarily.",
        incorrect: "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU= sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=",
        correct: "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=",
        related: &["SOFI0253"],
    },
    Entry {
        code: "SOFI0255",
        title: "Malformed package URL",
        help: "Supply an absolute URL including the scheme and host.",
        explanation: "The URL parser could not read the address. Check the scheme separator, host \
            and optional port. A bare host is not an absolute URL.",
        incorrect: "npm.example.org/packages",
        correct: "https://npm.example.org/packages",
        related: &["SOFI0256"],
    },
    Entry {
        code: "SOFI0256",
        title: "Unsupported package URL origin",
        help: "Use an HTTPS URL with a host.",
        explanation: "Sofi needs a web origin for a registry or package archive. Other schemes, \
            including file and FTP, cannot be used to fetch packages.",
        incorrect: "ftp://npm.example.org",
        correct: "https://npm.example.org",
        related: &["SOFI0257"],
    },
    Entry {
        code: "SOFI0257",
        title: "Unencrypted remote package URL",
        help: "Use HTTPS for remote hosts. HTTP is only accepted for localhost, 127.0.0.1 or \
            [::1].",
        explanation: "Plain HTTP allows others on the network to read credentials or change package \
            metadata. Switch the remote endpoint to HTTPS instead of disabling certificate \
            checks.",
        incorrect: "http://npm.example.org",
        correct: "https://npm.example.org",
        related: &["SOFI0256"],
    },
    Entry {
        code: "SOFI0258",
        title: "Registry URL contains a query or fragment",
        help: "Remove everything from the first question mark or hash onward.",
        explanation: "The registry URL is a base for package requests. A query string or fragment \
            is not part of that base. Keep the path identifying the registry.",
        incorrect: "https://npm.example.org/public#packages",
        correct: "https://npm.example.org/public",
        related: &["SOFI0259"],
    },
    Entry {
        code: "SOFI0259",
        title: "Credentials in package URL",
        help: "Remove the user information from the URL and pass registry credentials via \
            SOFI_REGISTRY_TOKEN / SOFI_REGISTRY_AUTH or SOFI_REGISTRIES_<NAME>_{TOKEN,AUTH}.",
        explanation: "Sofi rejects URLs with a username or password. A URL may appear in project \
            files or logs, so keep authentication separate from the registry address. \
            Rotate any credentials already shared.",
        incorrect: "https://user@npm.example.org",
        correct: "https://npm.example.org",
        related: &["SOFI0258"],
    },
];
