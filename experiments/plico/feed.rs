use reqwest::{Client, Url};
use std::time::Duration;
use tyle::{Host, Script};
type Error = Box<dyn std::error::Error>;
pub type Reply = Result<String, String>;
pub const LIMIT: usize = 64 * 1024;

async fn download(client: Client, endpoint: Url) -> Reply {
    let mut response = client.get(endpoint).send().await.map_err(|e| {
        if e.is_timeout() {
            "Request timed out"
        } else {
            "Connection failed"
        }
    })?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "Response interrupted")? {
        if chunk.len() > LIMIT - body.len() {
            return Err("Feed too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).map_err(|_| "Invalid UTF-8".into())
}

#[derive(Clone)]
pub struct Source(Script);
impl Source {
    pub fn new(url: &str) -> Result<Self, Error> {
        let endpoint = Url::parse(url)?;
        if !matches!(endpoint.scheme(), "http" | "https") {
            return Err("Expected HTTP(S)".into());
        }
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .build()?;
        let script = Host::new()
            .stack_depth(32)
            .bind_async("fetch_feed", 100, move || {
                download(client.clone(), endpoint.clone())
            })
            .compile(include_str!("fetch.tyl"))?;
        script.module().function::<(), Reply>("load")?;
        Ok(Self(script))
    }
    pub async fn load(self) -> Result<Reply, Error> {
        Ok(self.0.call_async("load", (), 100_000).await?)
    }
}
