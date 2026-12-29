//! The default `slay!()` binding works with an aliased dependency and auto-HTMX.

kitgen::slay!();

#[cfg(test)]
mod kit {
    use crate::slay::{Markup, Props, component, html};

    #[derive(Props)]
    #[props(crate = kitgen)]
    pub struct NoticeProps<'a> {
        lines: &'a [&'a str],
    }

    #[component(crate = kitgen)]
    pub fn notice(props: NoticeProps<'_>) -> Markup {
        html! { starter-notice { @for line in props.lines { (line) } } }
    }
}

#[cfg(test)]
mod named {
    use crate::kit::notice as kit_notice;
    use crate::slay::{Markup, html};
    use maud::*;

    #[test]
    fn explicit_import_keeps_schema_checks_and_native_markup() {
        let native: Markup = maud::html! { raw-widget {} };
        let _: maud::Markup = crate::slay::StarterNotice::new().render();
        // Only the checked macro can pass a non-Render slice to a local component.
        let lines: &[&str] = &["Hello", "World"];
        let _: maud::Markup = html! { starter-notice { (native) kit-notice lines=(lines); } };
        #[cfg(feature = "htmx")]
        let _: Markup = html! { starter-notice hx-swap=(kitgen::hx_swap!("delete")); };
        #[cfg(not(feature = "htmx"))]
        let _: Markup = html! { starter-notice hx-targt="ordinary"; };
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "htmx")]
    use crate::slay::hx_swap;
    use crate::slay::{DOCTYPE, Markup, PreEscaped, Render, StarterNotice, html};

    #[test]
    fn flat_imports_bind_the_generated_kit() {
        let _: Markup = html! { (DOCTYPE) (PreEscaped("<!-- ok -->")) starter-notice { "Hello" } };
        let _: Markup = StarterNotice::new().render();
        #[cfg(feature = "used-bundle")]
        let _: Markup = html! { (crate::slay::head()) };
        #[cfg(feature = "htmx")]
        let _: Markup = html! { button hx-swap=(hx_swap!("delete")) {} };
        #[cfg(not(feature = "htmx"))]
        let _: Markup = html! { button hx-targt="ordinary" {} };
    }
}
