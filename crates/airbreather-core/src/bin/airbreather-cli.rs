//! Headless command-line driver for `airbreather-core`.

use std::process::exit;
use std::sync::Arc;

use airbreather_core::{USER_AGENT, debug};
use anyhow::Result;
use gpui::http_client::read_proxy_from_env;
use gpui::{App, AppContext as _, Task, WindowingRequest};
use reqwest_client::ReqwestClient;

const USAGE: &str = "\
usage: airbreather-cli <command>

commands:
  resolve <handle|did|https-url>          identity and OAuth server discovery only
  debug describe-server [<service-url>]   call describeServer (default https://bsky.social)
  help                                    show this message";

enum Command {
    Resolve { input: String },
    DescribeServer { service: String },
}

impl Command {
    /// Returns `Ok(None)` when the user asked for help.
    fn parse(args: &[String]) -> Result<Option<Self>, String> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args.as_slice() {
            [] | ["help" | "-h" | "--help"] => Ok(None),
            ["resolve", input] => Ok(Some(Self::Resolve {
                input: (*input).into(),
            })),
            ["debug", "describe-server"] => Ok(Some(Self::DescribeServer {
                service: "https://bsky.social".into(),
            })),
            ["debug", "describe-server", service] => Ok(Some(Self::DescribeServer {
                service: (*service).into(),
            })),
            _ => Err(format!("unknown command: {}", args.join(" "))),
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match Command::parse(&args) {
        Ok(Some(command)) => command,
        Ok(None) => {
            println!("{USAGE}");
            return;
        }
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            exit(2);
        }
    };

    gpui_platform::application()
        .with_windowing(WindowingRequest::Headless)
        .run(move |cx: &mut App| {
            let http = ReqwestClient::proxy_and_user_agent(read_proxy_from_env(), USER_AGENT)
                .expect("failed to build the HTTP client");
            cx.set_http_client(Arc::new(http));

            let task = run(command, cx);
            cx.spawn(async move |cx| match task.await {
                Ok(()) => cx.update(|cx| cx.quit()),
                Err(error) => {
                    eprintln!("error: {error:#}");
                    // `quit` always exits with status 0.
                    exit(1);
                }
            })
            .detach();
        });
}

fn run(command: Command, cx: &mut App) -> Task<Result<()>> {
    match command {
        Command::Resolve { input } => {
            let http = cx.http_client();
            cx.background_spawn(async move {
                let resolution = debug::resolve(http, &input).await?;
                let server = &resolution.authorization_server;
                println!("input:                {input}");
                println!(
                    "did:                  {}",
                    resolution
                        .did
                        .as_deref()
                        .unwrap_or("(server URL, no account)")
                );
                println!("pds:                  {}", resolution.pds);
                println!("authorization server: {}", server.issuer);
                println!("authorize endpoint:   {}", server.authorization_endpoint);
                println!(
                    "par endpoint:         {}",
                    server
                        .pushed_authorization_request_endpoint
                        .as_deref()
                        .unwrap_or("(none)")
                );
                println!(
                    "par required:         {}",
                    server
                        .require_pushed_authorization_requests
                        .unwrap_or(false)
                );
                println!(
                    "dpop algorithms:      {}",
                    server.dpop_signing_alg_values_supported.join(" ")
                );
                println!(
                    "client id documents:  {}",
                    server
                        .client_id_metadata_document_supported
                        .unwrap_or(false)
                );
                println!(
                    "scopes:               {}",
                    server.scopes_supported.join(" ")
                );
                Ok(())
            })
        }
        Command::DescribeServer { service } => {
            let http = cx.http_client();
            // The background executor requires a `Send` future: compiling this proves atrium's
            // futures, over GPUI's HTTP client, are `Send`.
            cx.background_spawn(async move {
                let description = debug::describe_server(http, &service).await?;
                println!("service:              {service}");
                println!("did:                  {}", description.did);
                println!(
                    "user domains:         {}",
                    description.available_user_domains.join(", ")
                );
                println!("invite code required: {}", description.invite_code_required);
                Ok(())
            })
        }
    }
}
