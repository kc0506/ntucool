//! Tiny single-owner OAuth 2.1 + PKCE shim — enough to satisfy Claude.ai
//! custom connectors and ChatGPT (which mandates OAuth 2.1 + DCR).
//!
//! Design: this isn't a "real" IdP. There's no user database, no scope model,
//! no multi-tenancy. The single check is "did the requester paste the pairing
//! code we printed to the owner's terminal" — proof of possession of the host.
//! On success we mint an opaque bearer into [`super::auth::Tokens`].
//!
//! Endpoints:
//!   GET  /.well-known/oauth-protected-resource    RFC 9728
//!   GET  /.well-known/oauth-authorization-server  RFC 8414
//!   POST /register                                 RFC 7591 DCR (accept-any)
//!   GET  /authorize                                consent HTML form
//!   POST /authorize/confirm                        verify pairing → 302 with code
//!   POST /token                                    PKCE S256 → bearer

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use axum::{
    extract::{Form, Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Json, Router,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::auth::{self, Tokens};

const AUTHZ_CODE_TTL: Duration = Duration::from_secs(5 * 60);

// ── public state, plumbed into router ────────────────────────────────────────

#[derive(Clone)]
pub struct OAuthState {
    pub public_base: String,
    pub tokens: Tokens,
    pub pairing: Pairing,
    pub authz_codes: Arc<Mutex<HashMap<String, AuthzCodeEntry>>>,
}

/// Disk-backed pairing code — single-line file at `mcp_pairing_path`. Persists
/// across server restarts (so a headless `cool mcp` can be paired later via
/// `cool mcp pairing show` over ssh) but is rotatable on demand.
#[derive(Clone)]
pub struct Pairing {
    path: PathBuf,
}

impl Pairing {
    pub fn open(path: PathBuf) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        Ok(Self { path })
    }

    /// Read the current code, or `None` if the file is missing/empty.
    pub fn read(&self) -> Result<Option<String>> {
        if !self.path.exists() {
            return Ok(None);
        }
        let s = std::fs::read_to_string(&self.path)
            .with_context(|| format!("read {}", self.path.display()))?;
        let trimmed = s.trim().to_string();
        Ok(if trimmed.is_empty() { None } else { Some(trimmed) })
    }

    /// Generate a new code, write it, return it. Replaces any existing code.
    pub fn rotate(&self) -> Result<String> {
        let code = mint_pairing();
        write_atomic(&self.path, &code)?;
        Ok(code)
    }

    /// Read existing code; if none, generate and persist one.
    pub fn ensure(&self) -> Result<String> {
        match self.read()? {
            Some(c) => Ok(c),
            None => self.rotate(),
        }
    }

    /// Remove the pairing file — subsequent `/authorize/confirm` calls fail
    /// until `rotate()` (or `ensure()`) creates a new one.
    pub fn clear(&self) -> Result<()> {
        if self.path.exists() {
            std::fs::remove_file(&self.path)
                .with_context(|| format!("remove {}", self.path.display()))?;
        }
        Ok(())
    }

    fn matches(&self, presented: &str) -> bool {
        match self.read() {
            Ok(Some(c)) => constant_time_eq(c.as_bytes(), presented.trim().as_bytes()),
            _ => false,
        }
    }
}

fn write_atomic(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create {}", parent.display()))?;
    }
    let tmp = path.with_extension("txt.tmp");
    std::fs::write(&tmp, content).with_context(|| format!("write {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)
        .with_context(|| format!("rename {} → {}", tmp.display(), path.display()))?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct AuthzCodeEntry {
    redirect_uri: String,
    code_challenge: String,
    issued_at: Instant,
}

pub fn router(state: OAuthState) -> Router {
    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(prm_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(as_metadata),
        )
        .route("/register", post(register))
        .route("/authorize", get(authorize_form))
        .route("/authorize/confirm", post(authorize_confirm))
        .route("/token", post(token_exchange))
        .with_state(state)
}

// ── discovery docs ───────────────────────────────────────────────────────────

#[derive(Serialize)]
struct PrmDoc {
    resource: String,
    authorization_servers: Vec<String>,
    scopes_supported: Vec<&'static str>,
    bearer_methods_supported: Vec<&'static str>,
}

async fn prm_metadata(State(s): State<OAuthState>) -> Json<PrmDoc> {
    let base = s.public_base.trim_end_matches('/').to_string();
    Json(PrmDoc {
        resource: base.clone(),
        authorization_servers: vec![base],
        scopes_supported: vec!["mcp"],
        bearer_methods_supported: vec!["header"],
    })
}

#[derive(Serialize)]
struct AsDoc {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: String,
    response_types_supported: Vec<&'static str>,
    grant_types_supported: Vec<&'static str>,
    code_challenge_methods_supported: Vec<&'static str>,
    token_endpoint_auth_methods_supported: Vec<&'static str>,
    scopes_supported: Vec<&'static str>,
}

async fn as_metadata(State(s): State<OAuthState>) -> Json<AsDoc> {
    let base = s.public_base.trim_end_matches('/').to_string();
    Json(AsDoc {
        issuer: base.clone(),
        authorization_endpoint: format!("{base}/authorize"),
        token_endpoint: format!("{base}/token"),
        registration_endpoint: format!("{base}/register"),
        response_types_supported: vec!["code"],
        grant_types_supported: vec!["authorization_code"],
        code_challenge_methods_supported: vec!["S256"],
        token_endpoint_auth_methods_supported: vec!["none"],
        scopes_supported: vec!["mcp"],
    })
}

// ── dynamic client registration (accept-any) ────────────────────────────────

#[derive(Debug, Deserialize, Default)]
struct DcrRequest {
    #[serde(default)]
    redirect_uris: Vec<String>,
    #[serde(default)]
    client_name: Option<String>,
    #[serde(flatten)]
    _other: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Serialize)]
struct DcrResponse {
    client_id: String,
    client_id_issued_at: u64,
    redirect_uris: Vec<String>,
    token_endpoint_auth_method: &'static str,
    grant_types: Vec<&'static str>,
    response_types: Vec<&'static str>,
    client_name: Option<String>,
}

async fn register(Json(req): Json<DcrRequest>) -> (StatusCode, Json<DcrResponse>) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let body = DcrResponse {
        client_id: auth::mint(),
        client_id_issued_at: now,
        redirect_uris: req.redirect_uris,
        token_endpoint_auth_method: "none",
        grant_types: vec!["authorization_code"],
        response_types: vec!["code"],
        client_name: req.client_name,
    };
    (StatusCode::CREATED, Json(body))
}

// ── /authorize: consent form (browser GET) ──────────────────────────────────

#[derive(Debug, Deserialize)]
struct AuthorizeQuery {
    response_type: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    #[serde(default)]
    scope: Option<String>,
}

async fn authorize_form(Query(q): Query<AuthorizeQuery>) -> Response {
    if q.response_type.as_deref() != Some("code") {
        return error_html(StatusCode::BAD_REQUEST, "response_type must be 'code'");
    }
    let Some(redirect_uri) = q.redirect_uri.as_deref() else {
        return error_html(StatusCode::BAD_REQUEST, "missing redirect_uri");
    };
    let Some(code_challenge) = q.code_challenge.as_deref() else {
        return error_html(StatusCode::BAD_REQUEST, "missing code_challenge (PKCE required)");
    };
    if q.code_challenge_method.as_deref() != Some("S256") {
        return error_html(
            StatusCode::BAD_REQUEST,
            "code_challenge_method must be S256",
        );
    }

    let html = consent_html(ConsentParams {
        client_id: q.client_id.as_deref().unwrap_or(""),
        redirect_uri,
        code_challenge,
        state: q.state.as_deref().unwrap_or(""),
        scope: q.scope.as_deref().unwrap_or("mcp"),
        error: None,
    });
    Html(html).into_response()
}

#[derive(Debug, Deserialize)]
struct ConfirmForm {
    pairing_code: String,
    client_id: String,
    redirect_uri: String,
    code_challenge: String,
    state: String,
    #[serde(default)]
    scope: String,
}

async fn authorize_confirm(
    State(s): State<OAuthState>,
    Form(form): Form<ConfirmForm>,
) -> Response {
    if !s.pairing.matches(&form.pairing_code) {
        let html = consent_html(ConsentParams {
            client_id: &form.client_id,
            redirect_uri: &form.redirect_uri,
            code_challenge: &form.code_challenge,
            state: &form.state,
            scope: &form.scope,
            error: Some("Pairing code did not match (or has expired — restart `cool mcp` to regenerate)."),
        });
        return (StatusCode::UNAUTHORIZED, Html(html)).into_response();
    }

    // Mint authorization code, store keyed by code → (redirect_uri, code_challenge).
    let code = auth::mint();
    {
        let mut map = s.authz_codes.lock().unwrap();
        gc_expired(&mut map);
        map.insert(
            code.clone(),
            AuthzCodeEntry {
                redirect_uri: form.redirect_uri.clone(),
                code_challenge: form.code_challenge.clone(),
                issued_at: Instant::now(),
            },
        );
    }

    let sep = if form.redirect_uri.contains('?') { '&' } else { '?' };
    let location = format!(
        "{}{}code={}&state={}",
        form.redirect_uri,
        sep,
        url_escape(&code),
        url_escape(&form.state)
    );
    Redirect::to(&location).into_response()
}

// ── /token: PKCE exchange → opaque bearer ────────────────────────────────────

#[derive(Debug, Deserialize)]
struct TokenForm {
    grant_type: String,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    redirect_uri: Option<String>,
    #[serde(default)]
    code_verifier: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
}

#[derive(Serialize)]
struct TokenResponse {
    access_token: String,
    token_type: &'static str,
    scope: &'static str,
}

#[derive(Serialize)]
struct OAuthError {
    error: &'static str,
    error_description: String,
}

async fn token_exchange(
    State(s): State<OAuthState>,
    Form(form): Form<TokenForm>,
) -> Response {
    if form.grant_type != "authorization_code" {
        return oauth_err(
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
            format!("grant_type {} not supported", form.grant_type),
        );
    }
    let (Some(code), Some(redirect_uri), Some(verifier)) =
        (form.code, form.redirect_uri, form.code_verifier)
    else {
        return oauth_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "code, redirect_uri, and code_verifier are required".into(),
        );
    };

    let entry = {
        let mut map = s.authz_codes.lock().unwrap();
        gc_expired(&mut map);
        map.remove(&code) // single-use
    };
    let Some(entry) = entry else {
        return oauth_err(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "authorization code not found or already used".into(),
        );
    };
    if entry.issued_at.elapsed() > AUTHZ_CODE_TTL {
        return oauth_err(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "authorization code expired".into(),
        );
    }
    if entry.redirect_uri != redirect_uri {
        return oauth_err(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "redirect_uri mismatch".into(),
        );
    }

    // PKCE S256: base64url(sha256(verifier)) == stored challenge.
    let hash = Sha256::digest(verifier.as_bytes());
    let computed = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hash);
    if !constant_time_eq(computed.as_bytes(), entry.code_challenge.as_bytes()) {
        return oauth_err(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "PKCE verifier did not match code_challenge".into(),
        );
    }

    let label = form
        .client_id
        .as_deref()
        .map(|c| format!("oauth:{}", &c[..c.len().min(8)]))
        .unwrap_or_else(|| "oauth:anon".into());
    let entry = match s.tokens.insert(label).await {
        Ok(e) => e,
        Err(e) => {
            tracing::error!(error = %e, "persist token failed");
            return oauth_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "failed to persist token".into(),
            );
        }
    };
    tracing::info!(prefix = entry.prefix(), "minted bearer via OAuth");

    Json(TokenResponse {
        access_token: entry.token,
        token_type: "Bearer",
        scope: "mcp",
    })
    .into_response()
}

// ── helpers ──────────────────────────────────────────────────────────────────

struct ConsentParams<'a> {
    client_id: &'a str,
    redirect_uri: &'a str,
    code_challenge: &'a str,
    state: &'a str,
    scope: &'a str,
    error: Option<&'a str>,
}

fn consent_html(p: ConsentParams<'_>) -> String {
    let banner = match p.error {
        Some(msg) => format!(
            r#"<div style="background:#fee;border:1px solid #c00;padding:8px 12px;border-radius:6px;color:#900;margin-bottom:16px">{}</div>"#,
            html_escape(msg)
        ),
        None => String::new(),
    };
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Authorize cool-mcp</title>
<style>
  body {{ font-family: -apple-system, system-ui, sans-serif; max-width: 480px;
          margin: 60px auto; padding: 0 24px; color: #222; line-height: 1.5; }}
  h1 {{ font-size: 20px; margin: 0 0 8px; }}
  .sub {{ color: #666; font-size: 14px; margin-bottom: 24px; }}
  label {{ display: block; font-weight: 600; margin: 16px 0 6px; }}
  input[type=text] {{ width: 100%; padding: 10px 12px; font-size: 16px;
                       font-family: ui-monospace, SFMono-Regular, monospace;
                       border: 1px solid #ccc; border-radius: 6px; box-sizing: border-box; }}
  button {{ margin-top: 20px; padding: 10px 16px; font-size: 15px; border: 0;
            border-radius: 6px; background: #111; color: #fff; cursor: pointer; }}
  .meta {{ margin-top: 32px; font-size: 12px; color: #888; }}
  code {{ background: #f4f4f4; padding: 1px 5px; border-radius: 3px; }}
</style>
</head>
<body>
<h1>Authorize cool-mcp</h1>
<p class="sub">An AI client is requesting access. Confirm by entering the pairing code
printed in the terminal where <code>cool mcp --http</code> is running.</p>
{banner}
<form method="POST" action="/authorize/confirm">
  <label for="pairing_code">Pairing code</label>
  <input id="pairing_code" name="pairing_code" type="text" autofocus autocomplete="off" spellcheck="false">
  <input type="hidden" name="client_id" value="{cid}">
  <input type="hidden" name="redirect_uri" value="{ru}">
  <input type="hidden" name="code_challenge" value="{cc}">
  <input type="hidden" name="state" value="{st}">
  <input type="hidden" name="scope" value="{sc}">
  <button type="submit">Authorize</button>
</form>
<p class="meta">Scope: <code>{sc}</code> · client: <code>{cid_short}</code></p>
</body>
</html>"#,
        banner = banner,
        cid = html_escape(p.client_id),
        cid_short = html_escape(&p.client_id[..p.client_id.len().min(12)]),
        ru = html_escape(p.redirect_uri),
        cc = html_escape(p.code_challenge),
        st = html_escape(p.state),
        sc = html_escape(p.scope),
    )
}

fn error_html(status: StatusCode, msg: &str) -> Response {
    let body = format!(
        r#"<!doctype html><meta charset=utf-8><body style="font-family:sans-serif;max-width:480px;margin:60px auto"><h1>Authorization error</h1><p>{}</p></body>"#,
        html_escape(msg)
    );
    (status, Html(body)).into_response()
}

fn oauth_err(status: StatusCode, code: &'static str, desc: String) -> Response {
    let mut resp = Json(OAuthError {
        error: code,
        error_description: desc,
    })
    .into_response();
    *resp.status_mut() = status;
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    resp
}

fn gc_expired(map: &mut HashMap<String, AuthzCodeEntry>) {
    map.retain(|_, e| e.issued_at.elapsed() <= AUTHZ_CODE_TTL);
}

fn mint_pairing() -> String {
    // 8 chars, biased to unambiguous alphabet (no 0/O/1/I), grouped 4-4.
    const ALPHA: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    use rand::Rng;
    let mut rng = rand::thread_rng();
    let pick = |rng: &mut rand::rngs::ThreadRng| ALPHA[rng.gen_range(0..ALPHA.len())] as char;
    let g1: String = (0..4).map(|_| pick(&mut rng)).collect();
    let g2: String = (0..4).map(|_| pick(&mut rng)).collect();
    format!("{g1}-{g2}")
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn url_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if safe {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{:02X}", b);
        }
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
