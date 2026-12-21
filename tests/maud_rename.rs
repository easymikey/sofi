use sofi_compile_tests::for_maud::button_acme;

#[cfg(test)]
mod tests {
    use crate::maud_rename::*;

    #[test]
    fn maud_renders_the_new_tag() {
        let markup = maud::html! { (button_acme::SlButton::default()) };
        assert_eq!(markup.into_string(), "<acme-button></acme-button>");
    }
}
