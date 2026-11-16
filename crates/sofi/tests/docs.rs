//! Element rustdoc sections and `#[deprecated]` from the manifest.

#[cfg(test)]
mod tests {
    use sofi::html::Elements;

    #[test]
    fn documents_sections_and_deprecations() {
        let code = Elements::new("tests/fixtures/docs.json")
            .generate()
            .map(|generated| generated.to_string())
            .unwrap_or_else(|error| error.to_string());
        let missing: Vec<&str> = [
            "/// Short.\n///\n/// Long.\n///\n/// # Slots\n///\n/// - `icon`: An icon.\n",
            "/// # Events\n///\n/// - `x-go`: Goes.\n",
            "/// # CSS custom properties\n///\n/// - `--x-gap`: Gap.\n",
            "/// # CSS parts\n///\n/// - `base`: Base.\n",
            "/// # Methods\n///\n/// - `focus`: Focuses.\n#[deprecated(note = \"Use x-new.\")]\n",
            "#[deprecated]\n    pub size: Option<String>,",
            "#[deprecated(note = \"Use x-old.\")]\n    Base,",
        ]
        .into_iter()
        .filter(|expected| !code.contains(expected))
        .collect();
        assert_eq!(missing, Vec::<&str>::new(), "missing in\n{code}");
        assert!(!code.contains("secret"));
        assert!(!code.contains("#[deprecated]\n    pub mode"));
    }
}
