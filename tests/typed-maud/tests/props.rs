//! Grouped props resolve through ordinary Rust imports, including renamed dependencies.
#[cfg(test)]
mod tests {
    use kitgen::component as local;

    mod model {
        use kitgen::Props as Inputs;

        #[derive(Inputs)]
        #[props(crate = kitgen)]
        pub struct SearchProps<'a> {
            pub query: &'a str,
        }

        #[derive(kitgen::Props)]
        #[props(crate = kitgen)]
        pub struct LabelProps<'a> {
            pub text: &'a str,
            pub class: Option<&'a str>,
        }
    }

    use model::{LabelProps, LabelProps as AliasProps};

    #[kitgen::component(crate = kitgen)]
    fn label(props: LabelProps<'_>) -> maud::Markup {
        maud::html! { (props.text) (props.class.unwrap_or_default()) }
    }

    #[kitgen::component(props, crate = kitgen)]
    fn alias(input: AliasProps<'_>) -> maud::Markup {
        maud::html! { (input.text) (input.class.unwrap_or_default()) }
    }

    type Inputs<'a> = model::SearchProps<'a>;

    #[local(crate = kitgen)]
    fn search<'a>(#[props] input: Inputs<'a>) -> maud::Markup {
        maud::html! { (input.query) }
    }

    #[test]
    fn imported_and_renamed_props_support_borrowed_classes() {
        let text = String::from("label");
        let _ = maud::Render::render(&Search::new().query(&text));
        let _ = maud::Render::render(&Label::new().text(&text).class("first"));
        let _ = maud::Render::render(&Alias::new().text(&text).class("second"));
    }
}

#[cfg(test)]
mod namespaces {
    use kitgen::{Props, component as local};

    mod local {}

    #[derive(Props)]
    #[props(crate = kitgen)]
    struct Props {
        text: String,
    }

    #[local(crate = kitgen)]
    fn notice(props: Props) -> maud::Markup {
        maud::html! { (props.text) }
    }

    #[test]
    fn macro_imports_do_not_claim_type_names() {
        let _ = maud::Render::render(&Notice::new().text(String::new()));
    }
}

#[cfg(test)]
mod generated {
    macro_rules! define {
        ($dep:ident) => {
            #[derive($dep::Props)]
            #[props(crate = $dep)]
            struct TitleProps<'a> {
                text: &'a str,
            }

            #[$dep::component(crate = $dep)]
            fn title(props: TitleProps<'_>) -> maud::Markup {
                maud::html! { (props.text) }
            }
        };
    }

    define!(kitgen);

    #[test]
    fn macro_expansion_uses_the_cargo_alias() {
        let _ = maud::Render::render(&Title::new().text("title"));
    }
}

#[cfg(test)]
mod class_defaults {
    use kitgen::{Markup, Props, component};
    use maud::Render as _;

    #[derive(Props)]
    #[props(crate = kitgen)]
    struct OwnedProps {
        #[prop(default = Some(String::from("base")))]
        class: Option<String>,
    }

    #[component(crate = kitgen)]
    fn owned(props: OwnedProps) -> Markup {
        props.class.unwrap_or_default().render()
    }

    #[derive(Props)]
    #[props(crate = kitgen)]
    struct BorrowedProps<'a> {
        #[prop(default = Some("base"))]
        class: Option<&'a str>,
    }

    #[component(crate = kitgen)]
    fn borrowed(props: BorrowedProps<'_>) -> Markup {
        props.class.unwrap_or_default().render()
    }

    #[derive(Props)]
    #[props(crate = kitgen)]
    struct LiteralProps {
        #[prop(default = Some("base"))]
        class: Option<String>,
    }

    #[component(crate = kitgen)]
    fn literal(props: LiteralProps) -> Markup {
        props.class.unwrap_or_default().render()
    }

    fn legacy_class() -> Option<&'static str> {
        Some("base")
    }

    #[derive(Props)]
    #[props(crate = kitgen)]
    struct LegacyProps {
        #[prop(default = legacy_class())]
        class: Option<String>,
    }

    #[component(crate = kitgen)]
    fn legacy(props: LegacyProps) -> Markup {
        props.class.unwrap_or_default().render()
    }

    static TEXT: String = String::new();

    #[derive(Props)]
    #[props(crate = kitgen)]
    struct CoercedProps {
        #[prop(default = Some(&TEXT))]
        class: Option<String>,
    }

    #[component(crate = kitgen)]
    fn coerced(props: CoercedProps) -> Markup {
        props.class.unwrap_or_default().render()
    }

    #[derive(Props)]
    #[props(crate = kitgen)]
    struct EmptyProps {
        #[prop(default = None)]
        class: Option<String>,
    }

    #[component(crate = kitgen)]
    fn empty(props: EmptyProps) -> Markup {
        props.class.unwrap_or_default().render()
    }

    #[test]
    fn owned_and_borrowed_class_defaults_compile() {
        let _: Markup = Owned::new().render();
        let _: Markup = Borrowed::new().class("extra").render();
        let _: Markup = Literal::new().render();
        let _: Markup = Empty::new().render();
        let _: Markup = Legacy::new().render();
        let _: Markup = Coerced::new().render();
    }
}

#[cfg(test)]
mod callbacks {
    use kitgen::{Markup, component};
    use maud::Render as _;

    #[component]
    fn notify(label: &str, callback: fn(&str), format: &dyn Fn(&str) -> String) -> Markup {
        let message = format(label);
        callback(&message);
        message.render()
    }

    #[component]
    fn inspect(label: &str, callback: for<'a> fn(&'a str)) -> Markup {
        callback(label);
        label.render()
    }

    #[test]
    fn callbacks_accept_borrows_shorter_than_the_builder() {
        let label = String::from("name");
        let _: Markup = Inspect::new().label(&label).callback(|_| {}).render();
        let _: Markup = Notify::new()
            .label(&label)
            .callback(|message| assert_eq!(message, "NAME"))
            .format(&str::to_uppercase)
            .render();
    }
}
