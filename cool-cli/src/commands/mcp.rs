//! `cool mcp` and `cool mcp token …` — entry, flags, and token management.

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Args, Subcommand};

use crate::mcp::{self, auth::Tokens, oauth::Pairing};

use super::GlobalOpts;

#[derive(Args, Debug)]
pub struct McpArgs {
    #[command(subcommand)]
    pub sub: Option<McpSub>,

    /// Serve over HTTP instead of stdio (for remote AI clients via a tunnel).
    /// Defaults: bind 127.0.0.1:8765, public_base derived from bind.
    #[arg(long)]
    pub http: bool,

    /// Bind address. Only valid with --http. Default 127.0.0.1:8765.
    #[arg(long, value_name = "SOCKETADDR")]
    pub bind: Option<String>,

    /// Public-facing base URL (e.g. https://<tunnel>.trycloudflare.com).
    /// Only valid with --http. Defaults to http://<bind> — almost always
    /// wrong for remote use. Set this whenever the server is fronted by a
    /// reverse proxy or tunnel: file URLs and OAuth metadata depend on it.
    #[arg(long, value_name = "URL")]
    pub public_base: Option<String>,

    /// Disable bearer-token gate and the OAuth shim. Loopback / dev only.
    #[arg(long)]
    pub no_auth: bool,

    /// TTL (seconds) for file-URL tokens returned by `files_fetch` in HTTP mode.
    #[arg(long, default_value_t = 3600)]
    pub file_ttl_secs: u64,
}

#[derive(Subcommand, Debug)]
pub enum McpSub {
    /// Manage bearer tokens used by the HTTP transport's auth gate.
    Token(TokenArgs),
    /// Show / rotate / clear the pairing code consumed by the OAuth consent page.
    Pairing(PairingArgs),
}

#[derive(Args, Debug)]
pub struct PairingArgs {
    #[command(subcommand)]
    pub sub: PairingSub,
}

#[derive(Subcommand, Debug)]
pub enum PairingSub {
    /// Print the current pairing code (creates one if absent).
    Show,
    /// Generate a new pairing code, invalidating the old one.
    Rotate,
    /// Delete the pairing code — future OAuth attempts fail until `rotate`.
    Clear,
}

#[derive(Args, Debug)]
pub struct TokenArgs {
    #[command(subcommand)]
    pub sub: TokenSub,
}

#[derive(Subcommand, Debug)]
pub enum TokenSub {
    /// List bearer tokens (only prefixes shown — full values were displayed at mint time).
    List,
    /// Mint a new bearer token and print it once.
    New {
        /// Human-readable tag for the token (e.g. "vscode-laptop").
        #[arg(long, default_value = "manual")]
        label: String,
    },
    /// Revoke every token whose value starts with the given prefix.
    Revoke {
        /// Prefix (>= 4 chars) of the token to revoke.
        prefix: String,
    },
}

pub async fn run(args: McpArgs, _opts: &GlobalOpts) -> Result<()> {
    match args.sub {
        Some(McpSub::Token(t)) => run_token(t).await,
        Some(McpSub::Pairing(p)) => run_pairing(p).await,
        None if args.http => {
            let bind: SocketAddr = args
                .bind
                .as_deref()
                .unwrap_or("127.0.0.1:8765")
                .parse()
                .context("--bind must be a SocketAddr like 127.0.0.1:8765")?;
            mcp::serve_http(mcp::HttpServeOpts {
                bind,
                public_base: args.public_base,
                no_auth: args.no_auth,
                ttl: Duration::from_secs(args.file_ttl_secs),
            })
            .await
        }
        None => {
            if args.bind.is_some() || args.public_base.is_some() || args.no_auth {
                anyhow::bail!(
                    "--bind / --public-base / --no-auth are only valid with --http"
                );
            }
            mcp::serve_stdio().await
        }
    }
}

async fn run_token(args: TokenArgs) -> Result<()> {
    let path = cool_api::paths::mcp_tokens_path();
    let tokens = Tokens::open(path.clone())
        .with_context(|| format!("open token store {}", path.display()))?;

    match args.sub {
        TokenSub::List => {
            let all = tokens.list().await;
            if all.is_empty() {
                println!("(no tokens — run `cool mcp token new` to mint one)");
                return Ok(());
            }
            println!("{:<10}  {:<20}  {}", "PREFIX", "LABEL", "ISSUED (unix)");
            for e in all {
                println!("{:<10}  {:<20}  {}", e.prefix(), e.label, e.issued_at);
            }
        }
        TokenSub::New { label } => {
            let entry = tokens.insert(label).await?;
            println!(
                "Bearer token (paste into AI client's Authorization header; shown once):"
            );
            println!();
            println!("  {}", entry.token);
            println!();
            println!(
                "Use as: Authorization: Bearer {}",
                entry.token
            );
        }
        TokenSub::Revoke { prefix } => {
            if prefix.len() < 4 {
                anyhow::bail!("prefix must be at least 4 characters");
            }
            let n = tokens.revoke(&prefix).await?;
            println!("Revoked {n} token(s) matching prefix {prefix:?}");
        }
    }
    Ok(())
}

async fn run_pairing(args: PairingArgs) -> Result<()> {
    let path = cool_api::paths::mcp_pairing_path();
    let pairing = Pairing::open(path.clone())
        .with_context(|| format!("open pairing file {}", path.display()))?;

    match args.sub {
        PairingSub::Show => {
            let code = pairing.ensure()?;
            println!("{code}");
        }
        PairingSub::Rotate => {
            let code = pairing.rotate()?;
            println!("New pairing code:");
            println!();
            println!("    {code}");
            println!();
            println!("Paste this into the AI client's consent page when authorizing.");
            println!("Existing bearer tokens are unaffected; only future pairings change.");
        }
        PairingSub::Clear => {
            pairing.clear()?;
            println!("Pairing cleared — `cool mcp pairing rotate` to enable pairing again.");
        }
    }
    Ok(())
}
