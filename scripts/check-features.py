"""Check minimal Cargo graphs without compiling a consumer."""

from subprocess import check_output


def graph(package, features, edges="normal,no-proc-macro"):
    # Host proc macros may use syn/full even when the target does not.
    output = check_output([
        "cargo", "tree", "--locked", "--no-default-features",
        "-p", package, "--features", features, "--edges", edges,
        "--prefix", "none", "--format", "{lib} {f}",
    ], text=True)
    enabled = set()
    for line in output.splitlines():
        crate, _, flags = line.partition(" ")
        enabled.add(crate)
        for flag in flags.removesuffix(" (*)").split(","):
            if flag:
                enabled.add(f"{crate}/{flag}")
    return enabled


def reject(label, unexpected):
    if unexpected:
        raise SystemExit(f"{label}: unexpected dependencies or features: {', '.join(sorted(unexpected))}")


runtime = graph("sofi", "maud-macro")
reject("Maud runtime", runtime - {"sofi", "sofi/maud-macro"})

build = graph("sofi", "axum,maud")
reject("Axum + Maud build", build & {
    "clap", "clap_builder", "clap_complete", "clap_derive", "similar", "prettyplease",
    "syn/full", "sofi_core/cli", "sofi_types/cli", "sofi/maud-macro", "sofi/pretty",
    "sofi/askama", "sofi/leptos", "sofi/dioxus",
})

tests = graph("sofi-tests", "maud", "normal,dev,build")
reject("Maud tests", tests & {"askama", "sofi/askama", "sofi_compile_tests/askama"})
