//! Local children dispatch with only the constructors in scope.
#![deny(clippy::pedantic)]

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use kitgen::prelude::{Html, Slot, html};

    use cards::{grouped as grouped_card, manual as manual_card};

    mod cards {
        use std::cell::Cell;

        use kitgen::prelude::{Html, Props, component};

        #[derive(Props)]
        #[props(crate = kitgen)]
        pub struct CardProps {
            pub children: Html,
        }

        #[component(crate = kitgen)]
        pub fn grouped(props: CardProps) -> Html {
            props.children
        }

        pub struct Manual(Html);

        pub fn manual() -> Manual {
            Manual(maud::html! {})
        }

        impl Manual {
            pub fn children(self, body: &Cell<bool>) -> Html {
                body.set(true);
                self.0
            }
        }
    }

    #[test]
    fn grouped_bodies_and_slots_preserve_manual_setter_input() {
        let received = Cell::new(false);
        let _: Html = html! {
            grouped-card {
                grouped-card children=(Slot::from(html! { manual-card children=(&received); }));
            }
        };
        assert!(received.get());
    }
}
