/// The generated source, or the error text so a failure shows in the diff.
fn generated() -> String {
    crate::support::fixture_code::<sofi::Html>("json")
}

#[cfg(test)]
mod tests {
    use sofi_compile_tests::for_html::{
        button_serde::{SlButtonSize, SlButtonType, SlButtonVariant},
        json::{XData, XDataItems, XDataItemsTags, XDataJob, XDataList, XDataPoint, XDataValue},
        numeric_json::{XScale, XScaleSteps},
    };

    use crate::json::generated;

    #[test]
    fn generated_code_snapshot() {
        insta::assert_snapshot!("json", generated());
    }

    #[test]
    fn renders_json_attributes() {
        let data = XData::new()
            .tags(vec!["a\"b".to_owned(), "<&>\\".to_owned()])
            .pair(("x".to_owned(), 2.0))
            .point(XDataPoint { x: f64::NAN, label: None })
            .value(XDataValue::Many(vec!["m".to_owned()]))
            .items(vec![
                XDataItems {
                    id: "1".to_owned(),
                    tags: Some(vec![XDataItemsTags::A, XDataItemsTags::B]),
                },
                XDataItems { id: "2".to_owned(), tags: None },
            ])
            .nodes(String::new())
            .range((1.0, None, Some("z".to_owned())))
            .list(XDataList { first: "a".to_owned(), rest: vec![1.0, 2.0] })
            .job(XDataJob { id: String::new() });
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
        let one = XData::new()
            .point(XDataPoint { x: 1.5, label: Some("l".to_owned()) })
            .value(XDataValue::One("o".to_owned()));
        assert!(!one.to_string().contains("range="));
        assert!(one.to_string().contains(
            "point=\"{&quot;x&quot;:1.5,&quot;label&quot;:&quot;l&quot;}\" value=\"&quot;o&quot;\""
        ));
    }

    #[test]
    fn names_dropped_function_members() {
        assert!(
            generated().contains(
                "/// Leaves out the function members `run`, `done`: they only exist in JS."
            )
        );
    }

    #[test]
    fn numeric_fallback_cannot_insert_an_extra_array_item() {
        let steps = vec![XScaleSteps::Other("3,4".to_owned())];
        assert_eq!(XScale::new().steps(steps), XScale::new().attr("steps", r#"["3,4"]"#));
    }

    #[test]
    fn numeric_fallback_keeps_unknown_strings_as_one_json_value() {
        let raw =
            ["future", "", "NaN", "true", "null", "+3", "01", "-.1", "1.", "2e+", "3]", "a\"\n\\"];
        let json = serde_json::to_string(&raw).unwrap();
        let parsed = raw.map(|value| value.parse::<XScaleSteps>().unwrap());
        let steps: Vec<XScaleSteps> = serde_json::from_str(&json).unwrap();
        assert_eq!(steps, parsed);
        assert_eq!(serde_json::to_string(&steps).unwrap(), json);
        assert_eq!(XScale::new().steps(steps), XScale::new().attr("steps", json));
    }

    #[test]
    fn numeric_fallback_preserves_valid_number_lexemes() {
        let raw = ["0", "-0", "-23.50", "0.01e+7", "9E-8", "9007199254740993", "1e500"];
        let steps = core::iter::once(XScaleSteps::V1)
            .chain(raw.map(|value| XScaleSteps::Other(value.to_owned())))
            .chain([XScaleSteps::V2])
            .collect::<Vec<_>>();
        let json = format!("[1,{},2]", raw.join(","));
        assert_eq!(XScale::new().steps(steps), XScale::new().attr("steps", json));
    }

    #[test]
    fn serde_serializes_and_deserializes_generated_enums() {
        let variant_json = serde_json::to_string(&SlButtonVariant::Danger).unwrap();
        assert_eq!(variant_json, r#""danger""#);
        let parsed_variant: SlButtonVariant = serde_json::from_str(&variant_json).unwrap();
        assert_eq!(parsed_variant, SlButtonVariant::Danger);

        let unknown_variant: SlButtonVariant = serde_json::from_str(r#""custom""#).unwrap();
        assert_eq!(unknown_variant, SlButtonVariant::Other("custom".to_owned()));
        assert_eq!(serde_json::to_string(&unknown_variant).unwrap(), r#""custom""#);

        let type_json = serde_json::to_string(&SlButtonType::Submit).unwrap();
        assert_eq!(type_json, r#""submit""#);
        assert_eq!(serde_json::from_str::<SlButtonType>(&type_json).unwrap(), SlButtonType::Submit);

        let size_json = serde_json::to_string(&SlButtonSize::V2_5).unwrap();
        assert_eq!(size_json, r#""2.5""#);
        assert_eq!(serde_json::from_str::<SlButtonSize>(&size_json).unwrap(), SlButtonSize::V2_5);
    }
}
