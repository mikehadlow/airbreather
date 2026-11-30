//! Turns a callback URL, however it arrived, into atrium's [`CallbackParams`].
//!
//! Every redirect path ends here: the loopback listener, a URL pasted into the terminal, and
//! (in the app) `app.airbreather:/callback?...` delivered through `on_open_urls`.

use std::fmt;

use atrium_oauth::CallbackParams;
use url::{Position, Url};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallbackError {
    /// Not a URL, or not one for the redirect URI the login was started with.
    NotOurs(String),
    /// The authorization server answered with an error instead of a code (RFC 6749, 4.1.2.1).
    Server {
        error: String,
        description: Option<String>,
        state: Option<String>,
    },
    /// A required parameter is missing.
    Missing(&'static str),
    /// A parameter appears more than once (RFC 6749, 3.1).
    Repeated(String),
}

impl CallbackError {
    /// The user declined, or cancelled, on the consent screen.
    pub fn is_access_denied(&self) -> bool {
        matches!(self, Self::Server { error, .. } if error == "access_denied")
    }
}

impl fmt::Display for CallbackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotOurs(message) => f.write_str(message),
            Self::Server {
                error, description, ..
            } => {
                if self.is_access_denied() {
                    f.write_str("login was cancelled in the browser")?;
                } else {
                    write!(f, "the authorization server returned `{error}`")?;
                }
                match description {
                    Some(description) => write!(f, " ({description})"),
                    None => Ok(()),
                }
            }
            Self::Missing(name) => write!(f, "the callback URL has no `{name}` parameter"),
            Self::Repeated(name) => write!(f, "the callback URL repeats the `{name}` parameter"),
        }
    }
}

impl std::error::Error for CallbackError {}

/// Parses `callback_url`, which must be `redirect_uri` plus a query string.
pub(crate) fn parse(
    callback_url: &str,
    redirect_uri: &str,
) -> Result<CallbackParams, CallbackError> {
    let parse_url = |url: &str| {
        Url::parse(url.trim())
            .map_err(|error| CallbackError::NotOurs(format!("not a URL ({error}): {url}")))
    };
    let url = parse_url(callback_url)?;
    let expected = parse_url(redirect_uri)?;
    if url[..Position::AfterPath] != expected[..Position::AfterPath] {
        return Err(CallbackError::NotOurs(format!(
            "{} is not this login's redirect URI ({})",
            &url[..Position::AfterPath],
            &expected[..Position::AfterPath],
        )));
    }

    let (mut code, mut state, mut iss, mut error, mut description) = (None, None, None, None, None);
    for (name, value) in url.query_pairs() {
        let slot = match name.as_ref() {
            "code" => &mut code,
            "state" => &mut state,
            "iss" => &mut iss,
            "error" => &mut error,
            "error_description" => &mut description,
            _ => continue,
        };
        if slot.replace(value.into_owned()).is_some() {
            return Err(CallbackError::Repeated(name.into_owned()));
        }
    }

    if let Some(error) = error {
        return Err(CallbackError::Server {
            error,
            description,
            state,
        });
    }
    Ok(CallbackParams {
        code: code.ok_or(CallbackError::Missing("code"))?,
        state: Some(state.ok_or(CallbackError::Missing("state"))?),
        iss,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOPBACK: &str = "http://127.0.0.1:54321/callback";
    const CUSTOM_SCHEME: &str = "app.airbreather:/callback";

    fn params(code: &str, state: &str, iss: Option<&str>) -> CallbackParams {
        CallbackParams {
            code: code.into(),
            state: Some(state.into()),
            iss: iss.map(Into::into),
        }
    }

    #[test]
    fn parses_a_loopback_callback() {
        let url = format!("{LOOPBACK}?state=s1&iss=https%3A%2F%2Fbsky.social&code=cod-e_1");
        assert_eq!(
            parse(&url, LOOPBACK),
            Ok(params("cod-e_1", "s1", Some("https://bsky.social")))
        );
    }

    #[test]
    fn parses_a_custom_scheme_callback() {
        let url = format!("{CUSTOM_SCHEME}?code=c&state=s&iss=https%3A%2F%2Fbsky.social");
        assert_eq!(
            parse(&url, CUSTOM_SCHEME),
            Ok(params("c", "s", Some("https://bsky.social")))
        );
    }

    #[test]
    fn accepts_surrounding_whitespace_and_no_iss() {
        let url = format!("  {LOOPBACK}?code=c&state=s\n");
        assert_eq!(parse(&url, LOOPBACK), Ok(params("c", "s", None)));
    }

    #[test]
    fn reports_access_denied() {
        let url = format!(
            "{CUSTOM_SCHEME}?error=access_denied&error_description=Access+denied&state=s&iss=x"
        );
        let error = parse(&url, CUSTOM_SCHEME).unwrap_err();
        assert!(error.is_access_denied());
        assert_eq!(
            error,
            CallbackError::Server {
                error: "access_denied".into(),
                description: Some("Access denied".into()),
                state: Some("s".into()),
            }
        );
        assert_eq!(
            error.to_string(),
            "login was cancelled in the browser (Access denied)"
        );
    }

    #[test]
    fn reports_other_server_errors() {
        let url = format!("{LOOPBACK}?error=server_error");
        let error = parse(&url, LOOPBACK).unwrap_err();
        assert!(!error.is_access_denied());
        assert_eq!(
            error.to_string(),
            "the authorization server returned `server_error`"
        );
    }

    #[test]
    fn requires_code_and_state() {
        assert_eq!(
            parse(&format!("{LOOPBACK}?state=s"), LOOPBACK),
            Err(CallbackError::Missing("code"))
        );
        assert_eq!(
            parse(&format!("{LOOPBACK}?code=c"), LOOPBACK),
            Err(CallbackError::Missing("state"))
        );
        assert_eq!(
            parse(LOOPBACK, LOOPBACK),
            Err(CallbackError::Missing("code"))
        );
    }

    #[test]
    fn rejects_repeated_parameters() {
        assert_eq!(
            parse(&format!("{LOOPBACK}?code=a&state=s&code=b"), LOOPBACK),
            Err(CallbackError::Repeated("code".into()))
        );
    }

    #[test]
    fn rejects_other_redirect_uris() {
        for url in [
            "http://127.0.0.1:54322/callback?code=c&state=s",
            "http://127.0.0.1:54321/?code=c&state=s",
            "http://[::1]:54321/callback?code=c&state=s",
            "app.airbreather:/callback?code=c&state=s",
            "https://evil.example/callback?code=c&state=s",
        ] {
            assert!(
                matches!(parse(url, LOOPBACK), Err(CallbackError::NotOurs(_))),
                "{url}"
            );
        }
        assert!(matches!(
            parse("app.airbreather:/other?code=c&state=s", CUSTOM_SCHEME),
            Err(CallbackError::NotOurs(_))
        ));
    }

    #[test]
    fn rejects_text_that_is_not_a_url() {
        assert!(matches!(
            parse("code=c&state=s", LOOPBACK),
            Err(CallbackError::NotOurs(_))
        ));
    }
}
