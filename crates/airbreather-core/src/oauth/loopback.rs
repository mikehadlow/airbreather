//! A one-shot HTTP listener on `127.0.0.1` that receives the browser's redirect.

use std::future::Future;
use std::io::{self, Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use futures::channel::oneshot;

use super::callback;

/// How long a login may wait for the browser.
pub const TIMEOUT: Duration = Duration::from_secs(5 * 60);

const CALLBACK_PATH: &str = "/callback";
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Browsers open speculative connections that may never carry a request.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REQUEST_HEAD: usize = 16 * 1024;

/// Bound before the OAuth client is built, because the development client's ID names the
/// redirect URI, port included.
pub struct Loopback {
    listener: TcpListener,
    redirect_uri: String,
}

impl Loopback {
    /// Listens on an ephemeral port of `127.0.0.1`.
    pub fn bind() -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        Ok(Self {
            listener,
            redirect_uri: format!("http://127.0.0.1:{port}{CALLBACK_PATH}"),
        })
    }

    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Resolves to the full URL of the first request for the callback path, whatever its
    /// parameters. Listens on its own thread, so the future can be awaited on any executor.
    /// Dropping the future stops the listener.
    pub fn wait(self, timeout: Duration) -> impl Future<Output = Result<String>> + Send + 'static {
        let (sender, receiver) = oneshot::channel();
        thread::spawn(move || {
            let result = self.serve(timeout, &sender);
            let _ = sender.send(result);
        });
        async move {
            receiver
                .await
                .unwrap_or_else(|_| Err(anyhow!("the loopback listener stopped unexpectedly")))
        }
    }

    fn serve(self, timeout: Duration, sender: &oneshot::Sender<Result<String>>) -> Result<String> {
        self.listener.set_nonblocking(true)?;
        let deadline = Instant::now() + timeout;
        let (found_sender, found) = mpsc::channel();
        loop {
            if let Ok(url) = found.try_recv() {
                return Ok(url);
            }
            if sender.is_canceled() {
                bail!("login cancelled");
            }
            if Instant::now() >= deadline {
                bail!(
                    "timed out after {} seconds waiting for the browser to return",
                    timeout.as_secs()
                );
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    // One thread per connection, so an idle connection cannot hold up the
                    // one that carries the callback.
                    let found_sender = found_sender.clone();
                    let redirect_uri = self.redirect_uri.clone();
                    thread::spawn(move || {
                        if let Some(url) = handle(stream, &redirect_uri) {
                            let _ = found_sender.send(url);
                        }
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(POLL_INTERVAL)
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}

/// Answers one connection. Returns the callback URL if this was the callback request.
fn handle(mut stream: TcpStream, redirect_uri: &str) -> Option<String> {
    // Accepted sockets inherit the listener's non-blocking mode on macOS.
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(READ_TIMEOUT)).ok()?;
    let head = read_head(&mut stream)?;
    let mut request_line = head.lines().next()?.split_whitespace();
    let (method, target) = (request_line.next()?, request_line.next()?);

    if target.split('?').next() != Some(CALLBACK_PATH) {
        respond(&mut stream, "404 Not Found", "Not found.");
        return None;
    }
    if method != "GET" {
        respond(&mut stream, "405 Method Not Allowed", "Method not allowed.");
        return None;
    }
    let origin = redirect_uri.strip_suffix(CALLBACK_PATH)?;
    let url = format!("{origin}{target}");
    let message = match callback::parse(&url, redirect_uri) {
        Ok(_) => "Airbreather received the login response. You can close this tab.".to_string(),
        Err(error) if error.is_access_denied() => {
            "Login cancelled. You can close this tab.".to_string()
        }
        Err(error) => format!(
            "Login failed: {}. You can close this tab.",
            escape(&error.to_string())
        ),
    };
    respond(&mut stream, "200 OK", &message);
    Some(url)
}

/// Reads up to the end of the request headers. The body, if any, is ignored.
fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut buffer = [0; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 || head.len() + read > MAX_REQUEST_HEAD {
            return None;
        }
        head.extend_from_slice(&buffer[..read]);
    }
    String::from_utf8(head).ok()
}

fn respond(stream: &mut TcpStream, status: &str, message: &str) {
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Airbreather</title><p>{message}</p>\n"
    );
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\n\
         cache-control: no-store\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

fn escape(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '"' => "&quot;".to_string(),
            '\'' => "&#39;".to_string(),
            c => c.to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(redirect_uri: &str, raw: &str) -> String {
        let address = redirect_uri
            .strip_prefix("http://")
            .and_then(|rest| rest.strip_suffix(CALLBACK_PATH))
            .unwrap();
        let mut stream = TcpStream::connect(address).unwrap();
        stream.write_all(raw.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn redirect_uri_is_a_loopback_callback() {
        let loopback = Loopback::bind().unwrap();
        let uri = loopback.redirect_uri();
        assert!(uri.starts_with("http://127.0.0.1:"), "{uri}");
        assert!(uri.ends_with("/callback"), "{uri}");
        assert!(!uri.starts_with("http://127.0.0.1:0/"), "{uri}");
    }

    #[test]
    fn returns_the_callback_url_after_ignoring_idle_and_other_requests() {
        let loopback = Loopback::bind().unwrap();
        let redirect_uri = loopback.redirect_uri().to_string();
        let address = redirect_uri
            .strip_prefix("http://")
            .and_then(|rest| rest.strip_suffix(CALLBACK_PATH))
            .unwrap()
            .to_string();
        let waiting = thread::spawn(move || {
            futures::executor::block_on(loopback.wait(Duration::from_secs(5)))
        });

        // A speculative connection that never sends anything.
        let _idle = TcpStream::connect(&address).unwrap();
        let favicon = request(&redirect_uri, "GET /favicon.ico HTTP/1.1\r\n\r\n");
        assert!(favicon.starts_with("HTTP/1.1 404 "), "{favicon}");
        let started = Instant::now();
        let response = request(
            &redirect_uri,
            "GET /callback?code=c&state=s HTTP/1.1\r\nhost: 127.0.0.1\r\n\r\n",
        );

        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(
            response.contains("received the login response"),
            "{response}"
        );
        assert_eq!(
            waiting.join().unwrap().unwrap(),
            format!("{redirect_uri}?code=c&state=s")
        );
        assert!(started.elapsed() < READ_TIMEOUT);
    }

    #[test]
    fn returns_an_error_callback_too() {
        let loopback = Loopback::bind().unwrap();
        let redirect_uri = loopback.redirect_uri().to_string();
        let waiting = thread::spawn(move || {
            futures::executor::block_on(loopback.wait(Duration::from_secs(5)))
        });

        let response = request(
            &redirect_uri,
            "GET /callback?error=access_denied&state=s HTTP/1.1\r\n\r\n",
        );

        assert!(response.contains("Login cancelled."), "{response}");
        assert_eq!(
            waiting.join().unwrap().unwrap(),
            format!("{redirect_uri}?error=access_denied&state=s")
        );
    }

    #[test]
    fn escapes_reflected_error_text() {
        let loopback = Loopback::bind().unwrap();
        let redirect_uri = loopback.redirect_uri().to_string();
        let waiting = thread::spawn(move || {
            futures::executor::block_on(loopback.wait(Duration::from_secs(5)))
        });

        let response = request(
            &redirect_uri,
            "GET /callback?error=%3Cscript%3E HTTP/1.1\r\n\r\n",
        );

        assert!(response.contains("&lt;script&gt;"), "{response}");
        assert!(!response.contains("<script>"), "{response}");
        waiting.join().unwrap().unwrap();
    }

    #[test]
    fn times_out() {
        let loopback = Loopback::bind().unwrap();
        let error =
            futures::executor::block_on(loopback.wait(Duration::from_millis(200))).unwrap_err();
        assert!(error.to_string().starts_with("timed out"), "{error}");
    }
}
