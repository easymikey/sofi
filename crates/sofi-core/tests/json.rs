#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! JSON-valued attributes: freshness and rendering.

#[expect(clippy::too_many_lines, reason = "one attribute per JSON shape")]
#[path = "generated/json.rs"]
pub mod json;

use json::{
    XData,
    XDataItems,
    XDataItemsTags,
    XDataJob,
    XDataList,
    XDataPoint,
    XDataValue,
};

#[test]
fn checked_in_file_is_current() {
    let fresh = sofi_core::html::Elements::new("tests/fixtures/json.json")
        .generate()
        .map_or_else(
            |errors| errors.to_string(),
            |generated| generated.to_string(),
        );
    assert_eq!(fresh, include_str!("generated/json.rs"));
}

#[test]
fn renders_json_attributes() {
    let data = XData {
        tags: Some(vec!["a\"b".to_owned(), "<&>\\".to_owned()]),
        pair: Some(("x".to_owned(), 2.0)),
        point: Some(XDataPoint {
            x: f64::NAN,
            label: None,
        }),
        value: Some(XDataValue::Many(vec!["m".to_owned()])),
        items: Some(vec![
            XDataItems {
                id: "1".to_owned(),
                tags: Some(vec![XDataItemsTags::A, XDataItemsTags::B]),
            },
            XDataItems {
                id: "2".to_owned(),
                tags: None,
            },
        ]),
        nodes: Some(String::new()),
        range: Some((1.0, None, Some("z".to_owned()))),
        list: Some(XDataList {
            first: "a".to_owned(),
            rest: vec![1.0, 2.0],
        }),
        job: Some(XDataJob::default()),
        ..Default::default()
    };
    assert_eq!(
        data.to_string(),
        "<x-data tags=\"[&quot;a\\&quot;b&quot;,&quot;&lt;&amp;&gt;\\\\&quot;]\" \
         pair=\"[&quot;x&quot;,2]\" point=\"{&quot;x&quot;:null}\" \
         value=\"[&quot;m&quot;]\" \
         items=\"[{&quot;id&quot;:&quot;1&quot;,&quot;tags&quot;:[&quot;a&quot;,&quot;b&quot;]},{&quot;id&quot;:&quot;2&quot;}]\" \
         nodes=\"\" range=\"[1,null,&quot;z&quot;]\" \
         list=\"[&quot;a&quot;,1,2]\" \
         job=\"{&quot;id&quot;:&quot;&quot;}\"></x-data>"
    );
    let one = XData {
        point: Some(XDataPoint {
            x: 1.5,
            label: Some("l".to_owned()),
        }),
        value: Some(XDataValue::One("o".to_owned())),
        ..XData::default()
    };
    assert!(!one.to_string().contains("range="));
    assert!(one.to_string().contains(
        "point=\"{&quot;x&quot;:1.5,&quot;label&quot;:&quot;l&quot;}\" value=\"&quot;o&quot;\""
    ));
}

#[test]
fn names_dropped_function_members() {
    assert!(include_str!("generated/json.rs").contains(
        "/// Leaves out the function members `run`, `done`: they only exist in JS."
    ));
}
