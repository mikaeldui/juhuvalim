use juhuvalim::{Client, Entry, Format, Language, Query, VariableSelection};

#[tokio::test]
#[ignore = "requires access to the live Statistics Estonia API"]
async fn browse_and_query_live_api() {
    let client = Client::new().unwrap();
    let database = client
        .databases(Language::English)
        .await
        .unwrap()
        .into_iter()
        .find(|db| db.id == "stat")
        .expect("stat database");
    let search_results = database.search("population").await.unwrap();
    let found = search_results.first().expect("population search results");
    assert!(!found.table.metadata().await.unwrap().variables.is_empty());
    let mut entries = database.entries().await.unwrap();
    let table = loop {
        match entries.pop().expect("a table in the database") {
            Entry::Table(table) => break table,
            Entry::Folder(folder) => entries.extend(folder.entries().await.unwrap()),
            Entry::Unknown { .. } => {}
        }
    };

    let metadata = table.metadata().await.unwrap();
    assert!(!metadata.variables.is_empty());
    let selections = metadata.variables.iter().map(|variable| {
        VariableSelection::items(
            &variable.code,
            [variable.values.first().expect("variable values")],
        )
    });
    let result = table
        .query_json(&Query::new(selections, Format::JsonStat2))
        .await
        .unwrap();
    assert_eq!(result["class"], "dataset");
    assert!(result["value"].is_array() || result["value"].is_object());
}
