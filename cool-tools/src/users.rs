//! User lookup (`users_get`).
//!
//! Two endpoints, depending on whether a `course_id` is supplied:
//!
//! - `course_id = None` → `/api/v1/users/:id`. Canvas exposes this only to the
//!   user themselves at student privilege; teachers and classmates return 404.
//! - `course_id = Some(_)` → `/api/v1/courses/:course_id/users/:id`. The
//!   course-scoped route, which a student can use to resolve anyone visible in
//!   that course (classmates, teachers, TAs). `login_id`/`email` may still come
//!   back `null` because Canvas masks them by privilege.
//!
//! For the logged-in user prefer `profile::whoami`, which hits
//! `/users/self/profile` and returns richer self-only fields like
//! `primary_email`.

use anyhow::Result;

use cool_api::generated::endpoints;
use cool_api::generated::params::ShowUserDetailsParams;
use cool_api::CoolClient;

use crate::types::UserSummary;

pub async fn users_get(
    client: &CoolClient,
    user_id: i64,
    course_id: Option<i64>,
) -> Result<UserSummary> {
    let id_str = user_id.to_string();
    let result = match course_id {
        Some(cid) => {
            let cid_str = cid.to_string();
            endpoints::get_single_user(client, &cid_str, &id_str).await
        }
        None => {
            let params = ShowUserDetailsParams::default();
            endpoints::show_user_details(client, &id_str, &params).await
        }
    };
    let user = result.map_err(|e| {
        // Translate Canvas's two 404 shapes into something actionable. The
        // global /users/:id route 404s on anyone-but-self at student privilege;
        // the suggestion is to retry with the course they share.
        if e.is_not_found() {
            match course_id {
                Some(cid) => anyhow::anyhow!(
                    "User {user_id} not found in course {cid} (or you can't see them there)."
                ),
                None => anyhow::anyhow!(
                    "User {user_id} not found via /users/:id. At student \
                     privilege Canvas only resolves this endpoint for your own \
                     id — pass `course_id` to look up teachers/classmates via \
                     the course-scoped /courses/:course_id/users/:id route."
                ),
            }
        } else {
            e.into()
        }
    })?;
    Ok(UserSummary {
        id: user.id.unwrap_or(user_id),
        name: user.name.unwrap_or_default(),
        short_name: user.short_name,
        sortable_name: user.sortable_name,
        login_id: user.login_id,
        email: user.email,
        avatar_url: user.avatar_url,
    })
}
