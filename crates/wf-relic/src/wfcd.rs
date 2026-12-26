//! Downloads from WFCD's `warframe-items` dataset.
//!
//! A catalogue built from several files is only cached once every file has
//! arrived: `wf_data::cache::load_or_fetch` keeps what it is given for a week, so a
//! catalogue with a hole in it would pass off "this file failed to download" as
//! "the game has no such item" all that time. When any file fails the whole
//! fetch does, and the previous complete copy keeps being served.

use futures::stream::{self, StreamExt, TryStreamExt};

const BASE: &str = "https://raw.githubusercontent.com/WFCD/warframe-items/master/data/json";
const CONCURRENT_DOWNLOADS: usize = 4;

/// The bodies of `files` (e.g. `"Melee"` for `Melee.json`), in the same order,
/// or an error naming the first that could not be fetched.
pub(crate) async fn download(client: &reqwest::Client, files: &[&str]) -> anyhow::Result<Vec<String>> {
    download_from(client, BASE, files).await
}

async fn download_from(client: &reqwest::Client, base: &str, files: &[&str]) -> anyhow::Result<Vec<String>> {
    let requests: Vec<_> = files.iter().map(|file| get(client, format!("{base}/{file}.json"))).collect();
    stream::iter(requests).buffered(CONCURRENT_DOWNLOADS).try_collect().await
}

async fn get(client: &reqwest::Client, url: String) -> anyhow::Result<String> {
    tracing::debug!("GET {url}");
    // reqwest's own errors already name the URL.
    Ok(client.get(&url).send().await?.error_for_status()?.text().await?)
}

/// `entries`, or an error if there are none: a file that parses to nothing
/// means its format changed, not that the game emptied out.
pub(crate) fn non_empty<T>(what: &str, entries: Vec<T>) -> anyhow::Result<Vec<T>> {
    anyhow::ensure!(!entries.is_empty(), "{what}: downloaded, but nothing in it was recognised");
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Answers every request with its own path, or 404 for `/Missing.json`.
    fn serve() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = request.split_whitespace().nth(1).unwrap_or("").to_string();
                let status = if path == "/Missing.json" { "404 Not Found" } else { "200 OK" };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{path}",
                    path.len()
                );
            }
        });
        base
    }

    #[tokio::test]
    async fn files_arrive_in_the_order_asked_for() {
        let bodies = download_from(&reqwest::Client::new(), &serve(), &["B", "A"]).await.unwrap();
        assert_eq!(bodies, ["/B.json", "/A.json"]);
    }

    #[tokio::test]
    async fn one_missing_file_fails_the_whole_download() {
        let err = download_from(&reqwest::Client::new(), &serve(), &["A", "Missing", "B"]).await.unwrap_err();
        assert!(err.to_string().contains("Missing.json"), "{err}");
    }

    #[test]
    fn an_empty_catalogue_is_an_error() {
        assert!(non_empty::<u8>("relics", Vec::new()).is_err());
        assert_eq!(non_empty("relics", vec![1]).unwrap(), [1]);
    }
}
