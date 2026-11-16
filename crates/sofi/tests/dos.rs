//! Hostile manifests and `.d.ts` trees generate in bounded time and stack.
use std::{
    error::Error,
    path::Path,
    time::{Duration, Instant},
};

use tempfile::TempDir;

type Test = Result<(), Box<dyn Error>>;

/// A fresh directory holding `custom-elements.json` with `declarations`.
fn manifest_in(declarations: &str) -> Result<TempDir, Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("custom-elements.json"),
        format!(
            r#"{{"schemaVersion":"1.0.0","modules":[{{"kind":"javascript-module","path":"x.js","declarations":[{declarations}]}}]}}"#
        ),
    )?;
    Ok(dir)
}

fn generate(dir: &Path) -> String {
    sofi::html::Elements::new(dir.join("custom-elements.json"))
        .generate()
        .map_or_else(|errors| errors.to_string(), |generated| generated.to_string())
}

/// Runs `f` on a thread with the default 2 MiB stack.
fn small_stack<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Box<dyn Error>> {
    Ok(std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)?
        .join()
        .map_err(|_| "stack overflow")?)
}

fn attributes(count: usize) -> String {
    let attrs = format!(r#"{}{{"name":"b"}}"#, r#"{"name":"a"},"#.repeat(count));
    format!(
        r#"{{"kind":"class","name":"X","customElement":true,"tagName":"x-a","attributes":[{attrs}]}}"#
    )
}

fn timed(count: usize) -> Result<Duration, Box<dyn Error>> {
    let dir = manifest_in(&attributes(count))?;
    let start = Instant::now();
    let code = generate(dir.path());
    let elapsed = start.elapsed();
    assert!(code.contains("pub struct"), "{}", code.chars().take(300).collect::<String>());
    Ok(elapsed)
}

#[test]
fn fifty_thousand_attributes_named_a_are_linear() -> Test {
    let small = timed(1_000)?;
    let large = timed(50_000)?;
    assert!(large < small * 500 + Duration::from_secs(1), "1k: {small:?}, 50k: {large:?}");
    Ok(())
}

#[test]
fn a_lone_carriage_return_in_a_description_compiles() -> Test {
    let dir = manifest_in(
        r#"{"kind":"class","name":"X","customElement":true,"tagName":"x-a",
        "description":"one\rtwo","summary":"s\rt",
        "attributes":[{"name":"a","description":"p\rq"}],
        "cssProperties":[{"name":"--x-a","description":"c\rd"}]}"#,
    )?;
    let code = generate(dir.path());
    syn::parse_file(&code)?;
    assert!(!code.contains('\r'), "{code}");
    Ok(())
}

#[test]
fn a_ten_thousand_deep_superclass_chain_does_not_overflow() -> Test {
    let parent = |n: u32| format!(r#","superclass":{{"name":"C{}","module":"x.js"}}"#, n + 1);
    let class = |n: u32, element: &str, superclass: &str| {
        format!(
            r#"{{"kind":"class","name":"C{n}",{element}"attributes":[{{"name":"a{n}"}}]{superclass}}}"#
        )
    };
    // Only the first class is an element: each element repeats the
    // attributes of every ancestor, which is quadratic by design.
    let classes: Vec<String> =
        std::iter::once(class(0, r#""customElement":true,"tagName":"x-c0","#, &parent(0)))
            .chain((1..9_999).map(|n| class(n, "", &parent(n))))
            .chain(std::iter::once(class(9_999, "", "")))
            .collect();
    let dir = manifest_in(&classes.join(","))?;
    let probe = dir.path().to_path_buf();
    let code = small_stack(move || generate(&probe))?;
    assert!(code.contains("pub struct"), "{}", code.chars().take(300).collect::<String>());
    Ok(())
}

#[test]
fn a_ten_thousand_file_dts_chain_does_not_overflow() -> Test {
    let dir = manifest_in(
        r#"{"kind":"class","name":"X","customElement":true,"tagName":"x-a","attributes":[{"name":"a"}]}"#,
    )?;
    (0..10_000).try_for_each(|n| {
        std::fs::write(
            dir.path().join(format!("m{n}.d.ts")),
            format!("export * from \"./m{}\";\nexport type T{n} = string;\n", n + 1),
        )
    })?;
    std::fs::write(dir.path().join("x.d.ts"), "export * from \"./m0\";\n")?;
    let probe = dir.path().to_path_buf();
    let code = small_stack(move || generate(&probe))?;
    assert!(code.contains("pub struct"), "{}", code.chars().take(300).collect::<String>());
    Ok(())
}

/// How many findings the linter reports on `source` as maud, on the default
/// 2 MiB stack.
fn lint_maud(source: String) -> Result<usize, Box<dyn Error>> {
    small_stack(move || {
        let generated = sofi::html::Elements::new("tests/fixtures/button.json").generate()?;
        Ok::<_, sofi::Errors>(
            sofi::Linter::new(&generated).check(&source, sofi::Syntax::Maud).len(),
        )
    })?
    .map_err(Into::into)
}

#[test]
fn a_long_group_in_maud_does_not_overflow_the_linter() -> Test {
    let group = format!("({})", "x".repeat(200_000));
    assert_eq!(lint_maud(format!("html! {{ p {{ {group} }} }}"))?, 0);
    Ok(())
}

#[test]
fn a_long_statement_in_maud_does_not_overflow_the_linter() -> Test {
    let statement = format!("@let a = {};", "x ".repeat(100_000));
    assert_eq!(lint_maud(format!("html! {{ {statement} p; }}"))?, 0);
    Ok(())
}

#[test]
fn many_attributes_in_maud_do_not_overflow_the_linter() -> Test {
    let attributes = " a".repeat(100_000);
    assert_eq!(lint_maud(format!("html! {{ p{attributes}; }}"))?, 0);
    Ok(())
}
