//! Organization tokens for one person, many at once (docs: Collect >
//! Telemetry push, "A token for one person is proof"). An organization
//! rolling telemetry out to hundreds of machines makes one token per member
//! and hands the list, email and token, to its device management tool.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use super::caller::Member;
use super::normalize_email;
use super::secret;
use super::tokens::{ApiToken, TokenKind};
use crate::AppState;
use crate::error::ApiError;
use crate::organizations::{self, Role};

/// The most tokens one request makes.
const MOST: usize = 1000;

/// Whom to make tokens for.
#[derive(Debug, Deserialize, ToSchema)]
pub struct NewPersonTokens {
    /// The members, by email. Left out: every member who has no
    /// organization token of their own yet.
    #[serde(default)]
    pub emails: Option<Vec<String>>,
    /// A label for every token, such as `telemetry`. Left out: `telemetry`.
    #[serde(default)]
    pub name: Option<String>,
}

/// One token made for one member: the only time its secret is shown.
#[derive(Debug, Serialize, ToSchema)]
pub struct PersonToken {
    pub email: String,
    #[serde(flatten)]
    pub api_token: ApiToken,
    /// The token itself. Store it now; it is never shown again.
    pub token: String,
}

/// The tokens made, and the members left out because they already have
/// one.
#[derive(Debug, Serialize, ToSchema)]
pub struct PersonTokens {
    pub created: Vec<PersonToken>,
    /// Emails of members who already had an organization token of their
    /// own, when no emails were given.
    pub skipped: Vec<String>,
}

/// Make an organization token for each of many members at once: those
/// named, or everyone without one yet. Everything sent with a member's
/// token is theirs. Org managers only, signed in.
#[utoipa::path(
    post,
    path = "/api-tokens/for-people",
    tag = "api-tokens",
    request_body = NewPersonTokens,
    responses(
        (status = CREATED, body = PersonTokens),
        (status = BAD_REQUEST, description = "An email is no member, or too many people", body = crate::error::ErrorBody),
        (status = FORBIDDEN, body = crate::error::ErrorBody),
    ),
)]
pub(super) async fn create_for_people(
    State(state): State<AppState>,
    member: Member,
    Json(request): Json<NewPersonTokens>,
) -> Result<(StatusCode, Json<PersonTokens>), ApiError> {
    member.require_session()?;
    member.require_role(Role::OrgManager)?;
    let name = request
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("telemetry")
        .to_owned();
    if name.chars().count() > 100 {
        return Err(ApiError::BadRequest(
            "The name is longer than 100 characters.".to_owned(),
        ));
    }
    let rows = sqlx::query!(
        r#"SELECT p.id, p.email,
                  EXISTS (SELECT 1 FROM api_tokens t
                          WHERE t.person_id = p.id AND t.kind = 'organization'
                            AND t.pins_person AND t.revoked_at IS NULL) AS "has_token!"
           FROM people p
           WHERE p.organization_id = $1 AND p.removed_at IS NULL
           ORDER BY p.email"#,
        member.organization_id
    )
    .fetch_all(&state.db)
    .await?;
    let members: BTreeMap<String, (Uuid, bool)> = rows
        .into_iter()
        .map(|row| (row.email.to_lowercase(), (row.id, row.has_token)))
        .collect();
    let (chosen, skipped) = choose(&members, request.emails.as_deref())?;
    if chosen.len() > MOST {
        return Err(ApiError::BadRequest(format!(
            "One request makes up to {MOST} tokens; this one names {}.",
            chosen.len()
        )));
    }
    let mut created = Vec::with_capacity(chosen.len());
    let mut tx = state.db.begin().await?;
    for (email, person_id) in chosen {
        let secret =
            secret::generate(TokenKind::Organization.prefix(), &state.config.secret_key)
                .map_err(|error| ApiError::Internal(anyhow::anyhow!("no randomness: {error}")))?;
        let row = sqlx::query!(
            r#"INSERT INTO api_tokens (organization_id, kind, name, person_id, token_hash, shown_prefix, pins_person)
               VALUES ($1, 'organization', $2, $3, $4, $5, true)
               RETURNING id, created_at"#,
            member.organization_id,
            name,
            person_id,
            secret.hash,
            secret.shown_prefix()
        )
        .fetch_one(&mut *tx)
        .await?;
        created.push(PersonToken {
            email,
            api_token: ApiToken {
                id: row.id,
                kind: TokenKind::Organization,
                name: name.clone(),
                shown_prefix: secret.shown_prefix(),
                person_id,
                needs_owner: false,
                pins_person: true,
                gateway: false,
                created_at: row.created_at,
                last_used_at: None,
            },
            token: secret.token,
        });
    }
    tx.commit().await?;
    for token in &created {
        organizations::record_audit_event(
            &state,
            member.organization_id,
            Some(member.person_id),
            "api_token.created",
            Some(token.api_token.id),
        );
    }
    Ok((StatusCode::CREATED, Json(PersonTokens { created, skipped })))
}

/// Members to make tokens for: email and person.
type Chosen = Vec<(String, Uuid)>;

/// The members to make tokens for, by email, and those left out. Named
/// emails must all be members; each counts once. With none named, everyone
/// without a token of their own.
fn choose(
    members: &BTreeMap<String, (Uuid, bool)>,
    emails: Option<&[String]>,
) -> Result<(Chosen, Vec<String>), ApiError> {
    let Some(emails) = emails else {
        let (have, need): (Vec<_>, Vec<_>) =
            members.iter().partition(|(_, (_, has_token))| *has_token);
        return Ok((
            need.into_iter()
                .map(|(email, (id, _))| (email.clone(), *id))
                .collect(),
            have.into_iter().map(|(email, _)| email.clone()).collect(),
        ));
    };
    let mut chosen: BTreeMap<String, Uuid> = BTreeMap::new();
    let mut unknown = Vec::new();
    for email in emails {
        let Ok(email) = normalize_email(email) else {
            unknown.push(email.trim().to_owned());
            continue;
        };
        match members.get(&email) {
            Some((id, _)) => {
                chosen.insert(email, *id);
            }
            None => unknown.push(email),
        }
    }
    if !unknown.is_empty() {
        return Err(ApiError::BadRequest(format!(
            "Not a member: {}. Invite them first; nothing was created.",
            unknown.join(", ")
        )));
    }
    Ok((chosen.into_iter().collect(), Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn members() -> BTreeMap<String, (Uuid, bool)> {
        [
            ("ana@acme.example".to_owned(), (Uuid::from_u128(1), false)),
            ("bo@acme.example".to_owned(), (Uuid::from_u128(2), true)),
            ("cy@acme.example".to_owned(), (Uuid::from_u128(3), false)),
        ]
        .into_iter()
        .collect()
    }

    #[test]
    fn everyone_means_everyone_without_a_token_yet() {
        let (chosen, skipped) = choose(&members(), None).unwrap();
        assert_eq!(
            chosen,
            [
                ("ana@acme.example".to_owned(), Uuid::from_u128(1)),
                ("cy@acme.example".to_owned(), Uuid::from_u128(3))
            ]
        );
        assert_eq!(skipped, ["bo@acme.example"]);
    }

    #[test]
    fn named_emails_must_be_members_and_count_once() {
        let emails = [" Bo@Acme.example".to_owned(), "bo@acme.example".to_owned()];
        let (chosen, skipped) = choose(&members(), Some(&emails)).unwrap();
        assert_eq!(chosen, [("bo@acme.example".to_owned(), Uuid::from_u128(2))]);
        assert!(skipped.is_empty());
        let emails = ["ana@acme.example".to_owned(), "zed@acme.example".to_owned()];
        assert!(choose(&members(), Some(&emails)).is_err());
        assert!(choose(&members(), Some(&["not an email".to_owned()])).is_err());
    }
}
