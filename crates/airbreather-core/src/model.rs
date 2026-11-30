//! Our own types. Views see these, never atrium's.

/// A logged-in account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub did: String,
    pub handle: String,
    /// The PDS the access token is for.
    pub pds: String,
    /// The scope the authorization server granted.
    pub scope: Option<String>,
    /// When the access token expires, as an RFC 3339 timestamp.
    pub access_expires_at: Option<String>,
}
