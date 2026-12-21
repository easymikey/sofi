use crate::diagnostics::Entry;

pub(in crate::diagnostics) static ENTRIES: &[Entry] = &[
    Entry {
        code: "SOFI0500",
        title: "Generator input is unreadable",
        help: "Check that the named file exists and is readable by the build user.",
        explanation: "Sofi needs the contents of the reported path before it can generate or \
            compare output. For example, if the manifest lives under dist, include \
            that directory in its path.",
        incorrect: "sofi gen --manifest cem.json -o ui.rs",
        correct: "sofi gen --manifest dist/cem.json -o ui.rs",
        related: &["SOFI0506"],
    },
    Entry {
        code: "SOFI0501",
        title: "Generator cannot load pins",
        help: "Correct the TOML or pin fields at the reported location, then run sofi \
            update.",
        explanation: "The generator reads exact package versions and integrity values from \
            project configuration. A TOML syntax error anywhere in that file can \
            prevent the pins from loading.",
        incorrect: "[pins",
        correct: "[pins]",
        related: &["SOFI0522"],
    },
    Entry {
        code: "SOFI0502",
        title: "Two generator configurations",
        help: "Keep the project settings in either sofi.toml or Cargo metadata, not \
            both.",
        explanation: "The generator found competing sources of project settings. Merge \
            dependencies and pins into one source before removing the redundant \
            configuration.",
        incorrect: "sofi.toml: [dependencies]\nCargo.toml: \
            [package.metadata.sofi.dependencies]",
        correct: "sofi.toml: [dependencies]\nCargo.toml: no Sofi metadata",
        related: &["SOFI0501"],
    },
    Entry {
        code: "SOFI0503",
        title: "Generated output cannot be written",
        help: "Check the output directory, write permissions and free space.",
        explanation: "The filesystem rejected a change to generated files. For example, if the \
            source tree is read-only, direct generation to a writable build \
            directory.",
        incorrect: "sofi gen --manifest cem.json -o src/ui.rs",
        correct: "sofi gen --manifest cem.json -o target/ui.rs",
        related: &["SOFI0504", "SOFI0518"],
    },
    Entry {
        code: "SOFI0504",
        title: "Symbolic link in generated output",
        help: "Choose a real directory and file under the intended output root.",
        explanation: "Sofi does not write through links because they can redirect a write \
            outside the output tree. Check every component of the path, not just its \
            last name.",
        incorrect: "src/ui → ../shared; output = \"src/ui/mod.rs\"",
        correct: "src/generated is a directory; output = \"src/generated/mod.rs\"",
        related: &["SOFI0503"],
    },
    Entry {
        code: "SOFI0505",
        title: "Build script output failed",
        help: "Run the build with a working standard output stream.",
        explanation: "The generator could not write instructions to Cargo. A closed pipe or an \
            output stream with no space left can interrupt the build even if the \
            generated files are valid.",
        incorrect: "Build runner closes the script's stdout before generation.",
        correct: "Build runner keeps stdout connected to Cargo until the script exits.",
        related: &["SOFI0507"],
    },
    Entry {
        code: "SOFI0506",
        title: "Invalid custom elements manifest",
        help: "Check the JSON syntax and the shape of the manifest at the reported \
            position.",
        explanation: "A custom elements manifest contains an array of modules. A package \
            descriptor or a JSON document with the wrong field types cannot substitute \
            for it.",
        incorrect: "{\"modules\":\"ui.js\"}",
        correct: "{\"modules\":[{\"kind\":\"javascript-module\",\"path\":\"ui.js\",\"declarations\":[{\"kind\":\"class\",\"name\":\"UiCard\",\"tagName\":\"ui-card\",\"customElement\":true}]}]}",
        related: &["SOFI0510"],
    },
    Entry {
        code: "SOFI0507",
        title: "Missing Cargo output directory",
        help: "Call run from build.rs or use write_to with an explicit directory.",
        explanation: "Cargo sets OUT_DIR when it runs a build script. A standalone tool has no \
            such guarantee, so it should supply its own output root.",
        incorrect: "// standalone tool\nplan.run()?;",
        correct: "// standalone tool\nplan.write_to(\"target/ui\")?;",
        related: &["SOFI0505"],
    },
    Entry {
        code: "SOFI0508",
        title: "Rename produces an invalid tag",
        help: "Use a replacement that yields a lowercase custom element name containing \
            a hyphen.",
        explanation: "A valid rule can still produce an invalid element name. For ui-card, \
            removing the entire ui- prefix leaves card, which has no hyphen.",
        incorrect: "rename = [\"ui-*=*\"]",
        correct: "rename = [\"ui-*=app-*\"]",
        related: &["SOFI0509"],
    },
    Entry {
        code: "SOFI0509",
        title: "Renamed tags collide",
        help: "Give each selected element a distinct final tag.",
        explanation: "The first matching rename rule applies to each tag. If both ui-card and \
            app-card are selected, renaming ui-card to app-card makes the two elements \
            indistinguishable.",
        incorrect: "rename = [\"ui-*=app-*\"]",
        correct: "rename = [\"ui-*=site-*\"]",
        related: &["SOFI0508", "SOFI0511"],
    },
    Entry {
        code: "SOFI0510",
        title: "No custom elements in manifest",
        help: "Check the package's customElements path and export at least one tagged \
            element.",
        explanation: "Sofi found no usable element declarations. Check that the selected \
            package exposes a manifest and that its modules actually declare custom \
            elements. An empty module list has nothing to generate.",
        incorrect: "{\"modules\":[]}",
        correct: "{\"modules\":[{\"kind\":\"javascript-module\",\"path\":\"ui.js\",\"declarations\":[{\"kind\":\"class\",\"name\":\"UiCard\",\"tagName\":\"ui-card\",\"customElement\":true}]}]}",
        related: &["SOFI0506", "SOFI0511", "SOFI0528"],
    },
    Entry {
        code: "SOFI0511",
        title: "Element selection is empty",
        help: "Check only and except against the original tag names.",
        explanation: "The manifest contains elements but none survived selection. For a library \
            that exports only ui-card, a misspelled prefix excludes the only possible \
            match.",
        incorrect: "only = [\"ux-*\"]",
        correct: "only = [\"ui-*\"]",
        related: &["SOFI0510"],
    },
    Entry {
        code: "SOFI0512",
        title: "Generated code failed an internal check",
        help: "Report the failure with the Sofi version and a minimal, sanitized \
            reproducer.",
        explanation: "Sofi rejected its own output. Editing generated Rust would hide the \
            symptom until the next run. Include the failing command, backend and \
            smallest public input that still reproduces the failure.",
        incorrect: "Bug report: The generated code is broken.",
        correct: "Bug report: sofi gen --manifest cem.json --backend html -o ui.rs fails \
            with SOFI0512. Sofi version, exact cause and reduced cem.json attached.",
        related: &["SOFI0506"],
    },
    Entry {
        code: "SOFI0513",
        title: "Absolute placement path",
        help: "Give the placement a relative path and set the output root separately.",
        explanation: "Codegen resolves each placement under a root supplied by Cargo or \
            write_to. An absolute path would ignore that root.",
        incorrect: "Codegen::file(\"/src/ui.rs\", elements)",
        correct: "Codegen::file(\"src/ui.rs\", elements)",
        related: &["SOFI0515", "SOFI0516"],
    },
    Entry {
        code: "SOFI0514",
        title: "Placement path is not UTF-8",
        help: "Rename the offending path component using valid UTF-8.",
        explanation: "Generated Rust needs to refer to module paths as text. A native filename \
            containing an invalid UTF-8 byte cannot be represented directly.",
        incorrect: "Unix filename bytes: b\"ui-\\xff.rs\"",
        correct: "Unix filename bytes: b\"ui-card.rs\"",
        related: &["SOFI0516"],
    },
    Entry {
        code: "SOFI0515",
        title: "Parent component in placement",
        help: "Remove .. from the placement and choose the output root separately.",
        explanation: "A parent component can escape the output root. Even a path that later \
            descends back into the tree must be expressed without parent components.",
        incorrect: "Codegen::file(\"../ui.rs\", elements)",
        correct: "Codegen::file(\"ui.rs\", elements)",
        related: &["SOFI0513", "SOFI0516"],
    },
    Entry {
        code: "SOFI0516",
        title: "Empty placement path",
        help: "Give the placement a file or directory name relative to the output root.",
        explanation: "A placement must own a path below the output root. An empty path names \
            the root itself, leaving no name for the generated module.",
        incorrect: "Codegen::modules(\"\", elements)",
        correct: "Codegen::modules(\"ui\", elements)",
        related: &["SOFI0513", "SOFI0531"],
    },
    Entry {
        code: "SOFI0517",
        title: "Overlapping output placements",
        help: "Give each placement a separate path outside the other module \
            directories.",
        explanation: "A module placement manages its entire directory, including stale \
            generated files. Two placements cannot share a path or put one output \
            inside the other's directory.",
        incorrect: "Codegen::modules(\"ui\", cards)\nCodegen::file(\"ui/forms.rs\", forms)",
        correct: "Codegen::modules(\"ui\", cards)\nCodegen::file(\"forms.rs\", forms)",
        related: &["SOFI0518", "SOFI0520"],
    },
    Entry {
        code: "SOFI0518",
        title: "Existing file is not generated",
        help: "Keep the existing file and choose a different output path.",
        explanation: "Sofi refuses to overwrite a file without its generated header. If \
            src/ui.rs contains handwritten code, generate bindings in a separate file \
            and import them from the handwritten module.",
        incorrect: "output = \"src/ui.rs\"",
        correct: "output = \"src/generated_ui.rs\"",
        related: &["SOFI0517"],
    },
    Entry {
        code: "SOFI0519",
        title: "Conflicting Cargo feature definitions",
        help: "Ensure each generated feature has one consistent list of dependencies.",
        explanation: "Two placements supplied the same feature name with different dependency \
            lists. Check which elements each placement selects and let just one \
            placement define the conflicting feature.",
        incorrect: "First table: ui-card = []\nSecond table: ui-card = [\"ui-icon\"]",
        correct: "First table: ui-card = []\nSecond table: ui-icon = []",
        related: &["SOFI0517", "SOFI0529"],
    },
    Entry {
        code: "SOFI0520",
        title: "Conflicting file operations",
        help: "Use distinct destinations for outputs that would change the same file \
            differently.",
        explanation: "A combined plan cannot both remove and write a file or write two \
            different versions of it. Check generated files, copied assets and \
            configuration edits for a shared destination.",
        incorrect: "Write src/ui.rs and remove src/ui.rs",
        correct: "Write src/ui.rs and remove src/old_ui.rs",
        related: &["SOFI0517", "SOFI0518"],
    },
    Entry {
        code: "SOFI0521",
        title: "Manifest description failed",
        help: "Check each reported reason and retry with the affected manifest in \
            isolation.",
        explanation: "A command that needs the generated view of a manifest could not obtain \
            it. Reproduce the reported problem with the same input before retrying \
            the original command. For example, if the manifest cannot be parsed, \
            verify that you selected the JSON file rather than the script it describes.",
        incorrect: "sofi gen --manifest ui.js -o ui.rs",
        correct: "sofi gen --manifest custom-elements.json -o ui.rs",
        related: &["SOFI0506", "SOFI0511"],
    },
    Entry {
        code: "SOFI0522",
        title: "Missing generation dependency pin",
        help: "run sofi update",
        explanation: "A registry dependency used during generation has no exact version in the \
            project's pins. This can also happen for dependencies of local libraries. \
            Resolve the pins before fetching packages.",
        incorrect: "sofi fetch\nsofi gen",
        correct: "sofi update\nsofi fetch\nsofi gen",
        related: &["SOFI0523", "SOFI0525"],
    },
    Entry {
        code: "SOFI0523",
        title: "Generation pin outside requested range",
        help: "run sofi update",
        explanation: "The recorded release no longer satisfies the configured range. After \
            changing a dependency requirement, resolve the new range instead of \
            editing the pinned version by hand.",
        incorrect: "Requirement: ^4; pinned version: 3.3.1",
        correct: "Requirement: ^4; resolved version: 4.0.0",
        related: &["SOFI0522", "SOFI0525"],
    },
    Entry {
        code: "SOFI0524",
        title: "Generation cache directory unavailable",
        help: "set XDG_CACHE_HOME or HOME",
        explanation: "Registry packages need a cache location. In a stripped-down build \
            environment, provide an absolute path to a directory the build account can \
            use.",
        incorrect: "HOME and XDG_CACHE_HOME unset",
        correct: "XDG_CACHE_HOME=/home/build/.cache",
        related: &["SOFI0525"],
    },
    Entry {
        code: "SOFI0525",
        title: "Generation package missing from cache",
        help: "run sofi fetch",
        explanation: "The project has a pin but the corresponding package is not available \
            locally. Populate the cache using the same configuration and user account \
            that will run generation.",
        incorrect: "sofi gen",
        correct: "sofi fetch\nsofi gen",
        related: &["SOFI0522", "SOFI0524"],
    },
    Entry {
        code: "SOFI0526",
        title: "Invalid library package JSON",
        help: "Fix package.json at the reported line and column.",
        explanation: "Sofi reads package metadata to locate the element manifest. Use JSON with \
            quoted keys and values and no trailing commas.",
        incorrect: "{\"name\":\"ui\",\"customElements\":\"./cem.json\",}",
        correct: "{\"name\":\"ui\",\"customElements\":\"./cem.json\"}",
        related: &["SOFI0527", "SOFI0528"],
    },
    Entry {
        code: "SOFI0527",
        title: "Library package name mismatch",
        help: "Match the dependency key to the name in the intended package.json.",
        explanation: "The selected directory contains a different package or the package has no \
            name. For a local package named ui-kit, use ui-kit as the dependency key \
            and check that path points to its root.",
        incorrect: "ui = { path = \"../kit\", output = \"ui.rs\" }",
        correct: "ui-kit = { path = \"../kit\", output = \"ui.rs\" }",
        related: &["SOFI0526", "SOFI0528"],
    },
    Entry {
        code: "SOFI0528",
        title: "Missing in-package custom elements path",
        help: "Set customElements in package.json to a manifest inside the package.",
        explanation: "Sofi cannot discover a library manifest from a missing or unusable \
            customElements field. Include the manifest in the package and point to it \
            with a relative path that stays within the package root.",
        incorrect: "{\"name\":\"ui\",\"customElements\":\"../cem.json\"}",
        correct: "{\"name\":\"ui\",\"customElements\":\"./cem.json\"}",
        related: &["SOFI0510", "SOFI0526"],
    },
    Entry {
        code: "SOFI0529",
        title: "Feature printing requires the features layout",
        help: "Use the features layout for every job or omit --print-features.",
        explanation: "Only the features layout puts element modules behind Cargo features. A \
            file or modules layout has no corresponding feature table to print.",
        incorrect: "sofi gen --manifest cem.json -o ui --layout modules --print-features",
        correct: "sofi gen --manifest cem.json -o ui --layout features --print-features",
        related: &["SOFI0519", "SOFI0530"],
    },
    Entry {
        code: "SOFI0530",
        title: "Module layout targets a Rust file",
        help: "Use a directory output for the modules and features layouts.",
        explanation: "These layouts write mod.rs and per-element files. An output ending in .rs \
            designates a single file, not a directory that can hold the module tree.",
        incorrect: "layout = \"modules\"\noutput = \"src/ui.rs\"",
        correct: "layout = \"modules\"\noutput = \"src/ui\"",
        related: &["SOFI0529", "SOFI0531"],
    },
    Entry {
        code: "SOFI0531",
        title: "Module output has no directory name",
        help: "End the output path with a named module directory.",
        explanation: "A split layout needs a final directory component so Sofi can identify the \
            module it manages. A filesystem root or a parent reference has no such \
            name.",
        incorrect: "layout = \"modules\"\noutput = \"src/..\"",
        correct: "layout = \"modules\"\noutput = \"src/ui\"",
        related: &["SOFI0516", "SOFI0530"],
    },
    Entry {
        code: "SOFI0532",
        title: "Invalid generation configuration",
        help: "Fix the reported configuration problems before planning generation.",
        explanation: "The project configuration could not be interpreted. Resolve every related \
            issue before checking whether the packages are ready for generation. A \
            local dependency, for instance, cannot also request a registry version.",
        incorrect: "ui = { path = \"../ui\", version = \"^1\", output = \"ui.rs\" }",
        correct: "ui = { path = \"../ui\", output = \"ui.rs\" }",
        related: &["SOFI0533"],
    },
    Entry {
        code: "SOFI0533",
        title: "Generation entries cannot be planned",
        help: "Check the reported cause for each dependency entry.",
        explanation: "Sofi found problems while building generation jobs from the project. \
            Correct all affected entries; fixing one job does not resolve an \
            independent error in another.",
        incorrect: "ui = { path = \"../ui\", layout = \"modules\", output = \"ui.rs\" }\nkit \
            = { path = \"../kit\", layout = \"features\", output = \"kit.rs\" }",
        correct: "ui = { path = \"../ui\", layout = \"modules\", output = \"ui\" }\nkit = { \
            path = \"../kit\", layout = \"features\", output = \"kit\" }",
        related: &["SOFI0530", "SOFI0532"],
    },
];
