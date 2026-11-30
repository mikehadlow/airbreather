//! Handle and DID resolution.

use std::sync::Arc;

use atrium_common::resolver::Resolver as _;
use atrium_identity::did::{CommonDidResolver, CommonDidResolverConfig, DEFAULT_PLC_DIRECTORY_URL};
use atrium_identity::handle::{
    AtprotoHandleResolver, AtprotoHandleResolverConfig, DohDnsTxtResolver, DohDnsTxtResolverConfig,
};
use atrium_identity::identity_resolver::{IdentityResolver, IdentityResolverConfig};

use crate::http::GpuiHttpClient;

/// Answers the `_atproto.<handle>` TXT lookups. This sends handles to a third party: revisit
/// before milestone 6, where system DNS (`res_query`) is the alternative.
const DOH_SERVICE_URL: &str = "https://cloudflare-dns.com/dns-query";

/// DNS TXT first, then `https://<handle>/.well-known/atproto-did`.
pub(crate) type HandleResolver =
    AtprotoHandleResolver<DohDnsTxtResolver<GpuiHttpClient>, GpuiHttpClient>;

/// `did:plc` through the PLC directory, `did:web` through `/.well-known/did.json`.
pub(crate) type DidResolver = CommonDidResolver<GpuiHttpClient>;

pub(crate) fn handle_resolver(http: Arc<GpuiHttpClient>) -> HandleResolver {
    AtprotoHandleResolver::new(AtprotoHandleResolverConfig {
        dns_txt_resolver: DohDnsTxtResolver::new(DohDnsTxtResolverConfig {
            service_url: DOH_SERVICE_URL.into(),
            http_client: http.clone(),
        }),
        http_client: http,
    })
}

pub(crate) fn did_resolver(http: Arc<GpuiHttpClient>) -> DidResolver {
    CommonDidResolver::new(CommonDidResolverConfig {
        plc_directory_url: DEFAULT_PLC_DIRECTORY_URL.into(),
        http_client: http,
    })
}

/// An account's DID and the PDS that hosts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Identity {
    pub did: String,
    pub pds: String,
}

/// Resolves a handle or DID to an [`Identity`]. A handle must be listed in its DID document.
pub(crate) async fn resolve(
    http: Arc<GpuiHttpClient>,
    input: &str,
) -> Result<Identity, atrium_identity::Error> {
    let resolver = IdentityResolver::new(IdentityResolverConfig {
        did_resolver: did_resolver(http.clone()),
        handle_resolver: handle_resolver(http),
    });
    let identity = resolver.resolve(&normalize(input)).await?;
    Ok(Identity {
        did: identity.did,
        pds: identity.pds,
    })
}

/// Accepts what people paste: surrounding spaces, a leading `@` and capitals in handles.
pub(crate) fn normalize(input: &str) -> String {
    let input = input.trim();
    let input = input.strip_prefix('@').unwrap_or(input);
    if input.starts_with("did:") {
        input.to_string()
    } else {
        input.to_ascii_lowercase()
    }
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn normalizes_handles_but_not_dids() {
        assert_eq!(normalize(" @Alice.Bsky.Social "), "alice.bsky.social");
        assert_eq!(normalize("alice.bsky.social"), "alice.bsky.social");
        assert_eq!(
            normalize("did:plc:ewvi7nxzyoun6zhxrhs64oiz"),
            "did:plc:ewvi7nxzyoun6zhxrhs64oiz"
        );
        assert_eq!(normalize("did:web:Example.com"), "did:web:Example.com");
    }
}
