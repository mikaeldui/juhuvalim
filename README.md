# juhuvalim

A synchronous Rust client for the [Statistics Estonia statistical database API](https://www.stat.ee/sites/default/files/2021-02/API-manual.pdf).

Add `juhuvalim` and `serde_json` to your dependencies, then:

```rust,no_run
use juhuvalim::Client;
use serde_json::json;

let client = Client::new()?;
let databases = client.get("en")?;
let limits = client.config("en")?;
let metadata = client.get("en/stat/RV021")?;
let results = client.search("en/stat", "population")?;
let data = client.query_json("en/stat/RV021", &json!({
    "query": [
        {"code": "Sugu", "selection": {"filter": "item", "values": ["1"]}},
        {"code": "Aasta", "selection": {"filter": "item", "values": ["2023"]}},
        {"code": "Vanuserühm", "selection": {"filter": "item", "values": ["1"]}}
    ],
    "response": {"format": "json-stat2"}
}))?;
# Ok::<(), juhuvalim::Error>(())
```

Paths are relative to `/api/v1/`; use `et` instead of `en` for Estonian.
Consult table metadata for the current variable codes and values. `query`
returns bytes for non-JSON formats such as CSV or XLSX; `query_json` decodes
JSON formats. HTTP errors, including rate limits, are returned to the caller.
The blocking client should be used on a blocking thread in async applications.

Run local tests with `cargo test`. To exercise the live API, run
`cargo test --test live_api -- --ignored`; it requires network access.

The publishing workflow tests each push and pull request. On pushes to the
default branch or a manual dispatch from that branch, it publishes a unique
`0.<workflow run number>.<run attempt>` version to crates.io. Configure the
repository secret `CARGO_REGISTRY_TOKEN` with a crates.io token that can publish
this crate. Versions are assigned during the workflow, not committed to the
repository.
