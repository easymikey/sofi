include!("example.rs");

#[tokio::test]
async fn readme_example() {
    let _: maud::Markup = notice().await;
}
