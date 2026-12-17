//! A scripted HTTP server: the test sees each request and chooses each answer.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

/// A server whose every answer the test chooses: each request (head and body) is handed to the
/// test, which then sends the reply: `Some(status, body)` to answer, `None` to drop the
/// connection unanswered. Replies may be queued before the request arrives, or held back to keep
/// the request waiting.
pub struct Scripted {
    pub url: String,
    pub requests: mpsc::Receiver<(String, String)>,
    replies: mpsc::Sender<Option<(u16, String, String)>>,
}

impl Scripted {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (req_tx, requests) = mpsc::channel();
        let (replies, reply_rx) = mpsc::channel::<Option<(u16, String, String)>>();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut head, mut length) = (String::new(), 0usize);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap_or(0);
                    }
                    head.push_str(&line);
                }
                let mut body = vec![0u8; length];
                let _ = reader.read_exact(&mut body);
                if req_tx
                    .send((head, String::from_utf8_lossy(&body).into_owned()))
                    .is_err()
                {
                    break;
                }
                let Ok(reply) = reply_rx.recv() else { break };
                if let Some((status, headers, body)) = reply {
                    let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                }
            }
        });
        Self {
            url,
            requests,
            replies,
        }
    }

    pub fn request(&self) -> (String, String) {
        self.requests
            .recv_timeout(Duration::from_secs(20))
            .expect("the CLI sent no request")
    }

    pub fn reply(&self, reply: Option<(u16, &str)>) {
        self.replies
            .send(reply.map(|(s, b)| (s, String::new(), b.to_owned())))
            .unwrap();
    }

    /// Answers with extra `headers` (each line ending in CRLF) before the body.
    pub fn reply_with(&self, status: u16, headers: &str, body: &str) {
        self.replies
            .send(Some((status, headers.to_owned(), body.to_owned())))
            .unwrap();
    }
}
