//! Group-based access policy: one evaluator used by API enforcement and the
//! Effective Access admin view.
//!
//! Precedence (documented in `docs/GROUPS.md`):
//! 1. explicit `none` from the user or any of their groups wins;
//! 2. otherwise the strongest grant wins (`write` includes `read`);
//! 3. with no grant the legacy ACL (`share_members`) decides, so
//!    upgrading installations keep exactly the same effective access;
//! 4. administrators bypass folder policy; personal homes keep ownership rules.
//!
//! Results are cached in-process and invalidated by [`bump_generation`] after
//! every committed membership/rule/share change.

pub mod middleware;
pub mod perm;
pub mod review;

pub use perm::Perm;

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock, RwLock,
    },
};

use serde::Serialize;
use sqlx::{Row, SqlitePool};

use crate::{
    auth::{AuthUser, Role},
    error::{AppError, AppResult},
};

/// Stable application ids offered by the group policy.
pub const APP_IDS: &[&str] = &[
    "monitor",
    "packages",
    "logs",
    "controlpanel",
    "agent",
];

/// The "Applications" folder on the desktop: lists every installed app the
/// account may open. It is not an access-controlled surface (it only links
/// to other apps), so it is not in [`APP_IDS`]; it can be pinned and placed
/// on the desktop like the others.
pub const LAUNCHER_APP: &str = "launcher";

/// Apps App Center can uninstall and install again. Uninstalling hides
/// the app and closes its API for everyone (administrators included); its
/// data, schedules and running containers stay. Every other app is built in.
pub const REMOVABLE_APPS: &[&str] = &["agent"];

/// Removable apps that start uninstalled: App Center installs them when an
/// administrator asks (they are listed in [`ADDED_APPS_SETTING`] then).
pub const OPTIONAL_APPS: &[&str] = &["agent"];

const REMOVED_APPS_SETTING: &str = "apps.removed";
const ADDED_APPS_SETTING: &str = "apps.added";

async fn app_list_setting(pool: &SqlitePool, key: &str) -> Vec<String> {
    crate::db::get_setting(pool, key)
        .await
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default()
}

/// An installed App Center app with a window (other than AI Agent, which
/// the policy knows as `agent`): its access rules work like a built-in
/// app's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageApp {
    pub id: String,
    pub name: String,
    pub description: String,
    /// It has no server program: its window does only what the person could
    /// do with Astermon's own API, so every account may open it unless a rule
    /// says otherwise. Apps with a server program need an administrator's
    /// grant.
    pub window_only: bool,
}

fn package_apps() -> &'static RwLock<Vec<PackageApp>> {
    static APPS: OnceLock<RwLock<Vec<PackageApp>>> = OnceLock::new();
    APPS.get_or_init(|| RwLock::new(Vec::new()))
}

/// The installed package apps (the app host calls this whenever they change).
pub fn set_package_apps(mut apps: Vec<PackageApp>) {
    apps.retain(|app| !APP_IDS.contains(&app.id.as_str()) && app.id != LAUNCHER_APP);
    apps.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.id.cmp(&b.id))
    });
    apps.dedup_by(|a, b| a.id == b.id);
    let mut current = package_apps().write().unwrap_or_else(|e| e.into_inner());
    if *current != apps {
        *current = apps;
        drop(current);
        bump_generation();
    }
}

/// An installed package app by id.
pub fn package_app(app_id: &str) -> Option<PackageApp> {
    package_apps()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|app| app.id == app_id)
        .cloned()
}

/// Whether the policy knows this application (built in or installed).
pub fn is_app_id(app_id: &str) -> bool {
    APP_IDS.contains(&app_id) || package_app(app_id).is_some()
}

/// Every application the policy offers: the built-in ones, then the
/// installed package apps by name.
pub fn app_ids() -> Vec<String> {
    APP_IDS
        .iter()
        .map(|id| (*id).to_string())
        .chain(
            package_apps()
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|app| app.id.clone()),
        )
        .collect()
}

/// Ids that may be pinned to the taskbar or placed on the desktop.
pub fn is_desktop_app(app_id: &str) -> bool {
    app_id == LAUNCHER_APP || is_app_id(app_id)
}

/// Removable apps that are not installed: uninstalled ones, and optional
/// ones nobody installed yet.
pub async fn removed_apps(pool: &SqlitePool) -> Vec<String> {
    let added = app_list_setting(pool, ADDED_APPS_SETTING).await;
    let mut removed: Vec<String> = app_list_setting(pool, REMOVED_APPS_SETTING)
        .await
        .into_iter()
        .filter(|id| REMOVABLE_APPS.contains(&id.as_str()) && !OPTIONAL_APPS.contains(&id.as_str()))
        .collect();
    for id in OPTIONAL_APPS {
        if !added.iter().any(|a| a == id) {
            removed.push((*id).to_string());
        }
    }
    removed
}

/// Whether an app is installed (built-in apps always are).
pub async fn app_installed(pool: &SqlitePool, app_id: &str) -> bool {
    !REMOVABLE_APPS.contains(&app_id) || !removed_apps(pool).await.iter().any(|id| id == app_id)
}

/// Install or uninstall a removable app. Returns whether anything changed.
pub async fn set_app_installed(
    pool: &SqlitePool,
    app_id: &str,
    installed: bool,
) -> AppResult<bool> {
    if !REMOVABLE_APPS.contains(&app_id) {
        return Err(AppError::bad_request(format!(
            "{} is built in and cannot be installed or uninstalled",
            app_label(app_id)
        )));
    }
    let was_installed = !removed_apps(pool).await.iter().any(|id| id == app_id);
    if was_installed == installed {
        return Ok(false);
    }
    // Optional apps are recorded when installed; the others when removed.
    let (key, listed) = if OPTIONAL_APPS.contains(&app_id) {
        (ADDED_APPS_SETTING, installed)
    } else {
        (REMOVED_APPS_SETTING, !installed)
    };
    let mut list = app_list_setting(pool, key).await;
    list.retain(|id| id != app_id);
    if listed {
        list.push(app_id.to_string());
    }
    list.sort();
    crate::db::set_setting(
        pool,
        key,
        &serde_json::to_string(&list).unwrap_or_else(|_| "[]".into()),
    )
    .await?;
    bump_generation();
    Ok(true)
}

pub fn app_label(app_id: &str) -> String {
    let label = match app_id {
        "launcher" => "Applications",
        "monitor" => "Resource Monitor",
        "packages" => "App Center",
        "logs" => "Activity Logs",
        "controlpanel" => "Control Panel",
        "agent" => "AI Agent",
        _ => {
            return package_app(app_id)
                .map(|app| app.name)
                .unwrap_or_else(|| "Unknown application".into())
        }
    };
    label.to_string()
}

/// One line about an application (App Center's app pages).
pub fn app_description(app_id: &str) -> String {
    let description = match app_id {
        "launcher" => "Every app you can open, in one folder.",
        "monitor" => "Live CPU, memory, disk and network metrics.",
        "packages" => "Install and manage apps and verified runtimes.",
        "logs" => "Audit trail of sign-ins, file operations and administrative actions.",
        "controlpanel" => "Profile, users, shared folders, storage and system settings.",
        "agent" => {
            "Chat with AI agents on the models your administrator sets up: Claude, GPT, DeepSeek, OpenRouter, local models and more."
        }
        _ => {
            return package_app(app_id)
                .map(|app| app.description)
                .unwrap_or_default()
        }
    };
    description.to_string()
}

/// Applications that stay open to every authenticated account regardless of
/// group or direct deny rules (account self-service; admin sections stay
/// role-gated).
pub fn app_always_allowed(app_id: &str) -> bool {
    app_id == "controlpanel"
}

/// Applications allowed to every authenticated user by default.
fn app_default_allowed(app_id: &str) -> bool {
    matches!(app_id, "monitor" | "logs" | "controlpanel")
        || package_app(app_id).is_some_and(|app| app.window_only)
}

fn app_default_read_only(_app_id: &str) -> bool {
    false
}

/// Admin-only surfaces whose group grant is a full grant rather than
/// read-only: members of a group granted App Center install, update,
/// uninstall and cancel packages (approving a new GitHub source stays
/// administrator-only); members granted Terminal get shells in their own
/// sandbox container (`crate::sandbox`), never on the server itself.
fn app_grant_manages(app_id: &str) -> bool {
    matches!(app_id, "packages" | "agent") || package_app(app_id).is_some()
}

/// Whether an explicit group allow is read-only for this application.
fn app_grant_read_only(app_id: &str) -> bool {
    !app_default_allowed(app_id) && !app_grant_manages(app_id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppRule {
    Inherit,
    None,
    Allow,
}

impl AppRule {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "inherit" => Some(Self::Inherit),
            "none" => Some(Self::None),
            "allow" => Some(Self::Allow),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::None => "none",
            Self::Allow => "allow",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleSource {
    /// `direct` (user-level rule) or `group`.
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_name: Option<String>,
    pub rule: String,
}

fn direct_source(rule: &str) -> RuleSource {
    RuleSource {
        kind: "direct".into(),
        group_id: None,
        group_name: None,
        rule: rule.to_string(),
    }
}

fn group_source(group_id: i64, group_name: &str, rule: &str) -> RuleSource {
    RuleSource {
        kind: "group".into(),
        group_id: Some(group_id),
        group_name: Some(group_name.to_string()),
        rule: rule.to_string(),
    }
}

/// Result of evaluating application access for one account.
#[derive(Debug, Clone)]
pub struct AppAccess {
    pub app_id: String,
    pub allowed: bool,
    /// Group grants for non-administrators are read-only for
    /// Applications/Backup; this flag drives UI and mutation guards.
    pub read_only: bool,
    pub sources: Vec<RuleSource>,
    /// `admin`, `default`, `explicit`, `none` or `not-installed`.
    pub fallback: String,
}

// ---------------------------------------------------------------------------
// Decision cache
// ---------------------------------------------------------------------------

static GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
enum Cached {
    App(AppAccess),
}

type CacheMap = HashMap<(i64, String), (u64, Cached)>;

fn cache() -> &'static RwLock<CacheMap> {
    static CACHE: OnceLock<RwLock<CacheMap>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Invalidate every cached decision. Call after a policy, membership or share
/// change commits (the same process serves API and SSE, so this is immediate).
pub fn bump_generation() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    if let Ok(mut map) = cache().write() {
        map.clear();
    }
}

fn current_generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

fn cache_get(user_id: i64, key: &str) -> Option<Cached> {
    let guard = cache().read().ok()?;
    let (generation, value) = guard.get(&(user_id, key.to_string()))?;
    if *generation == current_generation() {
        Some(value.clone())
    } else {
        None
    }
}

/// Cache a decision under the generation observed *before* its inputs were
/// read. An evaluation that straddles a policy change (`bump_generation`)
/// read pre-change rules; stamping it with the newer generation would serve
/// that stale decision - e.g. a just-revoked grant - until the next change.
/// Stale results are therefore dropped, and one that races past the check
/// keeps its old generation, which `cache_get` never matches.
fn cache_put(user_id: i64, key: &str, read_at: u64, value: Cached) {
    if read_at != current_generation() {
        return;
    }
    if let Ok(mut map) = cache().write() {
        // Bound the cache; policy changes invalidate it anyway.
        if map.len() > 4096 {
            map.clear();
        }
        map.insert((user_id, key.to_string()), (read_at, value));
    }
}

/// The database a decision was read from. One server has one database, but
/// the cache is process-wide: tests run several servers in one process, each
/// with its own database whose account ids start at 1.
fn db_scope(pool: &SqlitePool) -> String {
    pool.connect_options().get_filename().display().to_string()
}

fn app_cache_key(pool: &SqlitePool, app_id: &str) -> String {
    format!("{}|app:{app_id}", db_scope(pool))
}

// ---------------------------------------------------------------------------
// Evaluator
// ---------------------------------------------------------------------------

/// Evaluate application access for one account.
pub async fn app_access(pool: &SqlitePool, user: &AuthUser, app_id: &str) -> AppResult<AppAccess> {
    if !is_app_id(app_id) {
        return Err(AppError::bad_request(format!(
            "unknown application {app_id:?}"
        )));
    }
    // An uninstalled app is closed for everyone, administrators included.
    if !app_installed(pool, app_id).await {
        return Ok(AppAccess {
            app_id: app_id.to_string(),
            allowed: false,
            read_only: false,
            sources: Vec::new(),
            fallback: "not-installed".into(),
        });
    }
    if user.is_admin() {
        return Ok(AppAccess {
            app_id: app_id.to_string(),
            allowed: true,
            read_only: false,
            sources: Vec::new(),
            fallback: "admin".into(),
        });
    }
    if app_always_allowed(app_id) {
        return Ok(AppAccess {
            app_id: app_id.to_string(),
            allowed: true,
            read_only: false,
            sources: Vec::new(),
            fallback: "always".into(),
        });
    }
    let key = app_cache_key(pool, app_id);
    let read_at = current_generation();
    if let Some(Cached::App(access)) = cache_get(user.id, &key) {
        return Ok(access);
    }

    let access = if user.is_admin() {
        AppAccess {
            app_id: app_id.to_string(),
            allowed: true,
            read_only: false,
            sources: Vec::new(),
            fallback: "admin".into(),
        }
    } else {
        let direct: Option<String> =
            sqlx::query_scalar("SELECT rule FROM user_app_rules WHERE user_id = ? AND app_id = ?")
                .bind(user.id)
                .bind(app_id)
                .fetch_optional(pool)
                .await?;
        let group_rows = sqlx::query(
            "SELECT g.id AS group_id, g.name AS group_name, r.rule AS rule
             FROM group_members gm
             JOIN groups g ON g.id = gm.group_id
             JOIN group_app_rules r ON r.group_id = g.id
             WHERE gm.user_id = ? AND r.app_id = ?
             ORDER BY g.name COLLATE NOCASE",
        )
        .bind(user.id)
        .bind(app_id)
        .fetch_all(pool)
        .await?;

        let mut sources = Vec::new();
        let mut explicit_deny = false;
        let mut explicit_allow = false;
        for row in &group_rows {
            let rule: String = row.get("rule");
            let Some(parsed) = AppRule::parse(&rule) else {
                continue;
            };
            if parsed == AppRule::Inherit {
                continue;
            }
            sources.push(group_source(
                row.get("group_id"),
                row.get::<String, _>("group_name").as_str(),
                parsed.as_str(),
            ));
            match parsed {
                AppRule::None => explicit_deny = true,
                AppRule::Allow => explicit_allow = true,
                AppRule::Inherit => {}
            }
        }
        if let Some(rule) = direct.as_deref() {
            if let Some(parsed) = AppRule::parse(rule) {
                if parsed != AppRule::Inherit {
                    sources.push(direct_source(parsed.as_str()));
                    match parsed {
                        AppRule::None => explicit_deny = true,
                        AppRule::Allow => explicit_allow = true,
                        AppRule::Inherit => {}
                    }
                }
            }
        }

        if explicit_deny {
            AppAccess {
                app_id: app_id.to_string(),
                allowed: false,
                read_only: false,
                sources,
                fallback: "explicit".into(),
            }
        } else if explicit_allow {
            // A group grant for a normally-admin-only surface (Applications,
            // Backup Center) is read-only; App Center's lets the group
            // manage packages; for surfaces every account may use by
            // default an explicit allow is just a regular grant.
            AppAccess {
                app_id: app_id.to_string(),
                allowed: true,
                read_only: app_grant_read_only(app_id),
                sources,
                fallback: "explicit".into(),
            }
        } else {
            AppAccess {
                app_id: app_id.to_string(),
                allowed: app_default_allowed(app_id),
                read_only: app_default_read_only(app_id),
                sources,
                fallback: "default".into(),
            }
        }
    };

    cache_put(user.id, &key, read_at, Cached::App(access.clone()));
    Ok(access)
}

/// Level hierarchy helper.
pub fn perm_at_least(have: Perm, need: Perm) -> bool {
    match need {
        Perm::Read => true,
        Perm::Write => matches!(have, Perm::Write | Perm::Admin),
        Perm::Admin => matches!(have, Perm::Admin),
    }
}

/// Guard for application API surfaces: returns 403 when the app is denied.
pub async fn app_surface(
    pool: &SqlitePool,
    _state: &crate::state::AppState,
    user: &AuthUser,
    app_id: &str,
) -> AppResult<AppAccess> {
    let access = app_access(pool, user, app_id).await?;
    if access.allowed {
        Ok(access)
    } else {
        Err(AppError::Forbidden(
            "access to this application is denied by group policy",
        ))
    }
}

// ---------------------------------------------------------------------------
// Effective access + group helpers used by the API/UI
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupRef {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveUser {
    pub id: i64,
    pub username: String,
    pub display_name: String,
    pub role: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppAccessDto {
    pub app_id: String,
    pub label: String,
    pub allowed: bool,
    pub read_only: bool,
    pub sources: Vec<RuleSource>,
    pub fallback: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveAccessDto {
    pub user: EffectiveUser,
    pub groups: Vec<GroupRef>,
    pub apps: Vec<AppAccessDto>,
}

/// Effective access for `user`, used by both the admin user editor and the
/// caller's own `/api/access/me`.
pub async fn effective_access(
    pool: &SqlitePool,
    user: &AuthUser,
    _include_hidden: bool,
) -> AppResult<EffectiveAccessDto> {
    let groups = group_refs_for_user(pool, user.id).await?;

    let ids = app_ids();
    let mut apps = Vec::with_capacity(ids.len());
    for app_id in &ids {
        let access = app_access(pool, user, app_id).await?;
        apps.push(AppAccessDto {
            app_id: access.app_id,
            label: app_label(app_id),
            allowed: access.allowed,
            read_only: access.read_only,
            sources: access.sources,
            fallback: access.fallback,
        });
    }

    Ok(EffectiveAccessDto {
        user: EffectiveUser {
            id: user.id,
            username: user.username.clone(),
            display_name: user.display_name.clone(),
            role: if user.is_admin() { "admin" } else { "user" }.to_string(),
        },
        groups,
        apps,
    })
}

/// Groups a user belongs to.
pub async fn group_refs_for_user(pool: &SqlitePool, user_id: i64) -> AppResult<Vec<GroupRef>> {
    let rows = sqlx::query(
        "SELECT g.id, g.name FROM group_members gm JOIN groups g ON g.id = gm.group_id
         WHERE gm.user_id = ? ORDER BY g.name COLLATE NOCASE",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| GroupRef {
            id: row.get("id"),
            name: row.get("name"),
        })
        .collect())
}

/// Batch variant for the users table (avoids N+1).
pub async fn group_refs_for_users(
    pool: &SqlitePool,
    user_ids: &[i64],
) -> AppResult<HashMap<i64, Vec<GroupRef>>> {
    let mut out: HashMap<i64, Vec<GroupRef>> = HashMap::new();
    if user_ids.is_empty() {
        return Ok(out);
    }
    let placeholders = std::iter::repeat_n("?", user_ids.len())
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT gm.user_id, g.id, g.name FROM group_members gm
         JOIN groups g ON g.id = gm.group_id
         WHERE gm.user_id IN ({placeholders})
         ORDER BY g.name COLLATE NOCASE"
    );
    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
    for id in user_ids {
        query = query.bind(id);
    }
    for row in query.fetch_all(pool).await? {
        out.entry(row.get("user_id")).or_default().push(GroupRef {
            id: row.get("id"),
            name: row.get("name"),
        });
    }
    Ok(out)
}

/// Accounts affected by a membership/rule change of one group.
pub async fn affected_users_for_group(pool: &SqlitePool, group_id: i64) -> AppResult<Vec<i64>> {
    let ids = sqlx::query_scalar("SELECT user_id FROM group_members WHERE group_id = ?")
        .bind(group_id)
        .fetch_all(pool)
        .await?;
    let mut ids: Vec<i64> = ids;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

// ---------------------------------------------------------------------------
// Live-event authorization
// ---------------------------------------------------------------------------

/// Which app governs a realtime event kind (`None` = always delivered to the
/// scoped audience). Mirrors `docs/GROUPS.md`.
pub fn event_app(kind: &str, data: &serde_json::Value) -> Option<&'static str> {
    match kind {
        "monitor" => Some("monitor"),
        "package.changed" | "package.catalog" => Some("packages"),
        "audit.created" => Some("logs"),
        "user.changed" | "settings.changed" | "group.changed" => Some("controlpanel"),
        "ai.delta" | "ai.message" | "ai.conversation" | "ai.config" => Some("agent"),
        "job.queued" | "job.start" | "job.progress" | "job.done" | "job.failed"
        | "job.cancelled" => {
            let job_kind = data.get("kind").and_then(|v| v.as_str()).unwrap_or("");
            if job_kind.starts_with("package") {
                Some("packages")
            } else {
                None
            }
        }
        // Ownership-scoped administrative events are delivered to their audience.
        "access.changed" | "appearance.changed" | "desktop.session" | "session.changed"
        | "notice" | "hello" | "ping" | "resync" => None,
        _ => None,
    }
}

/// Can `user` receive an event of this kind (application policy)?
pub async fn event_allowed(
    pool: &SqlitePool,
    user: &AuthUser,
    kind: &str,
    data: &serde_json::Value,
) -> bool {
    if user.is_admin() {
        return true;
    }
    match event_app(kind, data) {
        None => true,
        Some(app_id) => app_access(pool, user, app_id)
            .await
            .map(|access| access.allowed)
            .unwrap_or(false),
    }
}

/// Role reference used in tests/UI.
pub fn role_name(role: Role) -> &'static str {
    match role {
        Role::Admin => "admin",
        Role::User => "user",
    }
}

/// Pure application precedence: returns
/// `(allowed, read_only)` for a non-administrator.
pub fn merge_app<'a>(
    app_id: &str,
    direct: Option<&'a str>,
    group_rules: impl IntoIterator<Item = &'a str>,
) -> (bool, bool) {
    let mut deny = false;
    let mut allow = false;
    for rule in direct.into_iter().chain(group_rules) {
        match AppRule::parse(rule) {
            Some(AppRule::None) => deny = true,
            Some(AppRule::Allow) => allow = true,
            Some(AppRule::Inherit) | None => {}
        }
    }
    if deny {
        (false, false)
    } else if allow {
        (true, app_grant_read_only(app_id))
    } else {
        (app_default_allowed(app_id), app_default_read_only(app_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_decision(allowed: bool) -> Cached {
        Cached::App(AppAccess {
            app_id: "monitor".into(),
            allowed,
            read_only: false,
            sources: Vec::new(),
            fallback: "default".into(),
        })
    }

    #[test]
    fn a_package_center_grant_manages_while_other_admin_apps_stay_read_only() {
        assert_eq!(merge_app("packages", None, ["allow"]), (true, false));
        assert_eq!(merge_app("packages", None, ["allow"]), (true, false));
        assert_eq!(merge_app("packages", None, ["allow"]), (true, false));
        assert_eq!(merge_app("packages", None, ["inherit"]), (false, false));
        assert_eq!(
            merge_app("packages", Some("none"), ["allow"]),
            (false, false)
        );
        assert_eq!(merge_app("monitor", None, ["allow"]), (true, false));
        // Terminal: off by default, a grant gives a (sandbox) shell.
        assert_eq!(merge_app("packages", None, ["inherit"]), (false, false));
        assert_eq!(merge_app("packages", None, ["allow"]), (true, false));
    }

    #[test]
    fn decision_read_before_a_policy_change_is_never_served_after_it() {
        // A user id no fixture uses; other tests bump the generation
        // concurrently, which only makes the stale case more likely.
        let (user, key) = (-4_311, "app:monitor");
        // An evaluation reads the old policy...
        let read_at = current_generation();
        // ...an administrator revokes it while the evaluation is in flight...
        bump_generation();
        // ...and the evaluation finishes, caching what it read.
        cache_put(user, key, read_at, app_decision(true));
        assert!(
            cache_get(user, key).is_none(),
            "a pre-change decision must not be served as current"
        );

        // A decision read under the current policy is served (retry if a
        // concurrent test changes the generation in between).
        let served = (0..100).any(|_| {
            let read_at = current_generation();
            cache_put(user, key, read_at, app_decision(true));
            matches!(
                cache_get(user, key),
                Some(Cached::App(AppAccess { allowed: true, .. }))
            )
        });
        assert!(served, "a current decision should be cached");
    }

    #[test]
    fn app_rule_parsing() {
        assert_eq!(AppRule::parse("inherit"), Some(AppRule::Inherit));
        assert_eq!(AppRule::parse("none"), Some(AppRule::None));
        assert_eq!(AppRule::parse("allow"), Some(AppRule::Allow));
        assert_eq!(AppRule::parse("deny"), None);
    }

    #[test]
    fn perm_hierarchy() {
        assert!(perm_at_least(Perm::Read, Perm::Read));
        assert!(!perm_at_least(Perm::Read, Perm::Write));
        assert!(perm_at_least(Perm::Write, Perm::Read));
        assert!(perm_at_least(Perm::Write, Perm::Write));
        assert!(!perm_at_least(Perm::Write, Perm::Admin));
        assert!(perm_at_least(Perm::Admin, Perm::Write));
        assert!(perm_at_least(Perm::Admin, Perm::Admin));
    }

    #[test]
    fn event_app_mapping() {
        let job = serde_json::json!({"kind": "package.install"});
        assert_eq!(event_app("job.progress", &job), Some("packages"));
        let file_job = serde_json::json!({"kind": "file.copy"});
        assert_eq!(event_app("job.progress", &file_job), None);
        let package_job = serde_json::json!({"kind": "package.install"});
        assert_eq!(event_app("job.progress", &package_job), Some("packages"));
        assert_eq!(
            event_app("package.catalog", &serde_json::json!({})),
            Some("packages")
        );
        assert_eq!(
            event_app("audit.created", &serde_json::json!({})),
            Some("logs")
        );
        assert_eq!(event_app("access.changed", &serde_json::json!({})), None);
        assert_eq!(event_app("session.changed", &serde_json::json!({})), None);
    }

    #[test]
    fn installed_package_apps_join_the_policy() {
        let app = |id: &str, name: &str, window_only: bool| PackageApp {
            id: id.into(),
            name: name.into(),
            description: format!("{name} does things"),
            window_only,
        };
        set_package_apps(vec![
            app("zz-server-app", "Zeta", false),
            app("zz-window-app", "Alpha", true),
            // AI Agent keeps its built-in rules.
            app("agent", "AI Agent", false),
        ]);
        assert!(is_app_id("zz-window-app") && is_app_id("zz-server-app"));
        assert!(is_desktop_app("zz-window-app"));
        let ids = app_ids();
        assert_eq!(&ids[..APP_IDS.len()], APP_IDS);
        assert_eq!(&ids[APP_IDS.len()..], ["zz-window-app", "zz-server-app"]);
        assert_eq!(app_label("zz-window-app"), "Alpha");
        assert_eq!(app_description("zz-server-app"), "Zeta does things");
        assert_eq!(app_label("agent"), "AI Agent");
        // A window does only what the person could do anyway: open to all.
        assert!(app_default_allowed("zz-window-app"));
        // A server program needs a grant, and a grant is a full one.
        assert!(!app_default_allowed("zz-server-app"));
        assert!(!app_grant_read_only("zz-server-app"));
        set_package_apps(Vec::new());
        assert!(!is_app_id("zz-window-app"));
        assert_eq!(app_label("zz-window-app"), "Unknown application");
    }

    #[test]
    fn app_defaults_only_expected_apps_are_open() {
        assert_eq!(app_default_allowed("controlpanel"), true);
        for app in APP_IDS {
            let expected = matches!(*app, "monitor" | "logs" | "controlpanel");
            assert_eq!(app_default_allowed(app), expected, "default for {app}");
        }
        assert!(app_always_allowed("controlpanel"));
        assert!(!app_always_allowed("monitor"));
        assert!(!APP_IDS.contains(&"admin"));
    }
}
