//! `cool mcp` — MCP server exposing NTU COOL tools to AI assistants.
//!
//! Launched by an MCP client (Claude Desktop / Cursor / Claude Code) as
//! `cool mcp` over stdio. Reuses `cool-api` for auth (existing session.json)
//! and `cool-tools` for the actual tool logic.
//!
//! Every tool returns a contract-shape struct from `cool_tools::types` —
//! deliberately trimmed compared to raw Canvas responses. See `docs/TOOLS.md`
//! for the spec; if a tool description and `cool_tools::types` shape disagree,
//! the spec wins.

pub mod auth;
mod file_server;
pub mod oauth;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, Content, ServerCapabilities, ServerInfo},
    schemars,
    service::ServiceExt,
    tool, tool_handler, tool_router,
    transport::io::stdio,
    transport::streamable_http_server::{
        session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
    },
    ErrorData, ServerHandler,
};
use serde::Deserialize;

use cool_api::CoolClient;

use self::auth::{AuthState, Tokens};
use self::file_server::{FileServer, HttpPublisher, StdioPublisher};
use self::oauth::{OAuthState, Pairing};

#[derive(Clone)]
struct CoolServer {
    client: Arc<CoolClient>,
    /// Server-internal cache directory. Files are downloaded here on
    /// `files_fetch`; never exposed to the client.
    server_cache_dir: PathBuf,
    /// Server-internal text cache for `pdf_extract` / `pdf_search`. JSON
    /// sidecar per file, keyed identically to the bytes cache.
    text_cache_dir: PathBuf,
    /// Public-facing publisher: turns a server-internal `CachedFile` into
    /// a URI the client can read.
    file_server: Arc<FileServer>,
    tool_router: ToolRouter<Self>,
}

// ────────────────────────────────────────────────────────────────────────────
// Argument structs (Tier 0 / 1)
//
// Naming: `id` alone is ambiguous in a multi-arg context, so each resource's
// id is qualified (`assignment_id`, `topic_id`, …). Spec uses `id`; the
// qualified names are an intentional contract refinement for AI ergonomics.
// ────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CoursesListArgs {
    /// "active" (default) or "all" — controls whether past/inactive enrolments are included.
    #[serde(default)]
    filter: Option<String>,
    /// Substring of term name or sis_term_id (e.g. "112-1"). Only honoured when filter="all".
    #[serde(default)]
    term: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CoursesResolveArgs {
    /// Course name substring, course_code, or numeric ID
    query: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CoursesGetArgs {
    course_id: i64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct UsersGetArgs {
    /// Canvas user ID. Use `whoami` for the logged-in user (richer fields).
    user_id: i64,
    /// Optional course scope. When set, looks the user up via
    /// `/api/v1/courses/:course_id/users/:id` — required at student privilege
    /// to resolve teachers/classmates, since the global `/users/:id` only
    /// returns your own id.
    #[serde(default)]
    course_id: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct FilesListArgs {
    course_id: i64,
    /// Folder path within the course, "/"-separated. Defaults to course root.
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct FilesSearchArgs {
    /// Optional course scope. When omitted, searches across every course
    /// the user has access to via `/api/v1/users/self/files`.
    #[serde(default)]
    course_id: Option<i64>,
    /// Query string. Canvas requires at least 3 bytes; shorter queries error.
    query: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct FilesGetMetadataArgs {
    /// Global Canvas file ID. Resolved via `/api/v1/files/:id` — no course scope needed.
    file_id: i64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct FilesFetchArgs {
    /// Global Canvas file ID.
    file_id: i64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct AssignmentsListArgs {
    course_id: i64,
    /// Canvas server-side state filter. Values: upcoming (next 7 days, unsubmitted),
    /// future (>7 days out), overdue, past (submitted), undated, ungraded, unsubmitted.
    /// Omit to return everything.
    #[serde(default)]
    bucket: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct AssignmentsGetArgs {
    course_id: i64,
    assignment_id: i64,
    /// When true, also return the raw Canvas HTML alongside the default
    /// markdown rendering. Off by default to save tokens.
    #[serde(default)]
    with_html: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct AnnouncementsListArgs {
    /// Course IDs to scope to. Empty list = all currently-active enrolments.
    #[serde(default)]
    course_ids: Vec<i64>,
    /// ISO-8601 timestamp; only announcements posted at or after this time are returned.
    #[serde(default)]
    since: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct AnnouncementsGetArgs {
    course_id: i64,
    /// Discussion topic ID (announcements are stored as discussion topics in Canvas)
    topic_id: i64,
    /// When true, also return the raw Canvas HTML alongside the default markdown body.
    #[serde(default)]
    with_html: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ModulesListArgs {
    course_id: i64,
    /// When true, return each module's items inline so you don't have to call
    /// `modules_get` per module just to find where a resource lives. Default false.
    #[serde(default)]
    with_items: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ModulesGetArgs {
    course_id: i64,
    module_id: i64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct DiscussionsListArgs {
    course_id: i64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct DiscussionsGetArgs {
    course_id: i64,
    topic_id: i64,
    /// Include first-level entries (replies). Default true.
    #[serde(default = "default_true")]
    with_entries: bool,
    /// When true, also return raw Canvas HTML alongside the default markdown.
    #[serde(default)]
    with_html: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct PagesListArgs {
    course_id: i64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct PagesGetArgs {
    course_id: i64,
    /// Canvas page URL slug — the primary key for pages within a course.
    url: String,
    /// When true, also return raw Canvas HTML alongside the default markdown body.
    #[serde(default)]
    with_html: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct PdfExtractArgs {
    file_id: i64,
    /// Page selector. Forms: "all" (or omit), "5", "5-10". 1-indexed.
    /// Omit only when you actually want every page — large textbooks can
    /// blow the AI client's context budget.
    #[serde(default)]
    pages: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct PdfSearchArgs {
    course_id: i64,
    /// Case-insensitive substring. Whitespace is matched literally.
    query: String,
    /// Cap total hits across all PDFs. Defaults to 20.
    #[serde(default)]
    max_results: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SubmissionsMineArgs {
    /// Optional course scope. Omit to fan out across every active enrolment
    /// (sequential N+1 calls; expect ~1s per enrolled course).
    #[serde(default)]
    course_id: Option<i64>,
    /// Canvas workflow_state filter: "submitted" / "unsubmitted" / "graded" / "pending_review".
    /// Omit for everything (including unsubmitted assignments — useful for "what's still due").
    #[serde(default)]
    status: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct GradesGetArgs {
    /// Optional course scope. Omit to return every active StudentEnrollment's grade row.
    #[serde(default)]
    course_id: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct AssignmentsSubmitArgs {
    course_id: i64,
    assignment_id: i64,
    /// Local file path(s) on the machine running the MCP server, uploaded as
    /// an `online_upload` submission. Mutually exclusive with `text`.
    #[serde(default)]
    files: Vec<String>,
    /// Text / HTML body submitted as `online_text_entry`. Mutually exclusive with `files`.
    #[serde(default)]
    text: Option<String>,
    /// Optional comment delivered to the grader.
    #[serde(default)]
    comment: Option<String>,
    /// Must be `true` to actually submit. When `false` (default) the tool
    /// returns a preflight preview (what would be submitted + risks) and
    /// submits nothing — show that to the user before committing.
    #[serde(default)]
    confirm: bool,
    /// Acknowledge every `soft` risk (past due → late, re-submitting over an
    /// existing submission). `hard` risks (wrong submission type, locked, past
    /// lock date, disallowed extension) abort regardless. Only set this with
    /// the user's explicit go-ahead.
    #[serde(default)]
    i_understand: bool,
}

// ────────────────────────────────────────────────────────────────────────────
// Tool router
// ────────────────────────────────────────────────────────────────────────────

#[tool_router]
impl CoolServer {
    fn new(
        client: CoolClient,
        server_cache_dir: PathBuf,
        text_cache_dir: PathBuf,
        file_server: FileServer,
    ) -> Self {
        Self {
            client: Arc::new(client),
            server_cache_dir,
            text_cache_dir,
            file_server: Arc::new(file_server),
            tool_router: Self::tool_router(),
        }
    }

    // ── Tier 0 ─────────────────────────────────────────────────────────────

    #[tool(description = "Show the currently logged-in NTU COOL user. Returns ProfileSummary {id, name, login_id, primary_email}.")]
    async fn whoami(&self) -> Result<CallToolResult, ErrorData> {
        let profile = cool_tools::profile::whoami_summary(&self.client)
            .await
            .map_err(to_mcp_err)?;
        json_result(&profile)
    }

    #[tool(description = "Look up a user by Canvas user_id. Returns UserSummary \
        {id, name, short_name, sortable_name, login_id?, email?, avatar_url?}. \
        Two routes: omit `course_id` to hit /api/v1/users/:id — at student \
        privilege this only resolves the logged-in user's own id. Pass \
        `course_id` to hit /api/v1/courses/:course_id/users/:id, which \
        resolves any user visible in that course (teachers, classmates, TAs); \
        `login_id`/`email` may still be `null` because Canvas masks them by \
        privilege. Use `whoami` for yourself (richer ProfileSummary).")]
    async fn users_get(
        &self,
        Parameters(args): Parameters<UsersGetArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let user = cool_tools::users::users_get(&self.client, args.user_id, args.course_id)
            .await
            .map_err(to_mcp_err)?;
        json_result(&user)
    }

    #[tool(description = "List enrolled courses. Returns [CourseSummary {id, name, course_code, term}]. \
        filter='active' (default) returns currently enrolled courses; filter='all' \
        includes past/inactive. term filters by enrolment_term name substring (only when filter='all').")]
    async fn courses_list(
        &self,
        Parameters(args): Parameters<CoursesListArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let filter = match args.filter.as_deref().unwrap_or("active") {
            "all" => cool_tools::courses::ListFilter::All,
            _ => cool_tools::courses::ListFilter::Active,
        };
        let summaries =
            cool_tools::courses::list_summaries(&self.client, filter, args.term.as_deref())
                .await
                .map_err(to_mcp_err)?;
        json_result(&summaries)
    }

    #[tool(description = "Resolve a course query (name/course_code substring or numeric ID) to one or \
        more matches. Returns [ResolveMatch {id, name, course_code, score}] sorted by score (desc); 1.0 = exact id.")]
    async fn courses_resolve(
        &self,
        Parameters(args): Parameters<CoursesResolveArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let matches = cool_tools::courses::resolve_with_score(&self.client, &args.query)
            .await
            .map_err(to_mcp_err)?;
        json_result(&matches)
    }

    #[tool(description = "Get a course's syllabus, term, and teachers. Returns CourseDetail.")]
    async fn courses_get(
        &self,
        Parameters(args): Parameters<CoursesGetArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let detail = cool_tools::courses::get_detail(&self.client, args.course_id)
            .await
            .map_err(to_mcp_err)?;
        json_result(&detail)
    }

    // ── Tier 1: files ──────────────────────────────────────────────────────

    #[tool(description = "List a course folder's contents. Returns FolderListing {course_id, path, folders[], files[]}. \
        path defaults to course root (\"/\").")]
    async fn files_list(
        &self,
        Parameters(args): Parameters<FilesListArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let listing = cool_tools::files::list_in_course_summary(
            &self.client,
            args.course_id,
            args.path.as_deref(),
        )
        .await
        .map_err(to_mcp_err)?;
        json_result(&listing)
    }

    #[tool(description = "Filename search via Canvas search_term. course_id is optional: omit to \
        search across every course the user has access to. Returns [FileSummary]. Query must be at \
        least 3 bytes — Canvas rejects shorter queries with HTTP 400.")]
    async fn files_search(
        &self,
        Parameters(args): Parameters<FilesSearchArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let files =
            cool_tools::files::search_summaries(&self.client, args.course_id, &args.query)
                .await
                .map_err(to_mcp_err)?;
        json_result(&files)
    }

    #[tool(description = "Get a single file's metadata via the global /api/v1/files/:id endpoint. \
        Returns FileMetadata {id, display_name, size_bytes, mime_type, updated_at, url, folder_id}. \
        Note: the `url` field is Canvas's internal path that requires the user's browser session — \
        for AI/cross-machine bytes access use `files_fetch` instead.")]
    async fn files_get_metadata(
        &self,
        Parameters(args): Parameters<FilesGetMetadataArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let meta = cool_tools::files::get_metadata_global(&self.client, args.file_id)
            .await
            .map_err(to_mcp_err)?;
        json_result(&meta)
    }

    #[tool(description = "Fetch a file's bytes through the MCP server. Returns FilesFetchResult \
        {file_id, display_name, mime_type, size_bytes, uri, expires_at?}. The URI scheme depends \
        on the server's serve mode — independent of, and never revealing, the server's internal cache:\n\
        - stdio mode → `file://<output_dir>/<file_id>/<display_name>` to a copy under the publish \
          dir (configurable via COOL_MCP_OUTPUT_DIR; default $XDG_DATA_HOME/cool-mcp/files). The \
          output is decoupled from the server's internal cache so the client can read/move/delete \
          safely.\n\
        - http mode  → `http://host:port/files/<token>` short-lived signed URL backed by the \
          server's internal cache. `expires_at` is set in this mode (TTL via COOL_MCP_HTTP_TTL_SECS, \
          default 3600s). Repeat calls reuse the same token while it's still alive.\n\
        Cache-controlled — Canvas's updated_at gates re-downloads.")]
    async fn files_fetch(
        &self,
        Parameters(args): Parameters<FilesFetchArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let cached = cool_tools::files::cache_or_download(
            &self.client,
            args.file_id,
            &self.server_cache_dir,
        )
        .await
        .map_err(to_mcp_err)?;
        let result = self
            .file_server
            .publish(cached)
            .await
            .map_err(to_mcp_err)?;
        json_result(&result)
    }

    // ── Tier 1: assignments ────────────────────────────────────────────────

    #[tool(description = "List assignments for a course. Returns [AssignmentSummary]. \
        bucket is a Canvas server-side state filter:\n\
        - upcoming: due in the next 7 days, not yet submitted\n\
        - future: due more than 7 days out\n\
        - overdue: past due_at, not submitted\n\
        - past: already submitted\n\
        - undated: no due_at set\n\
        - ungraded: needs grading\n\
        - unsubmitted: no submission yet (regardless of due date)\n\
        Note the 7-day cutoff between `upcoming` and `future` — for \"what's due soon\" \
        queries spanning >1 week, omit bucket entirely or query both.")]
    async fn assignments_list(
        &self,
        Parameters(args): Parameters<AssignmentsListArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let assignments = cool_tools::assignments::list_summaries(
            &self.client,
            args.course_id,
            args.bucket.as_deref(),
        )
        .await
        .map_err(to_mcp_err)?;
        json_result(&assignments)
    }

    #[tool(description = "Get one assignment's description (HTML→Markdown via htmd), due date, points, \
        submission types, rubric, and `references` — Canvas-internal links mined from the description: \
        files, pages, other assignments, discussions, modules. References are tagged-union by `kind`. \
        Pass `with_html=true` to additionally receive the raw HTML in `description_html`. \
        Canvas requires course_id because /api/v1/assignments/:id is not exposed (404).")]
    async fn assignments_get(
        &self,
        Parameters(args): Parameters<AssignmentsGetArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let detail = cool_tools::assignments::get_detail(
            &self.client,
            args.course_id,
            args.assignment_id,
            args.with_html,
        )
        .await
        .map_err(to_mcp_err)?;
        json_result(&detail)
    }

    // ── Tier 1: announcements ──────────────────────────────────────────────

    #[tool(description = "List announcements across one or more courses. course_ids defaults to []; \
        when empty, all currently-active enrolments are used. since filters by ISO-8601 posted_at threshold.")]
    async fn announcements_list(
        &self,
        Parameters(args): Parameters<AnnouncementsListArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let announcements = cool_tools::announcements::list_summaries(
            &self.client,
            &args.course_ids,
            args.since.as_deref(),
        )
        .await
        .map_err(to_mcp_err)?;
        json_result(&announcements)
    }

    #[tool(description = "Get one announcement's body (HTML→Markdown via htmd) plus `references` \
        (Canvas-internal links extracted from the body). Pass `with_html=true` to additionally \
        receive the raw HTML in `body_html`. Canvas requires course_id alongside topic_id because \
        /api/v1/discussion_topics/:id is not exposed (404).")]
    async fn announcements_get(
        &self,
        Parameters(args): Parameters<AnnouncementsGetArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let detail = cool_tools::announcements::get_detail(
            &self.client,
            args.course_id,
            args.topic_id,
            args.with_html,
        )
        .await
        .map_err(to_mcp_err)?;
        json_result(&detail)
    }

    // ── Tier 1: modules ────────────────────────────────────────────────────

    #[tool(description = "List a course's modules. with_items=false (default) returns [ModuleSummary] \
        — id/name/position/items_count only. with_items=true returns [ModuleDetail] — same plus \
        every module's items {id, title, item_type, content_id, url, position, indent} inline, \
        in one paginated call. Prefer with_items=true when you'd otherwise iterate modules_get \
        across the course.")]
    async fn modules_list(
        &self,
        Parameters(args): Parameters<ModulesListArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        if args.with_items {
            let tree = cool_tools::modules::list_tree(&self.client, args.course_id)
                .await
                .map_err(to_mcp_err)?;
            json_result(&tree)
        } else {
            let modules = cool_tools::modules::list_summaries(&self.client, args.course_id)
                .await
                .map_err(to_mcp_err)?;
            json_result(&modules)
        }
    }

    #[tool(description = "Get one module with its items (type, content_id, url). Canvas requires course_id \
        because /api/v1/modules/:id is not exposed (404).")]
    async fn modules_get(
        &self,
        Parameters(args): Parameters<ModulesGetArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let detail =
            cool_tools::modules::get_detail(&self.client, args.course_id, args.module_id)
                .await
                .map_err(to_mcp_err)?;
        json_result(&detail)
    }

    // ── Tier 1: discussions ────────────────────────────────────────────────

    #[tool(description = "List a course's discussion topics (excluding announcements). Returns [DiscussionSummary].")]
    async fn discussions_list(
        &self,
        Parameters(args): Parameters<DiscussionsListArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let topics = cool_tools::discussions::list_summaries(&self.client, args.course_id)
            .await
            .map_err(to_mcp_err)?;
        json_result(&topics)
    }

    #[tool(description = "Get one discussion topic with body in Markdown plus `references` \
        (Canvas-internal links). with_entries=true (default) also fetches first-level entries, \
        each with its own message_md / references. Pass `with_html=true` to additionally receive \
        raw HTML on the topic and entries. Canvas requires course_id because \
        /api/v1/discussion_topics/:id is not exposed (404).")]
    async fn discussions_get(
        &self,
        Parameters(args): Parameters<DiscussionsGetArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let detail = cool_tools::discussions::get_detail(
            &self.client,
            args.course_id,
            args.topic_id,
            args.with_entries,
            args.with_html,
        )
        .await
        .map_err(to_mcp_err)?;
        json_result(&detail)
    }

    // ── Tier 1: pages ──────────────────────────────────────────────────────

    #[tool(description = "List a course's wiki pages. Returns [PageSummary {course_id, url, title, updated_at}]. \
        Returns an empty list when the course has the Pages feature disabled (default_view != \"wiki\").")]
    async fn pages_list(
        &self,
        Parameters(args): Parameters<PagesListArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let pages = cool_tools::pages::list_summaries(&self.client, args.course_id)
            .await
            .map_err(to_mcp_err)?;
        json_result(&pages)
    }

    #[tool(description = "Get one wiki page by its URL slug. Returns PageDetail with body_md \
        (HTML→Markdown via htmd) and `references` (Canvas-internal links). Pass `with_html=true` \
        to additionally receive the raw HTML in `body_html`.")]
    async fn pages_get(
        &self,
        Parameters(args): Parameters<PagesGetArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let detail = cool_tools::pages::get_detail(
            &self.client,
            args.course_id,
            &args.url,
            args.with_html,
        )
        .await
        .map_err(to_mcp_err)?;
        json_result(&detail)
    }

    // ── Tier 2: PDF extract & content search ──────────────────────────────

    #[tool(description = "Extract per-page text from a PDF in NTU COOL. Returns PdfExtractResult \
        {file_id, display_name, page_count, pages: [{page_no, text}], empty}. \
        `pages` arg selects a 1-indexed range: \"all\" (whole document), \"5\" (single page), \
        \"5-10\" (range, inclusive). Omitting `pages` returns every page — fine for short docs, \
        but cap with a range for textbooks. \
        Text is extracted once via pdf-extract and cached on disk keyed by Canvas's updated_at, \
        so repeat calls are sub-second. `empty=true` indicates an image-only or encrypted PDF.")]
    async fn pdf_extract(
        &self,
        Parameters(args): Parameters<PdfExtractArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let range = match args.pages.as_deref() {
            Some(s) => Some(cool_tools::pdf::PageRange::parse(s).map_err(to_mcp_err)?),
            None => None,
        };
        let result = cool_tools::pdf::extract(
            &self.client,
            args.file_id,
            range.as_ref(),
            &self.server_cache_dir,
            &self.text_cache_dir,
        )
        .await
        .map_err(to_mcp_err)?;
        json_result(&result)
    }

    #[tool(description = "Case-insensitive substring search across every PDF in a course. \
        Returns [PdfSearchHit {file_id, display_name, page, snippet}]. \
        First call against a course has to download + extract every PDF (slow — minutes for \
        a 50-PDF course); subsequent calls reuse the on-disk text cache and complete in \
        seconds. Limit results with max_results (default 20). To then read more context \
        around a hit, call pdf_extract with the same file_id and pages=\"<page>-<page+2>\".")]
    async fn pdf_search(
        &self,
        Parameters(args): Parameters<PdfSearchArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let max = args.max_results.unwrap_or(20);
        let hits = cool_tools::pdf::search_in_course(
            &self.client,
            args.course_id,
            &args.query,
            max,
            &self.server_cache_dir,
            &self.text_cache_dir,
        )
        .await
        .map_err(to_mcp_err)?;
        json_result(&hits)
    }

    // ── Tier 2: status (mine — submissions & grades) ───────────────────────

    #[tool(description = "List the logged-in user's submissions. Returns \
        [SubmissionMine {course_id, assignment_id, assignment_name?, points_possible?, \
        score?, grade?, workflow_state?, submitted_at?, graded_at?, late?, missing?, excused?}]. \
        course_id optional — omit to fan out across every active enrolment (one HTTP \
        round-trip per course). status optional — Canvas workflow filter, one of \
        \"submitted\" / \"unsubmitted\" / \"graded\" / \"pending_review\". Unfiltered listing \
        includes unsubmitted entries (one per assignment), so you can see what's still due.")]
    async fn submissions_mine(
        &self,
        Parameters(args): Parameters<SubmissionsMineArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let workflow = args
            .status
            .as_deref()
            .and_then(cool_tools::submissions::WorkflowFilter::parse);
        let subs = match args.course_id {
            Some(cid) => {
                cool_tools::submissions::submissions_mine_in_course(&self.client, cid, workflow)
                    .await
            }
            None => cool_tools::submissions::submissions_mine_all(&self.client, workflow).await,
        }
        .map_err(to_mcp_err)?;
        json_result(&subs)
    }

    #[tool(description = "Per-course grade summary. Returns \
        [CourseGrade {course_id, course_name?, current_grade?, current_score?, final_grade?, \
        final_score?, html_url?}] from /api/v1/users/self/enrollments. \
        current_* reflects only graded assignments to date; final_* treats ungraded as zero. \
        Both can be null when the course hides grades or no work is graded yet. \
        course_id optional — when set, returns only that course's row.")]
    async fn grades_get(
        &self,
        Parameters(args): Parameters<GradesGetArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let grades = cool_tools::grades::grades_get(&self.client, args.course_id)
            .await
            .map_err(to_mcp_err)?;
        json_result(&grades)
    }

    // ── Tier 3: write (assignment submission) ──────────────────────────────

    #[tool(description = "Submit an assignment — a WRITE operation that creates a graded \
        attempt on the user's record. Provide either `files` (online_upload) or `text` \
        (online_text_entry), never both. Two-stage by design:\n\
        - confirm=false (default): returns SubmitPreflight {assignment_name, submission_type, \
          due_at?, lock_at?, has_existing_submission, risks[]} and submits NOTHING. Always \
          do this first and show the user.\n\
        - confirm=true: performs the submission, returns SubmissionReceipt {workflow_state?, \
          submission_type?, submitted_at?, attempt?, late?, preview_url?}.\n\
        Each risk has severity hard|soft. Hard risks (wrong submission type, assignment \
        locked, past lock date, disallowed file extension) ALWAYS abort. Soft risks \
        (past due → marked late, overwriting an existing submission) abort unless \
        i_understand=true. Never set confirm or i_understand without the user's explicit \
        instruction to submit.\n\
        Gated by write_level (env NTUCOOL_WRITE_LEVEL, else nearest .ntucool.json \
        walking parent dirs from cwd — project-scoped, no ~/.ntucool.json global tier): \
        `none` (default) refuses every submit; `safe` allows only risk-free ones; \
        `guarded` lets i_understand clear soft risks; `unguarded` skips all checks. \
        confirm=false previews work at any level — if a submit is refused, the error \
        says how to raise the level.")]
    async fn assignments_submit(
        &self,
        Parameters(args): Parameters<AssignmentsSubmitArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let content = match (args.text.as_ref(), args.files.is_empty()) {
            (Some(t), true) => cool_tools::assignments::SubmitContent::Text(t.clone()),
            (Some(_), false) => {
                return Err(ErrorData::invalid_params(
                    "Pass either `files` or `text`, not both.".to_string(),
                    None,
                ))
            }
            (None, false) => cool_tools::assignments::SubmitContent::Files(
                args.files.iter().map(std::path::PathBuf::from).collect(),
            ),
            (None, true) => {
                return Err(ErrorData::invalid_params(
                    "Nothing to submit — provide `files` or `text`.".to_string(),
                    None,
                ))
            }
        };

        // confirm=false → preflight preview only, submit nothing.
        if !args.confirm {
            let pf = cool_tools::assignments::preflight(
                &self.client,
                args.course_id,
                args.assignment_id,
                &content,
            )
            .await
            .map_err(to_mcp_err)?;
            return json_result(&pf);
        }

        let opts = cool_tools::assignments::SubmitOptions {
            comment: args.comment.clone(),
            i_understand: args.i_understand,
        };
        let receipt = cool_tools::assignments::submit(
            &self.client,
            args.course_id,
            args.assignment_id,
            &content,
            &opts,
        )
        .await
        .map_err(to_mcp_err)?;
        json_result(&receipt)
    }
}

#[tool_handler]
impl ServerHandler for CoolServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            capabilities: ServerCapabilities::builder().enable_tools().build(),
            ..Default::default()
        }
    }
}

fn to_mcp_err(e: anyhow::Error) -> ErrorData {
    ErrorData::internal_error(format!("{e:#}"), None)
}

// ────────────────────────────────────────────────────────────────────────────
// Bootstrap helpers
// ────────────────────────────────────────────────────────────────────────────

/// stdio mode default output dir (where `files_fetch` puts a copy a client
/// can read). Distinct from the server's internal cache. Override via
/// `COOL_MCP_OUTPUT_DIR`.
fn default_stdio_output_dir() -> PathBuf {
    if let Ok(v) = std::env::var("COOL_MCP_OUTPUT_DIR") {
        return PathBuf::from(v);
    }
    cool_api::paths::mcp_publish_dir()
}

fn install_tracing() {
    use std::sync::OnceLock;
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let _ = tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
            )
            .try_init();
    });
}

fn build_client() -> CoolClient {
    // Lazy client: starts up cleanly even when no session.json exists yet.
    // The first authenticated tool call drives the relogin chain (which
    // requires credentials.json + password_cmd to succeed; otherwise the
    // call surfaces a clear 'no credentials' error to the AI client).
    let client = CoolClient::from_default_session_lazy();
    let path = cool_api::session::Session::default_path();
    match cool_api::session::Session::load(&path) {
        Ok(s) if s.is_likely_expired() => tracing::warn!(
            age_hours = s.age_hours(),
            "Session likely expired (>24h since login); 401 retry will use saved credentials"
        ),
        Ok(s) => tracing::info!(age_hours = s.age_hours(), "Session loaded"),
        Err(_) => tracing::warn!(
            "No session.json found; will attempt login via saved credentials on first request"
        ),
    }
    client
}

/// Normalize the operator's `--public-base` (or the loopback fallback) and
/// emit warnings to stderr for the two most common deploy footguns:
///   1. no `--public-base` + loopback bind → remote clients can't reach this
///   2. `http://` scheme on a non-loopback host → OAuth clients (Claude.ai,
///      ChatGPT) require HTTPS and will refuse to add the connector
fn resolve_public_base(explicit: Option<&str>, actual: SocketAddr) -> String {
    let (url, explicit_flag) = match explicit {
        Some(raw) => (normalize_url(raw), true),
        None => (format!("http://{actual}"), false),
    };
    let (scheme, host) = parse_scheme_host(&url);
    let loopback = is_loopback_host(&host);

    if !explicit_flag && loopback {
        eprintln!();
        eprintln!("  ⚠  --public-base not given; defaulting to {url}");
        eprintln!("     A loopback URL won't reach remote AI clients. Once you have");
        eprintln!("     a tunnel, restart with `--public-base https://<your-tunnel-url>`.");
    }
    if scheme == "http" && !loopback {
        eprintln!();
        eprintln!("  ⚠  --public-base scheme is http:// on a non-loopback host.");
        eprintln!("     Claude.ai / ChatGPT require https://, and will refuse to add");
        eprintln!("     a custom connector served over plain HTTP. Put TLS in front,");
        eprintln!("     or use a tunnel that terminates TLS (cloudflared / Tailscale).");
    }
    url
}

fn normalize_url(s: &str) -> String {
    let s = s.trim().trim_end_matches('/');
    let Some(idx) = s.find("://") else {
        return s.to_string();
    };
    let (scheme, after) = s.split_at(idx);
    let after = &after[3..];
    let (host_port, path) = match after.find('/') {
        Some(i) => (&after[..i], &after[i..]),
        None => (after, ""),
    };
    format!(
        "{}://{}{}",
        scheme.to_ascii_lowercase(),
        host_port.to_ascii_lowercase(),
        path
    )
}

fn parse_scheme_host(url: &str) -> (String, String) {
    let Some(idx) = url.find("://") else {
        return (String::new(), url.to_string());
    };
    let scheme = &url[..idx];
    let rest = &url[idx + 3..];
    let host_port = match rest.find('/') {
        Some(i) => &rest[..i],
        None => rest,
    };
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        // IPv6 literal: [::1] or [::1]:8765
        match rest.find(']') {
            Some(i) => &rest[..i],
            None => host_port,
        }
    } else {
        match host_port.rfind(':') {
            Some(i) => &host_port[..i],
            None => host_port,
        }
    };
    (scheme.to_string(), host.to_string())
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "0.0.0.0" | "::1" | "localhost")
}

fn ensure_cache_dirs() -> (PathBuf, PathBuf) {
    let cache_dir = cool_api::paths::mcp_files_cache_dir();
    let text_cache_dir = cool_api::paths::mcp_text_cache_dir();
    std::fs::create_dir_all(&cache_dir).ok();
    std::fs::create_dir_all(&text_cache_dir).ok();
    (cache_dir, text_cache_dir)
}

/// Build the publisher requested by env. Async because `HttpPublisher::start`
/// has to bind a TCP socket. Only used by the stdio entry point — `--http`
/// builds its own consolidated axum app via [`serve_http`].
async fn build_file_server_env() -> Result<FileServer> {
    let mode = std::env::var("COOL_MCP_FILE_MODE").unwrap_or_else(|_| "stdio".into());
    match mode.as_str() {
        "stdio" => {
            let output = default_stdio_output_dir();
            let publisher = StdioPublisher::new(output)?;
            Ok(FileServer::Stdio(publisher))
        }
        "http" => {
            let bind: SocketAddr = std::env::var("COOL_MCP_HTTP_BIND")
                .unwrap_or_else(|_| "127.0.0.1:0".into())
                .parse()
                .context("COOL_MCP_HTTP_BIND must be a SocketAddr like 127.0.0.1:31337")?;
            let public_base = std::env::var("COOL_MCP_HTTP_PUBLIC_BASE").ok();
            let ttl_secs: u64 = std::env::var("COOL_MCP_HTTP_TTL_SECS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(3600);
            let publisher =
                HttpPublisher::start(bind, public_base, Duration::from_secs(ttl_secs)).await?;
            Ok(FileServer::Http(publisher))
        }
        other => anyhow::bail!("unknown COOL_MCP_FILE_MODE={other}; expected stdio|http"),
    }
}

fn json_result<T: serde::Serialize>(value: &T) -> Result<CallToolResult, ErrorData> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| ErrorData::internal_error(format!("serialize: {e}"), None))?;
    Ok(CallToolResult::success(vec![Content::text(text)]))
}

/// stdio entry — `cool mcp` (default). Reads JSON-RPC frames off stdin/stdout
/// until the client disconnects. Used by Claude Desktop / Cursor / Claude Code.
pub async fn serve_stdio() -> Result<()> {
    install_tracing();
    let client = build_client();
    let (cache_dir, text_cache_dir) = ensure_cache_dirs();

    let file_server = build_file_server_env().await?;
    tracing::info!(
        cache_dir = %cache_dir.display(),
        text_cache_dir = %text_cache_dir.display(),
        publisher = %file_server.describe(),
        "cool mcp — MCP server starting on stdio"
    );

    let server = CoolServer::new(client, cache_dir, text_cache_dir, file_server);
    let running = server.serve(stdio()).await?;
    let reason = running.waiting().await?;
    tracing::info!(?reason, "cool mcp — MCP server exited");
    Ok(())
}

/// HTTP entry — `cool mcp --http`. One axum app fronting: MCP JSON-RPC on
/// `/mcp`, file bytes on `/files/{token}`, and (unless `--no-auth`) the
/// OAuth 2.1 + PKCE shim under `/.well-known/*`, `/register`, `/authorize`,
/// `/token`. A bearer middleware gates `/mcp`; file URLs stay readable
/// without bearer (the 32-hex token already gates them, and AI clients fetch
/// them as opaque URIs without our header).
pub struct HttpServeOpts {
    pub bind: SocketAddr,
    pub public_base: Option<String>,
    pub no_auth: bool,
    pub ttl: Duration,
}

pub async fn serve_http(opts: HttpServeOpts) -> Result<()> {
    install_tracing();
    let client = build_client();
    let (cache_dir, text_cache_dir) = ensure_cache_dirs();

    let listener = tokio::net::TcpListener::bind(opts.bind)
        .await
        .with_context(|| format!("bind {}", opts.bind))?;
    let actual = listener.local_addr()?;
    let public_base = resolve_public_base(opts.public_base.as_deref(), actual);

    // HttpPublisher is Clone — the underlying token map is Arc'd, so `router()`
    // and `FileServer::Http(publisher)` share state.
    let publisher = HttpPublisher::new(public_base.clone(), opts.ttl);
    let files_router = publisher.router();

    let template = CoolServer::new(
        client,
        cache_dir.clone(),
        text_cache_dir.clone(),
        FileServer::Http(publisher.clone()),
    );
    let mcp_service = StreamableHttpService::new(
        {
            let t = template.clone();
            move || Ok(t.clone())
        },
        LocalSessionManager::default().into(),
        StreamableHttpServerConfig::default(),
    );

    let app = if opts.no_auth {
        eprintln!();
        eprintln!("  cool mcp — HTTP listening on http://{actual}  [auth DISABLED]");
        eprintln!("  Public base: {public_base}");
        eprintln!();
        axum::Router::new()
            .nest_service("/mcp", mcp_service)
            .merge(files_router)
    } else {
        let tokens = Tokens::open(cool_api::paths::mcp_tokens_path())?;
        let pairing = Pairing::open(cool_api::paths::mcp_pairing_path())?;
        let pairing_code = pairing.ensure()?;
        let auth_state = AuthState {
            tokens: tokens.clone(),
            public_base: public_base.clone(),
        };
        let oauth_state = OAuthState {
            public_base: public_base.clone(),
            tokens: tokens.clone(),
            pairing: pairing.clone(),
            authz_codes: Arc::new(Mutex::new(HashMap::new())),
        };

        let existing = tokens.list().await.len();
        eprintln!();
        eprintln!("  cool mcp — HTTP listening on http://{actual}");
        eprintln!("  Public base: {public_base}");
        eprintln!();
        eprintln!("  Pairing code (rotate with `cool mcp pairing rotate`):");
        eprintln!();
        eprintln!("      {}", pairing_code);
        eprintln!();
        eprintln!("  Add to AI client: {}/mcp", public_base.trim_end_matches('/'));
        if existing > 0 {
            eprintln!("  ({existing} bearer token(s) already in store — `cool mcp token list`)");
        }
        eprintln!();

        // `route_layer` applies the bearer gate only to routes registered
        // before the call — i.e. just `/mcp`. Subsequent `.merge(...)` brings
        // in unguarded files + oauth endpoints.
        axum::Router::new()
            .nest_service("/mcp", mcp_service)
            .route_layer(axum::middleware::from_fn_with_state(
                auth_state,
                auth::require_bearer,
            ))
            .merge(files_router)
            .merge(oauth::router(oauth_state))
    };

    tracing::info!(
        cache_dir = %cache_dir.display(),
        text_cache_dir = %text_cache_dir.display(),
        %actual,
        %public_base,
        no_auth = opts.no_auth,
        "cool mcp — MCP server starting on HTTP"
    );
    axum::serve(listener, app).await?;
    Ok(())
}
