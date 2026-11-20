#[cfg(test)]
mod tests {
    use std::{
        path::Path,
        time::{Duration, Instant},
    };

    use rstest::rstest;
    use tempfile::TempDir;

    /// A fresh directory holding `custom-elements.json` with `declarations`.
    fn manifest_in(declarations: &str) -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("custom-elements.json"),
            format!(
                r#"{{"schemaVersion":"1.0.0","modules":[{{"kind":"javascript-module","path":"x.js","declarations":[{declarations}]}}]}}"#
            ),
        )
        .unwrap();
        dir
    }

    fn generate(dir: &Path) -> String {
        crate::support::code(&sofi::html::Elements::new(dir.join("custom-elements.json")))
    }

    /// Runs `f` on a thread with the default 2 MiB stack.
    fn small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(f)
            .unwrap()
            .join()
            .expect("stack overflow")
    }

    fn attributes(count: usize) -> String {
        let attrs = format!(r#"{}{{"name":"b"}}"#, r#"{"name":"a"},"#.repeat(count));
        format!(
            r#"{{"kind":"class","name":"X","customElement":true,"tagName":"x-a","attributes":[{attrs}]}}"#
        )
    }

    fn timed(count: usize) -> Duration {
        let dir = manifest_in(&attributes(count));
        let start = Instant::now();
        let code = generate(dir.path());
        let elapsed = start.elapsed();
        assert!(code.contains("pub struct"), "{}", code.chars().take(300).collect::<String>());
        elapsed
    }

    #[test]
    fn fifty_thousand_attributes_named_a_are_linear() {
        let small = timed(1_000);
        let large = timed(50_000);
        assert!(large < small * 500 + Duration::from_secs(1), "1k: {small:?}, 50k: {large:?}");
    }

    #[test]
    fn a_lone_carriage_return_in_a_description_compiles() {
        let dir = manifest_in(
            r#"{"kind":"class","name":"X","customElement":true,"tagName":"x-a",
        "description":"one\rtwo","summary":"s\rt",
        "attributes":[{"name":"a","description":"p\rq"}],
        "cssProperties":[{"name":"--x-a","description":"c\rd"}]}"#,
        );
        let code = generate(dir.path());
        syn::parse_file(&code).unwrap();
        assert!(!code.contains('\r'), "{code}");
    }

    #[test]
    fn a_ten_thousand_deep_superclass_chain_does_not_overflow() {
        let parent = |n: u32| format!(r#","superclass":{{"name":"C{}","module":"x.js"}}"#, n + 1);
        // Only the first class is an element: each element repeats the
        // attributes of every ancestor, which is quadratic by design.
        let classes: Vec<String> =
            std::iter::once(class(0, r#""customElement":true,"tagName":"x-c0","#, &parent(0)))
                .chain((1..9_999).map(|n| class(n, "", &parent(n))))
                .chain(std::iter::once(class(9_999, "", "")))
                .collect();
        let dir = manifest_in(&classes.join(","));
        let probe = dir.path().to_path_buf();
        let code = small_stack(move || generate(&probe));
        assert!(code.contains("pub struct"), "{}", code.chars().take(300).collect::<String>());
    }

    #[test]
    fn a_ten_thousand_file_dts_chain_does_not_overflow() {
        let dir = manifest_in(
            r#"{"kind":"class","name":"X","customElement":true,"tagName":"x-a","attributes":[{"name":"a"}]}"#,
        );
        (0..10_000).try_for_each(|n| write_chain_link(dir.path(), n)).unwrap();
        std::fs::write(dir.path().join("x.d.ts"), "export * from \"./m0\";\n").unwrap();
        let probe = dir.path().to_path_buf();
        let code = small_stack(move || generate(&probe));
        assert!(code.contains("pub struct"), "{}", code.chars().take(300).collect::<String>());
    }

    /// How many errors the linter reports on `source` as maud, on the default
    /// 2 MiB stack.
    fn lint_maud(source: String) -> usize {
        small_stack(move || errors_in(&source))
    }

    fn errors_in(source: &str) -> usize {
        let generated = sofi::html::Elements::new("fixtures/button.json").generate().unwrap();
        sofi::__private::Linter::new(&generated).check(source, sofi::__private::Syntax::Maud).len()
    }

    /// One class of the superclass chain.
    fn class(n: u32, element: &str, superclass: &str) -> String {
        format!(
            r#"{{"kind":"class","name":"C{n}",{element}"attributes":[{{"name":"a{n}"}}]{superclass}}}"#
        )
    }

    /// `m{n}.d.ts` re-exporting `m{n+1}.d.ts`.
    fn write_chain_link(dir: &Path, n: u32) -> std::io::Result<()> {
        std::fs::write(
            dir.join(format!("m{n}.d.ts")),
            format!("export * from \"./m{}\";\nexport type T{n} = string;\n", n + 1),
        )
    }

    #[rstest]
    #[case::group(format!("html! {{ p {{ ({}) }} }}", "x".repeat(200_000)))]
    #[case::statement(format!("html! {{ @let a = {}; p; }}", "x ".repeat(100_000)))]
    #[case::attributes(format!("html! {{ p{}; }}", " a".repeat(100_000)))]
    fn a_long_maud_source_does_not_overflow_the_linter(#[case] source: String) {
        assert_eq!(lint_maud(source), 0);
    }
}
