# juhuvalim

A synchronous Rust client for the [Statistics Estonia statistical database API](https://www.stat.ee/sites/default/files/2021-02/API-manual.pdf).

Add `juhuvalim` to your dependencies. Discover databases, folders and tables by
their names instead of constructing API paths:

```rust,no_run
use juhuvalim::{Client, Format, Language, Query, VariableSelection};

let client = Client::new()?;
let databases = client.databases(Language::English)?;
for database in &databases {
    println!("{}: {}", database.id, database.name);
}
let Some(database) = databases.first() else { return Ok(()); };
let results = database.search("population")?;
for result in &results {
    println!("{}: {}", result.table.id, result.table.name);
}
let Some(result) = results.first() else { return Ok(()); };
let table = &result.table;
println!("Table: {}", table.name);
let metadata = table.metadata()?;
for variable in &metadata.variables {
    println!("{}: {:?}", variable.text, variable.value_texts);
}
// Select the first available value for each variable.
let Some(selections) = metadata.variables.iter()
    .map(|variable| variable.values.first().map(|value|
        VariableSelection::items(&variable.code, [value])))
    .collect::<Option<Vec<_>>>() else { return Ok(()); };
let data = table.query_json(&Query::new(selections, Format::JsonStat2))?;
# Ok::<(), juhuvalim::Error>(())
```

Alternatively, browse `database.entries()` and then `folder.entries()`: these
return `Entry::Folder`, `Entry::Table`, or `Entry::Unknown`. Use
`Language::Estonian` for Estonian. Choose entries using their names, and use
the metadata's `values` and `value_texts` (in corresponding order) to select
what you need. `VariableSelection::all` selects all values of a variable.
`Table::query` returns bytes for formats such as CSV or XLSX; `query_json`
decodes JSON formats. HTTP errors, including rate limits, are returned to the
caller. The blocking client should be used on a blocking thread in async
applications.

The original path-based `Client::get`, `search`, `query`, `query_json`, and
`config` methods remain available for arbitrary paths and API options not
covered by the typed interface. Their paths are relative to `/api/v1/`.

Run local tests with `cargo test`. To exercise the live API, run
`cargo test --test live_api -- --ignored`; it requires network access.

The publishing workflow tests each push and pull request. On pushes to the
default branch or a manual dispatch from that branch, it publishes a unique
`0.<workflow run number>.<run attempt>` version to crates.io. Configure the
repository secret `CARGO_REGISTRY_TOKEN` with a crates.io token that can publish
this crate. Versions are assigned during the workflow, not committed to the
repository.
