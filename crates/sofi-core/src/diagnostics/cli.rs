use crate::diagnostics::Entry;

pub(in crate::diagnostics) static ENTRIES: &[Entry] = &[
    Entry {
        code: "SOFI0950",
        title: "Generation job has no manifests",
        help: "Supply at least one custom elements manifest for the job.",
        explanation: "A generation job needs a manifest to describe the elements. When invoking \
            Sofi directly, give --manifest a file path. For a configured library, check that \
            package.json points to the manifest in customElements. An empty --manifest \
            argument is normally rejected earlier as a command syntax error.",
        incorrect: "sofi gen --manifest -o ui.rs",
        correct: "sofi gen --manifest cem.json -o ui.rs",
        related: &["SOFI0951", "SOFI0957"],
    },
    Entry {
        code: "SOFI0951",
        title: "Missing generation output",
        help: "Give --output a Rust file or a directory for the generated code.",
        explanation: "When manifests are named explicitly, Sofi does not read an output from \
            a dependency entry. Choose a destination on the same command line. The command \
            parser normally catches a missing --output before the job is planned.",
        incorrect: "sofi gen --manifest cem.json",
        correct: "sofi gen --manifest cem.json --output src/ui.rs",
        related: &["SOFI0952", "SOFI0953"],
    },
    Entry {
        code: "SOFI0952",
        title: "Several manifests target one Rust file",
        help: "Use a directory output or pass only one manifest.",
        explanation: "An output ending in .rs names one file. The file layout writes a separate \
            Rust file for each manifest, so several manifests need an output directory.",
        incorrect: "sofi gen --manifest a.json b.json -o src/ui.rs",
        correct: "sofi gen --manifest a.json b.json -o src/ui",
        related: &["SOFI0953", "SOFI0954"],
    },
    Entry {
        code: "SOFI0953",
        title: "Several manifests target one module directory",
        help: "Run the modules or features layout separately for each manifest.",
        explanation: "Each split layout writes its own mod.rs and manages the element files in \
            that directory. Use distinct directories, or choose the file layout to generate \
            all manifests in one run.",
        incorrect: "sofi gen --manifest a.json b.json -o src/ui --layout modules",
        correct: "sofi gen --manifest a.json b.json -o src/ui --layout file",
        related: &["SOFI0952"],
    },
    Entry {
        code: "SOFI0954",
        title: "Manifest filename is not UTF-8",
        help: "Rename the manifest using UTF-8 or specify a single Rust file as the output.",
        explanation: "For a directory output with the file layout, Sofi needs a filename stem \
            it can use to form a module name. On Unix a filename may contain a byte such as \
            0xff that cannot be decoded as UTF-8. These Bash examples use that byte.",
        incorrect: r"sofi gen --manifest $'ui\xff.json' -o src",
        correct: r"sofi gen --manifest $'ui\xff.json' -o src/ui.rs",
        related: &["SOFI0952"],
    },
    Entry {
        code: "SOFI0955",
        title: "Unresolvable symbolic link in output",
        help: "Repair the link or choose an output path without it.",
        explanation: "Sofi resolves output paths before comparing them. A dangling link, a \
            link cycle or an inaccessible target prevents that check. If generated is a broken \
            link, use a real directory instead.",
        incorrect: "sofi gen --manifest cem.json -o generated/ui.rs --css-data css.json",
        correct: "sofi gen --manifest cem.json -o src/ui.rs --css-data css.json",
        related: &["SOFI0956"],
    },
    Entry {
        code: "SOFI0956",
        title: "Editor data overlaps another output",
        help: "Write each editor data file outside generated modules and apart from other outputs.",
        explanation: "The HTML and CSS custom data files must have different paths. Neither can \
            overwrite a generated Rust file or sit inside a managed module directory. Paths are \
            compared after resolving symbolic links.",
        incorrect: "sofi gen --manifest cem.json -o ui.rs --vscode-data data.json --css-data data.json",
        correct: "sofi gen --manifest cem.json -o ui.rs --vscode-data html.json --css-data css.json",
        related: &["SOFI0955"],
    },
    Entry {
        code: "SOFI0957",
        title: "Generation flag requires explicit manifests",
        help: "Set the option per dependency in the configuration or pass --manifest and --output.",
        explanation: "Without explicit manifests, each configured dependency supplies its own \
            output and generation settings. Sofi does not apply a command-line override such as \
            --backend to all entries.",
        incorrect: "sofi gen --backend maud",
        correct: "sofi gen --manifest cem.json -o ui.rs --backend maud",
        related: &["SOFI0950", "SOFI0951"],
    },
    Entry {
        code: "SOFI0958",
        title: "Invalid starter package name",
        help: "Choose a lowercase package name rather than a path or a reserved target name.",
        explanation: "Sofi creates the starter directory under the current directory. Start the \
            name with a lowercase ASCII letter and use only lowercase ASCII letters, digits, \
            hyphens and underscores. Avoid Cargo target names such as test and build.",
        incorrect: "sofi new build",
        correct: "sofi new ui-demo",
        related: &["SOFI0003"],
    },
    Entry {
        code: "SOFI0959",
        title: "Multiple build generation failures",
        help: "Resolve each listed generation error before rebuilding.",
        explanation: "A Cargo build can generate bindings for several libraries. When more \
            than one input fails, each diagnostic identifies a separate problem. For example, \
            if both libraries provide cem.json, correct both package.json paths.",
        incorrect: r#"ui/package.json: {"customElements":"missing.json"}
kit/package.json: {"customElements":"gone.json"}"#,
        correct: r#"ui/package.json: {"customElements":"cem.json"}
kit/package.json: {"customElements":"cem.json"}"#,
        related: &["SOFI0950"],
    },
];
