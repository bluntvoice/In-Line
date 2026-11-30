use super::*;
use sha2::{Digest, Sha256};

pub(in crate::database) fn snapshot_identity(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(display_error)?;
    let mut digest = Sha256::new();
    io::copy(&mut file, &mut digest).map_err(display_error)?;
    Ok(format!("{:x}", digest.finalize()))
}

pub(in crate::database) fn is_pristine(connection: &Connection) -> Result<bool, String> {
    connection
        .query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM tasks)
             AND NOT EXISTS(SELECT 1 FROM f4_seen_epochs)
             AND NOT EXISTS(SELECT 1 FROM f4_settings)",
            [],
            |row| row.get(0),
        )
        .map_err(display_error)
}

fn is_redacted(connection: &Connection) -> Result<bool, String> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM f4_archive_marker)",
            [],
            |row| row.get(0),
        )
        .map_err(display_error)
}

type Name = (String, String);

fn restore_resets(
    source: &Connection,
    target: &Connection,
    pristine: bool,
    mapping: &HashMap<i64, i64>,
) -> Result<HashSet<Name>, String> {
    let mut reset_names = HashSet::new();
    let highest = max_allocated_task_id(target)?;
    let rows = query_rows(
        source,
        "SELECT kind,name,token,cutoff FROM f4_name_resets ORDER BY kind,name",
        [],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        },
    )?;
    for (kind, name, token, source_cutoff) in rows {
        if remember_token(target, &token)? {
            let cutoff = if pristine {
                mapping
                    .iter()
                    .filter(|(id, _)| **id <= source_cutoff)
                    .map(|(_, id)| *id)
                    .max()
                    .unwrap_or(0)
            } else {
                highest
            };
            store_reset(target, &kind, &name, &token, cutoff)?;
            reset_names.insert((kind, name));
        }
    }
    Ok(reset_names)
}

fn same_reset(
    source: &Connection,
    target: &Connection,
    kind: &str,
    name: &str,
) -> Result<bool, String> {
    Ok(reset_for(source, kind, name)?.map(|reset| reset.token)
        == reset_for(target, kind, name)?.map(|reset| reset.token))
}

fn restore_evidence(
    source: &Connection,
    target: &Connection,
    token: &str,
    contact: &str,
    department: &str,
    mapping: &HashMap<i64, i64>,
) -> Result<(), String> {
    let rows = query_rows(
        source,
        "SELECT task_id,matched FROM f4_evidence WHERE pause_token=?1",
        [token],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
    )?;
    let department_reset = reset_for(target, DEPARTMENT, department)?;
    for (source_task_id, matched) in rows {
        if let Some(&id) = mapping.get(&source_task_id) {
            let actual_department = target
                .query_row(
                    "SELECT tasks.department FROM f4_task_samples AS s
                 JOIN tasks ON tasks.id=s.task_id WHERE s.task_id=?1 AND s.contact=?2",
                    params![id, contact],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(display_error)?;
            if let Some(stored) = actual_department {
                let matches = parse_contacts(&stored)
                    .iter()
                    .any(|name| name == department)
                    && passes_reset(
                        department_reset.as_ref(),
                        id,
                        task_origin(target, id)?.imported,
                    );
                if !matched || matches {
                    target
                        .execute(
                            "INSERT INTO f4_evidence VALUES(?1,?2,?3)",
                            params![token, id, matched],
                        )
                        .map_err(display_error)?;
                }
            }
        }
    }
    Ok(())
}

fn restore_pauses(
    source: &Connection,
    target: &Connection,
    pristine: bool,
    mapping: &HashMap<i64, i64>,
    reset_names: &HashSet<Name>,
) -> Result<(), String> {
    let rows = query_rows(
        source,
        "SELECT token,contact,department FROM f4_pauses ORDER BY contact,department",
        [],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        },
    )?;
    for (token, contact, department) in rows {
        if !remember_token(target, &token)? {
            continue;
        }
        let name_reset_in_merge = reset_names.contains(&(CONTACT.into(), contact.clone()))
            || reset_names.contains(&(DEPARTMENT.into(), department.clone()));
        if !pristine
            && (name_reset_in_merge
                || !same_reset(source, target, CONTACT, &contact)?
                || !same_reset(source, target, DEPARTMENT, &department)?)
        {
            continue;
        }
        store_pause(target, &contact, &department, &token)?;
        if pristine {
            restore_evidence(source, target, &token, &contact, &department, mapping)?;
        }
    }
    for token in query_rows(source, "SELECT token FROM f4_seen_epochs", [], |row| {
        row.get::<_, String>(0)
    })? {
        remember_token(target, &token)?;
    }
    Ok(())
}

fn restore_origins(
    source: &Connection,
    target: &Connection,
    snapshot: &str,
    pristine: bool,
    mapping: &HashMap<i64, i64>,
    inserted_tasks: &HashSet<i64>,
) -> Result<(), String> {
    let redacted = is_redacted(source)?;
    if pristine {
        let mut id_pairs = mapping.iter().collect::<Vec<_>>();
        id_pairs.sort_by_key(|(source, _)| **source);
        if mapping.len() != inserted_tasks.len()
            || id_pairs.windows(2).any(|pair| pair[0].1 >= pair[1].1)
        {
            return Err("无法验证智能关联的恢复顺序".into());
        }
        let replay_aliases = query_rows(
            source,
            "SELECT snapshot,source_task_id,task_id FROM f4_import_identity",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            },
        )?;
        for (old_snapshot, source_id, task_id) in replay_aliases {
            if let Some(target_id) = task_id.and_then(|id| mapping.get(&id)) {
                target
                    .execute(
                        "INSERT INTO f4_import_identity VALUES(?1,?2,?3)",
                        params![old_snapshot, source_id, target_id],
                    )
                    .map_err(display_error)?;
            }
        }
    }
    for (&source_id, &target_id) in mapping {
        let previous = target
            .query_row(
                "SELECT task_id FROM f4_import_identity WHERE snapshot=?1 AND source_task_id=?2",
                params![snapshot, source_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()
            .map_err(display_error)?
            .flatten();
        if inserted_tasks.contains(&target_id) {
            let from = task_origin(source, source_id)?;
            let duplicate = previous.is_some_and(|previous_id| previous_id != target_id);
            store_origin(
                target,
                target_id,
                TaskOrigin {
                    imported: !pristine || from.imported,
                    merged: from.merged || (redacted && historically_merged(source, source_id)?),
                    excluded: from.excluded || duplicate || redacted,
                },
            )?;
        }
        if previous.is_none() {
            target
                .execute(
                    "INSERT INTO f4_import_identity VALUES(?1,?2,?3)
                 ON CONFLICT(snapshot,source_task_id) DO UPDATE SET task_id=excluded.task_id",
                    params![snapshot, source_id, target_id],
                )
                .map_err(display_error)?;
        }
    }
    Ok(())
}

pub(in crate::database) fn apply_restore(
    source: &Connection,
    target: &Connection,
    snapshot: &str,
    pristine: bool,
    mapping: &HashMap<i64, i64>,
    inserted_tasks: &HashSet<i64>,
) -> Result<(), String> {
    restore_origins(source, target, snapshot, pristine, mapping, inserted_tasks)?;
    let reset_names = restore_resets(source, target, pristine, mapping)?;
    rebuild_samples(target, false)?;
    restore_pauses(source, target, pristine, mapping, &reset_names)?;
    if pristine && !enabled_on(source)? {
        set_enabled_on(target, false)?;
    }
    Ok(())
}

#[cfg(windows)]
pub(in crate::database) fn write_mcp_backup(
    connection: &Connection,
    path: &Path,
) -> Result<(), String> {
    // The original authorized business snapshot retains all pre-F4 data and the
    // artifact job itself. Never materialize the private F4 rows in its file.
    let mut snapshot = Connection::open_in_memory().map_err(display_error)?;
    {
        let backup =
            rusqlite::backup::Backup::new(connection, &mut snapshot).map_err(display_error)?;
        backup
            .run_to_completion(128, std::time::Duration::from_millis(1), None)
            .map_err(display_error)?;
    }
    snapshot
        .execute_batch(
            "
        PRAGMA temp_store=MEMORY;
        PRAGMA foreign_keys=ON;
        DELETE FROM f4_evidence;
        DELETE FROM f4_pauses;
        DELETE FROM f4_seen_epochs;
        DELETE FROM f4_name_resets;
        DELETE FROM f4_import_identity;
        DELETE FROM f4_task_origin;
        DELETE FROM f4_task_samples;
        DELETE FROM f4_settings;
        INSERT OR IGNORE INTO f4_archive_marker VALUES(1);
    ",
        )
        .map_err(display_error)?;
    if path.exists() {
        return Err("备份目标已存在，未覆盖".into());
    }
    snapshot
        .execute("VACUUM INTO ?1", [path.to_string_lossy().as_ref()])
        .map_err(display_error)?;
    Ok(())
}
