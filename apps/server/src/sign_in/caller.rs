//! Who is calling: the extractors every handler uses.
//!
//! - [`Member`] is what most endpoints take: a signed-in person (browser
//!   cookie or a `tc_cli_` token from `tc connect`), or a `tc_read_` token on a
//!   read (GET). It answers 401 to anything else.
//! - [`Caller`] also takes service tokens (`tc_svc_`) and the organization
//!   token (`tc_org_`). A handler that takes it says which credentials it
//!   accepts with [`Caller::require_credential`].
//!
//! Service tokens and the organization token keep working after the person
//! who created them leaves: their messages keep that person until someone
//! takes the token over (docs: Account > Grants and roles).

use axum::extract::{FromRef, FromRequestParts};
use axum::http::header::{AUTHORIZATION, COOKIE, ORIGIN};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use super::secret;
use crate::AppState;
use crate::error::ApiError;
use crate::organizations::Role;

/// The name of the browser session cookie.
pub const SESSION_COOKIE: &str = "tc_session";

/// How the caller proved who they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Credential {
    /// The browser's session cookie.
    BrowserSession,
    /// A `tc_cli_` token from `tc connect`, held by a local tool such as
    /// the CLI.
    LocalToolSession,
    Service {
        token_id: Uuid,
    },
    Read {
        token_id: Uuid,
    },
    Organization {
        token_id: Uuid,
    },
}

/// The kinds of [`Credential`], for [`Caller::require_credential`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    /// A signed-in person, in a browser or a local tool.
    Session,
    Service,
    Read,
    Organization,
}

impl CredentialKind {
    /// The credential as an error message names it.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Session => "a signed-in person (the web app, or tc connect's tc_cli_ token)",
            Self::Service => "a service token (tc_svc_)",
            Self::Read => "a read token (tc_read_)",
            Self::Organization => "the organization token (tc_org_)",
        }
    }
}

impl Credential {
    #[must_use]
    pub const fn kind(self) -> CredentialKind {
        match self {
            Self::BrowserSession | Self::LocalToolSession => CredentialKind::Session,
            Self::Service { .. } => CredentialKind::Service,
            Self::Read { .. } => CredentialKind::Read,
            Self::Organization { .. } => CredentialKind::Organization,
        }
    }
}

/// Any authenticated caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub organization_id: Uuid,
    /// The signed-in person, or the person a token belongs to: for a service
    /// token, the agent manager of what it reports.
    pub person_id: Uuid,
    /// That person's email: how the log names them, the tag value `person`.
    pub email: String,
    /// That person's role, read from the grants their role gave them in
    /// the log. A read token sees what this role sees.
    pub role: Role,
    /// Whether that person has left the organization. Only service and
    /// organization tokens of people who left still work.
    pub person_removed: bool,
    pub credential: Credential,
}

impl Caller {
    /// The caller as the log names them: the tag value `person`, their
    /// email.
    ///
    /// # Errors
    ///
    /// [`ApiError::Internal`] for an address the core refuses.
    pub fn person(&self) -> Result<tokencontroller_core::TagValue, ApiError> {
        crate::events::person(&self.email)
    }

    /// Refuses callers whose role is below `role`.
    ///
    /// # Errors
    ///
    /// [`ApiError::Forbidden`] when the role is too low.
    pub fn require_role(&self, role: Role) -> Result<(), ApiError> {
        if self.role >= role {
            Ok(())
        } else {
            Err(ApiError::Forbidden)
        }
    }

    /// Refuses callers whose credential is not one of `kinds`, naming the
    /// credentials the call takes.
    ///
    /// # Errors
    ///
    /// [`ApiError::NoCapability`] for any other credential.
    pub fn require_credential(&self, kinds: &[CredentialKind]) -> Result<(), ApiError> {
        if kinds.contains(&self.credential.kind()) {
            Ok(())
        } else {
            let takes: Vec<&str> = kinds.iter().map(|kind| kind.words()).collect();
            Err(ApiError::NoCapability(format!(
                "{} cannot make this call; it takes {}",
                self.credential.kind().words(),
                takes.join(" or ")
            )))
        }
    }

    /// Refuses everything but a person signed in to the web app: changes to
    /// the organization are made by people in the browser, not by tokens,
    /// and not by a CLI token either. What a CLI token may do on its own
    /// person's behalf takes [`Caller::require_person`].
    ///
    /// # Errors
    ///
    /// [`ApiError::Forbidden`] for tokens.
    pub fn require_session(&self) -> Result<(), ApiError> {
        if self.credential == Credential::BrowserSession {
            Ok(())
        } else {
            Err(ApiError::Forbidden)
        }
    }

    /// Refuses API tokens: only a signed-in person, in the browser or
    /// through the `tc_cli_` token of `tc connect`, may record, split and
    /// submit their own messages and edit their own rules (docs: API >
    /// Tokens).
    ///
    /// # Errors
    ///
    /// [`ApiError::Forbidden`] for service, read and organization tokens.
    pub fn require_person(&self) -> Result<(), ApiError> {
        self.require_credential(&[CredentialKind::Session])
    }
}

/// A signed-in person, or a read token on a read. See the module docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member(pub Caller);

impl std::ops::Deref for Member {
    type Target = Caller;

    fn deref(&self) -> &Caller {
        &self.0
    }
}

/// Works with any router state the service's [`AppState`] can be taken
/// from, so a build's own areas with their own state can use it.
impl<S> FromRequestParts<S> for Caller
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        let state = &AppState::from_ref(state);
        let caller = authenticate(&parts.headers, state).await?;
        if caller.credential == Credential::BrowserSession
            && !is_safe(&parts.method)
            && !same_origin(&parts.headers, &state.config.public_url)
        {
            return Err(ApiError::Forbidden);
        }
        Ok(caller)
    }
}

impl<S> FromRequestParts<S> for Member
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        let caller = Caller::from_request_parts(parts, state).await?;
        let allowed = match caller.credential.kind() {
            CredentialKind::Session => true,
            CredentialKind::Read => is_safe(&parts.method),
            CredentialKind::Service | CredentialKind::Organization => false,
        };
        if allowed && !caller.person_removed {
            Ok(Self(caller))
        } else {
            Err(ApiError::Unauthorized)
        }
    }
}

/// The person a request is signed in as, for code outside the handlers such
/// as the Enterprise plan's settings: a browser or local tool session of a
/// member who was not removed. `None` without one, for an API token, and
/// for a browser request from another site.
///
/// # Errors
///
/// Fails if a query fails.
pub async fn signed_in(state: &AppState, headers: &HeaderMap) -> Result<Option<Caller>, ApiError> {
    if !same_origin(headers, &state.config.public_url) {
        return Ok(None);
    }
    match authenticate(headers, state).await {
        Ok(caller) if caller.credential.kind() == CredentialKind::Session => Ok(Some(caller)),
        Ok(_) | Err(ApiError::Unauthorized | ApiError::InvalidToken) => Ok(None),
        Err(error) => Err(error),
    }
}

fn is_safe(method: &Method) -> bool {
    method == Method::GET || method == Method::HEAD
}

/// A browser sends `Origin` on cross-site requests. Requests without it come
/// from the same site or from a tool, so only a different origin is refused.
fn same_origin(headers: &HeaderMap, public_url: &str) -> bool {
    headers
        .get(ORIGIN)
        .and_then(|origin| origin.to_str().ok())
        .is_none_or(|origin| origin.trim_end_matches('/') == public_url)
}

/// The token in `Authorization: Bearer …`, if any.
#[must_use]
pub fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

/// The value of the session cookie, if any.
#[must_use]
pub fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == SESSION_COOKIE)
        .map(|(_, value)| value)
        .filter(|value| !value.is_empty())
}

async fn authenticate(headers: &HeaderMap, state: &AppState) -> Result<Caller, ApiError> {
    if let Some(token) = bearer_token(headers) {
        let kind = [
            (secret::SERVICE, "service"),
            (secret::READ, "read"),
            (secret::ORGANIZATION, "organization"),
        ]
        .into_iter()
        .find(|(prefix, _)| token.starts_with(prefix));
        // A bearer token the service does not know asks for no sign-in: it
        // is mistyped, revoked, expired or of another instance.
        return match kind {
            Some((_, kind)) => api_token(state, token, kind).await,
            None if token.starts_with(secret::CLI) => {
                session(state, token, false)
                    .await
                    .map_err(|error| match error {
                        ApiError::Unauthorized => ApiError::InvalidToken,
                        other => other,
                    })
            }
            None => Err(ApiError::InvalidToken),
        };
    }
    match session_cookie(headers) {
        Some(token) => session(state, token, true).await,
        None => Err(ApiError::Unauthorized),
    }
}

async fn session(state: &AppState, token: &str, from_cookie: bool) -> Result<Caller, ApiError> {
    let hash = secret::hash(token, &state.config.secret_key);
    // `last_seen_at` moves at most once a minute, and never waits: a page
    // sends several requests at once with the same session, and each one
    // writing the same row made them queue on its lock while holding a
    // database connection, until the pool ran dry (2026-11-19).
    let row = sqlx::query!(
        r#"
        WITH found AS (
            SELECT s.token_hash, p.id, p.organization_id, p.email, s.client
            FROM sessions s
            JOIN people p ON p.id = s.person_id
            WHERE s.token_hash = $1
              AND s.expires_at > now()
              AND p.removed_at IS NULL
        ), touched AS (
            UPDATE sessions
            SET last_seen_at = now()
            WHERE token_hash IN (
                SELECT token_hash FROM sessions
                WHERE token_hash IN (SELECT token_hash FROM found)
                  AND last_seen_at < now() - interval '1 minute'
                FOR UPDATE SKIP LOCKED
            )
        )
        SELECT id AS "id!", organization_id AS "organization_id!",
               email AS "email!", client AS "client!"
        FROM found
        "#,
        hash
    )
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::Unauthorized)?;
    // A cookie only ever holds a browser session; a local tool's token is
    // only accepted as a bearer token.
    let credential = match (row.client.as_str(), from_cookie) {
        ("browser", true) => Credential::BrowserSession,
        ("local_tool", false) => Credential::LocalToolSession,
        _ => return Err(ApiError::Unauthorized),
    };
    Ok(Caller {
        organization_id: row.organization_id,
        person_id: row.id,
        email: row.email,
        role: role_of(state, row.organization_id, row.id).await?,
        person_removed: false,
        credential,
    })
}

async fn api_token(state: &AppState, token: &str, kind: &str) -> Result<Caller, ApiError> {
    let hash = secret::hash(token, &state.config.secret_key);
    let row = sqlx::query!(
        r#"
        UPDATE api_tokens t
        SET last_used_at = now()
        FROM people p
        WHERE t.token_hash = $1
          AND t.kind = $2
          AND t.revoked_at IS NULL
          AND p.id = t.person_id
        RETURNING t.id, t.organization_id, p.id AS person_id, p.email,
                  p.removed_at IS NOT NULL AS "person_removed!"
        "#,
        hash,
        kind
    )
    .fetch_optional(&state.db)
    .await?;
    let Some(row) = row else {
        note_refused(state, &hash, kind).await;
        return Err(ApiError::InvalidToken);
    };
    let credential = match kind {
        "service" => Credential::Service { token_id: row.id },
        "read" => Credential::Read { token_id: row.id },
        _ => Credential::Organization { token_id: row.id },
    };
    // A read token of a person who left reads nothing.
    if row.person_removed && credential.kind() == CredentialKind::Read {
        return Err(ApiError::Unauthorized);
    }
    Ok(Caller {
        organization_id: row.organization_id,
        person_id: row.person_id,
        email: row.email,
        role: role_of(state, row.organization_id, row.person_id).await?,
        person_removed: row.person_removed,
        credential,
    })
}

/// Notes that a revoked token was still sent, at most once a minute, so
/// Settings can show what still sends it. The caller is refused either
/// way; a failure to note it is only logged.
async fn note_refused(state: &AppState, hash: &[u8], kind: &str) {
    let noted = sqlx::query!(
        r#"UPDATE api_tokens SET last_refused_at = now()
           WHERE token_hash = $1 AND kind = $2 AND revoked_at IS NOT NULL
             AND (last_refused_at IS NULL OR last_refused_at < now() - interval '1 minute')"#,
        hash,
        kind
    )
    .execute(&state.db)
    .await;
    if let Err(error) = noted {
        tracing::warn!(%error, "could not note a revoked token's use");
    }
}

/// A person's role, from the grants their role gave them in the log.
async fn role_of(
    state: &AppState,
    organization_id: Uuid,
    person_id: Uuid,
) -> Result<Role, ApiError> {
    let log = crate::events::Log::load_grants(&state.db, organization_id).await?;
    Ok(crate::grants::role_of(&log, person_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(*name, HeaderValue::from_static(value));
        }
        map
    }

    #[test]
    fn bearer_tokens_are_read_from_the_authorization_header() {
        assert_eq!(
            bearer_token(&headers(&[("authorization", "Bearer tc_svc_abc")])),
            Some("tc_svc_abc")
        );
        assert_eq!(
            bearer_token(&headers(&[("authorization", "Basic abc")])),
            None
        );
        assert_eq!(
            bearer_token(&headers(&[("authorization", "Bearer ")])),
            None
        );
        assert_eq!(bearer_token(&headers(&[])), None);
    }

    #[test]
    fn the_session_cookie_is_found_among_others() {
        let map = headers(&[("cookie", "theme=dark; tc_session=tc_ses_abc; other=1")]);
        assert_eq!(session_cookie(&map), Some("tc_ses_abc"));
        assert_eq!(session_cookie(&headers(&[("cookie", "tc_session=")])), None);
        assert_eq!(session_cookie(&headers(&[("cookie", "x=1")])), None);
    }

    #[test]
    fn only_another_origin_is_refused() {
        let public = "https://app.tokencontroller.com";
        assert!(same_origin(&headers(&[]), public));
        assert!(same_origin(
            &headers(&[("origin", "https://app.tokencontroller.com")]),
            public
        ));
        assert!(!same_origin(
            &headers(&[("origin", "https://evil.example")]),
            public
        ));
    }

    #[test]
    fn roles_below_the_required_one_are_refused() {
        let caller = Caller {
            organization_id: Uuid::nil(),
            person_id: Uuid::nil(),
            email: "p@kestrel.example".to_owned(),
            role: Role::PeopleManager,
            person_removed: false,
            credential: Credential::BrowserSession,
        };
        assert!(caller.require_role(Role::AgentManager).is_ok());
        assert!(caller.require_role(Role::PeopleManager).is_ok());
        assert!(caller.require_role(Role::OrgManager).is_err());
        assert_eq!(caller.person().unwrap().as_str(), "p@kestrel.example");
        assert!(caller.require_session().is_ok());
        assert!(caller.require_person().is_ok());
        assert!(
            caller
                .require_credential(&[CredentialKind::Service])
                .is_err()
        );
    }

    #[test]
    fn a_cli_token_acts_for_its_person_but_never_for_the_organization() {
        let caller = |credential| Caller {
            organization_id: Uuid::nil(),
            person_id: Uuid::nil(),
            email: "p@kestrel.example".to_owned(),
            role: Role::AgentManager,
            person_removed: false,
            credential,
        };
        let cli = caller(Credential::LocalToolSession);
        assert!(cli.require_person().is_ok());
        assert!(cli.require_session().is_err());
        for token in [
            Credential::Service {
                token_id: Uuid::nil(),
            },
            Credential::Read {
                token_id: Uuid::nil(),
            },
            Credential::Organization {
                token_id: Uuid::nil(),
            },
        ] {
            assert!(caller(token).require_person().is_err());
        }
    }
}
