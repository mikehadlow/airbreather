//! OAuth login through atrium-oauth, over GPUI's HTTP client.

pub mod callback;
pub mod loopback;

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use anyhow::{Context as _, Result, anyhow, ensure};
use atrium_api::agent::SessionManager as _;
use atrium_api::client::AtpServiceClient;
use atrium_common::store::Store as _;
use atrium_oauth::store::session::MemorySessionStore;
use atrium_oauth::store::state::{MemoryStateStore, StateStore};
use atrium_oauth::{
    AtprotoLocalhostClientMetadata, AuthorizeOptions, OAuthClient, OAuthClientConfig,
    OAuthResolverConfig, Scope,
};
use futures::FutureExt as _;
use gpui::http_client::HttpClient;

use crate::http::GpuiHttpClient;
use crate::identity::{self, DidResolver, HandleResolver};
use crate::model::Account;
use callback::CallbackError;

/// The spike's control scope: broad, so that a failure is about OAuth plumbing rather than
/// scopes. Not what we ship (see step 8 of the milestone 2 plan).
pub const DEFAULT_SCOPE: &str = "atproto transition:generic";

type Client<S> = OAuthClient<S, MemorySessionStore, DidResolver, HandleResolver, GpuiHttpClient>;

/// One login attempt, from `authorize` to `complete`. They are joined only by the state store,
/// so the callback URL can arrive from anywhere: a loopback listener, a paste, or a custom URL
/// scheme.
pub struct Login<S = MemoryStateStore> {
    client: Client<S>,
    state_store: S,
    session_store: MemorySessionStore,
    redirect_uri: String,
    scopes: Vec<Scope>,
}

impl Login {
    /// The development client, whose ID is `http://localhost?redirect_uri=...&scope=...`.
    /// `redirect_uri` must be `http://127.0.0.1:<port>/...` or `http://[::1]:<port>/...`, and is
    /// the only one the client accepts.
    pub fn development(http: Arc<dyn HttpClient>, redirect_uri: &str, scope: &str) -> Result<Self> {
        Self::with_state_store(http, redirect_uri, scope, MemoryStateStore::default())
    }
}

impl<S> Login<S>
where
    S: StateStore + Clone + Send + Sync + 'static,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    pub(crate) fn with_state_store(
        http: Arc<dyn HttpClient>,
        redirect_uri: &str,
        scope: &str,
        state_store: S,
    ) -> Result<Self> {
        let scopes = parse_scopes(scope)?;
        let http = GpuiHttpClient::new(http);
        let shared = Arc::new(http.clone());
        let session_store = MemorySessionStore::default();
        // Both stores are cheap handles onto shared maps: the clones kept here see what the
        // client writes.
        let client = OAuthClient::new(OAuthClientConfig {
            client_metadata: AtprotoLocalhostClientMetadata {
                redirect_uris: Some(vec![redirect_uri.to_string()]),
                scopes: Some(scopes.clone()),
            },
            keys: None,
            state_store: state_store.clone(),
            session_store: session_store.clone(),
            resolver: OAuthResolverConfig {
                did_resolver: identity::did_resolver(shared.clone()),
                handle_resolver: identity::handle_resolver(shared),
                authorization_server_metadata: Default::default(),
                protected_resource_metadata: Default::default(),
            },
            http_client: http,
        })
        .context("invalid OAuth client metadata")?;
        Ok(Self {
            client,
            state_store,
            session_store,
            redirect_uri: redirect_uri.to_string(),
            scopes,
        })
    }

    pub fn client_id(&self) -> &str {
        &self.client.client_metadata.client_id
    }

    /// Resolves `input` (a handle, a DID, or a PDS or entryway `https://` URL), pushes the
    /// authorization request, and returns the URL to open in the browser.
    pub async fn authorize(&self, input: &str) -> Result<String> {
        let input = login_input(input);
        // The scopes in the client ID and in the request are separate: atrium's default
        // request scope is `atproto` alone, whatever the client metadata says.
        let options = AuthorizeOptions {
            redirect_uri: Some(self.redirect_uri.clone()),
            scopes: self.scopes.clone(),
            ..Default::default()
        };
        self.client
            .authorize(&input, options)
            .await
            .with_context(|| format!("could not start login for {input}"))
    }

    /// Exchanges the code in `callback_url` for tokens, and checks them with an authenticated
    /// `com.atproto.server.getSession`.
    pub async fn complete(&self, callback_url: &str) -> Result<Account> {
        let params = match callback::parse(callback_url, &self.redirect_uri) {
            Ok(params) => params,
            Err(error) => {
                if let CallbackError::Server {
                    state: Some(state), ..
                } = &error
                {
                    // Forget the pending login, as atrium does on a successful callback. An
                    // unknown state is not an error here: the server's error stands either way.
                    let _ = self.state_store.del(state).await;
                }
                return Err(error.into());
            }
        };

        // atrium-oauth 0.2.0 calls `todo!()` when the token exchange fails. Contain the panic
        // until that is patched.
        let (session, _) = AssertUnwindSafe(self.client.callback(params))
            .catch_unwind()
            .await
            .map_err(|_| anyhow!("the token exchange failed, and atrium-oauth panicked"))?
            .context("could not complete login")?;

        let did = session.did().await.context("the new session has no DID")?;
        let stored = self
            .session_store
            .get(&did)
            .await?
            .context("atrium did not store the new session")?;
        let me = AtpServiceClient::new(session)
            .service
            .com
            .atproto
            .server
            .get_session()
            .await
            .context("getSession with the new session failed")?;
        ensure!(
            me.did == did,
            "getSession returned {}, but the token is for {}",
            me.did.as_str(),
            did.as_str()
        );

        let token_set = stored.token_set;
        Ok(Account {
            did: did.to_string(),
            handle: me.data.handle.to_string(),
            pds: token_set.aud,
            scope: token_set.scope,
            access_expires_at: token_set.expires_at.map(|at| at.as_str().to_string()),
        })
    }
}

/// Normalises handles and DIDs as `resolve` does. Server URLs are left alone.
fn login_input(input: &str) -> String {
    let input = input.trim();
    if input.starts_with("https://") || input.starts_with("http://") {
        input.to_string()
    } else {
        identity::normalize(input)
    }
}

/// Splits a space-separated scope string. Known scopes become atrium's `Scope::Known`, which
/// its production client metadata checks for `atproto`.
fn parse_scopes(scope: &str) -> Result<Vec<Scope>> {
    let scopes = scope
        .split_whitespace()
        .map(|scope| serde_json::from_value(serde_json::Value::String(scope.into())))
        .collect::<Result<Vec<Scope>, _>>()?;
    ensure!(
        scopes.iter().any(|scope| scope.as_ref() == "atproto"),
        "the scope must include `atproto`"
    );
    Ok(scopes)
}

#[cfg(test)]
mod tests {
    use atrium_oauth::KnownScope;
    use reqwest_client::ReqwestClient;

    use super::*;

    #[test]
    fn parses_known_and_unknown_scopes() {
        assert_eq!(
            parse_scopes(" atproto  transition:generic rpc:app.bsky.feed.getTimeline?aud=*")
                .unwrap(),
            vec![
                Scope::Known(KnownScope::Atproto),
                Scope::Known(KnownScope::TransitionGeneric),
                Scope::Unknown("rpc:app.bsky.feed.getTimeline?aud=*".into()),
            ]
        );
        assert!(parse_scopes("transition:generic").is_err());
    }

    #[test]
    fn development_client_id_names_the_redirect_uri_and_scope() {
        let login = Login::development(
            Arc::new(ReqwestClient::new()),
            "http://127.0.0.1:54321/callback",
            DEFAULT_SCOPE,
        )
        .unwrap();
        assert_eq!(
            login.client_id(),
            "http://localhost?redirect_uri=http%3A%2F%2F127.0.0.1%3A54321%2Fcallback\
             &scope=atproto+transition%3Ageneric"
        );
    }

    #[test]
    fn development_client_rejects_non_loopback_redirect_uris() {
        for uri in [
            "http://localhost:54321/callback",
            "https://127.0.0.1:54321/callback",
            "app.airbreather:/callback",
        ] {
            assert!(
                Login::development(Arc::new(ReqwestClient::new()), uri, DEFAULT_SCOPE).is_err(),
                "{uri}"
            );
        }
    }

    #[test]
    fn leaves_server_urls_alone() {
        assert_eq!(login_input(" https://bsky.social "), "https://bsky.social");
        assert_eq!(login_input("@Alice.Bsky.Social"), "alice.bsky.social");
    }
}
