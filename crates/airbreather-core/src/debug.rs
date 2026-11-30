//! Diagnostic calls behind the CLI's `debug` and `resolve` commands.

use std::sync::Arc;

use anyhow::{Context as _, Result, bail, ensure};
use atrium_api::client::AtpServiceClient;
use atrium_xrpc::HttpClient as _;
use gpui::http_client::HttpClient;
use gpui::http_client::http::{Request, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::http::{GpuiHttpClient, PublicXrpcClient};
use crate::identity;

/// The parts of `com.atproto.server.describeServer` worth printing.
#[derive(Debug, Clone)]
pub struct ServerDescription {
    pub did: String,
    pub available_user_domains: Vec<String>,
    pub invite_code_required: bool,
}

/// Calls the unauthenticated `com.atproto.server.describeServer` on `service`, for example
/// `https://bsky.social`.
pub async fn describe_server(
    http: Arc<dyn HttpClient>,
    service: &str,
) -> Result<ServerDescription> {
    let client = AtpServiceClient::new(PublicXrpcClient::new(GpuiHttpClient::new(http), service));
    let output = client.service.com.atproto.server.describe_server().await?;
    Ok(ServerDescription {
        did: output.data.did.to_string(),
        available_user_domains: output.data.available_user_domains,
        invite_code_required: output.data.invite_code_required.unwrap_or(false),
    })
}

/// Everything login needs to know before it starts.
#[derive(Debug, Clone)]
pub struct Resolution {
    /// `None` when the input was a server URL rather than an account.
    pub did: Option<String>,
    /// The server the input named, or the account's PDS.
    pub pds: String,
    pub authorization_server: AuthorizationServer,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuthorizationServer {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub pushed_authorization_request_endpoint: Option<String>,
    pub require_pushed_authorization_requests: Option<bool>,
    #[serde(default)]
    pub dpop_signing_alg_values_supported: Vec<String>,
    #[serde(default)]
    pub scopes_supported: Vec<String>,
    pub client_id_metadata_document_supported: Option<bool>,
    #[serde(default)]
    pub protected_resources: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct ProtectedResource {
    resource: String,
    #[serde(default)]
    authorization_servers: Vec<String>,
}

/// Resolves a handle, DID or `https://` server URL down to its authorization server.
///
/// atrium-oauth does this inside `OAuthClient::authorize`, but keeps its resolver private, so the
/// metadata half is repeated here, with the same checks. Login itself uses atrium's.
pub async fn resolve(http: Arc<dyn HttpClient>, input: &str) -> Result<Resolution> {
    let http = Arc::new(GpuiHttpClient::new(http));
    let input = input.trim();
    if input.starts_with("https://") {
        // A PDS, or failing that an entryway that is its own authorization server.
        let authorization_server = match authorization_server_for_pds(&http, input).await {
            Ok(server) => server,
            Err(pds_error) => match authorization_server(&http, input).await {
                Ok(server) => server,
                Err(issuer_error) => bail!(
                    "{input} is neither a PDS ({pds_error:#}) nor an authorization server \
                     ({issuer_error:#})"
                ),
            },
        };
        return Ok(Resolution {
            did: None,
            pds: input.to_string(),
            authorization_server,
        });
    }
    if input.starts_with("http://") {
        bail!("server URLs must use https");
    }

    let identity = identity::resolve(http.clone(), input)
        .await
        .with_context(|| format!("could not resolve {input}"))?;
    let authorization_server = authorization_server_for_pds(&http, &identity.pds).await?;
    Ok(Resolution {
        did: Some(identity.did),
        pds: identity.pds,
        authorization_server,
    })
}

async fn authorization_server_for_pds(
    http: &GpuiHttpClient,
    pds: &str,
) -> Result<AuthorizationServer> {
    let resource: ProtectedResource = get_json(
        http,
        format!(
            "{}/.well-known/oauth-protected-resource",
            pds.trim_end_matches('/')
        ),
    )
    .await?;
    ensure!(
        resource.resource == pds,
        "protected resource metadata names {}, not {pds}",
        resource.resource
    );
    let [issuer] = resource.authorization_servers.as_slice() else {
        bail!(
            "{pds} must name exactly one authorization server, not {:?}",
            resource.authorization_servers
        );
    };
    let server = authorization_server(http, issuer).await?;
    if let Some(protected) = &server.protected_resources {
        ensure!(
            protected.contains(&resource.resource),
            "{issuer} does not list {pds} as a protected resource"
        );
    }
    Ok(server)
}

async fn authorization_server(http: &GpuiHttpClient, issuer: &str) -> Result<AuthorizationServer> {
    let server: AuthorizationServer = get_json(
        http,
        format!(
            "{}/.well-known/oauth-authorization-server",
            issuer.trim_end_matches('/')
        ),
    )
    .await?;
    ensure!(
        server.issuer == issuer,
        "authorization server metadata names issuer {}, not {issuer}",
        server.issuer
    );
    Ok(server)
}

async fn get_json<T: DeserializeOwned>(http: &GpuiHttpClient, url: String) -> Result<T> {
    let response = http
        .send_http(Request::get(&url).body(Vec::new())?)
        .await
        .map_err(anyhow::Error::from_boxed)
        .with_context(|| format!("GET {url}"))?;
    ensure!(
        response.status() == StatusCode::OK,
        "GET {url}: HTTP {}",
        response.status()
    );
    serde_json::from_slice(response.body()).with_context(|| format!("GET {url}: unexpected JSON"))
}
