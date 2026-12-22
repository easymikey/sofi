use crate::diagnostics::Entry;

pub(in crate::diagnostics) static ENTRIES: &[Entry] = &[
    Entry {
        code: "SOFI0601",
        title: "Invalid generator package metadata",
        help: "Fix the reported package.json and rerun generation.",
        explanation: "Sofi could not parse the package metadata beside the manifest. Generation \
            continues without using that metadata to resolve module specifiers. Check the \
            reported location for invalid JSON, such as a trailing comma.",
        incorrect: "{\"name\":\"my-ui\",}",
        correct: "{\"name\":\"my-ui\"}",
        related: &["SOFI0609"],
    },
    Entry {
        code: "SOFI0602",
        title: "Duplicate element declaration",
        help: "Keep one declaration per tag in the manifest.",
        explanation: "Sofi uses the first declaration and ignores later ones for the same tag. If \
            two classes implement distinct elements, give each its own registered tag in \
            the source and rebuild the manifest.",
        incorrect: "\"declarations\":[{\"name\":\"Card\",\"tagName\":\"x-card\"},{\"name\":\"Panel\",\"tagName\":\"x-card\"}]",
        correct: "\"declarations\":[{\"name\":\"Card\",\"tagName\":\"x-card\"},{\"name\":\"Panel\",\"tagName\":\"x-panel\"}]",
        related: &["SOFI0603"],
    },
    Entry {
        code: "SOFI0603",
        title: "Invalid element tag",
        help: "Use the registered custom element name, including its hyphen.",
        explanation: "Sofi skips tags that cannot be custom element names. A tag must start with a \
            lowercase ASCII letter, contain a hyphen and have no uppercase ASCII letters. \
            Check that the manifest lists the tag rather than the class name.",
        incorrect: "\"tagName\":\"MyCard\"",
        correct: "\"tagName\":\"my-card\"",
        related: &["SOFI0602", "SOFI0607"],
    },
    Entry {
        code: "SOFI0604",
        title: "Invalid markup name",
        help: "Correct the invalid name in the element declaration.",
        explanation: "Sofi skips names that cannot be used in markup. For example, a space splits \
            an attribute into two tokens. Make the manifest match the actual attribute or \
            slot name.",
        incorrect: "\"attributes\":[{\"name\":\"icon size\"}]",
        correct: "\"attributes\":[{\"name\":\"icon-size\"}]",
        related: &["SOFI0606"],
    },
    Entry {
        code: "SOFI0605",
        title: "Tag unsupported by backend",
        help: "Choose a backend that can emit the registered tag.",
        explanation: "A valid custom element tag can still be outside a backend's component \
            syntax. Sofi omits component markup for that tag. For a backend that rejects \
            dots in tags, use plain HTML output instead.",
        incorrect: "Component markup with an unsupported tag: <x-card.v2></x-card.v2>",
        correct: "HTML output for the same tag: <x-card.v2></x-card.v2>",
        related: &["SOFI0603", "SOFI0606"],
    },
    Entry {
        code: "SOFI0606",
        title: "Member name unsupported by backend",
        help: "Use a supported component API or choose a compatible backend.",
        explanation: "Sofi cannot generate a prop for this member. For example, Leptos attribute \
            props require an ASCII letter followed by ASCII letters, digits or hyphens. \
            If you control the component, expose a compatible name and update its \
            manifest.",
        incorrect: "\"attributes\":[{\"name\":\"icon_size\"}]",
        correct: "\"attributes\":[{\"name\":\"icon-size\"}]",
        related: &["SOFI0604", "SOFI0605"],
    },
    Entry {
        code: "SOFI0607",
        title: "Invalid element dependency name",
        help: "List dependencies by tag rather than by class or package name.",
        explanation: "The dependencies array describes elements rendered internally. Sofi cannot \
            follow a reference that is not a custom element name. Use the tag from the \
            dependency's declaration.",
        incorrect: "\"dependencies\":[\"MyIcon\"]",
        correct: "\"dependencies\":[\"my-icon\"]",
        related: &["SOFI0603", "SOFI0608"],
    },
    Entry {
        code: "SOFI0608",
        title: "Undeclared element dependency",
        help: "Correct the dependency tag or include its declaration in the manifest.",
        explanation: "The dependency name is valid but no matching element was declared. For \
            example, if the manifest declares my-icon, a reference to my-icons will not \
            resolve.",
        incorrect: "\"dependencies\":[\"my-icons\"]",
        correct: "\"dependencies\":[\"my-icon\"]",
        related: &["SOFI0607", "SOFI0602"],
    },
    Entry {
        code: "SOFI0609",
        title: "Unresolved member type",
        help: "Check the member type and the matching TypeScript declarations.",
        explanation: "Sofi could not model the attribute or property type. Check the path to the \
            .d.ts files and any referenced aliases. If you maintain the manifest, \
            describe the actual type directly when an alias cannot be resolved.",
        incorrect: "\"type\":{\"text\":\"MissingSizeAlias\"}",
        correct: "\"type\":{\"text\":\"'small' | 'large'\"}",
        related: &["SOFI0601", "SOFI0610"],
    },
    Entry {
        code: "SOFI0610",
        title: "Dependency missing from package cache",
        help: "Run sofi fetch before generating bindings.",
        explanation: "The generator needs a dependency version that is not in the local cache. \
            Fetch the pinned packages for the same project and rerun generation with the \
            same cache.",
        incorrect: "sofi gen",
        correct: "sofi fetch && sofi gen",
        related: &["SOFI0609"],
    },
    Entry {
        code: "SOFI0611",
        title: "Unused tag rename",
        help: "Match a retained tag and check earlier rename rules.",
        explanation: "No selected tag used this rule. Selection happens before renaming and the \
            first matching rule wins. Put specific rules before broader ones, for example \
            when renaming sl-button separately.",
        incorrect: "rename = [\"sl-*=ui-*\", \"sl-button=ui-action\"]",
        correct: "rename = [\"sl-button=ui-action\", \"sl-*=ui-*\"]",
        related: &["SOFI0613", "SOFI0618"],
    },
    Entry {
        code: "SOFI0612",
        title: "Conflicting shortened Rust name",
        help: "Use the retained Rust name or change the prefix to strip.",
        explanation: "Sofi keeps the full name if shortening would produce a reserved name or a \
            collision with another type or helper. For example, stripping x- from x-self \
            would produce Self, a Rust keyword.",
        incorrect: "sofi gen --manifest ui.json -o ui.rs --strip-prefix x-",
        correct: "sofi gen --manifest ui.json -o ui.rs",
        related: &["SOFI0611"],
    },
    Entry {
        code: "SOFI0613",
        title: "Unmatched tag glob",
        help: "Check the pattern against the original manifest tags.",
        explanation: "No tag matched this selection pattern. Check the spelling and any suggested \
            match. For example, if the library declares sl-button, use its full name or a \
            glob that covers it.",
        incorrect: "only = [\"sl-buton\"]",
        correct: "only = [\"sl-button\"]",
        related: &["SOFI0611", "SOFI0615"],
    },
    Entry {
        code: "SOFI0614",
        title: "Non-generated output file retained",
        help: "Keep handwritten files outside the generated module directory.",
        explanation: "Sofi did not recognize this file as generated and left it untouched. This is \
            not drift. If the file belongs to your project, move it outside the output \
            directory and update references.",
        incorrect: "Handwritten helper: src/generated/helper.rs",
        correct: "Handwritten helper: src/helper.rs",
        related: &["SOFI0612"],
    },
    Entry {
        code: "SOFI0615",
        title: "Empty tag glob",
        help: "Supply a nonempty pattern or remove the empty entry.",
        explanation: "A selection glob or one side of a rename is empty. To select a family of \
            tags, specify its prefix followed by an asterisk.",
        incorrect: "only = [\"\"]",
        correct: "only = [\"sl-*\"]",
        related: &["SOFI0613", "SOFI0618"],
    },
    Entry {
        code: "SOFI0616",
        title: "Invalid character in tag glob",
        help: "Remove characters that cannot occur in a tag pattern.",
        explanation: "Tag globs accept custom element name characters and the wildcards * and ?. \
            Spaces and regular expression syntax such as brackets are not supported.",
        incorrect: "only = [\"sl [button]\"]",
        correct: "only = [\"sl-button\"]",
        related: &["SOFI0617", "SOFI0621"],
    },
    Entry {
        code: "SOFI0617",
        title: "Uppercase tag glob",
        help: "Use the lowercase spelling suggested in the message.",
        explanation: "ASCII uppercase letters cannot appear in custom element names. Write \
            patterns in terms of the registered tag, not the capitalization of its \
            class.",
        incorrect: "except = [\"SL-*\"]",
        correct: "except = [\"sl-*\"]",
        related: &["SOFI0616", "SOFI0613"],
    },
    Entry {
        code: "SOFI0618",
        title: "Missing rename separator",
        help: "Separate the source and target patterns with =.",
        explanation: "Each rename entry needs a source pattern, an equals sign and a target \
            pattern. Use exact names to change a single tag.",
        incorrect: "rename = [\"sl-button\"]",
        correct: "rename = [\"sl-button=ui-action\"]",
        related: &["SOFI0615", "SOFI0620"],
    },
    Entry {
        code: "SOFI0619",
        title: "Multiple rename wildcards",
        help: "Use at most one asterisk on each side of a rename.",
        explanation: "A rename can substitute one captured part of a tag. Use a single wildcard \
            for the entire suffix or split the mapping into exact rules.",
        incorrect: "rename = [\"sl-*-*=ui-*-*\"]",
        correct: "rename = [\"sl-*=ui-*\"]",
        related: &["SOFI0620", "SOFI0621"],
    },
    Entry {
        code: "SOFI0620",
        title: "Unpaired rename wildcard",
        help: "Use one asterisk on both sides or exact names on both sides.",
        explanation: "A wildcard in the source captures text that must be substituted into the \
            target. An exact source provides no text for a target wildcard.",
        incorrect: "rename = [\"sl-*=ui-button\"]",
        correct: "rename = [\"sl-*=ui-*\"]",
        related: &["SOFI0619", "SOFI0621"],
    },
    Entry {
        code: "SOFI0621",
        title: "Question mark in rename pattern",
        help: "Use an exact tag or a single paired asterisk instead of ?.",
        explanation: "The single-character wildcard works in selection globs but not in rename \
            rules. To rename just one tag, spell out both names.",
        incorrect: "rename = [\"sl-?utton=ui-action\"]",
        correct: "rename = [\"sl-button=ui-action\"]",
        related: &["SOFI0619", "SOFI0620"],
    },
    Entry {
        code: "SOFI0622",
        title: "Unused build data-attribute",
        help: "Use the attribute in scanned templates or remove it from [build].data-attributes.",
        explanation: "This data-* name is declared under [build].data-attributes in sofi.toml, \
            but did not appear in any scanned Rust or template source. Remove stale names or \
            extend [vendor].scan if templates live outside the configured scan paths.",
        incorrect: "[build]\ndata-attributes = [\"data-id\", \"data-legacy\"]",
        correct: "[build]\ndata-attributes = [\"data-id\"]",
        related: &["SOFI0613"],
    },
    Entry {
        code: "SOFI0701",
        title: "Unknown custom element",
        help: "Check the tag spelling, selected manifests and rename rules.",
        explanation: "The tag is not among the elements available to lint after selection and \
            renaming. Use the suggested spelling if it matches the intended component, or \
            include the library that declares the tag.",
        incorrect: "<sl-buton></sl-buton>",
        correct: "<sl-button></sl-button>",
        related: &["SOFI0702", "SOFI0705"],
    },
    Entry {
        code: "SOFI0702",
        title: "Unknown element attribute",
        help: "Use an attribute declared for this element.",
        explanation: "The element is known, but its markup API does not include this attribute. \
            Check the suggested name and the manifest. A JavaScript property does not \
            necessarily have a matching HTML attribute.",
        incorrect: "<sl-button varaint=\"primary\"></sl-button>",
        correct: "<sl-button variant=\"primary\"></sl-button>",
        related: &["SOFI0701", "SOFI0703"],
    },
    Entry {
        code: "SOFI0703",
        title: "Invalid attribute value",
        help: "Choose one of the listed values for this attribute.",
        explanation: "The attribute accepts a fixed set of literal values. The supplied value is \
            outside that set. For example, use large if the available sizes are small, \
            medium and large.",
        incorrect: "<sl-button size=\"huge\"></sl-button>",
        correct: "<sl-button size=\"large\"></sl-button>",
        related: &["SOFI0702"],
    },
    Entry {
        code: "SOFI0704",
        title: "Unknown element slot",
        help: "Use a slot declared by the containing element.",
        explanation: "The child names a slot that the parent does not declare. Check the parent's \
            slot names, not the attributes of the child. Remove the slot attribute if the \
            child belongs in the default slot.",
        incorrect: "<sl-button><span slot=\"prefx\">+</span></sl-button>",
        correct: "<sl-button><span slot=\"prefix\">+</span></sl-button>",
        related: &["SOFI0701", "SOFI0702"],
    },
    Entry {
        code: "SOFI0705",
        title: "No element libraries to lint",
        help: "add a library with `customElements` in package.json or pass --manifest <PATH>",
        explanation: "Without an explicit manifest, lint looks for custom element libraries in the \
            project dependencies. None supplied a manifest. If you already have one, \
            point lint directly at it.",
        incorrect: "sofi lint page.html",
        correct: "sofi lint --manifest ui/custom-elements.json page.html",
        related: &["SOFI0701"],
    },
];
