use juhuvalim::Client;
use serde_json::{Value, json};

#[test]
#[ignore = "requires access to the live Statistics Estonia API"]
fn browse_and_query_live_api() {
    let client = Client::new().unwrap();
    let databases = client.get("en").unwrap();
    assert!(
        databases
            .as_array()
            .unwrap()
            .iter()
            .any(|db| db["dbid"] == "stat")
    );

    let metadata = client.get("en/stat/RV021").unwrap();
    let variables = metadata["variables"].as_array().unwrap();
    assert!(!variables.is_empty());
    let selections: Vec<Value> = variables
        .iter()
        .map(|variable| {
            json!({
                "code": variable["code"].as_str().unwrap(),
                "selection": {
                    "filter": "item",
                    "values": [variable["values"].as_array().unwrap().first().unwrap()]
                }
            })
        })
        .collect();
    let result = client
        .query_json(
            "en/stat/RV021",
            &json!({"query": selections, "response": {"format": "json-stat2"}}),
        )
        .unwrap();
    assert_eq!(result["class"], "dataset");
    assert!(result["value"].is_array() || result["value"].is_object());
}
