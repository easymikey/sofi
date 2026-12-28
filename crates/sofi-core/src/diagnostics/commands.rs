use crate::diagnostics::Entry;

pub(in crate::diagnostics) static ENTRIES: &[Entry] = &[
    Entry {
        code: "SOFI0900",
        title: "Registry override for a local folder",
        help: "drop --registry to add a library folder",
        explanation: "A folder supplies its own package.json. The registry flag sets a route for \
            a scoped registry package, not for the dependencies of a local folder. Configure \
            those routes under [registries] in sofi.toml or Cargo.toml instead.",
        incorrect: "sofi add ./ui --registry https://npm.example.org/",
        correct: "sofi add ./ui",
        related: &["SOFI0901"],
    },
    Entry {
        code: "SOFI0901",
        title: "Registry override for an unscoped package",
        help: "give a scoped name such as @scope/name",
        explanation: "The registry flag writes a scope route under [registries] in the Sofi config. Use the full published \
            package name including its scope. If the package really is unscoped, omit the \
            flag and use the default registry.",
        incorrect: "sofi add ui --registry https://npm.example.org/",
        correct: "sofi add @acme/ui --registry https://npm.example.org/",
        related: &["SOFI0900"],
    },
    Entry {
        code: "SOFI0902",
        title: "Missing library package name",
        help: "Set the name field in the library's package.json.",
        explanation: "Sofi needs the package name to identify a local dependency. A directory \
            name is not a substitute. Use the npm name of the library, including the scope \
            if it has one.",
        incorrect: r#"{"customElements":"./cem.json"}"#,
        correct: r#"{"name":"@acme/ui","customElements":"./cem.json"}"#,
        related: &["SOFI0906"],
    },
    Entry {
        code: "SOFI0903",
        title: "Generation flags for a script package",
        help: "drop --backend and --output to vendor it",
        explanation: "A script package without a custom elements manifest can supply assets but \
            cannot supply Rust bindings. Add it without code generation options, or choose \
            a package that publishes a manifest.",
        incorrect: "sofi add lodash --output src/lodash.rs",
        correct: "sofi add lodash",
        related: &["SOFI0904"],
    },
    Entry {
        code: "SOFI0904",
        title: "Stored output for a script package",
        help: "remove `output` from its entry in the config file to vendor it, or add the old version that has customElements",
        explanation: "An existing dependency entry requests Rust output but the selected release \
            has no custom elements manifest. If you only need scripts, remove generation \
            settings from the entry before adding the package again.",
        incorrect: "[dependencies]\nkit = { version = \"^2\", output = \"src/kit.rs\" }",
        correct: "[dependencies]\nkit = \"^2\"",
        related: &["SOFI0903"],
    },
    Entry {
        code: "SOFI0905",
        title: "Added package absent from the resolution",
        help: "Try an explicit version range and report the missing resolution if it persists.",
        explanation: "When adding a package without a range, Sofi normally derives one from the \
            selected release. Resolution finished without that package, so Sofi cannot \
            infer the range. Specify a known published range to avoid inference.",
        incorrect: "sofi add lit",
        correct: "sofi add lit@^3",
        related: &["SOFI0003"],
    },
    Entry {
        code: "SOFI0906",
        title: "Path libraries failed validation before fetch",
        help: "Check each reported library path and its package.json before fetching again.",
        explanation: "Sofi validates all local libraries before fetching the pinned packages. \
            Check the related problems for each entry. For example, if the library lives \
            in ui, point the entry at that directory rather than the manifest file.",
        incorrect: "[dependencies]\nui = { path = \"ui/package.json\" }",
        correct: "[dependencies]\nui = { path = \"ui\" }",
        related: &["SOFI0902"],
    },
    Entry {
        code: "SOFI0907",
        title: "No dependency entries to query or remove",
        help: "run sofi add <package> to add a library",
        explanation: "The selected project has no dependency entries. Check the config path \
            before removing an entry or asking why a package is present. If you meant \
            to start a new project, add its first dependency instead.",
        incorrect: "sofi why lit",
        correct: "sofi add lit\nsofi why lit",
        related: &["SOFI0909", "SOFI0910"],
    },
    Entry {
        code: "SOFI0908",
        title: "No registry dependencies to check for updates",
        help: "run sofi add <package> to add a library",
        explanation: "The outdated command compares direct registry dependencies with available \
            releases. Local paths alone do not provide versions to compare. Select a \
            project with version requirements or add a registry dependency.",
        incorrect: "[dependencies]\nui = { path = \"ui\" }",
        correct: "[dependencies]\nui = { path = \"ui\" }\nlit = \"^3\"",
        related: &["SOFI0907", "SOFI0911"],
    },
    Entry {
        code: "SOFI0909",
        title: "Removal target is not a dependency entry",
        help: "Use an exact key from the dependencies table, including its scope.",
        explanation: "Remove accepts a direct dependency key, not a versioned package spec or \
            a transitive pin. Check the listed entries and remove the one that declares \
            the dependency.",
        incorrect: "sofi remove @acme/ui@2",
        correct: "sofi remove @acme/ui",
        related: &["SOFI0907", "SOFI0910"],
    },
    Entry {
        code: "SOFI0910",
        title: "Package not reachable from project dependencies",
        help: "Check the package name and the dependency tree of the selected project.",
        explanation: "No dependency chain leads to the requested package. Ask for the exact \
            package name without a version. A stale pin alone does not establish a chain \
            from the current dependencies.",
        incorrect: "sofi why lit@3",
        correct: "sofi why lit",
        related: &["SOFI0907", "SOFI0909"],
    },
    Entry {
        code: "SOFI0911",
        title: "Update target is neither a dependency nor a pin",
        help: "Pass a package name from dependencies or pins, without a version range.",
        explanation: "A targeted update selects an existing package and respects its declared \
            range. Use add to introduce a new dependency or change the range. To update \
            every pin, omit the names.",
        incorrect: "sofi update lit@^3",
        correct: "sofi update lit",
        related: &["SOFI0908", "SOFI0912"],
    },
    Entry {
        code: "SOFI0912",
        title: "Remaining dependencies need an unpinned release",
        help: "run sofi update",
        explanation: "A dependency has no pin or resolves to a different version. For example, \
            changing a range from ^2 to ^3 can leave a pin at 2.0.0. In this case, audit \
            stops before requesting advisories and prune leaves the pins unchanged. \
            Remove still deletes the requested dependency but keeps every pin and warns.",
        incorrect: "sofi remove kit\nsofi fetch",
        correct: "sofi remove kit\nsofi update",
        related: &["SOFI0911"],
    },
    Entry {
        code: "SOFI0913",
        title: "Invalid Cargo manifest during build script setup",
        help: "Fix the TOML syntax in Cargo.toml before running init --build-rs again.",
        explanation: "Sofi must parse the existing manifest before adding the build dependency \
            while preserving other settings. Check for incomplete table headers, unclosed \
            strings or duplicate keys.",
        incorrect: "[build-dependencies\nsofi = \"0.6\"",
        correct: "[build-dependencies]\nsofi = \"0.6\"",
        related: &["SOFI0914"],
    },
    Entry {
        code: "SOFI0914",
        title: "Cargo build dependencies are not a table",
        help: "Use a build-dependencies table in Cargo.toml.",
        explanation: "Sofi cannot add a named build dependency to an array or scalar. Put each \
            dependency under its own key in the build-dependencies table.",
        incorrect: "build-dependencies = [\"sofi\"]",
        correct: "[build-dependencies]\nsofi = \"0.6\"",
        related: &["SOFI0915"],
    },
    Entry {
        code: "SOFI0915",
        title: "Invalid Sofi build dependency declaration",
        help: "Declare sofi as a version string or dependency table under build-dependencies.",
        explanation: "Sofi needs a dependency specification it can extend with the build \
            feature. Keep the existing source in a dependency table or use a quoted \
            version for a registry release.",
        incorrect: "[build-dependencies]\nsofi = 0.6",
        correct: "[build-dependencies]\nsofi = \"0.6\"",
        related: &["SOFI0914", "SOFI0917"],
    },
    Entry {
        code: "SOFI0916",
        title: "Sofi build dependency name already in use",
        help: "Rename the other dependency so the sofi key refers to the sofi crate.",
        explanation: "The generated build script imports sofi by name. Sofi will not change \
            a dependency that uses that name for a different crate. Give that crate its \
            own key and update any existing imports.",
        incorrect: "[build-dependencies]\nsofi = { package = \"cc\", version = \"1\" }",
        correct: "[build-dependencies]\ncc = \"1\"\nsofi = \"0.6\"",
        related: &["SOFI0915"],
    },
    Entry {
        code: "SOFI0917",
        title: "Sofi build dependency features are not an array",
        help: "List the sofi build dependency features as an array of strings.",
        explanation: "Cargo expects an array even for one feature. Sofi needs an array to \
            enable build without replacing features already selected in Cargo.toml.",
        incorrect: "[build-dependencies]\nsofi = { version = \"0.6\", features = \"build\" }",
        correct: "[build-dependencies]\nsofi = { version = \"0.6\", features = [\"build\"] }",
        related: &["SOFI0915"],
    },
    Entry {
        code: "SOFI0918",
        title: "Unsupported config filename for build script setup",
        help: "Choose sofi.toml or Cargo.toml beside build.rs.",
        explanation: "The generated build script looks for the standard configuration files \
            in the project directory. A custom filename passed to init would not be \
            discovered when Cargo runs the script.",
        incorrect: "sofi init @acme/ui --build-rs --config app/ui.toml",
        correct: "sofi init @acme/ui --build-rs --config app/sofi.toml",
        related: &["SOFI0913"],
    },
];
