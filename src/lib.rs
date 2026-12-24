//! A synchronous client for the Statistics Estonia PX-Web API.
//!
//! See the [API manual](https://www.stat.ee/sites/default/files/2021-02/API-manual.pdf)
//! for database paths, selection filters, and response formats.

use reqwest::{Url, blocking::Client as HttpClient};
use serde_json::Value;
use std::{error, fmt, time::Duration};

const API_URL: &str = "https://andmed.stat.ee/api/v1/";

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

/// A reusable, blocking API client.
///
/// Like `reqwest::blocking`, this client must not be used directly inside an
/// async runtime; use a blocking thread instead.
#[derive(Clone)]
pub struct Client {
    http: HttpClient,
    base_url: Url,
}

impl Client {
    /// Creates a client with a 30-second request timeout.
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            http: HttpClient::builder()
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

    /// Lists databases or folders, or retrieves table metadata.
    ///
    /// Paths are relative to `/api/v1/`, for example `en`, `en/stat`, or
    /// `en/stat/RV021`.
    pub fn get(&self, path: &str) -> Result<Value, Error> {
        Ok(self
            .http
            .get(self.url(path)?)
            .send()?
            .error_for_status()?
            .json()?)
    }

    /// Retrieves API limits and configuration for a language, such as `en`.
    pub fn config(&self, language: &str) -> Result<Value, Error> {
        let mut url = self.url(language)?;
        url.set_query(Some("config"));
        Ok(self.http.get(url).send()?.error_for_status()?.json()?)
    }

    /// Searches a database, for example `search("en/stat", "price index")`.
    pub fn search(&self, database_path: &str, terms: &str) -> Result<Value, Error> {
        Ok(self
            .http
            .get(self.url(database_path)?)
            .query(&[("query", terms)])
            .send()?
            .error_for_status()?
            .json()?)
    }

    /// Posts a PX-Web query and returns the raw response, including non-JSON formats.
    pub fn query(&self, table_path: &str, query: &Value) -> Result<Vec<u8>, Error> {
        Ok(self
            .http
            .post(self.url(table_path)?)
            .json(query)
            .send()?
            .error_for_status()?
            .bytes()?
            .to_vec())
    }

    /// Posts a PX-Web query and decodes a JSON response.
    pub fn query_json(&self, table_path: &str, query: &Value) -> Result<Value, Error> {
        Ok(self
            .http
            .post(self.url(table_path)?)
            .json(query)
            .send()?
            .error_for_status()?
            .json()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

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
            http: HttpClient::builder().no_proxy().build().unwrap(),
            base_url: Url::parse(&format!("http://{address}/api/v1/")).unwrap(),
        };
        (client, handle)
    }

    #[test]
    fn search_encodes_paths_and_terms() {
        let (client, request) =
            mock("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]");
        assert_eq!(
            client.search("en/stat/ä", "price index & more").unwrap(),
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
        assert_eq!(client.query("en/stat/RV021", &body).unwrap(), b"a,b\r\n");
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
        assert_eq!(client.config("en").unwrap(), serde_json::json!({}));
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
        assert!(matches!(client.get("en/../stat"), Err(Error::InvalidPath)));
        assert!(matches!(client.get("en//stat"), Err(Error::InvalidPath)));
        match client.get("en") {
            Err(Error::Http(error)) => assert_eq!(error.status().unwrap().as_u16(), 429),
            other => panic!("unexpected result: {other:?}"),
        }
        request.join().unwrap();
    }
}
