# juhuvalim

[![Crates.io](https://img.shields.io/crates/v/juhuvalim.svg)](https://crates.io/crates/juhuvalim)
[![License: Unlicense](https://img.shields.io/badge/license-Unlicense-blue.svg)](LICENSE)

An async Rust client for the
[Statistics Estonia statistical database API](https://www.stat.ee/sites/default/files/2021-02/API-manual.pdf)
(PX-Web). Browse databases, folders and tables by name, read table metadata,
and fetch data in several formats, without building API paths by hand.

## Installation

```sh
cargo add juhuvalim
```

## Quick start

```rust,no_run
use juhuvalim::{Client, Format, Language, Query, VariableSelection};

async fn example() -> Result<(), juhuvalim::Error> {
let client = Client::new()?;

// Pick a database and search it.
let databases = client.databases(Language::English).await?;
let Some(database) = databases.first() else { return Ok(()); };
let results = database.search("population").await?;
let Some(result) = results.first() else { return Ok(()); };
let table = &result.table;
println!("Table: {}", table.name);

// Inspect the variables, then select the first value of each.
let metadata = table.metadata().await?;
for variable in &metadata.variables {
    println!("{}: {:?}", variable.text, variable.value_texts);
}
let Some(selections) = metadata.variables.iter()
    .map(|variable| variable.values.first().map(|value|
        VariableSelection::items(&variable.code, [value])))
    .collect::<Option<Vec<_>>>() else { return Ok(()); };

// Query the data as JSON-stat 2.
let data = table.query_json(&Query::new(selections, Format::JsonStat2)).await?;
Ok(())
}
```

## Concepts

- **Navigation:** `client.databases(language)` lists databases. Call
  `database.entries()` or `folder.entries()` to walk the tree; each returns
  `Entry::Folder`, `Entry::Table` or `Entry::Unknown`. `database.search(terms)`
  finds tables directly.
- **Languages:** `Language::English` or `Language::Estonian`.
- **Metadata:** `table.metadata()` returns variables whose `values` and
  `value_texts` are in corresponding order, so you can pick values by label.
- **Selections:** `VariableSelection::items` picks specific values;
  `VariableSelection::all` picks every value of a variable.
- **Formats:** `Format` supports `JsonStat2`, `JsonStat`, `Json`, `Csv`, `Csv2`,
  `Csv3`, `Px`, `Sdmx` and `Xlsx`. `Table::query` returns raw bytes (for CSV,
  XLSX and so on); `Table::query_json` decodes the JSON formats.

## Notes

- All network methods are async and should be awaited inside an async runtime.
  `Client::new` and query builders are synchronous.
- HTTP errors, including rate limits, are returned to the caller as `Error`;
  there is no built-in retry.
- The path-based `Client::get`, `search`, `query`, `query_json` and `config`
  methods remain available for arbitrary paths and API options the typed
  interface doesn't cover. Paths are relative to `/api/v1/`.

## Terminal explorer

<img width="2112" height="1620" alt="image" src="https://github.com/user-attachments/assets/6e27900e-9772-4183-aa6c-87ce8d0ef009" />

Run the interactive example in a terminal with Unicode and mouse support:

```sh
cargo run --example explorer
```

Browse databases and folders with the arrow keys and Enter, or click an item.
Use `/` to search the current database, `l` to switch English/Estonian, `c`
to view API configuration, and `Esc` to go back. `R` reloads the database
list, and `q` quits. Requests run in the background; errors appear in the
status line.

On a table, use Tab or the left/right arrows to switch between variables and
values. Space or a mouse click toggles a value; `a` selects all or clears the
current variable. The first value is selected by default. Choose a response
format with `f` and press `r` to run the query. Results can be scrolled with
the keyboard or mouse. JSON-stat 2 results show labeled observations and their
dimensions: use Up/Down or click to select an observation, and Page Up/Down
or the mouse wheel over the detail pane to scroll its details. Other formats
are shown as text or as a binary export prompt. Press `e` to export the original response bytes to a
path; existing files are never overwritten. Large selections may exceed the
API's limits (check configuration with `c`).

## Development

```sh
cargo test                                   # local tests
cargo test --test live_api -- --ignored      # live API tests (needs network)
```

## Publishing

CI tests every push and pull request. Pushes to the default branch, or a manual
dispatch from that branch, publish a unique `0.<run number>.<run attempt>`
version to crates.io; versions are assigned by the workflow and not committed.
Set the repository secret `CARGO_REGISTRY_TOKEN` to a crates.io token that can
publish this crate.

## License

[The Unlicense](LICENSE): public domain.
