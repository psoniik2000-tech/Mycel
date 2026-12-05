use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Same protocol as `mailbox/worker.js`, in memory.
pub async fn mock_mailbox() -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    type Rows = Vec<(String, String, Vec<u8>)>;
    let rows: Arc<Mutex<Rows>> = Arc::default();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            let rows = rows.clone();
            tokio::spawn(async move {
                let mut buf = vec![];
                let mut chunk = [0u8; 4096];
                let (head, body) = loop {
                    let n = s.read(&mut chunk).await.unwrap();
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_string();
                        let len = head
                            .lines()
                            .find_map(|l| {
                                l.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        while buf.len() < i + 4 + len {
                            let n = s.read(&mut chunk).await.unwrap();
                            buf.extend_from_slice(&chunk[..n]);
                        }
                        break (head, buf[i + 4..i + 4 + len].to_vec());
                    }
                };
                let mut parts = head.split(' ');
                let (method, path) = (parts.next().unwrap(), parts.next().unwrap());
                let (path, query) = path.split_once('?').unwrap_or((path, ""));
                let seg: Vec<_> = path.trim_start_matches("/box/").split('/').collect();
                let reply = {
                    let mut rows = rows.lock().unwrap();
                    if method == "POST" {
                        if !rows.iter().any(|r| r.0 == seg[0] && r.1 == seg[1]) {
                            rows.push((seg[0].into(), seg[1].into(), body));
                        }
                        "ok".to_string()
                    } else {
                        let after: usize = query.trim_start_matches("after=").parse().unwrap();
                        rows.iter()
                            .enumerate()
                            .filter(|(i, r)| i + 1 > after && r.0 == seg[0])
                            .map(|(i, r)| {
                                format!("{} {}\n", i + 1, data_encoding::BASE64.encode(&r.2))
                            })
                            .collect()
                    }
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                s.write_all(resp.as_bytes()).await.unwrap();
            });
        }
    });
    url
}
