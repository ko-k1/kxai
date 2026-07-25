//! Minimal HTTP server fixture for provider adapter tests.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Clone)]
pub(crate) struct MockResponse {
    status: u16,
    extra_headers: &'static str,
    body: &'static str,
}

impl MockResponse {
    pub(crate) fn new(status: u16, extra_headers: &'static str, body: &'static str) -> Self {
        Self {
            status,
            extra_headers,
            body,
        }
    }
}

pub(crate) async fn spawn_status_server(
    responses: Vec<MockResponse>,
) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let server_attempts = attempts.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let attempt = server_attempts.fetch_add(1, Ordering::SeqCst);
            let response = responses
                .get(attempt)
                .or_else(|| responses.last())
                .expect("at least one response")
                .clone();

            let mut buffer = [0_u8; 1024];
            let _ = socket.read(&mut buffer).await;
            let reply = format!(
                "HTTP/1.1 {} test\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.status,
                response.extra_headers,
                response.body.len(),
                response.body
            );
            let _ = socket.write_all(reply.as_bytes()).await;

            if attempt + 1 >= responses.len() {
                break;
            }
        }
    });

    (format!("http://{address}/test"), attempts)
}
