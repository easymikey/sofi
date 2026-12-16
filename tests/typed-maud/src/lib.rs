//! A consumer with Sofi renamed in both dependency tables. These negative
//! controls use the same generated kit as the rendering tests.
//!
//! ```compile_fail
//! mod kit { kitgen::bind_maud!(self); }
//! ```
//! ```compile_fail
//! mod kit { mod nested { kitgen::bind_maud!(super::kit); } }
//! ```
//! ```compile_fail
//! mod kit { include!(concat!(env!("OUT_DIR"), "/style_slot.rs")); }
//! let _ = kitgen::maud_html!(kit; x-panel style;);
//! ```
//! ```compile_fail
//! mod kit { include!(concat!(env!("OUT_DIR"), "/ui.rs")); }
//! let _ = kitgen::maud_html!(kit; ui-button hx-"bad injected";);
//! ```
//! ```compile_fail
//! mod kit { include!(concat!(env!("OUT_DIR"), "/ui.rs")); }
//! let _ = kitgen::maud_html!(kit; ui-buttonx {});
//! ```
//! ```compile_fail
//! mod kit { include!(concat!(env!("OUT_DIR"), "/ui.rs")); }
//! let _ = kitgen::maud_html!(kit; ui-button labelx="x" {});
//! ```
//! ```compile_fail
//! mod kit { include!(concat!(env!("OUT_DIR"), "/ui.rs")); }
//! let _ = kitgen::maud_html!(kit; ui-button #first #second {});
//! ```
//! ```compile_fail,E0277
//! mod kit { include!(concat!(env!("OUT_DIR"), "/ui.rs")); }
//! let _ = kitgen::maud_html!(kit; ui-button variant="danger" {});
//! ```
//! ```compile_fail,E0277
//! mod kit { include!(concat!(env!("OUT_DIR"), "/ui.rs")); }
//! let _ = kitgen::maud_html!(kit; ui-button tabindex="wide";);
//! ```
//! ```compile_fail,E0308
//! mod kit { include!(concat!(env!("OUT_DIR"), "/ui.rs")); }
//! let _ = kitgen::maud_html!(kit; ui-button disabled[Some(true)];);
//! ```
//! ```
//! mod kit { include!(concat!(env!("OUT_DIR"), "/ui.rs")); }
//! assert_eq!(kitgen::maud_html!(kit; ui-button {}).into_string(), "<ui-button></ui-button>");
//! ```
#[cfg(all(test, feature = "used-bundle"))]
mod mixed_fragment;

/// Full Shoelace fixture.
pub mod library {
    include!(concat!(env!("OUT_DIR"), "/library.rs"));
    kitgen::bind_maud!(crate::library);
}
/// A second kit with renamed tags.
pub mod ui {
    include!(concat!(env!("OUT_DIR"), "/ui.rs"));
    kitgen::bind_maud!(ui);
}
/// Public consumer API; generated helpers remain local to the defining crate.
pub fn form() -> maud::Markup {
    library::html! { form { sl-input {} (ui::html! { ui-button { "Save" } }) } }
}

#[cfg(test)]
mod tests {
    use super::{library, ui};
    mod kit {
        include!(concat!(env!("OUT_DIR"), "/style_slot.rs"));
    }
    #[test]
    fn own_class_preserves_shorthand() {
        assert_eq!(
            kit::XPanel::new().add_class("foo").class("bar"),
            kit::XPanel::new().class("foo bar")
        );
    }

    #[test]
    fn bracket_flag_does_not_bind_a_caller_constant() {
        #[allow(non_upper_case_globals, reason = "regression for a caller binding named flag")]
        const flag: bool = false;
        let busy = !flag;
        assert_eq!(ui::html! { ui-button disabled=[busy]; }.0, "<ui-button disabled></ui-button>");
    }
    #[test]
    fn typed_globals_optional_values_and_toggles() {
        for enabled in [false, true] {
            let text = enabled.then_some("< &");
            let number = enabled.then_some(3);
            let variant = enabled.then_some(ui::SlButtonVariant::Danger);
            let actual = ui::html! {
                ui-button title=[text] tabindex=[number] inert[enabled]
                    variant=[variant] label=[text] tab-index=[number] disabled[enabled]
                    hx-ext data-busy[enabled] aria-label=[text] hx-on::after-request="<&"
                    .base.active[enabled] #save class="more";
            };
            let class = if enabled { "base active more" } else { "base more" };
            let expected = maud::html! {
                ui-button title=[text] tabindex=[number] inert[enabled]
                    variant=[enabled.then_some("danger")] label=[text] tab-index=[number] disabled[enabled]
                    hx-ext data-busy[enabled] aria-label=[text] hx-on::after-request="<&" class=(class) id="save" {}
            };
            assert_eq!(actual.0, expected.0);
        }
    }
    #[test]
    fn quoted_raw_names_allow_punctuation() {
        let actual = ui::html! { ui-button "hx-on::*"="<&"; };
        let native = maud::html! { ui-button "hx-on::*"="<&" {} };
        assert_eq!(actual.0, native.0);
    }
    #[test]
    fn every_manifest_tag_renders_under_its_own_name() {
        macro_rules! check {
            ($builder:ident, $name:literal; $($tag:tt)+) => {{
                let typed = library::html! { $($tag)+ {} }.into_string();
                let explicit = maud::html! { (library::$builder::new()) }.into_string();
                assert_eq!(typed, explicit, "builder/template mismatch for {}", $name);
                assert_eq!(typed, concat!("<", $name, "></", $name, ">"));
            }};
        }
        include!(concat!(env!("OUT_DIR"), "/all.rs"));
    }
    #[test]
    fn template_matches_explicit_builders() {
        for flag in [true, false] {
            let title = "<Save & exit>";
            assert_eq!(ui::html! { ui-button disabled=[flag]; }.0.contains(" disabled"), flag);
            let actual = ui::html! {
                @let items = [title];
                form #results {
                    @for item in items {
                        @if !item.is_empty() {
                            @match flag {
                                true | false => ui-button #action.a.b label=(item) disabled=[flag]
                                    variant=(ui::SlButtonVariant::Danger) hx-get="/search" hx-trigger="click"
                                    hx-target="#results" hx-swap-oob="true" { span { (item) } },
                            }
                        } @else { "empty" }
                    }
                }
            };
            let button = ui::SlButton::new()
                .attr("id", "action")
                .attr("class", "a b")
                .label(title)
                .disabled(flag)
                .variant(ui::SlButtonVariant::Danger)
                .attr("hx-get", "/search")
                .attr("hx-trigger", "click")
                .attr("hx-target", "#results")
                .attr("hx-swap-oob", "true")
                .children(maud::html! { span { (title) } });
            assert_eq!(actual.0, maud::html! { form #results { (button) } }.0);
        }
    }
    #[test]
    fn native_markup_and_rust_positions_stay_native() {
        macro_rules! rust_tokens {
            (not-a-component {}) => {
                true
            };
        }
        let mut pending = Some("<&>");
        let actual = library::html! {
            @let show = rust_tokens!(not-a-component {});
            @while let Some(text) = pending.take() {
                div .visible[show] title=@if show { (text) } @else { "none" } {
                    @match Some(text) {
                        Some(value) if !value.is_empty() => sl-badge { (value) },
                        _ => { "none" },
                    }
                }
            }
        };
        assert_eq!(actual.0, maud::html! { div.visible title="<&>" { sl-badge { "<&>" } } }.0);
    }
    #[test]
    fn named_style_slot_does_not_shadow_element_attribute() {
        for style in [Some("color: red"), None] {
            let actual = kitgen::maud_html!(kit; x-panel "style"=[style] { x-panel slot="style"; });
            let mut builder = kit::XPanel::new().style(kit::XPanel::new());
            if let Some(value) = style {
                builder = builder.attr("style", value);
            }
            assert_eq!(actual.0, maud::html! { (builder) }.0);
        }
    }
    #[test]
    fn colliding_tags_still_select_distinct_builders() {
        #[allow(clippy::upper_case_acronyms, reason = "generated collision fixture")]
        mod kit {
            include!(concat!(env!("OUT_DIR"), "/collision.rs"));
        }
        let markup = kitgen::maud_html!(kit; a-b-c {} abc- {});
        assert_eq!(markup.0, "<a-b-c></a-b-c><abc-></abc->");
    }
    #[test]
    fn colliding_builder_names_do_not_change_manifest_spelling() {
        #[allow(clippy::wrong_self_convention, reason = "generated setter uses the manifest name")]
        mod reserved {
            include!(concat!(env!("OUT_DIR"), "/reserved.rs"));
        }
        let markup = kitgen::maud_html!(reserved; x-tabs new="new" to-string="text" {});
        assert_eq!(markup.0, r#"<x-tabs new="new" to-string="text"></x-tabs>"#);
    }
    #[test]
    fn composes_components_without_naming_builders() {
        let actual = library::html! { main { sl-card { sl-input value=("<&") {} sl-button disabled { "Go" } } } };
        assert_eq!(
            actual.0,
            maud::html! { main { sl-card { sl-input value="<&" {} sl-button disabled { "Go" } } } }
                .0
        );
    }
    #[test]
    fn named_slot_only_element_accepts_children_block() {
        let actual = library::html! {
            sl-input label="Email" {
                span slot="prefix" { "@" }
                sl-icon slot="suffix" name="envelope";
            }
        };
        let expected = maud::html! {
            sl-input label="Email" {
                span slot="prefix" { "@" }
                sl-icon slot="suffix" name="envelope" {}
            }
        };
        assert_eq!(actual.0, expected.0);
    }
    #[test]
    fn hx_on_and_at_directives_in_attribute_values() {
        for (show, code, mode) in [(true, "<&", Some("fast")), (false, "unused", None)] {
            let actual = ui::html! {
                ui-button
                    label=@if show { "Go: " (code) } @else { "Stop" }
                    title=@if show { (code) }
                    hx-on::after-request=@if let Some(m) = mode { "handle('" (m) "')" } @else { "noop()" }
                    data-kind=@match mode {
                        Some("fast") => "express",
                        Some(other) => { "mode-" (other) },
                        None => {},
                    };
            };
            let label = if show { format!("Go: {code}") } else { "Stop".to_owned() };
            let title = if show { code } else { "" };
            let handler = match mode {
                Some(m) => format!("handle('{m}')"),
                None => "noop()".to_owned(),
            };
            let kind = match mode {
                Some("fast") => "express".to_owned(),
                Some(other) => format!("mode-{other}"),
                None => String::new(),
            };
            let expected = ui::SlButton::new()
                .label(label)
                .title(title)
                .attr("hx-on::after-request", handler)
                .attr("data-kind", kind);
            assert_eq!(actual.0, maud::html! { (expected) }.0);
        }
    }
}

#[cfg(test)]
mod unimported {
    #[test]
    fn bare_binding_resolves_from_another_module() {
        let _ = crate::ui::html! { ui-button; };
    }
}
