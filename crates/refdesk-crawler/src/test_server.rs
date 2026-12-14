//! Tiny HTTP/1.1 server on 127.0.0.1 for tests: one request per connection, no network.

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

pub struct Resp {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    /// Send `Content-Length`; without it the body ends when the connection closes.
    pub length: bool,
}

impl Resp {
    pub fn new(status: u16, ctype: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: vec![("Content-Type", ctype.to_string())],
            body: body.into(),
            length: true,
        }
    }
    pub fn html(body: impl Into<Vec<u8>>) -> Self {
        Self::new(200, "text/html; charset=utf-8", body)
    }
    pub fn status(status: u16) -> Self {
        Self::new(status, "text/plain", "")
    }
    pub fn redirect(to: &str) -> Self {
        let mut r = Self::status(302);
        r.headers.push(("Location", to.to_string()));
        r
    }
}

pub struct Server {
    /// `http://127.0.0.1:<port>`
    pub base: String,
    hits: Arc<Mutex<Vec<String>>>,
}

impl Server {
    /// Request paths in arrival order.
    pub fn hits(&self) -> Vec<String> {
        self.hits.lock().unwrap().clone()
    }
}

/// Serve `handler(path, base)` until the test's runtime shuts down.
pub async fn serve(handler: impl Fn(&str, &str) -> Resp + Send + Sync + 'static) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(Mutex::new(Vec::new()));
    let (log, b, handler) = (hits.clone(), base.clone(), Arc::new(handler));
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (log, b, handler) = (log.clone(), b.clone(), handler.clone());
            tokio::spawn(async move {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.ok();
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).await.unwrap_or(0) <= 2 {
                        break; // blank line ends the headers
                    }
                }
                log.lock().unwrap().push(path.clone());
                let r = handler(&path, &b);
                let mut head = format!("HTTP/1.1 {} X\r\nConnection: close\r\n", r.status);
                for (k, v) in &r.headers {
                    head += &format!("{k}: {v}\r\n");
                }
                if r.length {
                    head += &format!("Content-Length: {}\r\n", r.body.len());
                }
                head += "\r\n";
                let mut s = reader.into_inner();
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.write_all(&r.body).await;
                let _ = s.shutdown().await;
            });
        }
    });
    Server { base, hits }
}
