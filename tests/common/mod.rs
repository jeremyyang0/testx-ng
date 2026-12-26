#![allow(dead_code)]

use axum::Router;
use reqwest::{Client, Method, Response};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use tokio::net::TcpListener;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

pub struct TestServer {
    pub base_url: String,
    pub host: String,
    pub port: u16,
    pub client: Client,
    _handle: tokio::task::JoinHandle<()>,
}

impl TestServer {
    pub async fn spawn(router: Router) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind 127.0.0.1:0");
        let addr = listener.local_addr().expect("local_addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        let client = Client::builder()
            .no_proxy()
            .build()
            .expect("build reqwest client");
        Self {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            host: "127.0.0.1".to_string(),
            port: addr.port(),
            client,
            _handle: handle,
        }
    }

    pub async fn req(
        &self,
        method: Method,
        path: &str,
        bearer: Option<&str>,
        body: Option<&Value>,
    ) -> Response {
        let url = if path.starts_with("http://") || path.starts_with("https://") {
            path.to_string()
        } else {
            format!("{}{}", self.base_url, path)
        };
        let mut rb = self.client.request(method, url);
        if let Some(tok) = bearer {
            if !tok.is_empty() {
                rb = rb.header("Authorization", format!("Bearer {tok}"));
            }
        }
        if let Some(b) = body {
            rb = rb.json(b);
        }
        rb.send().await.expect("http send")
    }

    pub async fn login(&self, username: &str, password: &str) -> String {
        let body = serde_json::json!({
            "username": username,
            "password": password,
        });
        let resp = self
            .req(Method::POST, "/api/v1/auth/login", None, Some(&body))
            .await;
        assert_eq!(
            resp.status().as_u16(),
            200,
            "login({username}) failed: {}",
            resp.text().await.unwrap_or_default()
        );
        let v: Value = resp.json().await.expect("login json");
        let tok = v["access_token"].as_str().unwrap_or_default().to_string();
        assert!(!tok.is_empty(), "empty access_token for {username}");
        tok
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self._handle.abort();
    }
}

pub fn build_test_zip(files: &[(&str, &str)]) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default();
        for (name, content) in files {
            zw.start_file(*name, opts).expect("start_file");
            zw.write_all(content.as_bytes()).expect("write_all");
        }
        zw.finish().expect("finish zip");
    }
    buf.into_inner()
}

pub fn map_from_json(v: Value) -> serde_json::Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => serde_json::Map::new(),
    }
}

pub fn btree_from_json(v: Value) -> BTreeMap<String, Value> {
    match v {
        Value::Object(m) => m.into_iter().collect(),
        _ => BTreeMap::new(),
    }
}

pub fn btree_str_map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}
