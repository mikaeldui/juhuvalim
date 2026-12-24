use juhuvalim::{Client, Entry, Format, Language, Query, VariableSelection};

#[test]
#[ignore = "requires access to the live Statistics Estonia API"]
fn browse_and_query_live_api() {
    let client = Client::new().unwrap();
    let database = client
        .databases(Language::English)
        .unwrap()
        .into_iter()
        .find(|db| db.id == "stat")
        .expect("stat database");
    let search_results = database.search("population").unwrap();
    let found = search_results.first().expect("population search results");
    assert!(!found.table.metadata().unwrap().variables.is_empty());
    let mut entries = database.entries().unwrap();
    let table = loop {
        match entries.pop().expect("a table in the database") {
            Entry::Table(table) => break table,
            Entry::Folder(folder) => entries.extend(folder.entries().unwrap()),
            Entry::Unknown { .. } => {}
        }
    };

    let metadata = table.metadata().unwrap();
    assert!(!metadata.variables.is_empty());
    let selections = metadata.variables.iter().map(|variable| {
        VariableSelection::items(
            &variable.code,
            [variable.values.first().expect("variable values")],
        )
    });
    let result = table
        .query_json(&Query::new(selections, Format::JsonStat2))
        .unwrap();
    assert_eq!(result["class"], "dataset");
    assert!(result["value"].is_array() || result["value"].is_object());
}
