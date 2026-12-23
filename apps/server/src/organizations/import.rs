//! Importing people from a CSV file (docs: Account > People): one row per
//! person with their email, and optionally their name, role, attributes
//! (such as `team`) and other ids. New addresses are invited, members
//! already on record get the attributes and other ids of their row. Values
//! of an attribute that are not on record yet, such as a new team, are
//! added. Nothing is written while a row has an error.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokencontroller_core::{AttributeValue, PersonAttribute, Record, TagName, TagValue};
use utoipa::ToSchema;
use uuid::Uuid;

use super::Role;
use super::members::{self, InviteSetup, MemberStatus};
use crate::AppState;
use crate::error::ApiError;
use crate::events::json::TagsSchema;
use crate::events::{self, Log, access};
use crate::sign_in::{Member, domain_allowed, normalize_email};
use crate::{grants, tags};

/// The most rows one import takes.
pub const MAX_ROWS: usize = 1_000;

/// Columns every file may have besides attribute names.
const EMAIL: &str = "email";
const NAME: &str = "name";
const ROLE: &str = "role";
const OTHER_IDS: [&str; 2] = ["other_ids", "other ids"];
/// Google Workspace's column of each person's organizational unit, a path
/// such as `/Engineering/Data`.
const ORG_UNIT_PATH: &str = "org unit path";

/// A CSV file of people to import.
#[derive(Debug, Deserialize, ToSchema)]
pub struct PeopleImport {
    /// The file's text. A header row names the columns: `email` (needed),
    /// `name`, `role` (`agent manager` or `org manager`), `other_ids`
    /// (separated by spaces or semicolons), and any attribute name of the
    /// organization, such as `team` or `department`.
    pub csv: String,
    /// Only check the file and answer what an import would do.
    #[serde(default)]
    pub preview: bool,
    /// Email an invite to each new person, and to each member in the file
    /// who was invited and never sent one. Default: yes.
    #[serde(default = "yes")]
    pub send_invites: bool,
    /// How the invites tell people to send usage. Default: `telemetry`
    /// when the organization sends telemetry, else `install`.
    #[serde(default)]
    pub setup: Option<InviteSetup>,
    /// Columns to read as an attribute of another name: the column as
    /// `left_out_columns` names it, to the attribute name, such as
    /// `{"org unit path": "team"}`. A value that is a path, such as
    /// Google Workspace's `/Engineering/Data`, is read as its last part,
    /// `Data`.
    #[serde(default)]
    #[schema(value_type = TagsSchema)]
    pub columns: BTreeMap<String, String>,
}

const fn yes() -> bool {
    true
}

/// What happens to one row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImportOutcome {
    /// A new person, invited.
    Invite,
    /// A member on record whose name, attributes or other ids change.
    Update,
    /// A member on record whom the row does not change.
    Unchanged,
    /// The row cannot be imported; see `error`.
    Error,
}

/// One row of the file, as the import reads it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ImportRow {
    /// The line in the file, counting the header as line 1.
    pub line: u64,
    pub email: String,
    pub name: String,
    /// The role a new person gets. Members on record keep theirs.
    pub role: Role,
    /// The row's attributes, such as `{"team": "web"}`.
    #[schema(value_type = TagsSchema)]
    pub attributes: BTreeMap<String, String>,
    pub other_ids: Vec<String>,
    pub outcome: ImportOutcome,
    /// Messages on _no person_ whose ids name the row's person, by its
    /// email or one of its other ids, and that move to them when the
    /// import is written: the rule the move itself uses.
    pub moves: u64,
    /// Messages on _no person_ whose ids name the row's person but that
    /// stay there: claimed through the shared token while the person holds
    /// a token of their own (ADR 0046), or dated before the cutoff.
    pub stays: u64,
    /// Why the row cannot be imported.
    #[schema(required = true)]
    pub error: Option<String>,
}

/// What an import did, or would do in a preview.
#[derive(Debug, Serialize, ToSchema)]
pub struct PeopleImported {
    pub rows: Vec<ImportRow>,
    /// New people invited.
    pub invited: usize,
    /// Members on record changed.
    pub updated: usize,
    /// Members on record in the file who were invited and never sent the
    /// invite, such as after an import without invites. An import with
    /// `send_invites` sends it.
    pub uninvited: usize,
    /// Invites mailed by this import: the new people's and the uninvited
    /// members'. 0 in a preview or without `send_invites`.
    pub invites_sent: usize,
    /// Attribute values added because a row named them, such as `team: data`.
    /// A value on record, or one an earlier row names, that differs only
    /// in case is taken as it is: `Data` is `data`.
    pub new_values: Vec<String>,
    /// Rows with an error. An import with any is refused.
    pub errors: usize,
    /// Columns of a directory's export that are no attribute name of the
    /// organization, as the import names them (lower case, without a
    /// bracketed note): left out. A file written for the import is refused
    /// for such a column instead.
    pub left_out_columns: Vec<String>,
    /// Rows left out because the directory's export says the account is
    /// suspended, archived (Google Workspace) or not enabled (Microsoft
    /// Entra).
    pub inactive: usize,
    /// Messages on _no person_ that move to the people in the file.
    pub moves: u64,
    /// Messages on _no person_ that name people in the file and stay
    /// there: claimed through the shared token while the person holds a
    /// token of their own.
    pub stay_claimed: u64,
    /// Messages on _no person_ that name people in the file and stay
    /// there because they are dated before the cutoff and you hold no
    /// adjust.
    pub stay_before_cutoff: u64,
    /// Whether anything was written: false for a preview.
    pub imported: bool,
}

/// A member on record, as an import row meets them.
struct Known {
    id: Uuid,
    name: String,
    role: Role,
    attributes: BTreeMap<String, String>,
    other_ids: Vec<String>,
    /// Invited, not signed in, and never sent the invite.
    uninvited: bool,
}

/// One row read from the file, before it is checked against the record.
struct Read {
    line: u64,
    email: String,
    name: Option<String>,
    role: Option<Role>,
    attributes: BTreeMap<String, String>,
    other_ids: Vec<String>,
    error: Option<String>,
}

/// Import people from a CSV file: invite the new ones and set the
/// attributes and other ids of everyone in it. Org managers only. With
/// `preview`, nothing is written.
#[utoipa::path(
    post,
    path = "/members/import",
    tag = "members",
    request_body = PeopleImport,
    responses(
        (status = OK, body = PeopleImported),
        (status = BAD_REQUEST, description = "The file cannot be read, or a row has an error", body = crate::error::ErrorBody),
        (status = CONFLICT, description = "The new people would pass the member limit", body = crate::error::ErrorBody),
    ),
)]
pub(super) async fn import_people(
    State(state): State<AppState>,
    member: Member,
    Json(request): Json<PeopleImport>,
) -> Result<Json<PeopleImported>, ApiError> {
    member.require_session()?;
    let log = Log::load(&state, member.organization_id).await?;
    let fold = log.fold(OffsetDateTime::now_utc())?;
    let caller = member.person()?;
    access::require_org_manager(&fold, &caller)?;
    let organization_id = member.organization_id;

    let mut header = Header::read(&request.csv)?;
    header.read_as(&request.columns)?;
    let (columns, left_out_columns) = pick_columns(&state, organization_id, &header).await?;
    let (read, inactive) = read_rows(&request.csv, &header, &columns)?;
    let known = known_members(&state, organization_id).await?;
    let (mut rows, new_values) =
        check_against_record(&state, organization_id, &fold, &known, read).await?;
    let rules =
        crate::ingest::no_person::ClaimRules::load(&state, organization_id, &fold, &caller).await?;
    let fates = count_moves(&fold, rules, &mut rows);
    let count = |outcome: ImportOutcome| rows.iter().filter(|row| row.outcome == outcome).count();
    let invited = count(ImportOutcome::Invite);
    let updated = count(ImportOutcome::Update);
    let errors = count(ImportOutcome::Error);
    let uninvited = uninvited_in(&rows, &known);
    let mut answer = PeopleImported {
        new_values: new_values
            .iter()
            .map(|(name, key)| format!("{name}: {key}"))
            .collect(),
        rows,
        invited,
        updated,
        uninvited: uninvited.len(),
        invites_sent: 0,
        errors,
        left_out_columns,
        inactive,
        moves: fates.moves,
        stay_claimed: fates.refused,
        stay_before_cutoff: fates.before_cutoff,
        imported: false,
    };
    check_room(&state, organization_id, invited).await?;
    if request.preview {
        return Ok(Json(answer));
    }
    if let Some(first) = answer.rows.iter().find(|row| row.error.is_some()) {
        return Err(ApiError::BadRequest(format!(
            "Line {}: {} Nothing was imported; fix the file and try again.",
            first.line,
            first.error.as_deref().unwrap_or_default()
        )));
    }
    let new_people = write(
        &state,
        &log,
        &caller,
        member.person_id,
        &known,
        &answer.rows,
        &new_values,
    )
    .await?;
    crate::ingest::no_person::claim(&state, organization_id, &caller).await?;
    super::record_audit_event(
        &state,
        organization_id,
        Some(member.person_id),
        "members.imported",
        None,
    );
    if request.send_invites {
        let due: Vec<Uuid> = new_people.into_iter().chain(uninvited).collect();
        answer.invites_sent = members::send_unsent(
            &state,
            member.person_id,
            organization_id,
            Some(&due),
            request.setup,
        )
        .await?
        .sent;
    }
    answer.imported = true;
    Ok(Json(answer))
}

/// Checks the rows read from a file against the organization's record
/// (sign-in domains, other organizations' members, other ids on record).
async fn check_against_record(
    state: &AppState,
    organization_id: Uuid,
    fold: &tokencontroller_core::state::State,
    known: &BTreeMap<String, Known>,
    read: Vec<Read>,
) -> Result<(Vec<ImportRow>, BTreeSet<(String, String)>), ApiError> {
    let taken_ids = super::other_ids::people_by_id(&state.db, organization_id).await?;
    let domains = sqlx::query_scalar!(
        "SELECT sign_in_domains FROM organizations WHERE id = $1",
        organization_id
    )
    .fetch_one(&state.db)
    .await?;
    let elsewhere = sqlx::query_scalar!(
        "SELECT email FROM people WHERE organization_id <> $1 AND removed_at IS NULL AND email = ANY($2)",
        organization_id,
        &read.iter().map(|row| row.email.clone()).collect::<Vec<_>>()
    )
    .fetch_all(&state.db)
    .await?;

    Ok(check_rows(
        read,
        &Context {
            fold,
            known,
            taken_ids: &taken_ids,
            domains: &domains,
            elsewhere: &elsewhere,
        },
    ))
}

/// Each attribute's values on record by name and key in lower case, with
/// the key as it is on record.
fn values_by_case(fold: &tokencontroller_core::state::State) -> BTreeMap<(String, String), String> {
    fold.values()
        .attribute_values()
        .map(|value| {
            (
                (
                    value.name.as_str().to_owned(),
                    value.key.as_str().to_lowercase(),
                ),
                value.key.as_str().to_owned(),
            )
        })
        .collect()
}

/// Reads each of a row's attribute values as the one on record, or the one
/// an earlier row named, that differs only in case, so `Data` is the
/// `data` there is (onboarding round 9); a new value is remembered for the
/// rows after it.
fn same_case(
    by_case: &mut BTreeMap<(String, String), String>,
    attributes: &mut BTreeMap<String, String>,
) {
    for (name, key) in attributes {
        let same = by_case
            .entry((name.clone(), key.to_lowercase()))
            .or_insert_with(|| key.clone());
        same.clone_into(key);
    }
}

/// The members on record in good rows who were invited and never sent the
/// invite.
fn uninvited_in(rows: &[ImportRow], known: &BTreeMap<String, Known>) -> Vec<Uuid> {
    rows.iter()
        .filter(|row| row.error.is_none())
        .filter_map(|row| known.get(&row.email))
        .filter(|found| found.uninvited)
        .map(|found| found.id)
        .collect()
}

/// How many messages on _no person_ the people in a file name, by fate.
#[derive(Debug, Default, PartialEq, Eq)]
struct Fates {
    moves: u64,
    refused: u64,
    before_cutoff: u64,
}

/// Sets on each good row how many messages on _no person_ move to it and
/// how many name it but stay, by the rule [`crate::ingest::no_person::claim`]
/// moves them with once the file's people and other ids are on record.
fn count_moves(
    fold: &tokencontroller_core::state::State,
    mut rules: crate::ingest::no_person::ClaimRules,
    rows: &mut [ImportRow],
) -> Fates {
    use crate::ingest::no_person::Fate;
    let good = || rows.iter().filter(|row| row.error.is_none());
    // A member's own email wins over another member's other id.
    for row in good() {
        for id in &row.other_ids {
            rules
                .people
                .entry(id.to_lowercase())
                .or_insert_with(|| row.email.clone());
        }
    }
    for row in good() {
        rules.people.insert(row.email.clone(), row.email.clone());
    }
    let in_file: BTreeSet<String> = good().map(|row| row.email.clone()).collect();
    let mut by_email: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut fates = Fates::default();
    let mut counted = BTreeSet::new();
    for named in rules.named(fold) {
        let email = named.email.to_lowercase();
        if !in_file.contains(&email) || !counted.insert(named.recorded.value.key()) {
            continue;
        }
        let (moving, staying) = by_email.entry(email).or_default();
        let (row, total) = match named.fate {
            Fate::Moves => (moving, &mut fates.moves),
            Fate::Refused => (staying, &mut fates.refused),
            Fate::BeforeCutoff => (staying, &mut fates.before_cutoff),
        };
        *row = row.saturating_add(1);
        *total = total.saturating_add(1);
    }
    for row in rows.iter_mut().filter(|row| row.error.is_none()) {
        if let Some(&(moves, stays)) = by_email.get(&row.email) {
            row.moves = moves;
            row.stays = stays;
        }
    }
    fates
}

/// What the rows of a file are checked against.
struct Context<'a> {
    fold: &'a tokencontroller_core::state::State,
    known: &'a BTreeMap<String, Known>,
    /// Every member's email and other ids, with the email of whom each names.
    taken_ids: &'a BTreeMap<String, String>,
    domains: &'a [String],
    /// Addresses in the file that are members of another organization.
    elsewhere: &'a [String],
}

/// Checks each row against the record: what it would do, its error, and
/// the attribute values the file names that are not on record yet.
fn check_rows(
    read: Vec<Read>,
    context: &Context<'_>,
) -> (Vec<ImportRow>, BTreeSet<(String, String)>) {
    let Context {
        fold,
        known,
        taken_ids,
        domains,
        elsewhere,
    } = *context;
    let mut rows = Vec::with_capacity(read.len());
    let mut new_values: BTreeSet<(String, String)> = BTreeSet::new();
    let mut by_case = values_by_case(fold);
    // Other ids named in this file so far, by the email of their row.
    let mut ids_in_file: BTreeMap<String, String> = BTreeMap::new();
    for mut row in read {
        same_case(&mut by_case, &mut row.attributes);
        let found = known.get(&row.email);
        let mut error = row.error.clone();
        if error.is_none() && found.is_none() {
            if !domain_allowed(&row.email, domains) {
                error = Some(format!("Sign-in is limited to {}.", domains.join(", ")));
            } else if elsewhere.contains(&row.email) {
                error = Some(
                    "A member of another organization. One account belongs to one organization."
                        .to_owned(),
                );
            }
        }
        let mut other_ids = row.other_ids.clone();
        if let Some(found) = found {
            other_ids.extend(found.other_ids.iter().cloned());
        }
        let other_ids = match super::other_ids::clean(&other_ids, &row.email) {
            Ok(ids) => ids,
            Err(problem) => {
                error.get_or_insert_with(|| problem.to_string());
                Vec::new()
            }
        };
        for id in &other_ids {
            let holder = taken_ids
                .get(id)
                .filter(|holder| **holder != row.email)
                .or_else(|| ids_in_file.get(id).filter(|holder| **holder != row.email));
            if let Some(holder) = holder {
                error.get_or_insert_with(|| format!("{id} already names {holder}."));
            }
            ids_in_file.insert(id.clone(), row.email.clone());
        }
        for (name, key) in &row.attributes {
            let known_value = TagName::new(name)
                .ok()
                .zip(TagValue::new(key).ok())
                .and_then(|(name, key)| fold.values().attribute_value(&name, &key).cloned());
            if known_value.is_none() {
                new_values.insert((name.clone(), key.clone()));
            }
        }
        let name = row
            .name
            .clone()
            .or_else(|| found.map(|known| known.name.clone()))
            .unwrap_or_default();
        let outcome = if error.is_some() {
            ImportOutcome::Error
        } else if let Some(found) = found {
            let changes = found.name != name
                || found.other_ids != other_ids
                || row
                    .attributes
                    .iter()
                    .any(|(attribute, key)| found.attributes.get(attribute) != Some(key));
            if changes {
                ImportOutcome::Update
            } else {
                ImportOutcome::Unchanged
            }
        } else {
            ImportOutcome::Invite
        };
        rows.push(ImportRow {
            line: row.line,
            email: row.email,
            name,
            role: found.map_or_else(
                || row.role.unwrap_or(Role::AgentManager),
                |known| known.role,
            ),
            attributes: row.attributes,
            other_ids,
            outcome,
            error,
            moves: 0,
            stays: 0,
        });
    }

    (rows, new_values)
}

/// Refuses an import whose new people would pass the organization's
/// member limit.
async fn check_room(
    state: &AppState,
    organization_id: Uuid,
    invited: usize,
) -> Result<(), ApiError> {
    if let Some(limit) = super::member_limit(state, organization_id).await? {
        let members = super::member_count(&state.db, organization_id).await?;
        let after = members.saturating_add(i64::try_from(invited).unwrap_or(i64::MAX));
        if after > limit.max {
            return Err(ApiError::Conflict(format!(
                "The file adds {invited} people to {members} members, past the limit of {}. {}",
                limit.max, limit.message
            )));
        }
    }
    Ok(())
}

/// Writes an import that has no error, in one transaction. Returns each
/// new person, whose invite is not sent yet.
async fn write(
    state: &AppState,
    log: &Log,
    caller: &TagValue,
    caller_id: Uuid,
    known: &BTreeMap<String, Known>,
    rows: &[ImportRow],
    new_values: &BTreeSet<(String, String)>,
) -> Result<Vec<Uuid>, ApiError> {
    let organization_id = log.organization_id;
    let slug = sqlx::query_scalar!(
        "SELECT slug FROM organizations WHERE id = $1",
        organization_id
    )
    .fetch_one(&state.db)
    .await?;
    let today = tokencontroller_core::price::date_of(OffsetDateTime::now_utc());
    let mut new_events = Vec::new();
    for (name, key) in new_values {
        new_events.push(
            events::event(Record::AttributeValue(AttributeValue {
                name: events::json::tag_name(name)?,
                key: events::json::tag_value(name, key)?,
                title: None,
                defaults: tokencontroller_core::Tags::new(),
            }))?
            .by(caller.clone()),
        );
    }
    let mut tx = state.db.begin().await?;
    let mut invites = Vec::new();
    for row in rows {
        let person = events::person(&row.email)?;
        let found = known.get(&row.email);
        let person_id = match (row.outcome, found) {
            (ImportOutcome::Invite, _) => {
                let person_id = sqlx::query_scalar!(
                    r#"INSERT INTO people (organization_id, email, name)
                       VALUES ($1, $2, $3) RETURNING id"#,
                    organization_id,
                    row.email,
                    row.name
                )
                .fetch_one(&mut *tx)
                .await?;
                let code = members::new_invite_code(&slug)?;
                sqlx::query!(
                    "INSERT INTO invites (code, organization_id, person_id, created_by) VALUES ($1, $2, $3, $4)",
                    code,
                    organization_id,
                    person_id,
                    caller_id
                )
                .execute(&mut *tx)
                .await?;
                grants::set_role_grants(
                    &mut tx,
                    log,
                    person_id,
                    &person,
                    row.role,
                    &[],
                    Some(caller),
                )
                .await?;
                invites.push(person_id);
                person_id
            }
            (ImportOutcome::Update, Some(found)) => {
                sqlx::query!(
                    "UPDATE people SET name = $3 WHERE id = $1 AND organization_id = $2",
                    found.id,
                    organization_id,
                    row.name
                )
                .execute(&mut *tx)
                .await?;
                found.id
            }
            _ => continue,
        };
        super::other_ids::set(&mut tx, organization_id, person_id, &row.other_ids).await?;
        for (attribute, key) in &row.attributes {
            let had = found.and_then(|known| known.attributes.get(attribute));
            if had == Some(key) {
                continue;
            }
            new_events.push(
                events::event(Record::PersonAttribute(PersonAttribute {
                    person: person.clone(),
                    name: events::json::tag_name(attribute)?,
                    key: events::json::tag_value(attribute, key)?,
                    // A changed attribute holds from today; a first one
                    // holds for every day.
                    from: had.map(|_| today),
                }))?
                .by(caller.clone()),
            );
        }
    }
    log.check_with(&new_events)?;
    for event in &new_events {
        events::append(&mut tx, organization_id, event).await?;
    }
    tx.commit().await?;
    Ok(invites)
}

/// The members on record, by email, with what an import row may change.
async fn known_members(
    state: &AppState,
    organization_id: Uuid,
) -> Result<BTreeMap<String, Known>, ApiError> {
    Ok(super::members(state, organization_id)
        .await?
        .into_iter()
        .filter(|member| member.status != MemberStatus::Removed)
        .map(|member| {
            (
                member.email,
                Known {
                    id: member.id,
                    name: member.name,
                    role: member.role,
                    attributes: member.attributes,
                    other_ids: member.other_ids,
                    uninvited: member.status == MemberStatus::Invited
                        && member.invite_sent_at.is_none()
                        && member.invite_link_shown_at.is_none(),
                },
            )
        })
        .collect())
}

/// Column names that mean `email` in a directory's export: Google
/// Workspace's user download (`Email Address [Required]`), Microsoft Entra's
/// (`mail`), Okta's (`Primary email`) and other common spellings.
const EMAIL_ALIASES: [&str; 6] = [
    "email address",
    "e-mail",
    "mail",
    "primary email",
    "work email",
    "email_address",
];

/// Column names that mean `name`.
const NAME_ALIASES: [&str; 3] = ["display name", "displayname", "full name"];

/// A first and a last name, joined into `name` when the file has none.
const FIRST_NAME: &str = "first name";
const LAST_NAME: &str = "last name";
const FIRST_NAME_ALIASES: [&str; 3] = ["given name", "givenname", "firstname"];
const LAST_NAME_ALIASES: [&str; 3] = ["surname", "family name", "lastname"];

/// Entra's sign-in name, read as the email when the file has no other.
const USER_PRINCIPAL_NAME: &str = "userprincipalname";

/// A directory's state of an account: Google Workspace's `Status [Read
/// Only]` and `New Status [Upload Only]` (`Suspended`, `Archived`), and
/// Entra's `accountEnabled` (`False`). Such rows are left out.
const STATUS: &str = "status";
const NEW_STATUS: &str = "new status";
const ACCOUNT_ENABLED: &str = "accountenabled";

/// The header row of a file, its columns named as the import reads them.
struct Header {
    /// Each column's name in file order: lower case, without a bracketed
    /// note such as Google Workspace's `[Required]`, aliases read as
    /// `email`, `name`, `first name` and `last name`.
    names: Vec<String>,
    separator: u8,
    /// A directory's export rather than a file written for the import: its
    /// email column has another name, or its headers carry bracketed notes.
    /// Its columns that are no attribute name are left out, not refused.
    export: bool,
    /// Columns read as an attribute of another name whose values are
    /// paths, by the attribute name: each value is its last part.
    paths: BTreeSet<String>,
}

impl Header {
    /// Reads the header row.
    ///
    /// # Errors
    ///
    /// [`ApiError::BadRequest`] when the file is empty, cannot be read, has
    /// no email column or names a column twice.
    fn read(text: &str) -> Result<Self, ApiError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let first = text
            .lines()
            .next()
            .filter(|line| !line.trim().is_empty())
            .ok_or_else(|| ApiError::BadRequest("The file is empty.".to_owned()))?;
        let separator = if first.matches(';').count() > first.matches(',').count() {
            b';'
        } else {
            b','
        };
        let mut reader = reader(text, separator);
        let mut export = false;
        let mut names: Vec<String> = Vec::new();
        for header in reader.headers().map_err(|error| unreadable(&error))? {
            let lower = header.trim().to_lowercase();
            let bare = match lower
                .strip_suffix(']')
                .and_then(|rest| rest.split_once('['))
            {
                Some((bare, _note)) => {
                    export = true;
                    bare.trim().to_owned()
                }
                None => lower,
            };
            let name = if EMAIL_ALIASES.contains(&bare.as_str()) {
                export = true;
                EMAIL.to_owned()
            } else if NAME_ALIASES.contains(&bare.as_str()) {
                NAME.to_owned()
            } else if FIRST_NAME_ALIASES.contains(&bare.as_str()) {
                FIRST_NAME.to_owned()
            } else if LAST_NAME_ALIASES.contains(&bare.as_str()) {
                LAST_NAME.to_owned()
            } else {
                bare
            };
            names.push(name);
        }
        if !names.iter().any(|name| name == EMAIL)
            && let Some(upn) = names.iter_mut().find(|name| *name == USER_PRINCIPAL_NAME)
        {
            EMAIL.clone_into(upn);
            export = true;
        }
        if !names.iter().any(|name| name == EMAIL) {
            return Err(ApiError::BadRequest(
                "The file needs an email column, such as: email,name,team. A directory's export works too, such as Google Workspace's user download (Email Address [Required]) or Microsoft Entra's (mail)."
                    .to_owned(),
            ));
        }
        let mut seen = BTreeSet::new();
        for name in &names {
            if !name.is_empty() && !seen.insert(name.as_str()) {
                return Err(ApiError::BadRequest(format!(
                    "The column {name:?} is there twice."
                )));
            }
        }
        Ok(Self {
            names,
            separator,
            export,
            paths: BTreeSet::new(),
        })
    }

    /// Renames columns to the attribute names `columns` gives them, by
    /// the column's name as the import names it. A Google Workspace org
    /// unit path is read as its last part.
    ///
    /// # Errors
    ///
    /// [`ApiError::BadRequest`] when the file has no such column, or the
    /// attribute is a column of the file already.
    fn read_as(&mut self, columns: &BTreeMap<String, String>) -> Result<(), ApiError> {
        for (column, attribute) in columns {
            let column = column.trim().to_lowercase();
            let attribute = attribute.trim().to_lowercase();
            if attribute.is_empty() || attribute == column {
                continue;
            }
            if self.names.contains(&attribute) {
                return Err(ApiError::BadRequest(format!(
                    "The file has a column {attribute:?} already: read {column:?} as another attribute, or leave it out."
                )));
            }
            let name = self
                .names
                .iter_mut()
                .find(|name| **name == column)
                .ok_or_else(|| {
                    ApiError::BadRequest(format!("The file has no column {column:?}."))
                })?;
            attribute.clone_into(name);
            if column == ORG_UNIT_PATH {
                self.paths.insert(attribute);
            }
        }
        Ok(())
    }

    /// The columns that may be attribute names: every one the import does
    /// not read itself.
    fn attribute_columns(&self) -> Vec<String> {
        self.names
            .iter()
            .filter(|name| {
                !name.is_empty()
                    && ![
                        EMAIL,
                        NAME,
                        ROLE,
                        FIRST_NAME,
                        LAST_NAME,
                        USER_PRINCIPAL_NAME,
                    ]
                    .contains(&name.as_str())
                    && !OTHER_IDS.contains(&name.as_str())
                    && !self.is_status(name)
            })
            .cloned()
            .collect()
    }

    /// Whether a column holds a directory's state of the account.
    fn is_status(&self, name: &str) -> bool {
        name == ACCOUNT_ENABLED || (self.export && (name == STATUS || name == NEW_STATUS))
    }
}

/// A CSV reader of the file without its byte order mark.
fn reader(text: &str, separator: u8) -> csv::Reader<&[u8]> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    csv::ReaderBuilder::new()
        .delimiter(separator)
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(text.as_bytes())
}

/// A file that cannot be read as CSV.
fn unreadable(error: &csv::Error) -> ApiError {
    ApiError::BadRequest(format!("The file cannot be read: {error}"))
}

/// The attribute columns of a file the import takes, and the columns it
/// leaves out, by their names in the file.
///
/// # Errors
///
/// [`ApiError::BadRequest`] for a column that is no attribute name of the
/// organization in a file written for the import; a directory's export
/// leaves such columns out instead. A database error.
async fn pick_columns(
    state: &AppState,
    organization_id: Uuid,
    header: &Header,
) -> Result<(Vec<String>, Vec<String>), ApiError> {
    let mut taken = Vec::new();
    let mut left_out = Vec::new();
    for column in header.attribute_columns() {
        if tags::kind_of(&state.db, organization_id, &column).await? == Some(tags::Kind::Attribute)
        {
            taken.push(column);
        } else if header.export {
            left_out.push(column);
        } else {
            return Err(ApiError::BadRequest(format!(
                "The column {column:?} is no attribute name of the organization. Add it under Attributes, or leave the column out."
            )));
        }
    }
    Ok((taken, left_out))
}

/// The rows of a file, and how many it left out because the directory
/// says the account is suspended, archived or disabled. Only `columns` are
/// read as attributes.
///
/// # Errors
///
/// [`ApiError::BadRequest`] when the file cannot be read, has no person or
/// more than [`MAX_ROWS`] rows.
fn read_rows(
    text: &str,
    header: &Header,
    columns: &[String],
) -> Result<(Vec<Read>, usize), ApiError> {
    let mut reader = reader(text, header.separator);
    let mut rows: Vec<Read> = Vec::new();
    let mut inactive = 0_usize;
    let mut emails = BTreeSet::new();
    for record in reader.records() {
        let record = record.map_err(|error| unreadable(&error))?;
        let cells: BTreeMap<&str, &str> = header
            .names
            .iter()
            .map(String::as_str)
            .zip(record.iter())
            .filter(|(name, value)| !name.is_empty() && !value.is_empty())
            .collect();
        if cells.is_empty() {
            continue;
        }
        if cells
            .iter()
            .any(|(name, value)| header.is_status(name) && inactive_status(name, value))
        {
            inactive = inactive.saturating_add(1);
            continue;
        }
        if rows.len() >= MAX_ROWS {
            return Err(ApiError::BadRequest(format!(
                "One import takes at most {MAX_ROWS} people."
            )));
        }
        let line = record.position().map_or(0, csv::Position::line);
        let mut row = read_row(line, &cells, columns);
        for (attribute, value) in &mut row.attributes {
            if header.paths.contains(attribute) {
                *value = last_part(value).to_owned();
            }
        }
        row.attributes.retain(|_, value| !value.is_empty());
        if !emails.insert(row.email.clone()) && !row.email.is_empty() {
            row.error
                .get_or_insert_with(|| format!("{} is in the file twice.", row.email));
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(ApiError::BadRequest(if inactive > 0 {
            "Every person in the file is suspended, archived or disabled in the directory."
                .to_owned()
        } else {
            "The file has a header and no people.".to_owned()
        }));
    }
    Ok((rows, inactive))
}

/// The last part of a path such as `/Engineering/Data`: `Data`. The root,
/// `/`, has none.
fn last_part(path: &str) -> &str {
    path.trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim()
}

/// Whether a directory's status cell says the account is not in use.
fn inactive_status(name: &str, value: &str) -> bool {
    let value = value.trim().to_lowercase();
    if name == ACCOUNT_ENABLED {
        value == "false"
    } else {
        value == "suspended" || value == "archived"
    }
}

/// One row's cells, read without the record: the first problem goes to
/// `error`.
fn read_row(line: u64, cells: &BTreeMap<&str, &str>, columns: &[String]) -> Read {
    // Entra leaves `mail` empty for some accounts; their sign-in name is
    // their address then.
    let raw_email = cells
        .get(EMAIL)
        .or_else(|| cells.get(USER_PRINCIPAL_NAME))
        .copied()
        .unwrap_or_default();
    let mut error = None;
    let email = if let Ok(email) = normalize_email(raw_email) {
        email
    } else {
        error = Some(if raw_email.is_empty() {
            "The email is missing.".to_owned()
        } else {
            format!("{raw_email:?} is no email address.")
        });
        raw_email.to_lowercase()
    };
    let joined = [FIRST_NAME, LAST_NAME]
        .iter()
        .filter_map(|column| cells.get(column))
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let name = match cells
        .get(NAME)
        .copied()
        .or_else(|| Some(joined.as_str()).filter(|joined| !joined.is_empty()))
        .map(members::clean_name)
        .transpose()
    {
        Ok(name) => name,
        Err(problem) => {
            error.get_or_insert_with(|| problem.to_string());
            None
        }
    };
    let role = match cells.get(ROLE).map(|role| role_of(role)).transpose() {
        Ok(role) => role,
        Err(problem) => {
            error.get_or_insert(problem);
            None
        }
    };
    let other_ids = OTHER_IDS
        .iter()
        .filter_map(|column| cells.get(column))
        .flat_map(|ids| ids.split(|c: char| c == ';' || c == ',' || c.is_whitespace()))
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect();
    let mut attributes = BTreeMap::new();
    for column in columns {
        if let Some(key) = cells.get(column.as_str()) {
            if let Err(problem) = events::json::tag_value(column, key) {
                error.get_or_insert_with(|| problem.to_string());
            }
            attributes.insert(column.clone(), (*key).to_owned());
        }
    }
    Read {
        line,
        email,
        name,
        role,
        attributes,
        other_ids,
        error,
    }
}

/// The role a cell names. A people manager needs filters, which a file
/// does not carry.
fn role_of(cell: &str) -> Result<Role, String> {
    match cell.trim().to_lowercase().replace(['_', '-'], " ").as_str() {
        "agent manager" => Ok(Role::AgentManager),
        "org manager" => Ok(Role::OrgManager),
        "people manager" => Err(
            "A people manager needs filters: import them as agent manager, then change the role under Grants and roles."
                .to_owned(),
        ),
        other => Err(format!(
            "{other:?} is no role: agent manager or org manager."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads a file taking every column that may be an attribute.
    fn parse(text: &str) -> Result<(Vec<String>, Vec<Read>), ApiError> {
        let header = Header::read(text)?;
        let columns = header.attribute_columns();
        let (rows, _) = read_rows(text, &header, &columns)?;
        Ok((columns, rows))
    }

    #[test]
    fn a_file_needs_an_email_column_and_a_person() {
        assert!(parse("").is_err());
        assert!(parse("name,team\nMei,data\n").is_err());
        assert!(parse("email,team\n").is_err());
        assert!(parse("email,email\na@x.example,b@x.example\n").is_err());
    }

    #[test]
    fn rows_bring_name_role_attributes_and_other_ids() {
        let (columns, rows) = parse(
            "\u{feff}Email,Name,Team,Role,Other IDs\n\
             Mei@Fernhill.example , Mei Lin ,data,org manager,mei-gh; mei@home.example\n\
             arjun@fernhill.example,,web,,\n",
        )
        .unwrap();
        assert_eq!(columns, vec!["team".to_owned()]);
        assert_eq!(rows.len(), 2);
        let mei = &rows[0];
        assert_eq!(mei.line, 2);
        assert_eq!(mei.email, "mei@fernhill.example");
        assert_eq!(mei.name.as_deref(), Some("Mei Lin"));
        assert_eq!(mei.role, Some(Role::OrgManager));
        assert_eq!(mei.attributes.get("team").map(String::as_str), Some("data"));
        assert_eq!(mei.other_ids, vec!["mei-gh", "mei@home.example"]);
        assert!(mei.error.is_none());
        let arjun = &rows[1];
        assert_eq!(arjun.line, 3);
        assert_eq!(arjun.name, None);
        assert_eq!(arjun.role, None);
        assert!(arjun.other_ids.is_empty());
    }

    #[test]
    fn a_semicolon_file_reads_too() {
        let (_, rows) = parse("email;team\nmei@fernhill.example;data\n").unwrap();
        assert_eq!(
            rows[0].attributes.get("team").map(String::as_str),
            Some("data")
        );
    }

    #[test]
    fn a_bad_row_carries_its_error_and_the_rest_still_read() {
        let (_, rows) = parse(
            "email,role\nnot-an-address,\nmei@fernhill.example,people manager\nmei@fernhill.example,\n,agent manager\n",
        )
        .unwrap();
        assert_eq!(rows.len(), 4);
        assert!(rows[0].error.as_deref().unwrap().contains("no email"));
        assert!(rows[1].error.as_deref().unwrap().contains("filters"));
        assert!(rows[2].error.as_deref().unwrap().contains("twice"));
        assert!(rows[3].error.as_deref().unwrap().contains("missing"));
    }

    #[test]
    fn roles_read_with_any_spelling() {
        assert_eq!(role_of("Agent_Manager"), Ok(Role::AgentManager));
        assert_eq!(role_of("org-manager"), Ok(Role::OrgManager));
        assert!(role_of("admin").is_err());
    }

    #[test]
    fn one_import_takes_at_most_a_thousand_people() {
        let mut text: String = std::iter::once("email\n".to_owned())
            .chain((0..MAX_ROWS).map(|n| format!("p{n}@x.example\n")))
            .collect();
        assert_eq!(parse(&text).unwrap().1.len(), MAX_ROWS);
        text.push_str("one-more@x.example\n");
        assert!(parse(&text).is_err());
    }

    #[test]
    fn a_google_workspace_user_download_reads_with_its_own_column_names() {
        let text = "First Name [Required],Last Name [Required],Email Address [Required],Password [Required],Org Unit Path [Required],Department,Status [READ ONLY]\n\
                    Mei,Lin,mei@fernhill.example,****,/Engineering,data,Active\n\
                    Old,Hand,old@fernhill.example,****,/,web,Suspended\n\
                    Arjun,,arjun@fernhill.example,****,/,,Archived\n\
                    Kira,Ivanova,kira@fernhill.example,****,/,security,Active\n";
        let header = Header::read(text).unwrap();
        assert!(header.export);
        assert_eq!(
            header.attribute_columns(),
            vec!["password", "org unit path", "department"]
        );
        let (rows, inactive) = read_rows(text, &header, &["department".to_owned()]).unwrap();
        assert_eq!(inactive, 2);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].email, "mei@fernhill.example");
        assert_eq!(rows[0].name.as_deref(), Some("Mei Lin"));
        assert_eq!(
            rows[0].attributes.get("department").map(String::as_str),
            Some("data")
        );
        assert_eq!(rows[1].line, 5);
        assert!(rows.iter().all(|row| row.error.is_none()));
    }

    #[test]
    fn a_path_reads_as_its_last_part() {
        assert_eq!(last_part("/Engineering/Data"), "Data");
        assert_eq!(last_part(" /Engineering/Web/ "), "Web");
        assert_eq!(last_part("data"), "data");
        assert_eq!(last_part("/"), "");
    }

    #[test]
    fn a_column_reads_as_another_attribute() {
        let text = "Email Address [Required],Org Unit Path [Required]\nmei@fernhill.example,/Engineering/Data\nli@fernhill.example,/\n";
        let mut header = Header::read(text).unwrap();
        header
            .read_as(&BTreeMap::from([(
                " Org Unit Path ".to_owned(),
                "Team".to_owned(),
            )]))
            .unwrap();
        assert_eq!(header.attribute_columns(), vec!["team"]);
        let (rows, _) = read_rows(text, &header, &["team".to_owned()]).unwrap();
        assert_eq!(
            rows[0].attributes.get("team").map(String::as_str),
            Some("Data")
        );
        assert!(rows[1].attributes.is_empty());
        let read_as = |text: &str, column: &str| {
            Header::read(text)
                .unwrap()
                .read_as(&BTreeMap::from([(column.to_owned(), "team".to_owned())]))
        };
        assert!(read_as("email,team,department\n", "department").is_err());
        assert!(read_as(text, "nope").is_err());
    }

    #[test]
    fn an_entra_download_reads_mail_and_falls_back_to_the_sign_in_name() {
        let text = "userPrincipalName,displayName,surname,mail,givenName,accountEnabled\n\
                    mei@fernhill.example,Mei Lin,Lin,mei@fernhill.example,Mei,True\n\
                    arjun@fernhill.example,Arjun Rao,Rao,,Arjun,TRUE\n\
                    gone@fernhill.example,Gone,,gone@fernhill.example,,False\n";
        let header = Header::read(text).unwrap();
        assert!(header.export);
        assert!(header.attribute_columns().is_empty());
        let (rows, inactive) = read_rows(text, &header, &[]).unwrap();
        assert_eq!(inactive, 1);
        assert_eq!(rows[0].name.as_deref(), Some("Mei Lin"));
        assert_eq!(rows[1].email, "arjun@fernhill.example");
        assert!(rows[1].error.is_none());
    }

    #[test]
    fn only_an_upn_still_reads_as_the_email() {
        let header = Header::read("userPrincipalName,givenName,surname\n").unwrap();
        assert!(header.names.contains(&EMAIL.to_owned()));
        assert!(!Header::read("email,name\n").unwrap().export);
        // A status column is an attribute in a file written for the import.
        let plain = Header::read("email,status\n").unwrap();
        assert_eq!(plain.attribute_columns(), vec!["status"]);
        assert!(!plain.is_status("status"));
    }

    #[test]
    fn a_directory_says_which_accounts_are_not_in_use() {
        assert!(inactive_status(ACCOUNT_ENABLED, " FALSE "));
        assert!(!inactive_status(ACCOUNT_ENABLED, "true"));
        assert!(inactive_status(STATUS, "Suspended"));
        assert!(inactive_status(NEW_STATUS, "archived"));
        assert!(!inactive_status(STATUS, "Active"));
    }

    #[test]
    fn a_file_of_suspended_people_only_says_so() {
        let Err(error) =
            parse("Email Address [Required],Status [READ ONLY]\nold@x.example,Suspended\n")
        else {
            panic!("a file of suspended people only is refused");
        };
        assert!(error.to_string().contains("suspended"), "{error}");
    }
}
