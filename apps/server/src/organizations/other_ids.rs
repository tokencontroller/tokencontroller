//! A member's other ids: emails and account ids their agents may report
//! instead of the address they sign in with, such as a claude.ai login or
//! the `enduser.id` an administrator sets for a cloud route. Telemetry finds
//! the person of a message by the member's email or any of these, ignoring
//! case (docs: Collect > Telemetry push, Account > Grants and roles).

use std::collections::{BTreeMap, BTreeSet};

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::error::ApiError;

/// The most other ids one member may have.
pub const MAX_OTHER_IDS: usize = 20;

/// The longest other id, as long as a tag value.
const MAX_CHARS: usize = 200;

/// Every member's email and other ids, lowercased, each with the email of
/// the member it names. A member's own email wins over another member's
/// other id. Removed members stay, so their past and late messages keep
/// their person.
///
/// # Errors
///
/// A database error.
pub async fn people_by_id(
    db: &PgPool,
    organization_id: Uuid,
) -> Result<BTreeMap<String, String>, ApiError> {
    let others = sqlx::query!(
        r#"SELECT o.other_id, p.email
           FROM person_other_ids o
           JOIN people p ON p.organization_id = o.organization_id AND p.id = o.person_id
           WHERE o.organization_id = $1"#,
        organization_id
    )
    .fetch_all(db)
    .await?;
    let mut people: BTreeMap<String, String> = others
        .into_iter()
        .map(|row| (row.other_id, row.email))
        .collect();
    let emails = sqlx::query_scalar!(
        "SELECT email FROM people WHERE organization_id = $1",
        organization_id
    )
    .fetch_all(db)
    .await?;
    for email in emails {
        people.insert(email.clone(), email);
    }
    Ok(people)
}

/// The emails, lowercased, of members who hold an organization token made
/// for them alone that is not revoked. Telemetry sent with a shared
/// organization token cannot name them: their own token is the proof, and
/// a claim of their id through the shared token stays on _no person_
/// (ADR 0046).
///
/// # Errors
///
/// A database error.
pub async fn with_own_token(
    db: &PgPool,
    organization_id: Uuid,
) -> Result<BTreeSet<String>, ApiError> {
    let emails = sqlx::query_scalar!(
        r#"SELECT DISTINCT lower(p.email) AS "email!"
           FROM api_tokens t
           JOIN people p ON p.id = t.person_id
           WHERE t.organization_id = $1 AND t.kind = 'organization'
             AND t.pins_person AND t.revoked_at IS NULL"#,
        organization_id
    )
    .fetch_all(db)
    .await?;
    Ok(emails.into_iter().collect())
}

/// Each member's other ids, by member, in alphabetical order.
///
/// # Errors
///
/// A database error.
pub async fn of_members(
    db: &PgPool,
    organization_id: Uuid,
) -> Result<BTreeMap<Uuid, Vec<String>>, ApiError> {
    let rows = sqlx::query!(
        r#"SELECT person_id, other_id FROM person_other_ids
           WHERE organization_id = $1
           ORDER BY other_id"#,
        organization_id
    )
    .fetch_all(db)
    .await?;
    let mut by_member: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
    for row in rows {
        by_member
            .entry(row.person_id)
            .or_default()
            .push(row.other_id);
    }
    Ok(by_member)
}

/// Other ids as stored: spaces at either end removed, lowercased, empty
/// ones and the member's own email left out, each once.
///
/// # Errors
///
/// [`ApiError::BadRequest`] for more than [`MAX_OTHER_IDS`] ids, or an id
/// that is too long or holds a control character or a space.
pub fn clean(ids: &[String], own_email: &str) -> Result<Vec<String>, ApiError> {
    let mut cleaned: Vec<String> = Vec::new();
    for id in ids {
        let id = id.trim().to_lowercase();
        if id.is_empty() || id == own_email || cleaned.contains(&id) {
            continue;
        }
        if id.chars().count() > MAX_CHARS || id.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(ApiError::BadRequest(format!(
                "{id:?} cannot be an other id: at most {MAX_CHARS} characters, with no spaces"
            )));
        }
        cleaned.push(id);
    }
    if cleaned.len() > MAX_OTHER_IDS {
        return Err(ApiError::BadRequest(format!(
            "A member has at most {MAX_OTHER_IDS} other ids."
        )));
    }
    cleaned.sort();
    Ok(cleaned)
}

/// Replaces a member's other ids with `ids`, as [`clean`] gives them.
///
/// # Errors
///
/// [`ApiError::Conflict`] when an id is another member's email or other
/// id, or a database error.
pub async fn set(
    conn: &mut PgConnection,
    organization_id: Uuid,
    person_id: Uuid,
    ids: &[String],
) -> Result<(), ApiError> {
    let taken = sqlx::query_scalar!(
        r#"SELECT email AS "id!" FROM people
             WHERE organization_id = $1 AND id <> $2 AND email = ANY($3)
           UNION ALL
           SELECT other_id FROM person_other_ids
             WHERE organization_id = $1 AND person_id <> $2 AND other_id = ANY($3)
           LIMIT 1"#,
        organization_id,
        person_id,
        ids
    )
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(taken) = taken {
        return Err(ApiError::Conflict(format!(
            "{taken} already names another member."
        )));
    }
    sqlx::query!(
        "DELETE FROM person_other_ids WHERE organization_id = $1 AND person_id = $2",
        organization_id,
        person_id
    )
    .execute(&mut *conn)
    .await?;
    for id in ids {
        sqlx::query!(
            r#"INSERT INTO person_other_ids (organization_id, person_id, other_id)
               VALUES ($1, $2, $3)"#,
            organization_id,
            person_id,
            id
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| (*text).to_owned()).collect()
    }

    #[test]
    fn other_ids_are_lowercased_once_and_never_the_own_email() {
        let cleaned = clean(
            &ids(&[
                " Mara.Home@Example.com ",
                "mara.home@example.com",
                "",
                "M.Ortner@kestrel.example",
                "ACCOUNT-7f3a",
            ]),
            "m.ortner@kestrel.example",
        )
        .unwrap();
        assert_eq!(cleaned, ids(&["account-7f3a", "mara.home@example.com"]));
    }

    #[test]
    fn an_other_id_with_a_space_or_too_long_is_refused() {
        assert!(clean(&ids(&["mara home"]), "m.ortner@kestrel.example").is_err());
        let long = "a".repeat(MAX_CHARS + 1);
        assert!(clean(&ids(&[&long]), "m.ortner@kestrel.example").is_err());
        let longest = "a".repeat(MAX_CHARS);
        assert!(clean(&ids(&[&longest]), "m.ortner@kestrel.example").is_ok());
    }

    #[test]
    fn a_member_has_at_most_twenty_other_ids() {
        let many: Vec<String> = (0..=MAX_OTHER_IDS).map(|n| format!("id-{n}")).collect();
        assert!(clean(&many, "m.ortner@kestrel.example").is_err());
        assert!(clean(&many[1..], "m.ortner@kestrel.example").is_ok());
    }
}
