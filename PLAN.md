# Airbreather plan

A lightweight, fast macOS client for Bluesky and the AT Protocol, built in Rust with GPUI.
It is aimed at developers and power users: keyboard-first with Vim-style navigation, a Zed-like
look, and (later) AT Protocol tooling alongside the social client.

Last updated: 2026-11-30. Crate versions and ecosystem facts below were checked on that date.

## Decisions

- Open source under the MIT licence, in a public repository.
- Apple Silicon only. Minimum macOS 15, which is the floor GPUI Kit documents.
- `airbreather.app` is the website, the Bluesky handle and the OAuth client domain.

## Principles

1. **Keyboard first.** Every feature is a GPUI action, bound in a key context and reachable from
   the command palette. The mouse works, but nothing requires it.
2. **Lightweight and fast.** Virtualised lists, no network or image decoding on the main thread,
   bounded caches, minimal dependency features. Budgets for start-up time, memory and scroll
   performance are set from measurements, then enforced.
3. **Protocol-general core.** The core talks AT Protocol (XRPC, records, identity), with Bluesky
   as the first application on top, so that tools for other lexicons can be added later.
4. **Built to distribute.** Signed, notarised, with a production OAuth client on `airbreather.app`.

## Stack

| Area | Choice | Notes |
|---|---|---|
| UI framework | `gpui-kit` 0.12.0, pinned exactly | One dependency that brings `gpui-component`, `gpui-base` and `gpui-pre` 0.3.15, an unmodified crates.io snapshot of Zed's GPUI. The official `gpui` crate is still 0.2.2 (October 2025); Zed is moving GPUI to `zed-industries/gpui` with a new release announced but not yet published. Expect a migration when it lands. |
| AT Protocol | atrium (`atrium-api`, `atrium-xrpc`, `atrium-identity`, `atrium-oauth`) behind an internal crate | See "Protocol library" below. |
| HTTP | GPUI's `HttpClient`, installed on the app | GPUI loads remote images through it, so the app needs one whatever the protocol library is. |
| Toolchain | Rust 1.100.1, pinned in `rust-toolchain.toml` | `Cargo.lock` committed. |

## Baseline measurements

Milestone 1 scaffold, an empty window, on an Apple Silicon Mac (2026-11-30):

| Measure | Value |
|---|---|
| Release binary (default release profile, not stripped) | 21.4 MB |
| Resident memory after 6 seconds, release build | about 99 MB |
| Clean debug build | 1m 12s |
| Clean release build | 1m 04s |

Everything added later is judged against these.

## Architecture

A Cargo workspace. `crates/airbreather` is the GPUI application: shell, views, theme, actions
and keymap. `crates/airbreather-core`, added at milestone 2, is the internal protocol library:
sessions, OAuth, XRPC, models and caching. More crates are added only when something forces it.

## Protocol library

Status: decided on 2026-11-30. The milestone 2 decision gate, after step 3, confirmed atrium the
same day (see "Decision gate" below). The spike continues to its end before the status becomes
final.

The question was whether to build a purpose-built AT Protocol library that fits GPUI, rather
than adopt `jacquard` or atrium wholesale. The library is not a goal in its own right: the aim
is maximum flexibility later and minimal development friction now, so it stays internal.

### Findings

Checked in the crate sources:

- GPUI owns HTTP. `App::http_client()` returns an `Arc<dyn HttpClient>`, the default is a null
  client, and `img()` fetches remote images through it. The published implementation is
  `gpui-pre-reqwest-client`, which is built on `reqwest` and therefore tokio.
- GPUI already provides the platform pieces OAuth needs: Keychain storage
  (`write_credentials`, `read_credentials`, `delete_credentials`), `on_open_urls` for
  custom-scheme callbacks, and `open_url` to launch the browser.
- atrium is transport-agnostic. `atrium_xrpc::HttpClient` is one method taking and returning
  plain `http` requests and responses. `atrium-xrpc` has no tokio dependency, `atrium-api` makes
  it optional, and `atrium-oauth` uses only `tokio::sync`. `atrium-oauth` exposes `authorize()`
  and `callback()` separately, takes pluggable session and state stores, and accepts arbitrary
  scope strings.
- `jacquard`, `jacquard-oauth` and `jacquard-identity` depend on `reqwest` unconditionally.

### What a fully purpose-built library contains

| Layer | Size | Specific to GPUI? |
|---|---|---|
| GPUI integration: transport, executor, Keychain session store, URL callback, view models | Small | Yes |
| XRPC client | Small | No |
| Identity: handle and DID resolution, PDS discovery | Small to medium | No |
| Rich text, moderation and labels | Medium | No |
| OAuth: PAR, PKCE, DPoP, nonce handling, token refresh | About 3,400 lines in `atrium-oauth`; security-critical | No |
| Lexicon types | About 30,000 lines in `atrium-api`, mostly generated; needs a code generator | No |
| Repository tooling: CBOR, CAR, MST, firehose | Medium to large | No |

### Decision

Own the GPUI-specific layer, and reuse atrium underneath it:

1. `airbreather-core` is the purpose-built library, internal to this repository. It runs on
   GPUI's executor and HTTP client, stores sessions in the Keychain, and exposes cheap-to-clone
   models to the views.
2. Underneath, it uses atrium's transport-agnostic crates for types, XRPC, identity and OAuth.
3. atrium types stay inside `airbreather-core`. The views depend only on our own models, so any
   layer can be replaced without touching the UI.
4. An atrium layer is replaced with our own code only when there is a measured or practical
   reason. OAuth is replaced last, if ever.

If the spike shows atrium cannot work this way, `jacquard` 0.12 is the fallback.

### Decision gate (2026-11-30)

Decision: continue with atrium. Evidence from milestone 2 steps 0 to 3 (details in
`plans/milestone-2-headless-auth-spike.md`):

- atrium runs on GPUI's background executor with HTTP through GPUI's client, and our code
  creates no tokio runtime. This holds for OAuth: `authorize()` and `callback()` futures are
  `Send`. No atrium change was needed.
- `atrium-oauth` works as a native public client for the development loopback flow. Login by
  handle, DID, entryway URL and PDS URL all succeed against `bsky.social`, and a cancelled
  consent fails cleanly. No atrium change was needed.
- Defects found, all small and local:
  1. `OAuthClient::callback` calls `todo!()` on any failed token exchange, losing the server's
     error. Contained in `airbreather-core` with `catch_unwind`. To be fixed in a fork carried
     with `[patch.crates-io]` and offered upstream.
  2. `exchange_code` sends the first registered redirect URI, not the one the login used.
     Harmless with one redirect URI.
  3. `DpopClient::new` checks the DPoP key against `token_endpoint_auth_signing_alg_values_supported`
     instead of `dpop_signing_alg_values_supported`. Harmless on `bsky.social`.
  4. `OAuthResolver::new` swaps the two metadata caches' configs. Harmless with defaults.
- Upstream: atrium released on 2026-10-27, mostly lexicon work by one main maintainer.
  `atrium-oauth` has had no substantive change since November 2024, and none of its 20 open
  issues concern OAuth. Outside pull requests are merged, some after months. Lightly maintained,
  but nothing found needs structural work.
- Not chosen: `jacquard` 0.12.2 (released 2026-09-05) is more active, but depends on `reqwest`
  unconditionally, so it would bring a second HTTP stack beside GPUI's, and is MPL-2.0.

Still open in milestone 2:

- The production custom-scheme flow: proven only in parts (separate `authorize()` and
  `callback()`, a parser for `app.airbreather:/callback`). Steps 4 and 9 complete it.
- Refresh and rotation written back through the session store (step 7). A failure there is
  blocking and would reopen this decision.
- Whether Bluesky publishes permission sets that cover a full client, or scopes must be listed
  individually (step 8).

## OAuth

Airbreather is a public native OAuth client.

- **Production client:** `client_id` is `https://airbreather.app/oauth-client-metadata.json`.
  The redirect URI is `app.airbreather:/callback` (the spec requires the custom scheme to be the
  `client_id` hostname reversed), registered as a URL scheme in the `.app` bundle.
- **Development client:** the spec's `http://localhost` client with a loopback redirect. No
  hosting or bundle needed.
- **Sessions:** public clients are limited to two-week sessions, so re-login must be quick and
  must not lose UI state.
- **Scopes:** use granular permissions (`repo:`, `rpc:`, `blob:`, permission sets via `include:`)
  rather than `transition:generic`. Start with what the client needs, and use the documented
  scope-upgrade flow when AT Protocol tools need broader access.
- **Storage:** tokens and the DPoP key go in the macOS Keychain, through GPUI's credentials API.

## Keyboard model (draft)

A starting point, to be refined in milestone 3. Bindings live in a keymap that users can
eventually override.

| Keys | Action |
|---|---|
| `j` / `k` | Next / previous item |
| `g g` / `G` | Top / bottom |
| `ctrl-d` / `ctrl-u` | Half page down / up |
| `enter` or `l` | Open the selected item (thread, profile, link) |
| `h` or `esc` | Back |
| `g t`, `g n`, `g p` | Go to timeline, notifications, own profile |
| `:` or `cmd-shift-p` | Command palette |
| `/` | Search |
| `c`, `r` | Compose, reply |
| `y y` | Copy the `at://` URI of the selected item |

## Milestones

1. **Scaffold.** Done. Workspace, pinned toolchain and dependencies, a window that opens, CI
   workflow (fmt, clippy, tests), licence.
2. **Headless auth spike.** A CLI in `airbreather-core` that logs in, persists the session and
   prints the timeline. It must prove both the loopback flow (development) and the manual
   callback flow that the production custom-scheme redirect will use, settle the initial scope
   string, and confirm the atrium decision.
3. **Shell and read-only timeline.** App shell, theme tokens, action and keymap layer, command
   palette, in-app login, virtualised timeline with rich text, avatars, pagination and refresh.
   Vim navigation works from the first view.
4. **Navigation.** Threads, profiles, notifications, image embeds, quote posts, link cards,
   back/forward history. First developer touches: copy `at://` URI, view the raw record.
5. **Writing.** Compose and reply with facet detection, like, repost, follow, optimistic updates.
6. **Distribution.** `airbreather.app` site with client metadata and handle verification,
   production OAuth client, `.app` bundle, signing, notarisation, update mechanism, content
   labels and moderation handling. First public release.
7. **AT Protocol tools.** Record and repository browser, lexicon-aware inspection, identity
   lookup, and whatever else proves useful by then.

Later candidates: multiple accounts, custom feeds, search, DMs, live updates, local cache.

## To verify

- `gpui-component` theming is flexible enough for a Zed-like look (milestone 3).

## Open decisions


- Bundle identifier (the URL scheme is fixed as `app.airbreather`).
- Hosting for `airbreather.app`.
