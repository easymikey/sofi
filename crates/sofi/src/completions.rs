//! Qualified paths for editor completion, not a validation schema.

macro_rules! names {
    ($($name:ident)*) => {$(
        #[expect(non_upper_case_globals, reason = "completion labels follow HTML spelling")]
        pub static $name: () = ();
    )*};
}

pub mod global {
    names! {
        accesskey autocapitalize autocorrect autofocus class contenteditable dir draggable
        enterkeyhint exportparts hidden id inert inputmode is itemid itemprop itemref itemscope
        itemtype lang nonce part popover role slot spellcheck style tabindex title translate
        writingsuggestions
    }
}

// Only suffixes that can be inserted verbatim after `aria-` or `hx-`.
pub mod aria {
    names! {
        activedescendant atomic autocomplete braillelabel brailleroledescription busy checked
        colcount colindex colindextext colspan controls current describedby description details
        disabled errormessage expanded flowto haspopup hidden invalid keyshortcuts label labelledby
        level live modal multiline multiselectable orientation owns placeholder posinset pressed
        readonly relevant required roledescription rowcount rowindex rowindextext rowspan selected
        setsize sort valuemax valuemin valuenow valuetext
    }
}

pub mod hx {
    names! {
        boost confirm delete disable disinherit encoding ext get headers history include indicator
        inherit on params patch post preserve prompt put request select sse swap sync target trigger
        validate vals vars ws
    }
}

// Keep `tags::<tag>` and `attrs::<tag>` in sync, even for global-only elements.
macro_rules! elements {
    ($($plain:ident)*; $($tag:ident { $($attr:ident)* })*) => {
        pub mod tags {
            names! { $($plain)* $($tag)* }
        }

        pub mod attrs {
            $(pub use super::global as $plain;)*
            $(pub mod $tag {
                pub use super::super::global::*;
                names! { $($attr)* }
            })*
        }
    };
}

elements! {
    abbr address article aside b bdi bdo body br caption cite code datalist dd dfn div dl dt em
    figcaption figure footer h1 h2 h3 h4 h5 h6 head header hgroup hr html i kbd legend main mark
    math menu nav noscript p picture pre rp rt ruby s samp search section selectedcontent small span
    strong sub summary sup svg table tbody tfoot thead title tr u ul var wbr;

    a { download href hreflang ping referrerpolicy rel target r#type }
    area { alt coords download href ping referrerpolicy rel shape target }
    audio { autoplay controls crossorigin r#loop muted preload src }
    base { href target }
    blockquote { cite }
    button {
        command commandfor disabled form formaction formenctype formmethod formnovalidate formtarget
        name popovertarget popovertargetaction r#type value
    }
    canvas { height width }
    col { span }
    colgroup { span }
    data { value }
    del { cite datetime }
    details { name open }
    dialog { closedby open }
    embed { height src r#type width }
    fieldset { disabled form name }
    form { action autocomplete enctype method name novalidate rel target }
    iframe { allow allowfullscreen height loading name referrerpolicy sandbox src srcdoc width }
    img {
        alt crossorigin decoding fetchpriority height ismap loading referrerpolicy sizes src srcset
        usemap width
    }
    input {
        accept alt autocomplete capture checked dirname disabled form formaction formenctype
        formmethod formnovalidate formtarget height list max maxlength min minlength multiple name
        pattern placeholder popovertarget popovertargetaction readonly required size src step r#type
        value width
    }
    ins { cite datetime }
    label { r#for }
    li { value }
    link {
        r#as blocking crossorigin disabled fetchpriority href hreflang imagesizes imagesrcset
        integrity media referrerpolicy rel sizes r#type
    }
    map { name }
    meta { charset content media name }
    meter { high low max min optimum value }
    object { data form height r#type usemap width }
    ol { reversed start r#type }
    optgroup { disabled label }
    option { disabled label selected value }
    output { r#for form name }
    progress { max value }
    q { cite }
    script { r#async blocking crossorigin defer fetchpriority integrity nomodule referrerpolicy src r#type }
    select { autocomplete disabled form multiple name required size }
    slot { name }
    source { height media sizes src srcset r#type width }
    style { blocking media }
    td { colspan headers rowspan }
    template { shadowrootclonable shadowrootdelegatesfocus shadowrootmode shadowrootserializable }
    textarea {
        autocomplete cols dirname disabled form maxlength minlength name placeholder readonly
        required rows wrap
    }
    th { abbr colspan headers rowspan scope }
    time { datetime }
    track { default kind label src srclang }
    video { autoplay controls crossorigin height r#loop muted playsinline poster preload src width }
}
