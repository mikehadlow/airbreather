//! Diagnostic calls behind the CLI's `debug` commands.

use std::sync::Arc;

use anyhow::Result;
use atrium_api::client::AtpServiceClient;
use gpui::http_client::HttpClient;

use crate::http::{GpuiHttpClient, PublicXrpcClient};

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
