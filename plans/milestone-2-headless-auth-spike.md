# Milestone 2: Headless auth spike

A command-line tool in `airbreather-core` that logs in to Bluesky with OAuth, keeps the session in
the macOS Keychain, and prints the home timeline. No UI. The point is to settle the protocol
library decision with running code before milestone 3 builds views on top of it.

Drafted 2026-11-30. Facts marked "checked" were read in the crate sources in the local cargo
registry on that date.

## Questions to answer

These come from the open points in `PLAN.md`. The spike is finished when each has a recorded
answer.

1. Does atrium run on GPUI's executor, with HTTP going through GPUI's `HttpClient`, without our
   code creating a tokio runtime?
2. Does `atrium-oauth` work as a native public client, for both the development loopback flow and
   the production custom-scheme flow?
3. Can the callback be handled out of band, as it will be when macOS delivers
   `app.airbreather:/callback?...` to the app through `on_open_urls`?
4. What is the initial scope string? In particular, do Bluesky's permission sets
   (`include:app.bsky.authFullApp`) work for a full client, or must scopes be listed one by one?
5. Do sessions persist and refresh correctly through the Keychain, across processes?
6. What does the protocol stack cost in binary size, dependencies and build time?

If the answers to 1 to 3 need more than small, contained patches to atrium, the fallback is
`jacquard` 0.12 (see "Decision gate").

## Out of scope

- Any UI, including in-app login (milestone 3).
- Hosting `airbreather.app`, the `.app` bundle and real custom-scheme delivery (milestone 6).
- Multiple accounts, writing records, moderation, labels.
- Replacing any atrium layer with our own code.

## Findings so far

Checked in the sources:

**atrium**

- `atrium-oauth` 0.2.0 has `default = ["default-client"]`, which pulls in `reqwest` with
  `default-tls`. We need `default-features = false`, which switches `OAuthClientConfig` to the
  variant that takes our own HTTP client.
- Its only tokio use outside tests is `tokio::sync`, which works on any executor. `atrium-xrpc`
  has no tokio dependency, and `atrium-api` needs only `tokio/sync` through its `agent` feature.
- `atrium_xrpc::HttpClient` and `XrpcClient` are `trait_variant::make(Send)`, so their futures must
  be `Send`. The store traits in `atrium-common` are probably the same (not checked: the crate is
  not in the local registry yet).
- `OAuthClient::authorize()` returns the authorization URL and `callback()` takes
  `CallbackParams { code, state, iss }`. They are separate calls joined only by the state store,
  which is what the custom-scheme flow needs.
- `authorize()` rejects a redirect URI that is not in the client metadata. For the loopback flow,
  the port must be chosen before the client is built.
- `callback()` calls `todo!()`, which panics, if the token exchange fails. `authorize()` also has a
  `todo!()` for servers without PAR, but Bluesky requires PAR, so that branch is unreachable in
  practice. The `unimplemented!()` calls in the DPoP and keyset code are for non-EC keys, which we
  do not use.
- `AtprotoLocalhostClientMetadata` (the development client) accepts only `http://127.0.0.1` or
  `http://[::1]` redirect URIs, with any port, and puts the redirect URIs and scopes into the
  `http://localhost?...` client ID query string.
- `AtprotoClientMetadata` (the production client) has no `application_type` field. That only
  matters for the hosted metadata document, which we write by hand. Locally, atrium uses the
  client ID and redirect URIs, and requires `atproto` in the scopes.
- The stored session (`Session { dpop_key, token_set }`) and the pending-login state
  (`InternalStateData`) are both `serde`, so they can be stored as JSON.
- `OAuthSession` refreshes the token when a response carries `DPoP error="invalid_token"`, and the
  DPoP client retries on `use_dpop_nonce`.
- `OAuthSession` implements `XrpcClient` and supports `configure_proxy_header`, so `app.bsky`
  calls can be proxied to the Bluesky AppView through the PDS.
- `atrium-identity` has a DNS-over-HTTPS TXT resolver behind the `doh-handle-resolver` feature
  (`hickory-proto` is used only to parse messages, HTTP goes through our client), plus well-known
  and AppView handle resolvers, and PLC and `did:web` DID resolvers.

**GPUI**

- `Application::with_windowing(WindowingRequest::Headless)` on macOS sets the `Accessory`
  activation policy: no Dock icon or menu bar, but the real macOS platform. So a headless CLI gets
  the real executor, `open_url` and the Keychain.
- The credentials API (`write_credentials`, `read_credentials`, `delete_credentials`) is on `App`,
  not on `AsyncApp`, and `AsyncApp` is not `Send`. A store that atrium calls from `Send` futures
  cannot hold an `AsyncApp`. See step 5.
- `gpui` re-exports its HTTP client crate as `gpui::http_client`.
- `gpui-pre-reqwest-client` 0.3.15, Zed's `reqwest_client` snapshot, is published. It runs
  `reqwest` on its own private tokio runtime.
- The native app build has no tokio today: `reqwest` is in `Cargo.lock` only as a WebAssembly
  dependency of `gpui-kit-assets`. The reqwest client will add tokio, `reqwest` and a TLS stack.
  The app needs an HTTP client for `img()` anyway, but the cost should be measured.

**Scopes**

- Bluesky has published permission sets, including `app.bsky.authFullApp`, used as
  `include:app.bsky.authFullApp?aud=did:web:api.bsky.app%23bsky_appview`
  ([discussion](https://github.com/bluesky-social/atproto/discussions/4437)). Developers reported
  `ScopeMissingError` on proxied calls with permission sets as recently as April 2026, so this
  needs testing, not assuming.

## Design

### Crate and dependencies

Add `crates/airbreather-core` (picked up by the existing `members = ["crates/*"]`).

Workspace dependencies, pinned exactly so they always match the `gpui-pre` that `gpui-kit`
selects. Bumping `gpui-kit` means bumping these together:

```toml
gpui = { package = "gpui-pre", version = "=0.3.15" }
gpui_platform = { package = "gpui-pre-platform", version = "=0.3.15" }
reqwest_client = { package = "gpui-pre-reqwest-client", version = "=0.3.15" }
atrium-api = { version = "0.26.0", default-features = false, features = ["agent", "bluesky"] }
atrium-xrpc = "0.12.4"
atrium-identity = { version = "0.2.0", features = ["doh-handle-resolver"] }
atrium-oauth = { version = "0.2.0", default-features = false }
```

`airbreather-core` depends on `gpui`, not `gpui-kit`, so it does not pull in the component
library. `gpui_platform` and `reqwest_client` are needed only by the CLI binary; whether they sit
behind a `cli` feature or are plain dependencies is decided in step 0 (the app depends on both
anyway). Argument parsing uses `std::env::args`; no `clap`.

### Layout

```
crates/airbreather-core/
  Cargo.toml
  src/lib.rs
  src/http.rs              GPUI HttpClient -> atrium_xrpc::HttpClient adapter
  src/identity.rs          handle and DID resolvers
  src/oauth.rs             client construction (development and production), login flow, scopes
  src/oauth/callback.rs    callback URL -> CallbackParams, shared by every redirect path
  src/oauth/loopback.rs    one-shot listener on 127.0.0.1
  src/store.rs             Keychain session store, in-memory state store, current-account record
  src/model.rs             our own types: Account, Author, Post, TimelinePage
  src/timeline.rs          getTimeline, mapped to model types
  src/bin/airbreather-cli.rs
```

atrium types stay inside these modules. The public API returns only `model` types and our own
error type, so milestone 3 views never see atrium.

### Public API sketch

The shape milestone 3 will call. The spike proves it works; names can change.

```rust
#[derive(Clone)]
pub struct Core { /* Arc'd internals, cheap to clone */ }

impl Core {
    pub fn new(cx: &mut App) -> Self;
    /// Resolves the input, does PAR, returns the URL to open in the browser.
    pub async fn begin_login(&self, input: &str, redirect: Redirect) -> Result<Url>;
    /// Takes the full callback URL, however it arrived.
    pub async fn complete_login(&self, callback_url: &str) -> Result<Account>;
    pub async fn restore(&self) -> Result<Option<Account>>;
    pub async fn timeline(&self, cursor: Option<String>, limit: u8) -> Result<TimelinePage>;
    pub async fn logout(&self) -> Result<()>;
}
```

### Runtime

The CLI is a GPUI application started headless:

```rust
gpui_platform::application()
    .with_windowing(WindowingRequest::Headless)
    .run(|cx| { /* install HTTP client, spawn the command, cx.quit() when done */ })
```

It installs the reqwest client with `cx.set_http_client(...)`, then runs the command as a GPUI
task. atrium futures run on GPUI's background executor if they are `Send`, otherwise on the
foreground executor. Which one works is part of the answer to question 1. The only tokio runtime
in the process is the reqwest client's private one.

### CLI

```
airbreather-cli resolve <handle|did|https-url>     identity and OAuth server discovery only
airbreather-cli login <handle|did|pds-url> [--manual] [--scope <scopes>]
airbreather-cli whoami
airbreather-cli timeline [--limit <n>] [--cursor <cursor>]
airbreather-cli logout                             revoke, then delete from the Keychain
airbreather-cli debug break-access-token           corrupt the stored access token to force a refresh
```

Use a test Bluesky account for all of this, not a main account.

### Test identities

Public accounts with known answers, for `resolve` and later regression checks. Everything here
is public: anyone can resolve a handle to its DID, and the DID document names the PDS. PDS hosts
can change if an account migrates, so these are as checked on 2026-11-30.

| Handle | DID | Handle found by | PDS | Use |
|---|---|---|---|---|
| `mikehadlow.com` | `did:plc:ept4l4zcjaajxvi5gtb6wnhr` | DNS TXT (well-known is a 404) | `https://panthercap.us-east.host.bsky.network` | The developer's main account: `resolve` only, never login |
| `bsky.app` | `did:plc:z72i7hdynmk6r22z27h6tvur` | DNS TXT (well-known is a 404) | `https://puffball.us-east.host.bsky.network` | Custom domain |
| `jay.bsky.team` | `did:plc:oky5czdrnfjpqslsw2a5iclo` | | `https://morel.us-east.host.bsky.network` | Normalisation, as `@Jay.bsky.team` |
| `airbreather-app.bsky.social` | `did:plc:vb6kw7sre4qqcztcongats6c` | | `https://scalycap.us-west.host.bsky.network` | The test account: the only one used for `login` |

All four use `https://bsky.social` as authorization server. Still needed: a `did:web` account.

Cross-check a handle against Bluesky's own resolver with
`curl "https://bsky.social/xrpc/com.atproto.identity.resolveHandle?handle=<handle>"`.

### Redirect flows

Both flows use the development client (`http://localhost?...`) and a loopback redirect URI, since
the production client needs hosted metadata (milestone 6). They differ in how the callback URL
reaches `complete_login`.

- **Loopback (development).** Bind `127.0.0.1:0` first, build the redirect URI from the chosen
  port, then build the client. Open the authorization URL with `cx.open_url`. Accept one HTTP
  request on the listener, answer with a short "You can close this tab" page, and pass the request
  URL to `complete_login`. Plain `std::net::TcpListener` on a background thread; no HTTP server
  dependency. Time out after five minutes.
- **Manual (stands in for the custom scheme).** Same authorization, but nothing listens. The
  browser lands on a "can't connect" page whose address bar holds the callback URL; the user
  pastes it into the terminal, read on a background thread. This exercises the production shape:
  `authorize()` and `callback()` separated in time, joined only by the state store, with the
  callback URL arriving from outside. In the app, the source will be `on_open_urls` instead of
  stdin.

`oauth::callback` parses a callback URL into `CallbackParams` or a typed error. It handles `code`,
`state` and `iss`, the OAuth error response (`error`, `error_description`, for example
`access_denied`), and both `http://127.0.0.1:<port>/?...` and `app.airbreather:/callback?...`
forms. It is unit tested, since all three redirect paths depend on it.

The pending-login state store is in memory. The CLI waits in one process, and the app is running
when macOS delivers the URL. If the app is relaunched mid-login, the login fails with a clear
message and the user starts again; persisting state is not worth it now.

### Session storage

- One Keychain item per account, holding the atrium `Session` as JSON, under a service name such
  as `airbreather.app/session/<did>`.
- One item holding the current account's DID, so `timeline` and `whoami` know whom to restore.
- The CLI uses a different service prefix from the app (for example `airbreather.app/dev-cli/`),
  so the two never share a refresh token. Refresh tokens rotate, and two processes refreshing the
  same session would invalidate each other.

## Steps

Each step ends with something runnable. Commit after each.

### 0. Crate scaffold

Add the crate, workspace dependencies and an empty CLI that starts headless and quits.

Done when: `cargo run -p airbreather-core --bin airbreather-cli` exits cleanly with no Dock icon,
and `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test` pass.

Result (2026-11-30):

- `gpui_platform` and `reqwest_client` are plain dependencies, not behind a `cli` feature.
- The `gpui_platform` workspace entry uses the same features as `gpui-kit`
  (`default-features = false`, `font-kit`, `wayland`, `runtime_shaders`), so the app and the CLI
  share one build of the platform.
- `atrium-identity` and `atrium-oauth` are added to the workspace in the steps that use them:
  cargo warns about unused workspace dependencies.
- `cx.quit()` ends in `[NSApp terminate:]`, which always exits with status 0. The CLI calls
  `std::process::exit(1)` itself on failure.
- No Dock icon: by code reading (`Accessory` is set before `[NSApp run]`), not yet watched.

### 1. HTTP adapter and executor proof

Implement `atrium_xrpc::HttpClient` over `Arc<dyn gpui::http_client::HttpClient>`: convert the
`http::Request<Vec<u8>>` to an `AsyncBody` request, read the response body to a `Vec<u8>`, never
follow redirects silently, and set a `User-Agent` of `Airbreather/<version>`.

Done when: a test call (for example an unauthenticated `com.atproto.server.describeServer` on
`bsky.social`) succeeds from a GPUI task, and we have recorded whether it ran on the background or
foreground executor. This answers most of question 1 before OAuth adds complexity.

Result (2026-11-30): `airbreather-cli debug describe-server [<url>]` succeeds against
`bsky.social`, spawned with `cx.background_spawn`. So atrium's futures over GPUI's HTTP client are
`Send` and run on the background executor.

- `ReqwestClient` follows up to 10 redirects unless the request carries a `RedirectPolicy`
  extension, so the adapter sets `RedirectPolicy::NoFollow` on every request. Checked:
  `http://bsky.social` fails with `xrpc response error: 301`.
- The adapter also sets a 30-second `RequestTimeout` covering the whole exchange.
- The CLI builds the client with `ReqwestClient::proxy_and_user_agent`, which honours proxy
  environment variables and uses Zed's TLS configuration.
- `cargo tree -i tokio`: tokio comes from `gpui-pre-reqwest-client` (its private runtime) and
  `atrium-api`/`atrium-common` (`tokio/sync`). Our code creates no runtime.
- Unit tests in `http.rs` run the adapter against a local listener: body, `User-Agent` and
  response round trip, and a 302 that is returned rather than followed.

### 2. Identity and `resolve`

Build the resolvers: handle by DNS-over-HTTPS TXT then `/.well-known/atproto-did`, DIDs by PLC
directory and `did:web`. Then use atrium-oauth's resolver for protected-resource and
authorization-server metadata.

Done when: `resolve <handle>` prints the DID, PDS and authorization server for a `bsky.social`
handle, a custom-domain handle and a `did:web` account if one is available.

DoH sends handles to a third-party resolver. Acceptable for the spike; revisit before
milestone 6 (system DNS through `res_query` is the alternative).

Result (2026-11-30): `airbreather-cli resolve <handle|did|https-url>` prints the DID, PDS,
authorization server and its OAuth metadata.

- Checked live (see "Test identities"): `mikehadlow.com` and `bsky.app` (custom domains, both
  found by DNS TXT), `@Jay.bsky.team` (leading `@` and capitals are normalised), a `*.bsky.social` handle, a
  `did:plc`, and `https://bsky.social` as a server URL. Every account so far uses `bsky.social` as
  authorization server, with PAR required, `ES256` among the DPoP algorithms and client ID
  metadata documents supported. Advertised scopes: `atproto transition:email
  transition:generic transition:chat.bsky`. The permission sets of question 4 are not listed
  there, so only a login can test them.
- Errors checked: unknown handle, malformed handle, `did:web` with no document, and a URL that is
  neither a PDS nor an authorization server.
- Not checked: a real `did:web` account. The `did:web` path runs (it fetched
  `https://bsky.social/.well-known/did.json`), but no account using it was found.
- `atrium-oauth`'s `OAuthResolver` is in a private module, and its metadata types are not
  exported either. `resolve` therefore repeats the metadata half (about 60 lines in `debug.rs`,
  with the same checks: `resource` matches, exactly one authorization server, `issuer` matches,
  `protected_resources` lists the PDS). Login will use atrium's own copy through
  `OAuthClient::authorize`; this one exists only for the CLI.
- `identity.rs` builds the handle resolver (DoH TXT through Cloudflare, then well-known) and the
  DID resolver (PLC directory, `did:web`), ready for `OAuthResolverConfig` in step 3.
- New crates: `atrium-identity`, `hickory-proto`, `enum-as-inner`.

### 3. Loopback login

`login <handle>` with the development client, an in-memory session store for now, and a starting
scope of `atproto transition:generic`. That scope is a control: it separates OAuth plumbing
problems from scope problems. It is not what we ship.

Also try the input forms `authorize()` accepts: a handle, a DID, and a PDS or entryway URL
(`https://bsky.social`).

Done when: login completes, the session's DID matches the account, and a cancelled consent
(`access_denied`) produces a clear error rather than a hang or panic.

Result (2026-11-30): `airbreather-cli login <handle|did|https-url>` logs in through the browser
with the development client and scope `atproto transition:generic`. The session is held in memory
and ends with the process.

- Checked live with the test account, each run ending with an authenticated
  `com.atproto.server.getSession` on the PDS that returned the expected DID and handle:
  - `@airbreather-app.bsky.social` (handle), `did:plc:vb6kw7sre4qqcztcongats6c` (DID),
    `https://bsky.social` (entryway) and `https://scalycap.us-west.host.bsky.network` (the PDS).
  - Granted scope `atproto transition:generic`. The access token lasts one hour.
  - Cancelled consent: Bluesky redirects with `error=access_denied` and
    `error_description=The user rejected the request`. The CLI prints "login was cancelled in
    the browser (The user rejected the request)" and exits 1. The pending state is deleted.
- `authorize()` and `callback()` run inside `background_spawn`, so their futures are `Send`. No
  tokio runtime in our code, and no atrium change, so question 1 holds for OAuth too.
- The `todo!()` in `callback()` (`oauth_client.rs:300`) was not reached by any real login. It is
  reached by every failed token exchange: `debug failed-exchange <input>` authorizes, then
  completes with the real `state` and `iss` and a made-up code, with no browser. It panics with
  "not yet implemented", and the server's error (`invalid_grant`) is lost. `Login::complete`
  wraps `callback()` in `catch_unwind` and returns an error instead. That containment depends
  on `panic = "unwind"`, which is the default.
  - Timeout: with the consent page left untouched, the CLI printed "timed out after 300 seconds
    waiting for the browser to return" and exited 1, five minutes after it started. The
    `loopback::tests::times_out` unit test covers the listener with a short timeout.
- Structure:
  - `oauth::Login` holds one attempt: `development(http, redirect_uri, scope)`, then
    `authorize(input)` returns the URL and `complete(callback_url)` returns a `model::Account`.
    The CLI binds `oauth::loopback::Loopback` first, then builds the client from its redirect
    URI (`http://127.0.0.1:<port>/callback`). It opens the browser with `cx.open_url` from the
    foreground, and runs `authorize` and `complete` on the background executor.
  - The listener runs on its own thread, with one thread per connection, so a browser's idle
    speculative connection cannot hold up the real callback. Other paths get a 404. It times
    out after five minutes, and dropping the future stops it.
  - The callback parser (`oauth/callback.rs`), planned for step 4, was built here, with unit
    tests for the loopback and `app.airbreather:/callback` forms, server errors, missing and
    repeated parameters, and URLs that are not this login's redirect URI.
- Learned from the sources and the runs:
  - The client metadata's scopes and the authorization request's scopes are separate.
    `AuthorizeOptions::default()` asks for `atproto` alone, so `Login` passes its scopes to both.
  - The development client ID contains the redirect URI, port included, and atrium sends the
    client ID on refresh. A new process will choose a new port, so step 5 must store the
    redirect URI with the session and rebuild the same client to refresh it. Refreshing needs no
    listener.
  - `exchange_code` sends `redirect_uris[0]`, not the redirect URI the login used. That only
    matters with several redirect URIs, and we register one.
  - `DpopClient::new` checks the key against `token_endpoint_auth_signing_alg_values_supported`,
    not `dpop_signing_alg_values_supported`. `bsky.social` lists `ES256` in both. A server that
    did not would fail at login.
  - `OAuthResolver::new` swaps the two metadata caches' configs. That is harmless while both are
    the defaults.
  - atrium's state store has no listing, so `debug failed-exchange` uses a small recording
    store. `Login` is generic over the state store for that reason only.
- New crates (18): `atrium-oauth`, the JOSE crates (`jose-jwk`, `jose-jwa`, `jose-b64`) and the
  RustCrypto P-256 stack (`p256`, `ecdsa`, `elliptic-curve`, `crypto-bigint`, `der`, `sec1`,
  `rfc6979` and their helpers). `dashmap`, `chrono` and `serde_html_form` were already in the
  tree. `url` is now a direct dependency, but it was already there too.

### Decision gate

Stop after step 3 and judge atrium. Continue with atrium if questions 1 and 2 are answered with at
most small fixes. Small means patches we could carry in a fork with `[patch.crates-io]` and offer
upstream, such as replacing the `todo!()` in `callback()` with an error.

Switch to the `jacquard` fallback if atrium needs a tokio runtime in our code, needs structural
changes to work as a native public client, or turns out to be unmaintained with several
problems like the `todo!()`. Check upstream activity and open issues at this point. Record the
decision and its reasons in `PLAN.md` either way.

Result (2026-11-30): continue with atrium. Questions 1 and 2 (loopback half) needed no fixes.
The `todo!()` is contained in our code and will be fixed in a `[patch.crates-io]` fork; three
latent defects are recorded but not patched. Evidence and upstream activity are in `PLAN.md`
under "Protocol library", "Decision gate".

### 4. Manual callback flow

Add `--manual` and the shared callback parser with its unit tests.

Done when: login completes by pasting the callback URL, a pasted URL with the wrong `state` is
rejected, and the parser tests cover the custom-scheme form.

### 5. Keychain session store

Implement the `SessionStore` on the Keychain. Because the store's futures must be `Send` and
`AsyncApp` is not, pick one of these, in order of preference:

1. Call the Keychain functions in `gpui-pre-apple` directly on the background executor, if they
   are public (the macOS platform calls `keychain::write_credentials` and friends there).
2. Run a small foreground task that owns the `App` access and serves store requests over a
   channel.
3. Call Security.framework through a small crate such as `security-framework`. Least preferred,
   since GPUI already has this code.

Add `whoami` and `logout` (revoke with `OAuthClient::revoke`, then delete the items).

Unsigned binaries that change on every rebuild can trigger a Keychain access prompt each time.
If that makes development painful, add a development-only file store (a `0600` JSON file under
`~/Library/Application Support/Airbreather/dev/`) behind a flag, and keep the Keychain store as
the default.

Done when: after `login`, a new process can run `whoami`, and `logout` leaves no Airbreather items
in Keychain Access.

### 6. Timeline

Wrap the restored `OAuthSession` in an atrium `Agent`, set the proxy header to
`did:web:api.bsky.app#bsky_appview`, call `app.bsky.feed.getTimeline`, and map the result into
`model` types: author handle and display name, text, created time, `at://` URI, reply, repost and
like counts, and whether the item is a repost or reply. Print one compact block per post and the
cursor.

Done when: `timeline --limit 20` prints the home timeline in a fresh process, `--cursor` returns
the next page, and a unit test covers the mapping from a recorded response (saved as a fixture
with personal data removed).

### 7. Refresh and rotation

Use `debug break-access-token`, then run `timeline`. atrium should get `invalid_token`, refresh,
retry, and write the rotated token set back through the store.

Done when: the timeline prints after the forced refresh, the Keychain item contains the new
refresh token, and a second fresh process still works. If atrium does not write the refreshed
session back through the store, that is a blocking finding.

### 8. Scopes

With the plumbing working, test candidate scope strings through `login --scope`, and check each
against `getTimeline` and the consent screen text:

| Candidate | Scope |
|---|---|
| Control | `atproto transition:generic` |
| Permission set | `atproto include:app.bsky.authFullApp?aud=did:web:api.bsky.app%23bsky_appview blob:image/* blob:video/*` |
| Explicit, minimal | `atproto rpc:app.bsky.feed.getTimeline?aud=did:web:api.bsky.app%23bsky_appview` |

Things to watch:

- The development client puts the scope into the `client_id` query string as well as the PAR
  request, so `%23` may end up double-encoded. Check what the authorization server receives.
- Whether the `aud` in the scope must match the proxy header exactly, with or without the
  `#bsky_appview` fragment. This is where the reported `ScopeMissingError` came from.
- Whether a permission set works at all with the `http://localhost` client.

Done when: an initial scope string for milestones 3 to 5 is chosen and recorded in `PLAN.md`,
with what was tried and why. Prefer the permission set if it works, since an explicit list for a
full client runs to about a hundred entries. Reporting
(`rpc:com.atproto.moderation.createReport?aud=*`) and chat are added when those features land.

### 9. Production client shape (offline)

Without hosting anything:

- Add a unit test that builds `AtprotoClientMetadata` with the production values
  (`client_id = https://airbreather.app/oauth-client-metadata.json`,
  `redirect_uris = ["app.airbreather:/callback"]`, `token_endpoint_auth_method = none`, the chosen
  scopes), converts it, and checks that `authorize()` would accept the custom-scheme redirect URI.
- Draft the hosted metadata document, including `"application_type": "native"`, `client_name`,
  `client_uri`, `dpop_bound_access_tokens` and the scope, and keep it in the repository (for
  example `site/oauth-client-metadata.json`) for milestone 6.

Done when: the test passes and the draft document is committed.

### 10. Measure and write up

Measure the CLI release binary size, the number of crates added to `Cargo.lock`, and the change in
clean debug and release build times for the workspace, against the baseline in `PLAN.md`.

Update `PLAN.md`:

- Protocol library: status from "subject to the milestone 2 spike" to confirmed (or the fallback
  taken), with the open points answered.
- OAuth: the chosen scope string, the Keychain layout, and any atrium patches being carried.
- Milestone 2 marked done, and anything learnt that changes milestone 3.

## Exit criteria

- From an empty Keychain: `login` (loopback) then `timeline` prints the home timeline, and a new
  process prints it again without logging in.
- `login --manual` works.
- A forced refresh works and is persisted. `logout` revokes and cleans up.
- Our code creates no tokio runtime, and how atrium's futures are driven is documented.
- No panics on the expected failure paths: cancelled consent, wrong `state`, network errors,
  revoked session.
- Unit tests for callback parsing, model mapping and production metadata. `cargo fmt`,
  `cargo clippy -D warnings` and `cargo test` pass.
- The answers to the six questions, and the measurements, are recorded in `PLAN.md`.

## Risks

| Risk | Mitigation |
|---|---|
| `callback()` panics through `todo!()` on a failed exchange | Patch in a fork with `[patch.crates-io]`, offer upstream. Until then, treat a failed exchange as fatal in the CLI. |
| atrium-oauth is lightly maintained | Check activity at the decision gate. Carrying a few patches is acceptable; structural work means `jacquard`. |
| Store traits require `Send` futures; GPUI's Keychain API is reached through the non-`Send` `App` | Step 5 options. |
| Permission sets fail with proxied AppView calls | Fall back to an explicit scope list and recheck before milestone 6. |
| Keychain prompts on every rebuild of the unsigned CLI | Development-only file store behind a flag. |
| Rotating refresh tokens shared by two processes | Separate Keychain service names for the CLI and the app. |
| The reqwest client adds a tokio runtime, TLS and noticeable size | Measured in step 10. It is needed for images anyway; if it is too heavy, a smaller `HttpClient` implementation becomes a later task. |
| Two-week session limit for public clients | Cannot be tested in the spike. Milestone 3's re-login must keep UI state, as `PLAN.md` already says. |
