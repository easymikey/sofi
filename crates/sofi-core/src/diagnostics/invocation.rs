use crate::diagnostics::Entry;

pub(in crate::diagnostics) static ENTRIES: &[Entry] = &[
    Entry {
        code: "SOFI0001",
        title: "Invalid command arguments",
        help: "Check the usage line and run the subcommand with --help to see accepted values.",
        explanation: "Sofi could not parse the command line, so the command did not run. \
            Check for a missing argument, a misspelled flag or a value outside the listed choices. \
            For example, pins accepts text or json for --format. To get one JSON object per line, \
            use json rather than jsonl.",
        incorrect: "sofi pins --format jsonl",
        correct: "sofi pins --format json",
        related: &["SOFI0003"],
    },
    Entry {
        code: "SOFI0002",
        title: "Unknown diagnostic code",
        help: "Run sofi explain --list and copy the exact code, including leading zeros.",
        explanation: "The installed version of Sofi has no explanation for this code. \
            Codes start with uppercase SOFI followed by four digits. If the spelling is correct \
            but the code is missing from the list, run explain with the same version of Sofi \
            that produced the diagnostic.",
        incorrect: "sofi explain SOFI1",
        correct: "sofi explain SOFI0001",
        related: &["SOFI0001"],
    },
    Entry {
        code: "SOFI0003",
        title: "Command execution failed",
        help: "Read the reported cause and check the input it names before retrying.",
        explanation: "Sofi accepted the arguments but could not finish the command. \
            The cause identifies the operation that failed. For example, pins reads sofi.toml \
            from the current directory by default. If you run it from the parent of a project \
            named app, point --config at the file inside app.",
        incorrect: "sofi pins",
        correct: "sofi pins --config app/sofi.toml",
        related: &["SOFI0001"],
    },
];
