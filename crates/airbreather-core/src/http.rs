//! Adapts GPUI's [`HttpClient`] to the one atrium calls.

use std::sync::Arc;
use std::time::Duration;

use futures::AsyncReadExt as _;
// atrium and GPUI must share one version of `http`, or these impls do not compile.
use gpui::http_client::http::{HeaderValue, Request, Response, header};
use gpui::http_client::{AsyncBody, HttpClient, RedirectPolicy, RequestTimeout};

pub const USER_AGENT: &str = concat!("Airbreather/", env!("CARGO_PKG_VERSION"));

/// Covers the whole exchange, including reading the body.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Sends atrium's requests through the application's HTTP client.
///
/// Redirects are never followed: atrium sees the 3xx response and fails on it. Every request
/// carries our `User-Agent`, whatever the underlying client was built with.
#[derive(Clone)]
pub(crate) struct GpuiHttpClient {
    client: Arc<dyn HttpClient>,
    user_agent: HeaderValue,
}

impl GpuiHttpClient {
    pub(crate) fn new(client: Arc<dyn HttpClient>) -> Self {
        Self {
            client,
            user_agent: HeaderValue::from_static(USER_AGENT),
        }
    }
}

impl atrium_xrpc::HttpClient for GpuiHttpClient {
    async fn send_http(&self, request: Request<Vec<u8>>) -> Result<Response<Vec<u8>>, BoxError> {
        let (mut parts, body) = request.into_parts();
        parts
            .headers
            .insert(header::USER_AGENT, self.user_agent.clone());
        parts.extensions.insert(RedirectPolicy::NoFollow);
        parts.extensions.insert(RequestTimeout(REQUEST_TIMEOUT));
        let body = if body.is_empty() {
            AsyncBody::empty()
        } else {
            AsyncBody::from(body)
        };

        let response = self.client.send(Request::from_parts(parts, body)).await?;

        let (parts, mut body) = response.into_parts();
        let mut bytes = Vec::new();
        body.read_to_end(&mut bytes).await?;
        Ok(Response::from_parts(parts, bytes))
    }
}

/// An XRPC client with no credentials, for public endpoints on a known host.
pub(crate) struct PublicXrpcClient {
    http: GpuiHttpClient,
    base_uri: String,
}

impl PublicXrpcClient {
    pub(crate) fn new(http: GpuiHttpClient, base_uri: impl Into<String>) -> Self {
        Self {
            http,
            base_uri: base_uri.into().trim_end_matches('/').to_string(),
        }
    }
}

impl atrium_xrpc::HttpClient for PublicXrpcClient {
    async fn send_http(&self, request: Request<Vec<u8>>) -> Result<Response<Vec<u8>>, BoxError> {
        self.http.send_http(request).await
    }
}

impl atrium_xrpc::XrpcClient for PublicXrpcClient {
    fn base_uri(&self) -> String {
        self.base_uri.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::thread;

    use atrium_xrpc::HttpClient as _;
    use reqwest_client::ReqwestClient;

    use super::*;

    /// Serves one request with `response`, and returns the raw request it received.
    fn serve_once(response: &'static str) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            loop {
                let read = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..read]);
                let text = String::from_utf8_lossy(&request);
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text[..end]
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
                if read == 0 {
                    break;
                }
            }
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8(request).unwrap()
        });
        (url, server)
    }

    fn client() -> GpuiHttpClient {
        GpuiHttpClient::new(Arc::new(ReqwestClient::new()))
    }

    #[test]
    fn sends_body_and_user_agent_and_reads_response() {
        let (url, server) = serve_once(
            "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: 5\r\nconnection: close\r\n\r\nhello",
        );
        let request = Request::post(format!("{url}/xrpc/test"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(br#"{"a":1}"#.to_vec())
            .unwrap();

        let response = futures::executor::block_on(client().send_http(request)).unwrap();

        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "text/plain");
        assert_eq!(response.body(), b"hello");
        let request = server.join().unwrap().to_ascii_lowercase();
        assert!(request.starts_with("post /xrpc/test "), "{request}");
        assert!(
            request.contains(&format!("user-agent: {}", USER_AGENT.to_ascii_lowercase())),
            "{request}"
        );
        assert!(request.ends_with(r#"{"a":1}"#), "{request}");
    }

    #[test]
    fn does_not_follow_redirects() {
        let (url, server) = serve_once(
            "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:1/elsewhere\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
        );
        let request = Request::get(format!("{url}/start"))
            .body(Vec::new())
            .unwrap();

        let response = futures::executor::block_on(client().send_http(request)).unwrap();

        assert_eq!(response.status(), 302);
        assert_eq!(
            response.headers()[header::LOCATION],
            "http://127.0.0.1:1/elsewhere"
        );
        server.join().unwrap();
    }
}
