//! Announcements — in Canvas an announcement is a `discussion_topic` with the
//! announcement flag set, so we list them via
//! `/courses/:id/discussion_topics?only_announcements=true` (the exact source
//! the web "Announcements" tab reads).
//!
//! We deliberately avoid the global `/api/v1/announcements?context_codes[]`
//! endpoint: it applies a default 14-day `start_date` window, so any
//! announcement older than two weeks silently drops out of the listing even
//! though `get` still fetches it fine. The course-scoped route has no such
//! window and returns the full history.

use anyhow::Result;
use futures::StreamExt;

use cool_api::generated::endpoints;
pub use cool_api::generated::models::DiscussionTopic;
use cool_api::generated::params::ListDiscussionTopicsCoursesParams;
use cool_api::CoolClient;

use crate::attachments;
use crate::text;
use crate::types::{AnnouncementDetail, AnnouncementSummary};

/// List announcements for one course (most recent first, per Canvas default).
///
/// Uses `only_announcements=true` on the course discussion-topics endpoint —
/// no date window, unlike the global `/announcements` route (see module doc).
pub async fn list(client: &CoolClient, course_id: i64) -> Result<Vec<DiscussionTopic>> {
    let params = ListDiscussionTopicsCoursesParams {
        only_announcements: Some(true),
        include: None,
        order_by: None,
        scope: None,
        filter_by: None,
        search_term: None,
        exclude_context_module_locked_topics: None,
    };

    let course_id_str = course_id.to_string();
    let mut out: Vec<DiscussionTopic> = Vec::new();
    let mut stream = std::pin::pin!(endpoints::list_discussion_topics_courses(
        client,
        &course_id_str,
        &params
    ));
    while let Some(item) = stream.next().await {
        out.push(item?);
    }
    Ok(out)
}

pub async fn show(
    client: &CoolClient,
    course_id: i64,
    topic_id: &str,
) -> Result<DiscussionTopic> {
    let topic: DiscussionTopic = client
        .get(
            &format!(
                "/api/v1/courses/{}/discussion_topics/{}",
                course_id, topic_id
            ),
            None::<&()>,
        )
        .await?;
    Ok(topic)
}

// ────────────────────────────────────────────────────────────────────────────
// Contract-shape adapters
// ────────────────────────────────────────────────────────────────────────────

fn topic_to_summary(t: &DiscussionTopic, course_id: i64) -> Option<AnnouncementSummary> {
    Some(AnnouncementSummary {
        id: t.id?,
        course_id,
        title: t.title.clone().unwrap_or_default(),
        posted_at: t.posted_at.map(|t| t.to_rfc3339()),
        author_name: t.user_name.clone(),
        html_url: t.html_url.clone(),
    })
}

/// List announcements across one or more courses, optionally newer than `since`.
/// Empty `course_ids` is honoured by fetching the user's currently-active
/// enrolments (Canvas `/announcements` itself requires at least one
/// `context_codes[]` argument, so the expansion happens client-side).
pub async fn list_summaries(
    client: &CoolClient,
    course_ids: &[i64],
    since: Option<&str>,
) -> Result<Vec<AnnouncementSummary>> {
    let resolved: Vec<i64> = if course_ids.is_empty() {
        crate::courses::list_active(client)
            .await?
            .into_iter()
            .filter_map(|c| c.id)
            .collect()
    } else {
        course_ids.to_vec()
    };

    let mut out: Vec<AnnouncementSummary> = Vec::new();
    for &cid in &resolved {
        let topics = list(client, cid).await?;
        for t in &topics {
            if let Some(threshold) = since {
                if let Some(posted) = t.posted_at {
                    if posted.to_rfc3339().as_str() < threshold {
                        continue;
                    }
                } else {
                    continue;
                }
            }
            if let Some(s) = topic_to_summary(t, cid) {
                out.push(s);
            }
        }
    }
    Ok(out)
}

pub async fn get_detail(
    client: &CoolClient,
    course_id: i64,
    topic_id: i64,
    with_html: bool,
) -> Result<AnnouncementDetail> {
    let topic_id_str = topic_id.to_string();
    let t = show(client, course_id, &topic_id_str).await?;
    let raw_html = t.message.as_deref();
    let body_md = raw_html.map(text::html_to_md).unwrap_or_default();
    let body_html = if with_html { raw_html.map(str::to_string) } else { None };
    let references = raw_html.map(attachments::extract_references).unwrap_or_default();
    Ok(AnnouncementDetail {
        id: t.id.unwrap_or(topic_id),
        course_id,
        title: t.title.unwrap_or_default(),
        body_md,
        body_html,
        posted_at: t.posted_at.map(|t| t.to_rfc3339()),
        author_name: t.user_name.clone(),
        html_url: t.html_url,
        references,
    })
}
