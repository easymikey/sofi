use sofi::{
    Backend, Diagnostic, Elements, Scripts,
    backend::{self, Element, Unsupported},
};

/// A port that reports only invalid tags.
#[derive(Debug, Default)]
struct OneFile;

impl Backend for OneFile {
    const NAME: &'static str = "onefile";
    const SCRIPTS: Scripts = Scripts::Omitted;

    fn unsupported(&self, element: &Element) -> Vec<Unsupported> {
        backend::invalid_markup_tag(element).into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_tag_is_reported_and_invalid_name_is_not() {
        let generated =
            Elements::<OneFile>::new("fixtures/invalid-markup-tag.json").generate().unwrap();
        let found: Vec<&Diagnostic> = generated.diagnostics().collect();
        assert_eq!(
            found,
            [&Diagnostic::Unsupported {
                backend: "onefile",
                tag: "x-0b2".parse().unwrap(),
                what: Unsupported::Tag,
            }]
        );
    }
}
