//! F4's private, transaction-bound association state.
use super::{contact_association as learning, *};
use std::collections::BTreeSet;

const CONTACT: &str = "contact";
const DEPARTMENT: &str = "department";

pub(super) fn migrate(connection: &Connection) -> Result<(), String> {
    connection
        .execute_batch(
            "
        CREATE TABLE IF NOT EXISTS f4_task_samples(
            task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
            contact TEXT NOT NULL, created_seconds INTEGER, created_nanos INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS f4_recent_by_contact ON f4_task_samples(
            contact, created_seconds DESC, created_nanos DESC, task_id DESC);
        CREATE TABLE IF NOT EXISTS f4_task_origin(
            task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
            imported INTEGER NOT NULL DEFAULT 0 CHECK(imported IN (0,1)),
            merged INTEGER NOT NULL DEFAULT 0 CHECK(merged IN (0,1)),
            excluded INTEGER NOT NULL DEFAULT 0 CHECK(excluded IN (0,1)));
        CREATE TABLE IF NOT EXISTS f4_name_resets(
            kind TEXT NOT NULL CHECK(kind IN ('contact','department')), name TEXT NOT NULL,
            token TEXT NOT NULL, cutoff INTEGER NOT NULL, PRIMARY KEY(kind,name));
        CREATE TABLE IF NOT EXISTS f4_seen_epochs(
            token TEXT PRIMARY KEY NOT NULL);
        CREATE TABLE IF NOT EXISTS f4_pauses(
            token TEXT PRIMARY KEY NOT NULL,
            contact TEXT NOT NULL, department TEXT NOT NULL, UNIQUE(contact,department));
        CREATE TABLE IF NOT EXISTS f4_evidence(
            pause_token TEXT NOT NULL REFERENCES f4_pauses(token) ON DELETE CASCADE,
            task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
            matched INTEGER NOT NULL CHECK(matched IN (0,1)),
            PRIMARY KEY(pause_token,task_id));
        CREATE INDEX IF NOT EXISTS f4_evidence_by_task ON f4_evidence(task_id);
        CREATE TABLE IF NOT EXISTS f4_settings(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            enabled INTEGER NOT NULL CHECK(enabled IN (0,1)));
        CREATE TABLE IF NOT EXISTS f4_archive_marker(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1));
        CREATE TABLE IF NOT EXISTS f4_import_identity(
            snapshot TEXT NOT NULL, source_task_id INTEGER NOT NULL,
            task_id INTEGER REFERENCES tasks(id) ON DELETE SET NULL,
            PRIMARY KEY(snapshot,source_task_id));
        CREATE INDEX IF NOT EXISTS f4_import_identity_by_task ON f4_import_identity(task_id);
    ",
        )
        .map_err(display_error)?;
    rebuild_samples(connection, true)
}

fn query_rows<T>(
    connection: &Connection,
    statement: &str,
    parameters: impl rusqlite::Params,
    map: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, String> {
    let mut query = connection
        .prepare_cached(statement)
        .map_err(display_error)?;
    let rows = query.query_map(parameters, map).map_err(display_error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(display_error)
}

#[derive(Default)]
struct TaskOrigin {
    imported: bool,
    merged: bool,
    excluded: bool,
}

fn task_origin(connection: &Connection, task_id: i64) -> Result<TaskOrigin, String> {
    connection
        .query_row(
            "SELECT imported,merged,excluded FROM f4_task_origin WHERE task_id=?1",
            [task_id],
            |row| {
                Ok(TaskOrigin {
                    imported: row.get(0)?,
                    merged: row.get(1)?,
                    excluded: row.get(2)?,
                })
            },
        )
        .optional()
        .map(|row| row.unwrap_or_default())
        .map_err(display_error)
}

fn store_origin(connection: &Connection, task_id: i64, origin: TaskOrigin) -> Result<(), String> {
    if !origin.imported && !origin.merged && !origin.excluded {
        connection
            .execute("DELETE FROM f4_task_origin WHERE task_id=?1", [task_id])
            .map_err(display_error)?;
    } else {
        connection
            .execute(
                "INSERT INTO f4_task_origin VALUES(?1,?2,?3,?4)
             ON CONFLICT(task_id) DO UPDATE SET imported=excluded.imported,
                merged=excluded.merged, excluded=excluded.excluded",
                params![task_id, origin.imported, origin.merged, origin.excluded],
            )
            .map_err(display_error)?;
    }
    Ok(())
}

#[derive(Debug)]
struct OptionReset {
    token: String,
    cutoff: i64,
}

fn reset_for(
    connection: &Connection,
    kind: &str,
    name: &str,
) -> Result<Option<OptionReset>, String> {
    connection
        .query_row(
            "SELECT token,cutoff FROM f4_name_resets WHERE kind=?1 AND name=?2",
            params![kind, name],
            |row| {
                Ok(OptionReset {
                    token: row.get(0)?,
                    cutoff: row.get(1)?,
                })
            },
        )
        .optional()
        .map_err(display_error)
}

fn max_allocated_task_id(connection: &Connection) -> Result<i64, String> {
    connection
        .query_row(
            "SELECT max(COALESCE((SELECT seq FROM sqlite_sequence WHERE name='tasks'),0),
                    COALESCE((SELECT MAX(id) FROM tasks),0))",
            [],
            |row| row.get(0),
        )
        .map_err(display_error)
}

fn new_token(connection: &Connection) -> Result<String, String> {
    connection
        .query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))
        .map_err(display_error)
}

fn remember_token(connection: &Connection, token: &str) -> Result<bool, String> {
    if token.len() != 32 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("智能关联恢复标识无效".into());
    }
    connection
        .execute("INSERT OR IGNORE INTO f4_seen_epochs VALUES(?1)", [token])
        .map(|changed| changed == 1)
        .map_err(display_error)
}

fn store_reset(
    connection: &Connection,
    kind: &str,
    name: &str,
    token: &str,
    cutoff: i64,
) -> Result<(), String> {
    connection
        .execute(
            "INSERT INTO f4_name_resets VALUES(?1,?2,?3,?4)
         ON CONFLICT(kind,name) DO UPDATE SET token=excluded.token,cutoff=excluded.cutoff",
            params![kind, name, token, cutoff],
        )
        .map_err(display_error)?;
    if kind == CONTACT {
        connection
            .execute("DELETE FROM f4_pauses WHERE contact=?1", [name])
            .map_err(display_error)?;
        connection
            .execute("DELETE FROM f4_task_samples WHERE contact=?1", [name])
            .map_err(display_error)?;
    } else {
        connection
            .execute("DELETE FROM f4_pauses WHERE department=?1", [name])
            .map_err(display_error)?;
    }
    Ok(())
}

// Also suitable for both affected names of a future real rename transaction.
pub(super) fn reset_name(connection: &Connection, kind: &str, name: &str) -> Result<(), String> {
    if !matches!(kind, CONTACT | DEPARTMENT) {
        return Ok(());
    }
    let token = new_token(connection)?;
    remember_token(connection, &token)?;
    store_reset(
        connection,
        kind,
        name,
        &token,
        max_allocated_task_id(connection)?,
    )
}

fn passes_reset(reset: Option<&OptionReset>, task_id: i64, imported: bool) -> bool {
    reset.is_none_or(|value| !imported && task_id > value.cutoff)
}

// A merge writes the source's role after moving its earlier logs to the target.
fn historically_merged(connection: &Connection, task_id: i64) -> Result<bool, String> {
    let rows = query_rows(
        connection,
        "SELECT log_type, substr(content,1,length('该重复事项已合并至 '))
         FROM task_logs WHERE task_id=?1 AND (log_type='merged' OR log_type LIKE 'timeline:v1:%:merged')
         ORDER BY id DESC",
        [task_id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    Ok(rows
        .iter()
        .find(|(kind, _)| timeline::mcp_type(kind).0 == "merged")
        .is_some_and(|(_, prefix)| prefix == "该重复事项已合并至 "))
}

fn project(
    connection: &Connection,
    task_id: i64,
    contact: Option<&str>,
    created_at: &str,
) -> Result<(), String> {
    let Some(contact) = contact else {
        return Ok(());
    };
    let origin = task_origin(connection, task_id)?;
    let reset = reset_for(connection, CONTACT, contact)?;
    if !origin.merged && !origin.excluded && passes_reset(reset.as_ref(), task_id, origin.imported)
    {
        let (seconds, nanos) = learning::creation_order(created_at);
        connection
            .execute(
                "INSERT INTO f4_task_samples VALUES(?1,?2,?3,?4)",
                params![task_id, contact, seconds, nanos],
            )
            .map_err(display_error)?;
    }
    Ok(())
}

fn rebuild_samples(connection: &Connection, infer_legacy_merges: bool) -> Result<(), String> {
    connection
        .execute("DELETE FROM f4_task_samples", [])
        .map_err(display_error)?;
    // Keyset batches bound migration memory even when existing history is large.
    let mut last_id = 0;
    loop {
        let batch = query_rows(
            connection,
            "SELECT id,contact,created_at,deleted_at IS NULL
             FROM tasks WHERE id>?1 ORDER BY id LIMIT 512",
            [last_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            },
        )?;
        if batch.is_empty() {
            return Ok(());
        }
        for (id, contact, created, active) in batch {
            last_id = id;
            if infer_legacy_merges && historically_merged(connection, id)? {
                let mut origin = task_origin(connection, id)?;
                origin.merged = true;
                store_origin(connection, id, origin)?;
            }
            if active {
                let contact = learning::single_contact(&contact);
                project(connection, id, contact.as_deref(), &created)?;
            }
        }
    }
}

pub(super) fn refresh_task(connection: &Connection, task: &LegalTask) -> Result<(), String> {
    connection
        .execute("DELETE FROM f4_task_samples WHERE task_id=?1", [task.id])
        .map_err(display_error)?;
    let contact = match task.contacts.as_slice() {
        [contact] if task.deleted_at.is_none() => Some(contact.as_str()),
        _ => None,
    };
    project(connection, task.id, contact, &task.created_at)?;
    let current: Option<String> = connection
        .query_row(
            "SELECT contact FROM f4_task_samples WHERE task_id=?1",
            [task.id],
            |row| row.get(0),
        )
        .optional()
        .map_err(display_error)?;
    let evidence = query_rows(
        connection,
        "SELECT ev.pause_token,p.contact,p.department,ev.matched
         FROM f4_evidence ev JOIN f4_pauses p ON p.token=ev.pause_token WHERE ev.task_id=?1",
        [task.id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, bool>(3)?,
            ))
        },
    )?;
    for (token, contact, department, matched) in evidence {
        if current.as_deref() != Some(contact.as_str()) {
            connection
                .execute(
                    "DELETE FROM f4_evidence WHERE pause_token=?1 AND task_id=?2",
                    params![token, task.id],
                )
                .map_err(display_error)?;
        } else if matched && !task.departments.contains(&department) {
            // A later edit cannot turn this existing item back into a new match.
            connection
                .execute(
                    "UPDATE f4_evidence SET matched=0 WHERE pause_token=?1 AND task_id=?2",
                    params![token, task.id],
                )
                .map_err(display_error)?;
        }
    }
    Ok(())
}

pub(super) fn record_merge(
    connection: &Connection,
    source_id: i64,
    target_id: i64,
) -> Result<(), String> {
    let mut source = task_origin(connection, source_id)?;
    source.merged = true;
    store_origin(connection, source_id, source)?;
    let mut target = task_origin(connection, target_id)?;
    target.merged = false;
    store_origin(connection, target_id, target)?;
    connection
        .execute(
            "UPDATE f4_import_identity SET task_id=?1 WHERE task_id=?2",
            params![target_id, source_id],
        )
        .map_err(display_error)?;
    refresh_task(connection, &get_task_on(connection, source_id)?)?;
    refresh_task(connection, &get_task_on(connection, target_id)?)
}

pub(super) fn record_creation(
    connection: &Connection,
    task: &LegalTask,
    gui: bool,
) -> Result<(), String> {
    let [contact] = task.contacts.as_slice() else {
        return Ok(());
    };
    let pairs = query_rows(
        connection,
        "SELECT department,token FROM f4_pauses WHERE contact=?1",
        [contact],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    for (department, pause_token) in pairs {
        let matches = task.departments.contains(&department);
        if !matches || gui {
            connection
                .execute(
                    "INSERT INTO f4_evidence VALUES(?1,?2,?3)
                 ON CONFLICT(pause_token, task_id) DO NOTHING",
                    params![pause_token, task.id, matches],
                )
                .map_err(display_error)?;
        }
    }
    Ok(())
}

fn enabled_on(connection: &Connection) -> Result<bool, String> {
    connection
        .query_row(
            "SELECT COALESCE((SELECT enabled FROM f4_settings WHERE singleton=1),1)",
            [],
            |row| row.get(0),
        )
        .map_err(display_error)
}

fn set_enabled_on(connection: &Connection, enabled: bool) -> Result<(), String> {
    connection
        .execute(
            "INSERT INTO f4_settings VALUES(1,?1)
         ON CONFLICT(singleton) DO UPDATE SET enabled=excluded.enabled",
            [enabled],
        )
        .map_err(display_error)?;
    Ok(())
}

fn pause_token(
    connection: &Connection,
    contact: &str,
    department: &str,
) -> Result<Option<String>, String> {
    connection
        .query_row(
            "SELECT token FROM f4_pauses WHERE contact=?1 AND department=?2",
            params![contact, department],
            |row| row.get(0),
        )
        .optional()
        .map_err(display_error)
}

fn recovered(connection: &Connection, token: &str) -> Result<bool, String> {
    let recent = query_rows(
        connection,
        "SELECT matched FROM f4_evidence WHERE pause_token=?1 ORDER BY task_id DESC LIMIT 3",
        [token],
        |row| row.get::<_, bool>(0),
    )?;
    Ok(recent == [true, true, true])
}

#[derive(Clone)]
pub(crate) struct Suggestion {
    pub(crate) department: String,
    contact_epoch: Option<String>,
    department_epoch: Option<String>,
    pause_epoch: Option<String>,
}

#[derive(Clone)]
pub(crate) struct PauseIntent {
    pub(crate) contact: String,
    pub(crate) suggestion: Suggestion,
}

fn suggestions_on(connection: &Connection, contact: &str) -> Result<Vec<Suggestion>, String> {
    if !enabled_on(connection)? || !learning::option_is_active(connection, CONTACT, contact)? {
        return Ok(Vec::new());
    }
    let contact_epoch = reset_for(connection, CONTACT, contact)?.map(|reset| reset.token);
    let mut samples = learning::recent_samples(connection, contact)?;
    let departments = learning::combine(samples.iter().map(|sample| sample.departments.clone()));
    let mut suggestions = BTreeMap::new();
    let mut inactive = BTreeSet::new();
    for department in departments {
        if !learning::option_is_active(connection, DEPARTMENT, &department)? {
            inactive.insert(department);
            continue;
        }
        let reset = reset_for(connection, DEPARTMENT, &department)?;
        if let Some(reset) = &reset {
            for sample in &mut samples {
                if sample.departments.contains(&department)
                    && !passes_reset(
                        Some(reset),
                        sample.task_id,
                        task_origin(connection, sample.task_id)?.imported,
                    )
                {
                    sample.departments.retain(|name| name != &department);
                }
            }
        }
        let pause_epoch = pause_token(connection, contact, &department)?;
        if let Some(token) = &pause_epoch {
            let matches = samples
                .iter()
                .filter(|sample| sample.departments.contains(&department))
                .count();
            if !learning::meets_threshold(matches, samples.len()) || !recovered(connection, token)?
            {
                continue;
            }
        }
        suggestions.insert(
            department.clone(),
            Suggestion {
                department,
                contact_epoch: contact_epoch.clone(),
                department_epoch: reset.map(|value| value.token),
                pause_epoch,
            },
        );
    }
    for sample in &mut samples {
        sample.departments.retain(|name| !inactive.contains(name));
    }
    Ok(
        learning::associate(&samples, |name| suggestions.contains_key(name))
            .into_iter()
            .filter_map(|name| suggestions.remove(&name))
            .collect(),
    )
}

fn store_pause(
    connection: &Connection,
    contact: &str,
    department: &str,
    token: &str,
) -> Result<(), String> {
    connection
        .execute(
            "DELETE FROM f4_pauses WHERE contact=?1 AND department=?2",
            params![contact, department],
        )
        .map_err(display_error)?;
    connection
        .execute(
            "INSERT INTO f4_pauses VALUES(?1,?2,?3)",
            params![token, contact, department],
        )
        .map_err(display_error)?;
    Ok(())
}

fn pause_on(connection: &Connection, intent: &PauseIntent) -> Result<(), String> {
    let contact = intent.contact.as_str();
    let suggestion = &intent.suggestion;
    let department = suggestion.department.as_str();
    let contact_epoch = reset_for(connection, CONTACT, contact)?.map(|reset| reset.token);
    let department_epoch = reset_for(connection, DEPARTMENT, department)?.map(|reset| reset.token);
    if contact_epoch != suggestion.contact_epoch
        || department_epoch != suggestion.department_epoch
        || pause_token(connection, contact, department)? != suggestion.pause_epoch
        || !learning::option_is_active(connection, CONTACT, contact)?
        || !learning::option_is_active(connection, DEPARTMENT, department)?
    {
        return Ok(());
    }
    let token = new_token(connection)?;
    remember_token(connection, &token)?;
    store_pause(connection, contact, department, &token)
}

fn remove_unavailable_automatic_departments(
    connection: &Connection,
    departments: &mut Vec<String>,
    automatic: &[String],
) -> Result<bool, String> {
    let mut unavailable = HashSet::new();
    for name in automatic {
        if !learning::option_is_active(connection, DEPARTMENT, name)? {
            unavailable.insert(name);
        }
    }
    let previous_count = departments.len();
    departments.retain(|name| !unavailable.contains(name));
    Ok(previous_count != departments.len())
}

impl Database {
    pub(crate) fn association_enabled(&self) -> Result<bool, String> {
        self.with_conn(enabled_on)
    }

    pub(crate) fn set_association_enabled(&self, enabled: bool) -> Result<(), String> {
        self.with_conn(|connection| set_enabled_on(connection, enabled))
    }

    pub(crate) fn department_suggestions(&self, contact: &str) -> Result<Vec<Suggestion>, String> {
        if contact.trim().is_empty() || contact.chars().count() > 100 {
            return Ok(Vec::new());
        }
        self.with_conn(|connection| suggestions_on(connection, contact.trim()))
    }

    pub(crate) fn save_gui_association_task(
        &self,
        mut input: TaskInput,
        pauses: &[PauseIntent],
        automatic: &[String],
    ) -> Result<LegalTask, String> {
        self.with_transaction(|connection| {
            if remove_unavailable_automatic_departments(
                connection,
                &mut input.departments,
                automatic,
            )? {
                input.department = input.departments.join("、");
            }
            let new = input.id.is_none();
            let task = save_task_on(connection, input)?;
            if new {
                record_creation(connection, &task, true)?;
            }
            for pause in pauses {
                pause_on(connection, pause)?;
            }
            Ok(task)
        })
    }

    pub(crate) fn create_gui_association_subtask(
        &self,
        mut input: CreateSubtaskInput,
        pauses: &[PauseIntent],
        automatic: &[String],
    ) -> Result<LegalTask, String> {
        self.with_transaction(|connection| {
            if let Some(departments) = &mut input.departments {
                remove_unavailable_automatic_departments(connection, departments, automatic)?;
            }
            let task = create_subtask_on_domain(connection, input)?;
            record_creation(connection, &task, true)?;
            for pause in pauses {
                pause_on(connection, pause)?;
            }
            Ok(task)
        })
    }
}

mod portable;
#[cfg(windows)]
pub(super) use portable::write_mcp_backup;
pub(super) use portable::{apply_restore, is_pristine, snapshot_identity};

#[cfg(test)]
mod tests;
