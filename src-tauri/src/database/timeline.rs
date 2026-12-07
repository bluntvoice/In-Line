//! A synchronous domain action owns its log scope. Nested effects inherit it
//! on the same connection, and each original task gets its own source identity.
use super::*;
use std::cell::RefCell;

const LEGACY_PREFIX: &str = "timeline:v1:";
const OPERATION_PREFIX: &str = "timeline:v2:";

struct Scope {
    connection: *const Connection,
    nonce: Option<String>,
}

thread_local! {
    static SCOPES: RefCell<Vec<Scope>> = const { RefCell::new(Vec::new()) };
}

pub(super) struct Operation<'a> {
    connection: &'a Connection,
    owns_scope: bool,
}

pub(super) fn begin(connection: &Connection) -> Operation<'_> {
    let owns_scope = SCOPES.with_borrow_mut(|scopes| {
        if scopes
            .iter()
            .any(|scope| std::ptr::eq(scope.connection, connection))
        {
            return false;
        }
        scopes.push(Scope {
            connection,
            nonce: None,
        });
        true
    });
    Operation {
        connection,
        owns_scope,
    }
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        if self.owns_scope {
            SCOPES.with_borrow_mut(|scopes| {
                scopes.retain(|scope| !std::ptr::eq(scope.connection, self.connection));
            });
        }
    }
}

pub(super) fn automatic(kind: &str) -> bool {
    matches!(
        kind,
        "created"
            | "updated"
            | "queue"
            | "status"
            | "urgent"
            | "work"
            | "archived"
            | "deleted"
            | "merged"
            | "relation"
            | "restored"
            | "import_conflict"
            | "scheduled_created"
            | "scheduled_reactivated"
            | "schedule_changed"
            | "scheduled_activated"
            | "scheduled_late"
            | "scheduled_early"
            | "scheduled_stopped"
            | "queue_number_voided"
            | "backup_number_remapped"
    )
}

pub(super) fn operation_id(
    connection: &Connection,
    task_id: i64,
    kind: &str,
) -> Result<Option<String>, String> {
    if !automatic(kind) {
        return Ok(None);
    }
    let _operation = begin(connection);
    let existing = SCOPES.with_borrow(|scopes| {
        scopes
            .iter()
            .find(|scope| std::ptr::eq(scope.connection, connection))
            .and_then(|scope| scope.nonce.clone())
    });
    let nonce = match existing {
        Some(nonce) => nonce,
        None => {
            let nonce: String = connection
                .query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))
                .map_err(display_error)?;
            SCOPES.with_borrow_mut(|scopes| {
                if let Some(scope) = scopes
                    .iter_mut()
                    .find(|scope| std::ptr::eq(scope.connection, connection))
                {
                    scope.nonce = Some(nonce.clone());
                }
            });
            nonce
        }
    };
    Ok(Some(format!("{OPERATION_PREFIX}{nonce}:{task_id}")))
}

fn valid_identity(value: &str) -> bool {
    let Some((nonce, id)) = value.split_once(':') else {
        return false;
    };
    nonce.len() == 32
        && nonce.bytes().all(|byte| byte.is_ascii_hexdigit())
        && !id.is_empty()
        && id.bytes().all(|byte| byte.is_ascii_digit())
        && !id.starts_with('0')
        && id.parse::<i64>().is_ok()
}

pub(super) fn legacy_type(raw: &str) -> Option<(&str, &str)> {
    let tagged = raw.strip_prefix(LEGACY_PREFIX)?;
    let (identity, kind) = tagged.rsplit_once(':')?;
    (automatic(kind) && valid_identity(identity)).then_some((kind, identity))
}

pub(super) fn visible_log<'a>(raw: &'a str, stored: Option<&str>) -> (&'a str, Option<String>) {
    let stored = stored.map(|value| work_link(value).map_or(value, |link| link.operation));
    let legacy = legacy_type(raw);
    let kind = legacy.map_or(raw, |(kind, _)| kind);
    if automatic(kind) {
        if let Some(value) = stored.filter(|value| {
            value
                .strip_prefix(OPERATION_PREFIX)
                .is_some_and(valid_identity)
        }) {
            return (kind, Some(value.to_ascii_lowercase()));
        }
        if let Some((_, identity)) = legacy {
            return (
                kind,
                Some(format!("{LEGACY_PREFIX}{}", identity.to_ascii_lowercase())),
            );
        }
    }
    (kind, None)
}

const WORK_LINK: &str = "|work-event:v1:";

// Use a portable identity for deduplication and the translated local event ID for validation.
struct WorkLink<'a> {
    operation: &'a str,
    token: &'a str,
    event_id: i64,
}

fn work_link(stored: &str) -> Option<WorkLink<'_>> {
    let (operation, link) = stored.split_once(WORK_LINK)?;
    if !operation.is_empty()
        && !operation
            .strip_prefix(OPERATION_PREFIX)
            .is_some_and(valid_identity)
    {
        return None;
    }
    let (token, id) = link.split_once(':')?;
    if token.len() != 32
        || !token
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let event_id: i64 = id.parse().ok()?;
    (event_id >= 0 && id == event_id.to_string()).then_some(WorkLink {
        operation,
        token,
        event_id,
    })
}

fn linked_storage(operation: &str, token: &str, event_id: i64) -> String {
    format!("{operation}{WORK_LINK}{token}:{event_id}")
}

pub(super) fn new_work_link(
    connection: &Connection,
    operation: Option<&str>,
    event_id: i64,
) -> Result<String, String> {
    let token: String = connection
        .query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))
        .map_err(display_error)?;
    Ok(linked_storage(
        operation.unwrap_or_default(),
        &token,
        event_id,
    ))
}

pub(super) fn void_audit_link(
    connection: &Connection,
    task_id: i64,
    event_id: i64,
) -> Result<Option<String>, String> {
    let mut statement = connection
        .prepare_cached(
            "SELECT operation_id FROM task_logs
             WHERE task_id=? AND log_type IN ('work','status') AND operation_id IS NOT NULL",
        )
        .map_err(display_error)?;
    let mut rows = statement.query([task_id]).map_err(display_error)?;
    let mut found = None;
    while let Some(row) = rows.next().map_err(display_error)? {
        let stored: String = row.get(0).map_err(display_error)?;
        if let Some(link) = work_link(&stored).filter(|link| link.event_id == event_id) {
            if found.is_some() {
                return Ok(None);
            }
            found = Some(linked_storage("", link.token, event_id));
        }
    }
    Ok(found)
}

pub(super) fn mark_work_links(
    connection: &Connection,
    task_id: i64,
    entries: &mut [(TaskLog, Option<String>)],
) -> Result<(), String> {
    let mut matches: HashMap<i64, Vec<(String, usize)>> = HashMap::new();
    for (index, (log, stored)) in entries.iter().enumerate() {
        if !matches!(log.log_type.as_str(), "work" | "status")
            && !(log.log_type == "audit" && log.content == "作废一条结构化处理活动")
        {
            continue;
        }
        if let Some(link) = stored
            .as_deref()
            .and_then(work_link)
            .filter(|link| link.event_id > 0)
        {
            matches
                .entry(link.event_id)
                .or_default()
                .push((link.token.to_owned(), index));
        }
    }
    if matches.is_empty() {
        return Ok(());
    }
    let mut statement = connection
        .prepare_cached("SELECT id,voided_at IS NOT NULL FROM task_work_events WHERE task_id=?")
        .map_err(display_error)?;
    let events: HashMap<i64, bool> = statement
        .query_map([task_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(display_error)?
        .collect::<Result<_, _>>()
        .map_err(display_error)?;
    for (event_id, links) in matches {
        let Some(is_voided) = events.get(&event_id) else {
            continue;
        };
        let mut originals = links
            .iter()
            .filter(|(_, index)| entries[*index].0.log_type != "audit");
        let Some((token, original)) = originals.next() else {
            continue;
        };
        if originals.next().is_some() {
            continue;
        }
        entries[*original].0.activity_display = Some(ActivityTimelineDisplay::Linked);
        if !*is_voided || links.len() != 2 {
            continue;
        }
        if let Some((_, audit)) = links
            .iter()
            .find(|(key, index)| key == token && index != original)
        {
            entries[*original].0.activity_display = Some(ActivityTimelineDisplay::Voided);
            entries[*audit].0.activity_display = Some(ActivityTimelineDisplay::PairedVoidAudit);
        }
    }
    Ok(())
}

pub(super) fn has_unlinked_history(connection: &Connection) -> Result<bool, String> {
    let mut statement = connection
        .prepare(
            "SELECT log_type, operation_id FROM task_logs
             WHERE log_type IN ('status', 'queue', 'work', 'queue_number_voided')
                OR log_type GLOB 'timeline:v1:*'",
        )
        .map_err(display_error)?;
    let mut rows = statement.query([]).map_err(display_error)?;
    while let Some(row) = rows.next().map_err(display_error)? {
        let raw: String = row.get(0).map_err(display_error)?;
        let stored: Option<String> = row.get(1).map_err(display_error)?;
        let (kind, associated) = visible_log(&raw, stored.as_deref());
        let kind = kind
            .strip_prefix(LEGACY_PREFIX)
            .and_then(|tagged| tagged.rsplit_once(':').map(|(_, suffix)| suffix))
            .unwrap_or(kind);
        if associated.is_none()
            && matches!(kind, "status" | "queue" | "work" | "queue_number_voided")
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn mcp_type(raw: &str) -> (&str, bool) {
    if let Some((kind, _)) = legacy_type(raw) {
        return (kind, kind.contains("relation") || kind.contains("merge"));
    }
    if raw
        .split_once(':')
        .is_some_and(|(namespace, _)| namespace.eq_ignore_ascii_case("timeline"))
    {
        return ("unknown", true);
    }
    (raw, raw.contains("relation") || raw.contains("merge"))
}

type LogKey = (String, String, String, String);

struct StoredLog {
    id: i64,
    raw_type: String,
    content: String,
    at: String,
    operation: Option<String>,
}

impl StoredLog {
    fn key(&self) -> Option<LogKey> {
        let (kind, operation) = visible_log(&self.raw_type, self.operation.as_deref());
        let identity = self
            .operation
            .as_deref()
            .and_then(work_link)
            .map(|link| format!("work-event:{}", link.token))
            .or(operation)?;
        Some((
            kind.to_owned(),
            identity,
            self.content.clone(),
            self.at.clone(),
        ))
    }
}

fn stored_logs(connection: &Connection, task_id: i64) -> Result<Vec<StoredLog>, String> {
    let mut query = connection.prepare(
        "SELECT id,log_type,content,created_at,operation_id FROM task_logs WHERE task_id=? ORDER BY id"
    ).map_err(display_error)?;
    let rows = query
        .query_map([task_id], |r| {
            Ok(StoredLog {
                id: r.get(0)?,
                raw_type: r.get(1)?,
                content: r.get(2)?,
                at: r.get(3)?,
                operation: r.get(4)?,
            })
        })
        .map_err(display_error)?;
    rows.collect::<Result<_, _>>().map_err(display_error)
}

#[derive(Default, PartialEq)]
struct ExistingLogs {
    associated: HashMap<LogKey, usize>,
    legacy: HashSet<(String, String, String)>,
}

impl ExistingLogs {
    fn load(connection: &Connection, task_id: i64) -> Result<Self, String> {
        let mut existing = Self::default();
        for log in stored_logs(connection, task_id)? {
            existing.insert(log);
        }
        Ok(existing)
    }

    fn insert(&mut self, log: StoredLog) {
        if let Some(key) = log.key() {
            *self.associated.entry(key).or_default() += 1;
        } else {
            self.legacy.insert((log.raw_type, log.content, log.at));
        }
    }

    fn matches(&mut self, log: &StoredLog, importing: bool) -> bool {
        if let Some(key) = log.key() {
            if let Some(remaining) = self.associated.get_mut(&key).filter(|count| **count > 0) {
                *remaining -= 1;
                return true;
            }
            return false;
        }
        let key = (log.raw_type.clone(), log.content.clone(), log.at.clone());
        if importing {
            !self.legacy.insert(key)
        } else {
            self.legacy.contains(&key)
        }
    }
}

pub(super) fn same_restore_history(
    source: &Connection,
    target: &Connection,
    source_id: i64,
    target_id: i64,
    remap_note: Option<&str>,
) -> Result<bool, String> {
    let source = ExistingLogs::load(source, source_id)?;
    let mut target_history = ExistingLogs::default();
    let mut unmatched_remap = false;
    for log in stored_logs(target, target_id)? {
        let (kind, operation) = visible_log(&log.raw_type, log.operation.as_deref());
        let local_source = match operation.as_deref() {
            Some(value) => value
                .rsplit_once(':')
                .is_some_and(|(_, id)| id.parse::<i64>().ok() == Some(target_id)),
            None => log.raw_type == kind && log.operation.is_none(),
        };
        let local_remap = kind == "backup_number_remapped"
            && local_source
            && remap_note == Some(log.content.as_str())
            && !log.key().map_or_else(
                || {
                    source.legacy.contains(&(
                        log.raw_type.clone(),
                        log.content.clone(),
                        log.at.clone(),
                    ))
                },
                |key| source.associated.contains_key(&key),
            );
        if local_remap {
            if unmatched_remap {
                return Ok(false);
            }
            unmatched_remap = true;
        } else {
            target_history.insert(log);
        }
    }
    Ok(source == target_history && unmatched_remap == remap_note.is_some())
}

pub(super) fn has_reviewed_conflict(connection: &Connection, task_id: i64) -> Result<bool, String> {
    let mut query = connection.prepare_cached(
        "SELECT log_type FROM task_logs WHERE task_id=? AND content='已人工复核并解除导入冲突标识'"
    ).map_err(display_error)?;
    let rows = query
        .query_map([task_id], |row| row.get::<_, String>(0))
        .map_err(display_error)?;
    for raw in rows {
        let raw = raw.map_err(display_error)?;
        if raw == "import_conflict"
            || legacy_type(&raw).is_some_and(|(kind, _)| kind == "import_conflict")
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn deduplicate_for_merge(
    connection: &Connection,
    source_id: i64,
    target_id: i64,
) -> Result<(), String> {
    let mut existing = ExistingLogs::load(connection, target_id)?;
    for log in stored_logs(connection, source_id)? {
        if existing.matches(&log, false) {
            connection
                .execute("DELETE FROM task_logs WHERE id=?", [log.id])
                .map_err(display_error)?;
        }
    }
    Ok(())
}

pub(super) fn copy_for_restore(
    source: &Connection,
    target: &Connection,
    source_id: i64,
    target_id: i64,
    event_ids: &HashMap<i64, i64>,
) -> Result<(), String> {
    let mut existing = ExistingLogs::load(target, target_id)?;
    for log in stored_logs(source, source_id)? {
        if !existing.matches(&log, true) {
            let operation = if let Some(link) = log.operation.as_deref().and_then(work_link) {
                // A missing event must never bind to an unrelated row with the same integer ID.
                Some(linked_storage(
                    link.operation,
                    link.token,
                    event_ids.get(&link.event_id).copied().unwrap_or(0),
                ))
            } else {
                log.operation
            };
            target.execute(
                "INSERT INTO task_logs(task_id,log_type,content,created_at,operation_id) VALUES(?,?,?,?,?)",
                params![target_id, log.raw_type, log.content, log.at, operation],
            ).map_err(display_error)?;
        }
    }
    Ok(())
}
