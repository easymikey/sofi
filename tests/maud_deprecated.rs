#[cfg(test)]
mod tests {

    #[test]
    fn generated_code_snapshot() {
        insta::assert_snapshot!(
            "deprecated",
            crate::support::fixture_code::<sofi::maud::Maud>("deprecated")
        );
    }
}
