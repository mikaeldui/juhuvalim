//! An async client for the Statistics Estonia PX-Web API.
//!
//! See the [API manual](https://www.stat.ee/sites/default/files/2021-02/API-manual.pdf)
//! for database paths, selection filters, and response formats.

use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{error, fmt, time::Duration};

const API_URL: &str = "https://andmed.stat.ee/api/v1/";

/// Language used for database names, metadata and results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    /// English.
    English,
    /// Estonian.
    Estonian,
}

impl Language {
    fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Estonian => "et",
        }
    }
}

#[derive(Deserialize)]
struct DatabaseRecord {
    dbid: String,
    text: String,
}

#[derive(Deserialize)]
struct EntryRecord {
    id: String,
    text: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct SearchRecord {
    id: String,
    path: String,
    title: String,
    score: Option<f64>,
    published: Option<String>,
}

/// A database discovered from the API.
#[derive(Clone)]
pub struct Database {
    /// The API's database identifier.
    pub id: String,
    /// The localized database name.
    pub name: String,
    client: Client,
    path: String,
}

/// A folder discovered within a database or another folder.
#[derive(Clone)]
pub struct Folder {
    /// The API's folder identifier.
    pub id: String,
    /// The localized folder name.
    pub name: String,
    client: Client,
    path: String,
}

/// A table discovered within a database or folder.
#[derive(Clone)]
pub struct Table {
    /// The API's table identifier.
    pub id: String,
    /// The localized table name.
    pub name: String,
    client: Client,
    path: String,
}

/// A table found by searching a database.
#[derive(Clone)]
pub struct SearchResult {
    /// The matching table, ready for metadata and data requests.
    pub table: Table,
    /// The relevance score, when provided by the API.
    pub score: Option<f64>,
    /// The latest update timestamp, when provided by the API.
    pub published: Option<String>,
}

/// An item returned when browsing a database or folder.
#[derive(Clone)]
pub enum Entry {
    /// A folder containing more entries.
    Folder(Folder),
    /// A table whose metadata and data can be requested.
    Table(Table),
    /// An unrecognized entry type returned by the API.
    Unknown {
        /// The API's identifier.
        id: String,
        /// The localized name.
        name: String,
        /// The API's type code.
        kind: String,
    },
}

/// Metadata describing the variables of a table.
#[derive(Debug, Clone, Deserialize)]
pub struct Metadata {
    /// Localized table title.
    pub title: String,
    /// Variables to select in a query.
    pub variables: Vec<Variable>,
}

/// A variable and the codes and localized labels of its possible values.
#[derive(Debug, Clone, Deserialize)]
pub struct Variable {
    /// Variable code used in a query.
    pub code: String,
    /// Localized variable name.
    pub text: String,
    /// Value codes in the same order as `value_texts`.
    pub values: Vec<String>,
    /// Localized value labels in the same order as `values`.
    #[serde(rename = "valueTexts")]
    pub value_texts: Vec<String>,
    /// Whether this variable represents a time series.
    #[serde(default)]
    pub time: bool,
}

/// A selection for one table variable.
#[derive(Debug, Clone, Serialize)]
pub struct VariableSelection {
    code: String,
    selection: Selection,
}

#[derive(Debug, Clone, Serialize)]
struct Selection {
    filter: &'static str,
    values: Vec<String>,
}

impl VariableSelection {
    /// Selects the specified value codes of a variable.
    pub fn items(
        code: impl Into<String>,
        values: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            code: code.into(),
            selection: Selection {
                filter: "item",
                values: values.into_iter().map(Into::into).collect(),
            },
        }
    }

    /// Selects all values of a variable.
    pub fn all(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            selection: Selection {
                filter: "all",
                values: vec!["*".into()],
            },
        }
    }
}

/// Output format for a table query.
#[derive(Debug, Clone, Copy, Serialize)]
pub enum Format {
    /// JSON-stat 2 dataset.
    #[serde(rename = "json-stat2")]
    JsonStat2,
    /// JSON-stat dataset.
    #[serde(rename = "json-stat")]
    JsonStat,
    /// PX-Web JSON.
    #[serde(rename = "json")]
    Json,
    /// CSV.
    #[serde(rename = "csv")]
    Csv,
    /// CSV with separate columns for variable values.
    #[serde(rename = "csv2")]
    Csv2,
    /// CSV with codes and labels.
    #[serde(rename = "csv3")]
    Csv3,
    /// PC-Axis format.
    #[serde(rename = "px")]
    Px,
    /// SDMX format.
    #[serde(rename = "sdmx")]
    Sdmx,
    /// Excel workbook.
    #[serde(rename = "xlsx")]
    Xlsx,
}

/// A PX-Web table query.
#[derive(Debug, Clone, Serialize)]
pub struct Query {
    query: Vec<VariableSelection>,
    response: Response,
}

#[derive(Debug, Clone, Serialize)]
struct Response {
    format: Format,
}

impl Query {
    /// Creates a query from variable selections and the desired response format.
    pub fn new(selections: impl IntoIterator<Item = VariableSelection>, format: Format) -> Self {
        Self {
            query: selections.into_iter().collect(),
            response: Response { format },
        }
    }
}

fn child_path(parent: &str, id: &str) -> Result<String, Error> {
    if id.is_empty() || id == "." || id == ".." || id.contains('/') {
        return Err(Error::InvalidPath);
    }
    Ok(format!("{parent}/{id}"))
}

impl Database {
    /// Lists the database's folders and tables.
    pub async fn entries(&self) -> Result<Vec<Entry>, Error> {
        self.client.entries(&self.path).await
    }

    /// Searches this database and returns tables that can be queried directly.
    pub async fn search(&self, terms: &str) -> Result<Vec<SearchResult>, Error> {
        let records: Vec<SearchRecord> = self
            .client
            .http
            .get(self.client.url(&self.path)?)
            .query(&[("query", terms)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        self.search_results(records)
    }

    fn search_results(&self, records: Vec<SearchRecord>) -> Result<Vec<SearchResult>, Error> {
        records
            .into_iter()
            .map(|record| {
                let mut path = self.path.clone();
                let directory = record.path.trim_matches('/');
                if !directory.is_empty() {
                    for part in directory.split('/') {
                        path = child_path(&path, part)?;
                    }
                }
                path = child_path(&path, &record.id)?;
                Ok(SearchResult {
                    table: Table {
                        id: record.id,
                        name: record.title,
                        client: self.client.clone(),
                        path,
                    },
                    score: record.score,
                    published: record.published,
                })
            })
            .collect()
    }
}

impl Folder {
    /// Lists the folder's children.
    pub async fn entries(&self) -> Result<Vec<Entry>, Error> {
        self.client.entries(&self.path).await
    }
}

impl Table {
    /// Retrieves the table's title, variables and possible values.
    pub async fn metadata(&self) -> Result<Metadata, Error> {
        Ok(self
            .client
            .http
            .get(self.client.url(&self.path)?)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    /// Runs a query and returns bytes, including for non-JSON formats.
    pub async fn query(&self, query: &Query) -> Result<Vec<u8>, Error> {
        self.client.query(&self.path, query).await
    }

    /// Runs a query and decodes a JSON response.
    pub async fn query_json(&self, query: &Query) -> Result<Value, Error> {
        self.client.query_json(&self.path, query).await
    }
}

/// An error building or executing an API request.
#[derive(Debug)]
pub enum Error {
    /// The API path contains an empty or relative path segment.
    InvalidPath,
    /// An HTTP, status, or response decoding error.
    Http(reqwest::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath => write!(f, "invalid API path"),
            Self::Http(error) => error.fmt(f),
        }
    }
}

impl error::Error for Error {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match self {
            Self::InvalidPath => None,
            Self::Http(error) => Some(error),
        }
    }
}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Self::Http(error)
    }
}

/// A reusable async API client.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base_url: Url,
}

impl Client {
    /// Creates a client with a 30-second request timeout.
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()?,
            base_url: Url::parse(API_URL).expect("valid API URL"),
        })
    }

    fn url(&self, path: &str) -> Result<Url, Error> {
        let mut url = self.base_url.clone();
        let path = path.trim_matches('/');
        if !path.is_empty() {
            let mut segments = url.path_segments_mut().expect("API URL is a base URL");
            segments.pop_if_empty();
            for segment in path.split('/') {
                if segment.is_empty() || segment == "." || segment == ".." {
                    return Err(Error::InvalidPath);
                }
                segments.push(segment);
            }
        }
        Ok(url)
    }

    /// Discovers the databases available in a language.
    pub async fn databases(&self, language: Language) -> Result<Vec<Database>, Error> {
        let records: Vec<DatabaseRecord> = self
            .http
            .get(self.url(language.code())?)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        self.database_list(language, records)
    }

    fn database_list(
        &self,
        language: Language,
        records: Vec<DatabaseRecord>,
    ) -> Result<Vec<Database>, Error> {
        records
            .into_iter()
            .map(|record| {
                Ok(Database {
                    path: child_path(language.code(), &record.dbid)?,
                    id: record.dbid,
                    name: record.text,
                    client: self.clone(),
                })
            })
            .collect()
    }

    async fn entries(&self, path: &str) -> Result<Vec<Entry>, Error> {
        let records: Vec<EntryRecord> = self
            .http
            .get(self.url(path)?)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        self.entry_list(path, records)
    }

    fn entry_list(&self, path: &str, records: Vec<EntryRecord>) -> Result<Vec<Entry>, Error> {
        records
            .into_iter()
            .map(|record| {
                let path = child_path(path, &record.id)?;
                Ok(match record.kind.as_str() {
                    "l" => Entry::Folder(Folder {
                        id: record.id,
                        name: record.text,
                        client: self.clone(),
                        path,
                    }),
                    "t" => Entry::Table(Table {
                        id: record.id,
                        name: record.text,
                        client: self.clone(),
                        path,
                    }),
                    _ => Entry::Unknown {
                        id: record.id,
                        name: record.text,
                        kind: record.kind,
                    },
                })
            })
            .collect()
    }

    /// Lists databases or folders, or retrieves table metadata.
    ///
    /// Paths are relative to `/api/v1/`, for example `en`, `en/stat`, or
    /// `en/stat/RV021`.
    pub async fn get(&self, path: &str) -> Result<Value, Error> {
        Ok(self
            .http
            .get(self.url(path)?)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    /// Retrieves API limits and configuration for a language, such as `en`.
    pub async fn config(&self, language: &str) -> Result<Value, Error> {
        let mut url = self.url(language)?;
        url.set_query(Some("config"));
        Ok(self
            .http
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    /// Searches a database, for example `search("en/stat", "price index")`.
    pub async fn search(&self, database_path: &str, terms: &str) -> Result<Value, Error> {
        Ok(self
            .http
            .get(self.url(database_path)?)
            .query(&[("query", terms)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    /// Posts a PX-Web query and returns the raw response, including non-JSON formats.
    pub async fn query(&self, table_path: &str, query: &impl Serialize) -> Result<Vec<u8>, Error> {
        Ok(self
            .http
            .post(self.url(table_path)?)
            .json(query)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?
            .to_vec())
    }

    /// Posts a PX-Web query and decodes a JSON response.
    pub async fn query_json(
        &self,
        table_path: &str,
        query: &impl Serialize,
    ) -> Result<Value, Error> {
        Ok(self
            .http
            .post(self.url(table_path)?)
            .json(query)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    fn block_on<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn mock(response: &'static str) -> (Client, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0; 4096];
            loop {
                let count = stream.read(&mut buffer).unwrap();
                bytes.extend_from_slice(&buffer[..count]);
                let request = String::from_utf8_lossy(&bytes);
                if let Some(end) = request.find("\r\n\r\n") {
                    let length = request[..end]
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        break;
                    }
                }
                assert_ne!(count, 0);
            }
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8(bytes).unwrap()
        });
        let client = Client {
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            base_url: Url::parse(&format!("http://{address}/api/v1/")).unwrap(),
        };
        (client, handle)
    }

    fn mock_sequence(bodies: Vec<&'static str>) -> (Client, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut requests = Vec::new();
            for body in bodies {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let count = stream.read(&mut buffer).unwrap();
                    assert_ne!(count, 0);
                    bytes.extend_from_slice(&buffer[..count]);
                    let request = String::from_utf8_lossy(&bytes);
                    if let Some(end) = request.find("\r\n\r\n") {
                        let length = request[..end]
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
                requests.push(String::from_utf8(bytes).unwrap());
            }
            requests
        });
        (
            Client {
                http: reqwest::Client::builder().no_proxy().build().unwrap(),
                base_url: Url::parse(&format!("http://{address}/api/v1/")).unwrap(),
            },
            handle,
        )
    }

    #[test]
    fn async_methods_discover_and_query() {
        let (client, requests) = mock_sequence(vec![
            r#"[{"dbid":"stat","text":"Statistics"}]"#,
            r#"[{"id":"RV021","text":"Population by year","type":"t"}]"#,
            r#"{"title":"Population","variables":[]}"#,
            r#"{"class":"dataset","value":[42]}"#,
        ]);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let database = client.databases(Language::English).await.unwrap().remove(0);
            let table = match database.entries().await.unwrap().remove(0) {
                Entry::Table(table) => table,
                _ => panic!("expected table"),
            };
            assert_eq!(table.metadata().await.unwrap().title, "Population");
            let query = Query::new([VariableSelection::all("Aasta")], Format::JsonStat2);
            assert_eq!(table.query_json(&query).await.unwrap()["value"][0], 42);
        });
        let requests = requests.join().unwrap();
        assert!(requests[3].starts_with("POST /api/v1/en/stat/RV021 HTTP/1.1"));
    }

    #[test]
    fn discovers_and_queries_nested_tables() {
        let (client, requests) = mock_sequence(vec![
            r#"[{"dbid":"stat","text":"Statistics"}]"#,
            r#"[{"id":"rahvastik ä","text":"Population","type":"l"},{"id":"x","text":"Other","type":"new"}]"#,
            r#"[{"id":"RV021","text":"Population by year","type":"t"}]"#,
            r#"{"title":"Population","variables":[{"code":"Aasta","text":"Year","values":["2023","2024"],"valueTexts":["2023","2024"],"time":true}]}"#,
            r#"{"class":"dataset","value":[42]}"#,
        ]);
        let database = block_on(client.databases(Language::English))
            .unwrap()
            .remove(0);
        assert_eq!(database.name, "Statistics");
        let mut entries = block_on(database.entries()).unwrap().into_iter();
        let folder = match entries.next().unwrap() {
            Entry::Folder(folder) => folder,
            _ => panic!("expected folder"),
        };
        assert!(matches!(entries.next().unwrap(), Entry::Unknown { kind, .. } if kind == "new"));
        let table = match block_on(folder.entries()).unwrap().remove(0) {
            Entry::Table(table) => table,
            _ => panic!("expected table"),
        };
        assert_eq!(table.name, "Population by year");
        let metadata = block_on(table.metadata()).unwrap();
        let variable = &metadata.variables[0];
        assert_eq!(variable.value_texts[0], "2023");
        assert!(variable.time);
        let query = Query::new(
            [VariableSelection::items(
                &variable.code,
                [&variable.values[0]],
            )],
            Format::JsonStat2,
        );
        assert_eq!(block_on(table.query_json(&query)).unwrap()["value"][0], 42);
        let requests = requests.join().unwrap();
        assert!(requests[0].starts_with("GET /api/v1/en HTTP/1.1"));
        assert!(requests[1].starts_with("GET /api/v1/en/stat HTTP/1.1"));
        assert!(requests[2].starts_with("GET /api/v1/en/stat/rahvastik%20%C3%A4 HTTP/1.1"));
        assert!(requests[3].starts_with("GET /api/v1/en/stat/rahvastik%20%C3%A4/RV021 HTTP/1.1"));
        assert!(requests[4].starts_with("POST /api/v1/en/stat/rahvastik%20%C3%A4/RV021 HTTP/1.1"));
        let body: Value =
            serde_json::from_str(requests[4].split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"query":[{"code":"Aasta","selection":{"filter":"item","values":["2023"]}}],"response":{"format":"json-stat2"}})
        );
    }

    #[test]
    fn typed_query_supports_all_values_and_binary_formats() {
        let (client, request) =
            mock("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\na,b\r\n");
        let table = Table {
            id: "RV021".into(),
            name: "Table".into(),
            path: "et/stat/RV021".into(),
            client,
        };
        let query = Query::new([VariableSelection::all("Aasta")], Format::Csv);
        assert_eq!(block_on(table.query(&query)).unwrap(), b"a,b\r\n");
        let request = request.join().unwrap();
        let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"query":[{"code":"Aasta","selection":{"filter":"all","values":["*"]}}],"response":{"format":"csv"}})
        );
    }

    #[test]
    fn search_results_are_usable_tables() {
        let (client, requests) = mock_sequence(vec![
            r#"[{"dbid":"stat","text":"Statistics"}]"#,
            r#"[{"id":"RV021","path":"/rahvastik ä/sub","title":"Population","score":0.9,"published":"2024-01-01"}]"#,
            r#"{"title":"Population","variables":[]}"#,
        ]);
        let database = block_on(client.databases(Language::Estonian))
            .unwrap()
            .remove(0);
        let result = block_on(database.search("population & age"))
            .unwrap()
            .remove(0);
        assert_eq!(result.table.name, "Population");
        assert_eq!(result.score, Some(0.9));
        assert_eq!(
            block_on(result.table.metadata()).unwrap().title,
            "Population"
        );
        let requests = requests.join().unwrap();
        assert!(requests[1].starts_with("GET /api/v1/et/stat?query=population+%26+age HTTP/1.1"));
        assert!(
            requests[2].starts_with("GET /api/v1/et/stat/rahvastik%20%C3%A4/sub/RV021 HTTP/1.1")
        );
    }

    #[test]
    fn search_rejects_relative_paths() {
        let (client, request) = mock_sequence(vec![
            r#"[{"dbid":"stat","text":"Statistics"}]"#,
            r#"[{"id":"RV021","path":"/../elsewhere","title":"Population"}]"#,
        ]);
        let database = block_on(client.databases(Language::English))
            .unwrap()
            .remove(0);
        assert!(matches!(
            block_on(database.search("population")),
            Err(Error::InvalidPath)
        ));
        request.join().unwrap();
    }

    #[test]
    fn rejects_invalid_ids_from_discovery() {
        let (client, request) = mock(
            "HTTP/1.1 200 OK\r\nContent-Length: 30\r\nConnection: close\r\n\r\n[{\"dbid\":\"../x\",\"text\":\"bad\"}]",
        );
        assert!(matches!(
            block_on(client.databases(Language::Estonian)),
            Err(Error::InvalidPath)
        ));
        assert!(
            request
                .join()
                .unwrap()
                .starts_with("GET /api/v1/et HTTP/1.1")
        );
    }

    #[test]
    fn search_encodes_paths_and_terms() {
        let (client, request) =
            mock("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]");
        assert_eq!(
            block_on(client.search("en/stat/ä", "price index & more")).unwrap(),
            serde_json::json!([])
        );
        let request = request.join().unwrap();
        assert!(
            request
                .starts_with("GET /api/v1/en/stat/%C3%A4?query=price+index+%26+more HTTP/1.1\r\n"),
            "{request}"
        );
    }

    #[test]
    fn posts_json_and_preserves_non_json_response() {
        let (client, request) =
            mock("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\na,b\r\n");
        let body = serde_json::json!({"query": [], "response": {"format": "csv"}});
        assert_eq!(
            block_on(client.query("en/stat/RV021", &body)).unwrap(),
            b"a,b\r\n"
        );
        let request = request.join().unwrap();
        assert!(request.starts_with("POST /api/v1/en/stat/RV021 HTTP/1.1\r\n"));
        assert_eq!(
            serde_json::from_str::<Value>(request.split_once("\r\n\r\n").unwrap().1).unwrap(),
            body
        );
        assert!(
            request
                .to_ascii_lowercase()
                .contains("content-type: application/json")
        );
    }

    #[test]
    fn requests_api_configuration() {
        let (client, request) =
            mock("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        assert_eq!(
            block_on(client.config("en")).unwrap(),
            serde_json::json!({})
        );
        assert!(
            request
                .join()
                .unwrap()
                .starts_with("GET /api/v1/en?config HTTP/1.1\r\n")
        );
    }

    #[test]
    fn rejects_invalid_paths_and_http_errors() {
        let (client, request) = mock(
            "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        assert!(matches!(
            block_on(client.get("en/../stat")),
            Err(Error::InvalidPath)
        ));
        assert!(matches!(
            block_on(client.get("en//stat")),
            Err(Error::InvalidPath)
        ));
        match block_on(client.get("en")) {
            Err(Error::Http(error)) => assert_eq!(error.status().unwrap().as_u16(), 429),
            other => panic!("unexpected result: {other:?}"),
        }
        request.join().unwrap();
    }
}
