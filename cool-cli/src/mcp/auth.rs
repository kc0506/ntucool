//! Bearer-token gate for the HTTP MCP transport.
//!
//! Single-owner model: the server holds an opaque token store on disk
//! (`xdg_data_home/cool-mcp/tokens.json`, mode 0600 on unix). Tokens get into
//! the store one of two ways: (a) `cool mcp token new` from the CLI, (b) an
//! OAuth 2.1 authorization-code exchange (see [`super::oauth`]). The
//! middleware here only checks "does this opaque bearer exist in the store",
//! agnostic to origin.
//!
//! On 401, we emit RFC 9728-style `WWW-Authenticate: Bearer
//! resource_metadata="<public_base>/.well-known/oauth-protected-resource"`
//! so AI clients (Claude.ai / ChatGPT) know where to discover our AS.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::Next,
    response::Response,
};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenEntry {
    pub token: String,
    pub label: String,
    pub issued_at: u64,
}

impl TokenEntry {
    pub fn prefix(&self) -> &str {
        &self.token[..self.token.len().min(8)]
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TokensFile {
    tokens: Vec<TokenEntry>,
}

/// Disk-backed bearer-token store. Disk file is the source of truth; we
/// read it on every operation so a long-running `cool mcp --http` server
/// instantly picks up tokens minted/revoked by a separate `cool mcp token`
/// invocation. File reads are microseconds for the expected size (<1 KB).
///
/// The intra-process `RwLock` only serializes writes against concurrent
/// reads/writes within the same process; cross-process races are mitigated
/// by writing via atomic rename. Single-user model — racing writers are
/// extremely unlikely in practice.
#[derive(Clone)]
pub struct Tokens {
    path: PathBuf,
    lock: Arc<RwLock<()>>,
}

impl Tokens {
    pub fn open(path: PathBuf) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        Ok(Self {
            path,
            lock: Arc::new(RwLock::new(())),
        })
    }

    fn load(&self) -> Result<TokensFile> {
        if !self.path.exists() {
            return Ok(TokensFile::default());
        }
        let bytes = std::fs::read(&self.path)
            .with_context(|| format!("read {}", self.path.display()))?;
        if bytes.is_empty() {
            return Ok(TokensFile::default());
        }
        serde_json::from_slice::<TokensFile>(&bytes)
            .with_context(|| format!("parse {}", self.path.display()))
    }

    pub async fn verify(&self, token: &str) -> bool {
        if token.is_empty() {
            return false;
        }
        let _g = self.lock.read().await;
        let Ok(file) = self.load() else {
            return false;
        };
        file.tokens
            .iter()
            .any(|e| constant_time_eq(e.token.as_bytes(), token.as_bytes()))
    }

    pub async fn list(&self) -> Vec<TokenEntry> {
        let _g = self.lock.read().await;
        self.load().map(|f| f.tokens).unwrap_or_default()
    }

    pub async fn insert(&self, label: String) -> Result<TokenEntry> {
        let entry = TokenEntry {
            token: mint(),
            label,
            issued_at: now_secs(),
        };
        let _g = self.lock.write().await;
        let mut file = self.load().unwrap_or_default();
        file.tokens.push(entry.clone());
        persist(&self.path, &file)?;
        Ok(entry)
    }

    /// Remove every token whose value starts with `prefix`. Returns count.
    pub async fn revoke(&self, prefix: &str) -> Result<usize> {
        let _g = self.lock.write().await;
        let mut file = self.load().unwrap_or_default();
        let before = file.tokens.len();
        file.tokens.retain(|e| !e.token.starts_with(prefix));
        let removed = before - file.tokens.len();
        if removed > 0 {
            persist(&self.path, &file)?;
        }
        Ok(removed)
    }
}

/// Per-request gate state — `Tokens` for verification, `public_base` for the
/// 401 `WWW-Authenticate` hint pointing to PRM.
#[derive(Clone)]
pub struct AuthState {
    pub tokens: Tokens,
    pub public_base: String,
}

pub async fn require_bearer(
    State(state): State<AuthState>,
    req: Request,
    next: Next,
) -> Response {
    let presented = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer ").or_else(|| s.strip_prefix("bearer ")))
        .unwrap_or("");

    if state.tokens.verify(presented).await {
        return next.run(req).await;
    }

    let prm = format!(
        "{}/.well-known/oauth-protected-resource",
        state.public_base.trim_end_matches('/')
    );
    let challenge = format!(
        "Bearer realm=\"cool-mcp\", resource_metadata=\"{}\"",
        prm
    );
    let mut resp = Response::new(Body::from(
        serde_json::json!({"error": "invalid_token"}).to_string(),
    ));
    *resp.status_mut() = StatusCode::UNAUTHORIZED;
    resp.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_str(&challenge).expect("ascii"),
    );
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    resp
}

// ── helpers ──────────────────────────────────────────────────────────────────

pub fn mint() -> String {
    use rand::Rng;
    let bytes: [u8; 32] = rand::thread_rng().gen();
    hex(&bytes)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn persist(path: &Path, file: &TokensFile) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create {}", parent.display()))?;
    }
    let bytes = serde_json::to_vec_pretty(file)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &bytes).with_context(|| format!("write {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)
        .with_context(|| format!("rename {} → {}", tmp.display(), path.display()))?;
    Ok(())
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
