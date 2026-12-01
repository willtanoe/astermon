//! Administrator access review: Effective Access, group member listings and
//! the impact of deleting a group.
//!
//! Every decision shown here comes from the same evaluator the API enforces
//! ([`super::app_access`]); this module never re-implements the precedence
//! rules.

use serde::Serialize;
use sqlx::{Row, SqlitePool};

use super::{
    app_access, app_label, group_refs_for_user, AppAccessDto, EffectiveUser, GroupRef,
};
use crate::{auth::AuthUser, error::AppResult};

/// Maximum folders/items per Effective Access page.
pub const MAX_PER_PAGE: i64 = 100;
/// Default items per Effective Access page.
pub const DEFAULT_PER_PAGE: i64 = 25;
/// Maximum users evaluated for a group-deletion impact preview.
pub const IMPACT_USER_LIMIT: usize = 50;

/// Effective Access response.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveAccessPage {
    pub user: EffectiveUser,
    pub groups: Vec<GroupRef>,
    pub page: i64,
    pub per_page: i64,
    pub apps: Vec<AppAccessDto>,
}

/// Query options for [`effective_access_page`].
#[derive(Debug, Clone, Default)]
pub struct ReviewQuery {
    pub page: i64,
    pub per_page: i64,
}

/// Effective Access evaluated with the enforcement evaluator (cached per account).
pub async fn effective_access_page(
    pool: &SqlitePool,
    user: &AuthUser,
    query: &ReviewQuery,
) -> AppResult<EffectiveAccessPage> {
    let per_page = if query.per_page <= 0 {
        DEFAULT_PER_PAGE
    } else {
        query.per_page.min(MAX_PER_PAGE)
    };
    let page = query.page.max(1);
    let groups = group_refs_for_user(pool, user.id).await?;

    let ids = super::app_ids();
    let mut apps = Vec::with_capacity(ids.len());
    for app_id in &ids {
        let access = app_access(pool, user, app_id).await?;
        apps.push(AppAccessDto {
            app_id: access.app_id,
            label: app_label(app_id).to_string(),
            allowed: access.allowed,
            read_only: access.read_only,
            sources: access.sources,
            fallback: access.fallback,
        });
    }

    Ok(EffectiveAccessPage {
        user: EffectiveUser {
            id: user.id,
            username: user.username.clone(),
            display_name: user.display_name.clone(),
            role: if user.is_admin() { "admin" } else { "user" }.to_string(),
        },
        groups,
        page,
        per_page,
        apps,
    })
}

// ---------------------------------------------------------------------------
// Group members
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupMemberDto {
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupMembersPage {
    pub items: Vec<GroupMemberDto>,
    pub page: i64,
    pub per_page: i64,
    pub total: i64,
    /// Members whose account is deactivated (always counted over the whole
    /// group so administrators can find them).
    pub inactive_total: i64,
}

fn like_pattern(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('%');
    for c in value.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// Paginated, searchable member list of one group (active and deactivated).
pub async fn group_members_page(
    pool: &SqlitePool,
    group_id: i64,
    search: Option<&str>,
    page: i64,
    per_page: i64,
) -> AppResult<GroupMembersPage> {
    let per_page = if per_page <= 0 {
        DEFAULT_PER_PAGE
    } else {
        per_page.min(MAX_PER_PAGE)
    };
    let page = page.max(1);
    let pattern = search
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(like_pattern);
    let filter = if pattern.is_some() {
        " AND (u.username LIKE ? ESCAPE '\\' OR LOWER(u.display_name) LIKE LOWER(?) ESCAPE '\\')"
    } else {
        ""
    };

    let count_sql = format!(
        "SELECT COUNT(*) FROM group_members gm JOIN users u ON u.id = gm.user_id
         WHERE gm.group_id = ?{filter}"
    );
    let mut count = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(count_sql)).bind(group_id);
    if let Some(pattern) = &pattern {
        count = count.bind(pattern.clone()).bind(pattern.clone());
    }
    let total = count.fetch_one(pool).await?;

    let inactive_total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM group_members gm JOIN users u ON u.id = gm.user_id
         WHERE gm.group_id = ? AND u.active = 0",
    )
    .bind(group_id)
    .fetch_one(pool)
    .await?;

    let rows_sql = format!(
        "SELECT u.id, u.username, u.display_name, u.role, u.active
         FROM group_members gm JOIN users u ON u.id = gm.user_id
         WHERE gm.group_id = ?{filter}
         ORDER BY u.active DESC, u.username COLLATE NOCASE
         LIMIT ? OFFSET ?"
    );
    let mut rows = sqlx::query(sqlx::AssertSqlSafe(rows_sql)).bind(group_id);
    if let Some(pattern) = &pattern {
        rows = rows.bind(pattern.clone()).bind(pattern.clone());
    }
    let rows = rows
        .bind(per_page)
        .bind((page - 1) * per_page)
        .fetch_all(pool)
        .await?;
    let items = rows
        .into_iter()
        .map(|row| GroupMemberDto {
            user_id: row.get("id"),
            username: row.get("username"),
            display_name: row.get("display_name"),
            role: row.get("role"),
            active: row.get::<bool, _>("active"),
        })
        .collect();
    Ok(GroupMembersPage {
        items,
        page,
        per_page,
        total,
        inactive_total,
    })
}

// ---------------------------------------------------------------------------
// Group deletion impact
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccessChange {
    /// `folder` or `app`.
    pub kind: String,
    /// Share id or application id.
    pub resource_id: String,
    /// Display name (share name or application label).
    pub resource: String,
    /// Folder: `none|read|write|admin`; app: `none|read-only|allowed`.
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserImpact {
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
    pub active: bool,
    pub changes: Vec<AccessChange>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupImpact {
    pub group_id: i64,
    pub group_name: String,
    pub members: i64,
    pub app_rules: i64,
    /// Members whose effective access changes (bounded).
    pub users: Vec<UserImpact>,
    /// Members evaluated (≤ [`IMPACT_USER_LIMIT`]).
    pub evaluated: i64,
    /// `true` when the group has more members than were evaluated.
    pub truncated: bool,
    /// Accounts are never deleted with a group.
    pub retained: Vec<&'static str>,
}

fn app_state_label(allowed: bool, read_only: bool) -> &'static str {
    match (allowed, read_only) {
        (false, _) => "none",
        (true, true) => "read-only",
        (true, false) => "allowed",
    }
}

/// Compute the access each member would lose or gain if `group_id` were
/// deleted. "Before" is the enforcement evaluator's decision; "after" applies
/// the same precedence ([`super::merge_app`]) to the committed rules with this
/// group's memberships and rules excluded — exactly what deletion removes. The
/// preview is read-only (no write transaction, no SQLite write lock).
pub async fn group_deletion_impact(pool: &SqlitePool, group_id: i64) -> AppResult<GroupImpact> {
    let group_name: String = sqlx::query_scalar("SELECT name FROM groups WHERE id = ?")
        .bind(group_id)
        .fetch_optional(pool)
        .await?
        .ok_or(crate::error::AppError::NotFound("group not found"))?;
    let members: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM group_members WHERE group_id = ?")
        .bind(group_id)
        .fetch_one(pool)
        .await?;
    let app_rules: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM group_app_rules WHERE group_id = ?")
            .bind(group_id)
            .fetch_one(pool)
            .await?;

    let member_rows = sqlx::query(
        "SELECT u.id, u.username, u.display_name, u.role, u.active, u.quota_bytes,
                u.must_change_password
         FROM group_members gm JOIN users u ON u.id = gm.user_id
         WHERE gm.group_id = ?
         ORDER BY u.active DESC, u.username COLLATE NOCASE
         LIMIT ?",
    )
    .bind(group_id)
    .bind(IMPACT_USER_LIMIT as i64)
    .fetch_all(pool)
    .await?;
    let accounts: Vec<(AuthUser, bool)> = member_rows
        .iter()
        .map(|row| {
            let role: crate::auth::Role = row.get("role");
            (
                AuthUser {
                    id: row.get("id"),
                    username: row.get("username"),
                    display_name: row.get("display_name"),
                    role,
                    session_id: String::new(),
                    quota_bytes: row.get("quota_bytes"),
                    must_change_password: row.get("must_change_password"),
                },
                row.get::<bool, _>("active"),
            )
        })
        .collect();

    // Resources this group has rules for (only those can change).
    let app_targets: Vec<String> = sqlx::query_scalar::<_, String>(
        "SELECT app_id FROM group_app_rules WHERE group_id = ? AND rule <> 'inherit' ORDER BY app_id",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?
    .into_iter()
    // A rule for a package app that is no longer installed changes nothing.
    .filter(|id| super::is_app_id(id))
    .collect();

    let before = snapshot(pool, &accounts, &app_targets).await?;

    let mut after = Vec::with_capacity(accounts.len());
    for (user, _) in &accounts {
        let mut apps = Vec::with_capacity(app_targets.len());
        for app_id in &app_targets {
            apps.push(evaluate_app_without_group(pool, user, app_id, group_id).await?);
        }
        after.push(apps);
    }

    let mut users = Vec::new();
    for (index, (user, active)) in accounts.iter().enumerate() {
        let before_apps = &before[index];
        let after_apps = &after[index];
        let mut changes = Vec::new();
        for (slot, app_id) in app_targets.iter().enumerate() {
            let was = before_apps[slot];
            let now = after_apps[slot];
            if was != now {
                changes.push(AccessChange {
                    kind: "app".into(),
                    resource_id: app_id.clone(),
                    resource: app_label(app_id).to_string(),
                    before: was.into(),
                    after: now.into(),
                });
            }
        }
        if !changes.is_empty() {
            users.push(UserImpact {
                user_id: user.id,
                username: user.username.clone(),
                display_name: user.display_name.clone(),
                active: *active,
                changes,
            });
        }
    }

    Ok(GroupImpact {
        group_id,
        group_name,
        members,
        app_rules,
        evaluated: accounts.len() as i64,
        truncated: members > accounts.len() as i64,
        users,
        retained: vec!["users"],
    })
}

async fn snapshot(
    pool: &SqlitePool,
    accounts: &[(AuthUser, bool)],
    apps: &[String],
) -> AppResult<Vec<Vec<&'static str>>> {
    let mut out = Vec::with_capacity(accounts.len());
    for (user, _) in accounts {
        let mut states = Vec::with_capacity(apps.len());
        for app_id in apps {
            let access = app_access(pool, user, app_id).await?;
            states.push(app_state_label(access.allowed, access.read_only));
        }
        out.push(states);
    }
    Ok(out)
}

/// Application decision with one group's memberships/rules excluded
/// ([`super::merge_app`]).
async fn evaluate_app_without_group(
    pool: &SqlitePool,
    user: &AuthUser,
    app_id: &str,
    excluded_group: i64,
) -> AppResult<&'static str> {
    if user.is_admin() {
        return Ok("allowed");
    }
    let direct: Option<String> =
        sqlx::query_scalar("SELECT rule FROM user_app_rules WHERE user_id = ? AND app_id = ?")
            .bind(user.id)
            .bind(app_id)
            .fetch_optional(pool)
            .await?;
    let group_rules: Vec<String> = sqlx::query_scalar(
        "SELECT r.rule FROM group_members gm
         JOIN group_app_rules r ON r.group_id = gm.group_id
         WHERE gm.user_id = ? AND r.app_id = ? AND gm.group_id <> ?",
    )
    .bind(user.id)
    .bind(app_id)
    .bind(excluded_group)
    .fetch_all(pool)
    .await?;
    let (allowed, read_only) = super::merge_app(
        app_id,
        direct.as_deref(),
        group_rules.iter().map(String::as_str),
    );
    Ok(app_state_label(allowed, read_only))
}
