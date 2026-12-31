use super::*;
use sha2::{Digest, Sha256};
use tests::{sample, TestClock};

struct Fixture {
    root: PathBuf,
    source: Database,
    target: Database,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "inline-f3-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir_all(root.join("source")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        Self {
            source: Database::open_at(root.join("source/inline.db")).unwrap(),
            target: Database::open_at(root.join("target/inline.db")).unwrap(),
            root,
        }
    }

    fn finish(self) {
        let Self {
            root,
            source,
            target,
        } = self;
        drop(source);
        drop(target);
        fs::remove_dir_all(root).unwrap();
    }
}

fn digest(path: impl AsRef<Path>) -> String {
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}

#[test]
fn current_open_paths_reject_future_schema_without_changing_the_file() {
    let f = Fixture::new();
    let future_root = f.root.join("future");
    fs::create_dir(&future_root).unwrap();
    let future = future_root.join("inline.db");
    f.source
        .with_conn(|c| Database::vacuum_into(c, &future))
        .unwrap();
    let connection = Connection::open(&future).unwrap();
    connection
        .execute_batch("PRAGMA journal_mode=DELETE;")
        .unwrap();
    connection
        .execute(
            "UPDATE schema_meta SET version=?1",
            [DATABASE_SCHEMA_VERSION + 1],
        )
        .unwrap();
    drop(connection);
    let before = digest(&future);

    for result in [
        Database::open_root(future_root.clone()),
        Database::open_reporting_at(future.clone()),
        Database::open_at(future.clone()),
    ] {
        assert!(result.err().unwrap().contains("数据库版本高于本程序"));
    }
    let target_backups = f.target.list_backups().unwrap().len();
    assert!(f
        .target
        .import_backup(future.to_string_lossy().into_owned())
        .unwrap_err()
        .contains("该备份来自更高版本"));
    assert_eq!(f.target.list_backups().unwrap().len(), target_backups);
    assert_eq!(digest(&future), before);
    assert!(!future_root.join("inline.db-wal").exists());
    assert!(!future_root.join("inline.db-shm").exists());
    assert!(!future_root.join("backups").exists());
    f.finish();
}

fn integrity(connection: &Connection, version: i64) {
    assert_eq!(Database::schema_version(connection).unwrap(), version);
    let check: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(check, "ok");
    assert!(!connection
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .exists([])
        .unwrap());
}

fn business(connection: &Connection) -> Vec<Vec<Vec<Value>>> {
    [
        "tasks",
        "status_history",
        "task_queue_entries",
        "task_work_events",
        "urgent_records",
        "queue_number_allocations",
        "task_logs",
        "daily_sequences",
    ]
    .into_iter()
    .map(|table| {
        let mut query = connection
            .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
            .unwrap();
        let columns = query.column_count();
        query
            .query_map([], |row| (0..columns).map(|index| row.get(index)).collect())
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    })
    .collect()
}

fn generation(connection: &Connection) -> i64 {
    connection
        .query_row("SELECT data_generation FROM mcp_data_basis", [], |row| {
            row.get(0)
        })
        .unwrap()
}

fn current_business(db: &Database) -> Vec<Vec<Vec<Value>>> {
    db.with_conn(|connection| Ok(business(connection))).unwrap()
}

fn counts(result: BackupMergeResult) -> (usize, usize, usize) {
    assert_eq!(result.conflict_tasks as usize, result.conflicts.len());
    (
        result.added_tasks as usize,
        result.merged_tasks as usize,
        result.conflict_tasks as usize,
    )
}

fn staged_files_cleared(db: &Database) {
    assert!(fs::read_dir(&db.backup_dir).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".merge-source-")
    }));
}

#[test]
fn compact_backup_round_trip_535_tasks() {
    let f = Fixture::new();
    for n in 1..=535 {
        let task = f
            .source
            .save_task(sample(&format!("复核运输协议第{n}份")))
            .unwrap();
        if n % 10 == 0 {
            f.source
                .add_log(task.id, format!("第{n}份附件已核对"))
                .unwrap();
        }
    }
    f.source
        .set_setting("ui_scale".into(), "130".into())
        .unwrap();
    let legacy = f.root.join("原始快照.db");
    f.source
        .with_conn(|c| Database::vacuum_into(c, &legacy))
        .unwrap();
    let bytes = legacy.metadata().unwrap().len();
    let backup = f.source.create_backup("manual").unwrap();
    println!("535 tasks: .db={bytes} bytes, .db.gz={} bytes", backup.size);
    assert!(backup.name.ends_with("-manual.db.gz"));
    assert!(backup.size < 1_000_000 && backup.size * 2 < bytes);
    Database::validate_backup_file(Path::new(&backup.path)).unwrap();
    let saved = read_snapshot(&backup.path);
    integrity(&saved, 16);
    let before = current_business(&f.source);
    assert_eq!(business(&saved), before);
    for table in [
        "mcp_change_events",
        "mcp_field_versions",
        "mcp_task_versions",
        "f4_task_samples",
    ] {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        let count = |c: &Connection| {
            c.query_row(&sql, [], |r| r.get::<_, i64>(0))
                .map_err(display_error)
        };
        assert!(f.source.with_conn(count).unwrap() > 0, "{table}");
        assert_eq!(count(&saved).unwrap(), 0);
    }
    assert_eq!(
        saved
            .query_row("SELECT total_events FROM mcp_change_index", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let imported = f.target.import_backup(backup.path).unwrap();
    assert!(imported.name.ends_with("-import.db.gz"));
    // Merge assigns a fresh allocated_at to current numbers. Compare both formats
    // at the same restore time, in addition to the exact source/snapshot check.
    let _clock = TestClock::at(&Utc::now().to_rfc3339());
    let control = Database::open_at(f.root.join("control/inline.db")).unwrap();
    let old = control
        .import_backup(legacy.to_string_lossy().into())
        .unwrap();
    assert_eq!(
        counts(control.restore_backup(old.path).unwrap()),
        (535, 0, 0)
    );
    assert_eq!(
        counts(f.target.restore_backup(imported.path).unwrap()),
        (535, 0, 0)
    );
    let after = current_business(&f.target);
    let reference = current_business(&control);
    drop(control);
    for (table, (expected, actual)) in reference.iter().zip(&after).enumerate() {
        assert_eq!(actual.len(), before[table].len());
        assert_eq!(actual.len(), expected.len(), "business table {table}");
        for (a, b) in actual.iter().zip(expected) {
            assert_eq!(a, b, "business table {table}");
        }
    }
    assert_eq!(f.target.settings().unwrap()["ui_scale"], "130");
    f.finish();
}

#[test]
fn legacy_import_restore_and_mixed_retention() {
    let f = Fixture::new();
    f.source.save_task(sample("旧版备份核对")).unwrap();
    let legacy = f.root.join("历史.DB");
    f.source
        .with_conn(|c| Database::vacuum_into(c, &legacy))
        .unwrap();
    Database::validate_backup_file(&legacy).unwrap();
    let imported = f
        .target
        .import_backup(legacy.to_string_lossy().into_owned())
        .unwrap();
    assert!(imported.name.ends_with("-import.db"));
    assert_eq!(
        counts(f.target.restore_backup(imported.path).unwrap()),
        (1, 0, 0)
    );
    let compressed = f.target.create_backup("manual").unwrap();
    let next = Database::available_backup_path(PathBuf::from(&compressed.path));
    assert!(next.to_string_lossy().ends_with("-manual-2.db.gz"));
    for n in 0..4 {
        fs::copy(&legacy, f.target.backup_dir.join(format!("manual-{n}.DB"))).unwrap();
    }
    Database::normalize_backup_names(&f.target.backup_dir).unwrap();
    let all = f.target.list_backups().unwrap();
    assert_eq!(all.len(), 7);
    assert_eq!(f.target.backup_overview().backups, all);
    let cleanup = f.target.cleanup_backups().unwrap();
    assert_eq!(cleanup.backups, all[..5]);
    assert_eq!(cleanup.deleted_count, 2);
    f.finish();
}

#[test]
fn publishing_a_compressed_snapshot_never_replaces_another_writer() {
    let f = Fixture::new();
    let path = f.source.backup_dir.join("manual-old.DB.GZ");
    fs::write(&path, b"existing").unwrap();
    assert!(f
        .source
        .with_conn(|c| Database::backup_connection(c, &path))
        .is_err());
    assert_eq!(fs::read(&path).unwrap(), b"existing");
    assert_eq!(fs::read_dir(&f.source.backup_dir).unwrap().count(), 1);
    Database::normalize_backup_names(&f.source.backup_dir).unwrap();
    let backups = f.source.list_backups().unwrap();
    assert_eq!(backups.len(), 1);
    assert!(backups[0].name.ends_with("-manual.db.gz"));
    f.finish();
}

#[test]
fn oversized_gzip_is_rejected_before_merge() {
    use std::io::Read;
    let f = Fixture::new();
    let path = f.target.backup_dir.join("超限.db.gz");
    let mut encoder = flate2::write::GzEncoder::new(
        fs::File::create(&path).unwrap(),
        flate2::Compression::fast(),
    );
    io::copy(&mut io::repeat(0).take(256 * 1024 * 1024 + 1), &mut encoder).unwrap();
    encoder.finish().unwrap();
    assert!(Database::validate_backup_file(&path)
        .unwrap_err()
        .contains("256 MiB"));
    assert!(f
        .target
        .restore_backup(path.to_string_lossy().into())
        .unwrap_err()
        .contains("256 MiB"));
    staged_files_cleared(&f.target);
    assert_eq!(fs::read_dir(&f.target.backup_dir).unwrap().count(), 1);
    f.finish();
}

#[test]
fn corrupt_gzip_never_leaves_staging_files() {
    let f = Fixture::new();
    let backup = f.source.create_backup("manual").unwrap();
    let mut bytes = fs::read(backup.path).unwrap();
    let path = f.target.backup_dir.join("损坏.DB.GZ");
    let len = bytes.len();
    bytes.push(0);
    for length in [4, len - 1, len + 1] {
        fs::write(&path, &bytes[..length]).unwrap();
        assert!(Database::validate_backup_file(&path).is_err());
        assert!(f
            .target
            .restore_backup(path.to_string_lossy().into())
            .is_err());
        staged_files_cleared(&f.target);
    }
    f.finish();
}

#[test]
fn restoring_the_same_conflict_does_not_expand_the_next_backup() {
    let _clock = TestClock::at("2026-10-02T10:00:00+08:00");
    let fixture = Fixture::new();
    let Fixture {
        source,
        target,
        root,
    } = &fixture;
    let title = "重复恢复的冲突事项";
    let mut input = sample(title);
    input.details = "合成详细说明".repeat(1_400);
    input.internal_notes = "独立办理记录".repeat(1_400);
    let original = source.save_task(input).unwrap();
    source.add_log(original.id, "合成源备注".into()).unwrap();
    let backup = source.create_backup("manual").unwrap();
    target.save_task(sample(title)).unwrap();
    target
        .save_task(sample(&format!("{title}（冲突）")))
        .unwrap();
    let source_hash = digest(&backup.path);
    let initial_generation = target.with_conn(|c| Ok(generation(c))).unwrap();
    let mut baseline = None;
    for round in 1..=3 {
        let imported = target.import_backup(backup.path.clone()).unwrap();
        assert_eq!(digest(&imported.path), source_hash);
        let previous_backups: HashSet<_> = target
            .list_backups()
            .unwrap()
            .into_iter()
            .map(|item| item.path)
            .collect();
        let before = current_business(target);
        let result = target.restore_backup(imported.path.clone()).unwrap();
        if round == 1 {
            assert_eq!(
                result.conflicts[0].imported_title,
                format!("{title}（冲突 2）")
            );
        }
        let result = counts(result);
        let snap = target.create_backup("manual").unwrap();
        let saved = read_snapshot(&snap.path);
        integrity(&saved, DATABASE_SCHEMA_VERSION);
        let rows = business(&saved);
        let pages = ["page_count", "page_size", "freelist_count"].map(|field| {
            saved
                .query_row(&format!("PRAGMA {field}"), [], |row| row.get::<_, u64>(0))
                .unwrap()
        });
        let backups = target.list_backups().unwrap();
        let emergency = backups
            .iter()
            .find(|item| {
                item.name.contains("before-restore") && !previous_backups.contains(&item.path)
            })
            .unwrap();
        let emergency_db = read_snapshot(&emergency.path);
        integrity(&emergency_db, DATABASE_SCHEMA_VERSION);
        assert_eq!(business(&emergency_db), before);
        assert_eq!(generation(&emergency_db), initial_generation + round - 1);
        let statistics = target
            .statistics(
                "2026-10-01T00:00:00+08:00".into(),
                "2026-10-03T00:00:00+08:00".into(),
                480,
            )
            .unwrap();
        let statistics = serde_json::to_value(statistics).unwrap();
        let live_sizes = ["inline.db", "inline.db-wal", "inline.db-shm"].map(|name| {
            fs::metadata(root.join("target").join(name))
                .map(|info| info.len())
                .unwrap_or(0)
        });
        println!("F3-01 round={round} result={result:?} business_counts={:?} size={} pages={pages:?} live_sizes={live_sizes:?} generation={} backups={} directory_bytes={} source_sha256={source_hash} emergency_sha256={} snapshot_sha256={} statistics={statistics}",
            rows.iter().map(Vec::len).collect::<Vec<_>>(), snap.size,
            generation(&saved),
            backups.len(), backups.iter().map(|item| item.size).sum::<u64>(),
            digest(&emergency.path), digest(&snap.path));
        assert_eq!(result, if round == 1 { (1, 0, 1) } else { (0, 1, 0) });
        assert_eq!(rows[0].len(), 3);
        assert_eq!(generation(&saved), initial_generation + round);
        assert_eq!(digest(&backup.path), source_hash);
        assert_eq!(digest(&imported.path), source_hash);
        staged_files_cleared(target);
        // Generation changes can alter gzip coding even with identical SQLite page counts.
        let unpacked = Staged::unpack(Path::new(&snap.path), &target.backup_dir).unwrap();
        let size = unpacked.0.metadata().unwrap().len();
        assert_eq!(size, pages[0] * pages[1]);
        let observed = (rows, size, pages, statistics);
        if let Some(baseline) = &baseline {
            assert_eq!(baseline, &observed);
        } else {
            baseline = Some(observed);
        }
    }
    fixture.finish();
}

#[test]
fn ambiguous_or_modified_conflict_copies_are_not_reused() {
    let _clock = TestClock::at("2026-10-02T10:00:00+08:00");
    for (label, sql) in [
        ("reviewed", "UPDATE tasks SET is_import_conflict=0 WHERE id=?1"),
        ("renamed", "UPDATE tasks SET title='用户改名' WHERE id=?1"),
        ("manual suffix", "UPDATE tasks SET title='同题（冲突 01）' WHERE id=?1"),
        ("details", "UPDATE tasks SET details='用户修改' WHERE id=?1"),
        ("planned", "UPDATE tasks SET planned_date='2026-11-01' WHERE id=?1"),
        ("schedule action", "UPDATE tasks SET schedule_action='late',schedule_action_at=created_at WHERE id=?1"),
        ("status", "UPDATE tasks SET status='waiting_confirmation' WHERE id=?1"),
        ("notes", "UPDATE tasks SET internal_notes='本地备注' WHERE id=?1"),
        ("color", "UPDATE tasks SET ticket_color='#224466' WHERE id=?1"),
        ("owner", "UPDATE queue_number_allocations SET task_id=NULL WHERE task_id=?1"),
        ("void", "UPDATE queue_number_allocations SET voided_at=allocated_at WHERE task_id=?1 AND voided_at IS NULL"),
        ("missing historical number", "DELETE FROM queue_number_allocations WHERE task_id=?1 AND void_reason LIKE '备份原号%'"),
        ("extra remap", "INSERT INTO task_logs(task_id,log_type,content,created_at,operation_id)
                         SELECT task_id,log_type,content,created_at,operation_id FROM task_logs
                          WHERE task_id=?1 AND log_type='backup_number_remapped'"),
        ("extra user history", "INSERT INTO task_logs(task_id,log_type,content,created_at)
                               VALUES(?1,'note','本地办理备注','2026-10-02T10:00:00+08:00')"),
    ] {
        let fixture = Fixture::new();
        let mut input = sample("同题");
        input.details = "源详情".into();
        fixture.source.save_task(input).unwrap();
        fixture.target.save_task(sample("同题")).unwrap();
        let b = fixture.source.create_backup("manual").unwrap();
        let imported = fixture.target.import_backup(b.path).unwrap();
        let path = imported.path;
        let first = fixture.target.restore_backup(path.clone()).unwrap();
        let id = first.conflicts[0].task_id;
        fixture.target.with_conn(|c| {
            assert!(c.execute(sql, [id]).map_err(display_error)? > 0, "{label}");
            Ok(())
        }).unwrap();
        let before = fixture.target.get_task(id).unwrap();
        let second = fixture.target.restore_backup(path).unwrap();
        assert_eq!(counts(second), (1, 0, 1), "{label}");
        assert_eq!(serde_json::to_value(fixture.target.get_task(id).unwrap()).unwrap(),
            serde_json::to_value(before).unwrap(), "{label}");
        println!("F3-02 incompatible {label}: independent conflict");
        fixture.finish();
    }

    let f = Fixture::new();
    let mut input = sample("双候选");
    input.details = "源详情".into();
    f.source.save_task(input).unwrap();
    f.target.save_task(sample("双候选")).unwrap();
    let b = f.source.create_backup("manual").unwrap();
    let path = f.target.import_backup(b.path).unwrap().path;
    let first = f.target.restore_backup(path.clone()).unwrap().conflicts[0].task_id;
    f.target
        .with_conn(|c| {
            c.execute("UPDATE tasks SET is_import_conflict=0 WHERE id=?", [first])
                .map_err(display_error)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        counts(f.target.restore_backup(path.clone()).unwrap()),
        (1, 0, 1)
    );
    f.target
        .with_conn(|c| {
            c.execute("UPDATE tasks SET is_import_conflict=1 WHERE id=?", [first])
                .map_err(display_error)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(counts(f.target.restore_backup(path).unwrap()), (1, 0, 1));
    f.finish();
}

#[test]
fn remapped_parent_and_children_keep_relationship_numbers_and_history() {
    let _clock = TestClock::at("2026-10-02T10:00:00+08:00");
    let f = Fixture::new();
    let mut child = sample("待办理子");
    child.details = "来源子事项".into();
    let child = f.source.save_task(child).unwrap();
    let mut parent = sample("预约父");
    parent.planned_date = Some("2026-10-05".into());
    parent.details = "来源父事项".into();
    let parent = f.source.save_task(parent).unwrap();
    assert!(parent.id > child.id);
    f.source.set_parent_task(child.id, Some(parent.id)).unwrap();
    let mut local_parent = sample("预约父");
    local_parent.planned_date = Some("2026-10-05".into());
    let local_parent = f.target.save_task(local_parent).unwrap();
    let local_child = f.target.save_task(sample("待办理子")).unwrap();
    f.target
        .set_parent_task(local_child.id, Some(local_parent.id))
        .unwrap();
    let other = f.target.save_task(sample("独立本地父")).unwrap();
    let b = f.source.create_backup("manual").unwrap();
    let path = f.target.import_backup(b.path).unwrap().path;
    let first = f.target.restore_backup(path.clone()).unwrap();
    let imported_child = first
        .conflicts
        .iter()
        .find(|row| row.source_title == "待办理子")
        .unwrap()
        .task_id;
    let imported_parent = first
        .conflicts
        .iter()
        .find(|row| row.source_title == "预约父")
        .unwrap()
        .task_id;
    assert_eq!(counts(first), (2, 0, 2));
    let c = f.target.get_task(imported_child).unwrap();
    let p = f.target.get_task(imported_parent).unwrap();
    assert_eq!(c.parent_task_id, Some(imported_parent));
    assert_eq!(c.subtask_sort_order, 1);
    assert!(c.has_active_queue && p.is_scheduled && !p.has_active_queue);
    assert_ne!(c.daily_sequence, child.daily_sequence);
    assert_ne!(p.daily_sequence, parent.daily_sequence);
    assert_eq!(
        f.target.get_task(local_child.id).unwrap().daily_sequence,
        local_child.daily_sequence
    );
    assert_eq!(
        f.target.get_task(local_parent.id).unwrap().daily_sequence,
        local_parent.daily_sequence
    );
    let before = current_business(&f.target);
    for _ in 0..2 {
        assert_eq!(
            counts(f.target.restore_backup(path.clone()).unwrap()),
            (0, 2, 0)
        );
        assert_eq!(current_business(&f.target), before);
    }
    println!(
        "F3-03/04 parent {} -> {} child {} -> {}, #{} / #{}",
        parent.id,
        imported_parent,
        child.id,
        imported_child,
        p.permanent_number,
        c.permanent_number
    );
    f.target
        .set_parent_task(imported_child, Some(other.id))
        .unwrap();
    assert_eq!(counts(f.target.restore_backup(path).unwrap()), (1, 1, 1));
    assert_eq!(
        f.target.get_task(imported_child).unwrap().parent_task_id,
        Some(other.id)
    );
    let _later = TestClock::at("2026-10-05T11:00:00+08:00");
    assert_eq!(f.target.activate_due_scheduled().unwrap(), 2);
    let activated = f.target.get_task(p.id).unwrap();
    assert_eq!(activated.daily_sequence, p.daily_sequence);
    assert!(activated.has_active_queue && !activated.is_scheduled);
    f.target
        .with_conn(|c| {
            integrity(c, DATABASE_SCHEMA_VERSION);
            let current = scheduling::owned_allocations(c, p.id)?;
            assert_eq!(
                current.iter().filter(|row| row.voided_at.is_none()).count(),
                1
            );
            assert!(current
                .iter()
                .any(|row| row.is_current(&activated) && row.activated_at.is_some()));
            let ledger_is_covered: bool = c
                .query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM queue_number_allocations a
                 LEFT JOIN daily_sequences s ON s.ticket_date=a.queue_date
                 WHERE s.last_sequence IS NULL OR s.last_sequence<a.daily_sequence)",
                    [],
                    |row| row.get(0),
                )
                .map_err(display_error)?;
            assert!(ledger_is_covered);
            Ok(())
        })
        .unwrap();
    f.finish();
}

#[test]
fn invalid_parent_links_and_unproven_parent_candidates_stay_independent() {
    let _clock = TestClock::at("2026-10-02T10:00:00+08:00");
    for label in ["missing", "self", "cycle", "ambiguous"] {
        let f = Fixture::new();
        let mut child = sample("关系子事项");
        child.details = "源子".into();
        let child = f.source.save_task(child).unwrap();
        let mut parent = sample("关系父事项");
        parent.details = "源父".into();
        let parent = f.source.save_task(parent).unwrap();
        f.source.set_parent_task(child.id, Some(parent.id)).unwrap();
        f.target.save_task(sample("关系子事项")).unwrap();
        f.target.save_task(sample("关系父事项")).unwrap();
        f.source
            .with_conn(|c| {
                if label == "missing" {
                    c.pragma_update(None, "foreign_keys", false)
                        .map_err(display_error)?;
                    c.execute("UPDATE tasks SET parent_task_id=999 WHERE id=?", [child.id])
                        .map_err(display_error)?;
                    c.pragma_update(None, "foreign_keys", true)
                        .map_err(display_error)?;
                } else if label == "self" {
                    c.execute("UPDATE tasks SET parent_task_id=id WHERE id=?", [child.id])
                        .map_err(display_error)?;
                } else if label == "cycle" {
                    c.execute(
                        "UPDATE tasks SET parent_task_id=? WHERE id=?",
                        params![child.id, parent.id],
                    )
                    .map_err(display_error)?;
                }
                Ok(())
            })
            .unwrap();
        let backup = f.source.create_backup("manual").unwrap();
        let path = f.target.import_backup(backup.path).unwrap().path;
        let first = f.target.restore_backup(path.clone()).unwrap();
        let copied_parent = first
            .conflicts
            .iter()
            .find(|row| row.source_title == "关系父事项")
            .unwrap()
            .task_id;
        let copied_child = first
            .conflicts
            .iter()
            .find(|row| row.source_title == "关系子事项")
            .unwrap()
            .task_id;
        assert_eq!(counts(first), (2, 0, 2), "{label}");
        if label == "ambiguous" {
            // Manufacture two independently restored copies with complete evidence.
            f.target
                .with_conn(|c| {
                    c.execute(
                        "UPDATE tasks SET is_import_conflict=0 WHERE id=?",
                        [copied_parent],
                    )
                    .map_err(display_error)?;
                    Ok(())
                })
                .unwrap();
            assert_eq!(
                counts(f.target.restore_backup(path.clone()).unwrap()),
                (2, 0, 2)
            );
            f.target
                .with_conn(|c| {
                    c.execute(
                        "UPDATE tasks SET is_import_conflict=1 WHERE id=?",
                        [copied_parent],
                    )
                    .map_err(display_error)?;
                    Ok(())
                })
                .unwrap();
        }
        let result = f.target.restore_backup(path).unwrap();
        let new_child = result
            .conflicts
            .iter()
            .find(|row| row.source_title == "关系子事项")
            .unwrap()
            .task_id;
        assert_ne!(new_child, copied_child);
        assert_eq!(
            counts(result),
            if matches!(label, "missing" | "self") {
                (1, 1, 1)
            } else {
                (2, 0, 2)
            },
            "{label}"
        );
        let child_parent = f.target.get_task(new_child).unwrap().parent_task_id;
        if label == "ambiguous" {
            assert!(child_parent.is_some_and(|id| id != copied_parent));
            assert_eq!(
                f.target.get_task(copied_child).unwrap().parent_task_id,
                Some(copied_parent)
            );
        } else {
            assert_eq!(child_parent, None, "{label}");
            assert_eq!(
                f.target.get_task(copied_child).unwrap().parent_task_id,
                None,
                "{label}"
            );
        }
        f.target
            .with_conn(|c| {
                integrity(c, DATABASE_SCHEMA_VERSION);
                Ok(())
            })
            .unwrap();
        println!("F3-03 {label}: no uncertain parent reuse");
        f.finish();
    }
}

#[test]
fn two_source_tasks_do_not_claim_the_same_exact_title_target() {
    let _clock = TestClock::at("2026-10-02T10:00:00+08:00");
    let f = Fixture::new();
    for _ in 0..2 {
        f.source.save_task(sample("同题不同事项")).unwrap();
    }
    let existing = f.target.save_task(sample("同题不同事项")).unwrap();
    let original = current_business(&f.target);
    let backup = f.source.create_backup("manual").unwrap();
    let path = f.target.import_backup(backup.path).unwrap().path;
    assert_eq!(
        counts(f.target.restore_backup(path.clone()).unwrap()),
        (2, 0, 2)
    );
    let restored = current_business(&f.target);
    for (before, after) in original.iter().take(7).zip(&restored) {
        assert_eq!(&after[..before.len()], before);
    }
    assert_eq!(
        f.target.get_task(existing.id).unwrap().permanent_number,
        existing.permanent_number
    );
    f.finish();
}

#[test]
fn existing_conflict_with_separate_permanent_and_active_queue_numbers_is_reused() {
    let _clock = TestClock::at("2026-10-02T10:00:00+08:00");
    let f = Fixture::new();
    let mut input = sample("旧恢复副本");
    input.details = "源内容".into();
    f.source.save_task(input).unwrap();
    f.target.save_task(sample("旧恢复副本")).unwrap();
    let b = f.source.create_backup("manual").unwrap();
    let path = f.target.import_backup(b.path).unwrap().path;
    let first = f.target.restore_backup(path.clone()).unwrap();
    let id = first.conflicts[0].task_id;
    f.target.with_conn(|c| {
        let task = get_task_on(c, id)?;
        // Recreate the prior restore's second allocation for the active queue.
        let queue_sequence = next_import_sequence(c, &task.ticket_date)?;
        c.execute(
            "INSERT INTO queue_number_allocations(task_id,permanent_number,queue_date,daily_sequence,allocated_at,activated_at)
             SELECT q.task_id,t.permanent_number,q.queue_date,?2,q.created_at,q.enqueued_at
             FROM task_queue_entries q JOIN tasks t ON t.id=q.task_id WHERE q.task_id=?1",
            params![id, queue_sequence],
        ).map_err(display_error)?;
        c.execute(
            "UPDATE queue_number_allocations SET activated_at=NULL,voided_at=?3,void_reason='导入时调整当前队列号码'
             WHERE task_id=?1 AND daily_sequence=?2",
            params![id, task.daily_sequence, now()],
        ).map_err(display_error)?;
        c.execute("UPDATE task_queue_entries SET daily_sequence=?2 WHERE task_id=?1", params![id, queue_sequence])
            .map_err(display_error)?;
        c.execute("UPDATE tasks SET daily_sequence=?2 WHERE id=?1", params![id, queue_sequence])
            .map_err(display_error)?;
        Ok(())
    }).unwrap();
    let before = current_business(&f.target);
    assert_eq!(counts(f.target.restore_backup(path).unwrap()), (0, 1, 0));
    assert_eq!(current_business(&f.target), before);
    f.finish();
}

#[test]
fn conflict_restore_preserves_closed_queues_colors_and_linked_histories() {
    let _clock = TestClock::at("2026-10-02T10:00:00+08:00");
    let f = Fixture::new();
    let mut input = sample("办理历史");
    input.details = "备份专有字段".into();
    input.internal_notes = "源内部备注".into();
    let task = f.source.save_task(input).unwrap();
    f.source
        .set_task_ticket_color(task.id, Some("#1a2b3c".into()))
        .unwrap();
    f.source.process_round(task.id).unwrap();
    f.source
        .enqueue_task(QueueInput {
            id: task.id,
            inherit_deadline: false,
            reason: "合成历史轮次".into(),
        })
        .unwrap();
    let work = f.source.list_work_events(task.id).unwrap()[0].id;
    let op = "timeline:v2:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:1";
    let other_op = "timeline:v2:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb:1";
    let legacy = "timeline:v1:cccccccccccccccccccccccccccccccc:1:queue";
    f.source.with_conn(|c| {
        c.execute(
            "UPDATE task_work_events SET voided_at=created_at,note='旧办理' WHERE id=?", [work]
        ).map_err(display_error)?;
        c.execute(
            "INSERT INTO task_work_events(task_id,result_status,handled_at,task_type_snapshot,source,note,created_at,updated_at,correction_of)
             SELECT task_id,'waiting_materials',handled_at,task_type_snapshot,source,'纠错办理',created_at,updated_at,id
             FROM task_work_events WHERE id=?", [work]
        ).map_err(display_error)?;
        for operation in [Some(op), Some(op), Some(other_op), None] {
            c.execute("INSERT INTO task_logs(task_id,log_type,content,created_at,operation_id) VALUES(?,?,?,?,?)",
                params![task.id, "queue", "同秒办理各记录", now(), operation]).map_err(display_error)?;
        }
        c.execute("INSERT INTO task_logs(task_id,log_type,content,created_at) VALUES(?,?,?,?)",
            params![task.id, legacy, "旧版关联", now()]).map_err(display_error)?;
        c.execute("INSERT INTO urgent_records(task_id,requester,reason,requested_at,confirmation_status)
                   VALUES(?,'合成请求人','合成加急',?,'confirmed')", params![task.id, now()]).map_err(display_error)?;
        Ok(())
    }).unwrap();
    f.source.add_log(task.id, "源人工备注".into()).unwrap();
    let local = f.target.save_task(sample("办理历史")).unwrap();
    f.target
        .record_work_event(WorkEventInput {
            task_id: local.id,
            result_status: "processed".into(),
            handled_at: now(),
            note: "无关本地事件".into(),
            sync_status: false,
        })
        .unwrap();
    f.target
        .with_conn(|c| {
            c.execute(
                "INSERT INTO mcp_ai_audit(id,client_id,action,task_id,reason,intent,before_json,after_json,request_json,created_at)
                 VALUES(1,'synthetic','retain',?,'synthetic','synthetic','{}','{}','{}',?)",
                params![local.id, now()],
            ).map_err(display_error)?;
            c.execute(
                "INSERT INTO mcp_receipts(client_id,request_key,request_hash,task_id,audit_id,result_json)
                 VALUES('synthetic','retain','synthetic',?,1,'{}')",
                [local.id],
            ).map_err(display_error)?;
            c.execute("INSERT INTO mcp_undo_requests(audit_id,client_id,reason,created_at)
                       VALUES(1,'synthetic','retain',?)", [now()]).map_err(display_error)?;
            c.execute("INSERT INTO mcp_batch_approvals(client_id,request_key,request_json,basis_json,preview_json,created_at)
                       VALUES('synthetic','retain','{}','{}','{}',?)", [now()]).map_err(display_error)?;
            Ok(())
        })
        .unwrap();
    let b = f.source.create_backup("manual").unwrap();
    let hash = digest(&b.path);
    let path = f.target.import_backup(b.path.clone()).unwrap().path;
    let first = f.target.restore_backup(path.clone()).unwrap();
    let id = first.conflicts[0].task_id;
    assert_eq!(counts(first), (1, 0, 1));
    let saved = f.target.get_task(id).unwrap();
    assert_eq!(saved.ticket_color, Some("#1A2B3C".into()));
    assert_eq!(saved.internal_notes, "源内部备注");
    let before = current_business(&f.target);
    for _ in 0..2 {
        assert_eq!(
            counts(f.target.restore_backup(path.clone()).unwrap()),
            (0, 1, 0)
        );
        assert_eq!(current_business(&f.target), before);
    }
    f.target
        .with_conn(|c| {
            integrity(c, DATABASE_SCHEMA_VERSION);
            let translated: (i64, i64) = c
                .query_row(
                    "SELECT original.id,corrected.id FROM task_work_events corrected
               JOIN task_work_events original ON original.id=corrected.correction_of
             WHERE corrected.task_id=?1 AND original.task_id=?1
               AND original.voided_at IS NOT NULL AND corrected.voided_at IS NULL",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(display_error)?;
            assert_ne!(translated.0, work);
            let receipt: i64 = c
                .query_row(
                    "SELECT r.task_id FROM mcp_receipts r JOIN mcp_ai_audit a ON a.id=r.audit_id AND a.task_id=r.task_id
                     JOIN mcp_undo_requests u ON u.audit_id=a.id AND u.status='pending'
                     JOIN mcp_batch_approvals b ON b.client_id=r.client_id AND b.request_key=r.request_key AND b.status='pending'
                     WHERE r.request_key='retain' AND r.result_json='{}'",
                    [],
                    |r| r.get(0),
                )
                .map_err(display_error)?;
            assert_eq!(receipt, local.id);
            Ok(())
        })
        .unwrap();
    let logs = f.target.get_logs(id).unwrap();
    assert_eq!(
        logs.iter()
            .filter(|l| l.operation_id.as_deref() == Some(op))
            .count(),
        2
    );
    assert_eq!(
        logs.iter()
            .filter(|l| l.operation_id.as_deref() == Some(other_op))
            .count(),
        1
    );
    assert!(logs
        .iter()
        .any(|l| l.content == "源人工备注" && l.operation_id.is_none()));
    assert!(logs.iter().any(|l| l.content == "旧版关联"
        && l.operation_id.as_deref() == Some("timeline:v1:cccccccccccccccccccccccccccccccc:1")));
    let history = f.target.mcp_history(id, true, true, false).unwrap();
    assert!(history.iter().any(|row| row["correctionOf"].is_i64()));
    assert_eq!(digest(&b.path), hash);
    println!("F3-05 matched closed + active queues, notes, two operation IDs and correction chain; digest={hash}");
    f.finish();
}

#[test]
fn legacy_restore_migrates_only_the_stage_and_rejects_unsafe_backups() {
    let _clock = TestClock::at("2026-10-02T10:00:00+08:00");
    for version in [8, 14, 15] {
        let f = Fixture::new();
        let mut input = sample("兼容备份");
        input.details = "版本夹具".into();
        let item = f.source.save_task(input).unwrap();
        f.source.with_conn(|c| {
            c.execute("INSERT INTO task_logs(task_id,log_type,content,created_at)
                       VALUES(?,'timeline:v1:cccccccccccccccccccccccccccccccc:1:queue','版本兼容旧标识',?)",
                params![item.id, now()]).map_err(display_error)?;
            if version == 8 {
                c.execute_batch("DROP INDEX idx_scheduled_due; DROP TABLE queue_number_allocations;
                     ALTER TABLE tasks DROP COLUMN planned_date; ALTER TABLE tasks DROP COLUMN is_scheduled;
                     ALTER TABLE tasks DROP COLUMN schedule_action; ALTER TABLE tasks DROP COLUMN schedule_action_at;")
                    .map_err(display_error)?;
            }
            if version < 15 {
                c.execute_batch("ALTER TABLE task_logs DROP COLUMN operation_id;").map_err(display_error)?;
            }
            c.execute("UPDATE schema_meta SET version=?", [version]).map_err(display_error)?;
            Ok(())
        }).unwrap();
        let b = f.source.create_backup("manual").unwrap();
        let hash = digest(&b.path);
        let saved = read_snapshot(&b.path);
        integrity(&saved, version);
        drop(saved);
        f.target.save_task(sample("兼容备份")).unwrap();
        let path = f.target.import_backup(b.path.clone()).unwrap().path;
        let first = f.target.restore_backup(path.clone()).unwrap();
        let id = first.conflicts[0].task_id;
        assert_eq!(counts(first), (1, 0, 1));
        let before = current_business(&f.target);
        assert_eq!(
            counts(f.target.restore_backup(path.clone()).unwrap()),
            (0, 1, 0)
        );
        assert_eq!(current_business(&f.target), before);
        assert_eq!(digest(&b.path), hash);
        assert_eq!(digest(path), hash);
        assert!(f
            .target
            .get_logs(id)
            .unwrap()
            .iter()
            .any(|l| l.content == "版本兼容旧标识" && l.operation_id.is_some()));
        f.target
            .with_conn(|c| {
                integrity(c, DATABASE_SCHEMA_VERSION);
                Ok(())
            })
            .unwrap();
        staged_files_cleared(&f.target);
        ro4_evidence(
            serde_json::json!({"event":"legacy","version":version,"sourceSha256":hash,
            "target":DATABASE_SCHEMA_VERSION,"first":[1,0,1],"replay":[0,1,0],"unchanged":true}),
        );
        println!(
            "F3-07 v{version} -> target v{DATABASE_SCHEMA_VERSION} repeated restore: digest={hash}, integrity=ok, FK=0"
        );
        f.finish();
    }

    let f = Fixture::new();
    f.target.save_task(sample("本地事项")).unwrap();
    let before = current_business(&f.target);
    let corrupt = f.target.backup_dir.join("synthetic-corrupt.db");
    fs::write(&corrupt, b"invalid SQLite file").unwrap();
    let future = f.target.backup_dir.join("synthetic-v16.db");
    f.source
        .with_conn(|c| Database::vacuum_into(c, &future))
        .unwrap();
    Connection::open(&future)
        .unwrap()
        .execute(
            "UPDATE schema_meta SET version=?1",
            [DATABASE_SCHEMA_VERSION + 1],
        )
        .unwrap();
    let generation_before = f.target.with_conn(|c| Ok(generation(c))).unwrap();
    for (kind, path) in [("corrupt", corrupt), ("future", future)] {
        let hash = digest(&path);
        let error = f
            .target
            .restore_backup(path.to_string_lossy().into_owned())
            .unwrap_err();
        assert_eq!(digest(&path), hash);
        assert_eq!(current_business(&f.target), before);
        assert_eq!(
            f.target.with_conn(|c| Ok(generation(c))).unwrap(),
            generation_before
        );
        println!(
            "F3-07 rejected {}: {error}; digest={hash}",
            path.file_name().unwrap().to_string_lossy()
        );
        ro4_evidence(
            serde_json::json!({"event":"rejected","kind":kind,"sha256":hash,
            "businessUnchanged":true,"generationUnchanged":true}),
        );
    }
    assert!(f
        .target
        .list_backups()
        .unwrap()
        .iter()
        .all(|b| !b.name.contains("before-restore")));
    staged_files_cleared(&f.target);
    f.finish();
}

#[test]
fn failed_restore_rolls_back_owner_history_and_generation_and_preserves_emergency_file() {
    let _clock = TestClock::at("2026-10-02T10:00:00+08:00");
    let f = Fixture::new();
    let a = f.source.save_task(sample("待回滚源事项")).unwrap();
    f.source.add_log(a.id, "触发回滚".into()).unwrap();
    f.target.save_task(sample("本地保全事项")).unwrap();
    let backup = f.source.create_backup("manual").unwrap();
    let path = f.target.import_backup(backup.path.clone()).unwrap().path;
    let source_hash = digest(&backup.path);
    let before = current_business(&f.target);
    let generation_before = f.target.with_conn(|c| Ok(generation(c))).unwrap();
    f.target
        .with_conn(|c| {
            c.execute_batch(
                "CREATE TRIGGER synthetic_restore_abort BEFORE INSERT ON task_logs
         WHEN NEW.content='触发回滚' BEGIN SELECT RAISE(ABORT,'synthetic restore rollback'); END;",
            )
            .map_err(display_error)
        })
        .unwrap();
    let error = f.target.restore_backup(path.clone()).unwrap_err();
    assert!(error.contains("synthetic restore rollback"), "{error}");
    assert_eq!(current_business(&f.target), before);
    assert_eq!(
        f.target.with_conn(|c| Ok(generation(c))).unwrap(),
        generation_before
    );
    let backup = f
        .target
        .list_backups()
        .unwrap()
        .into_iter()
        .find(|b| b.name.contains("before-restore"))
        .unwrap();
    let saved = read_snapshot(&backup.path);
    integrity(&saved, DATABASE_SCHEMA_VERSION);
    assert_eq!(business(&saved), before);
    assert_eq!(generation(&saved), generation_before);
    drop(saved);
    assert_eq!(digest(path), source_hash);
    staged_files_cleared(&f.target);
    f.target
        .with_conn(|c| {
            integrity(c, DATABASE_SCHEMA_VERSION);
            Ok(())
        })
        .unwrap();
    println!("F3-06 rollback: {error}; generation={generation_before} source_sha256={source_hash} emergency_sha256={}", digest(backup.path));
    ro4_evidence(
        serde_json::json!({"event":"rollback","sourceSha256":source_hash,
        "generation":generation_before,"recoveryMatchesBefore":true}),
    );
    f.finish();
}

// Emit only synthetic file digests, sizes, counts and timings to the hosted CI log.
fn ro4_evidence(fields: serde_json::Value) {
    use std::io::Write;
    writeln!(std::io::stdout().lock(), "RO4_RECOVERY {fields}").unwrap();
}

#[cfg(windows)]
fn ro4_hosted_fault_root() -> Option<Fixture> {
    if std::env::var_os("GITHUB_ACTIONS").is_none() {
        return None;
    }
    for (key, value) in [
        ("GITHUB_ACTIONS", "true"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("RUNNER_OS", "Windows"),
    ] {
        assert_eq!(std::env::var(key).as_deref(), Ok(value));
    }
    Some(Fixture::new())
}

#[cfg(windows)]
#[test]
fn ro4_locked_recovery_input_is_unchanged_and_reusable() {
    use std::os::windows::fs::OpenOptionsExt;
    let Some(f) = ro4_hosted_fault_root() else {
        return;
    };
    f.source.save_task(sample("供货合同复核")).unwrap();
    f.target.save_task(sample("本地付款条件核对")).unwrap();
    let original = f.source.create_backup("manual").unwrap();
    let prior = f.target.create_backup("manual").unwrap();
    let input = f.target.import_backup(original.path.clone()).unwrap();
    let hash = digest(&original.path);
    assert_eq!(digest(&input.path), hash);
    let old_hash = digest(&prior.path);
    let receipt = f.root.join("target/last-desktop-backup.json");
    let receipt_hash = digest(&receipt);
    let before = current_business(&f.target);
    let basis = f.target.with_conn(|c| Ok(generation(c))).unwrap();
    let listed = f.target.list_backups().unwrap();
    let locked = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(&input.path)
        .unwrap();
    let denied = fs::File::open(&input.path).unwrap_err();
    assert_eq!(denied.raw_os_error(), Some(32));
    let result = f.target.restore_backup(input.path.clone());
    drop(locked);
    assert!(result.is_err());
    assert_eq!(current_business(&f.target), before);
    assert_eq!(f.target.with_conn(|c| Ok(generation(c))).unwrap(), basis);
    assert_eq!(f.target.list_backups().unwrap(), listed);
    assert_eq!(digest(&input.path), hash);
    assert_eq!(digest(&prior.path), old_hash);
    assert_eq!(digest(&receipt), receipt_hash);
    staged_files_cleared(&f.target);

    let retry = counts(f.target.restore_backup(input.path.clone()).unwrap());
    assert_eq!(retry, (1, 0, 0));
    f.target
        .with_conn(|c| {
            integrity(c, 16);
            assert_eq!(generation(c), basis + 1);
            Ok(())
        })
        .unwrap();
    assert_eq!(current_business(&f.target)[0].len(), 2);
    assert_eq!(digest(&input.path), hash);
    assert_eq!(digest(&original.path), hash);
    assert_eq!(digest(&prior.path), old_hash);
    assert_eq!(digest(&receipt), receipt_hash);
    staged_files_cleared(&f.target);
    ro4_evidence(
        serde_json::json!({"event":"exclusiveInput","win32":denied.raw_os_error(),
        "unchanged":true,"generationBefore":basis,"generationAfterRetry":basis+1,
        "sourceSha256":hash,"priorSha256":old_hash,"retry":retry,"tasks":2}),
    );
}

#[cfg(windows)]
#[test]
fn ro4_unwritable_receipt_keeps_valid_backup_and_stale_preview_aborts() {
    let Some(f) = ro4_hosted_fault_root() else {
        return;
    };
    let db = &f.target;
    db.save_task(sample("合成服务协议复核")).unwrap();
    let before = current_business(db);
    let old = db.create_backup("manual").unwrap();
    let prior_hash = digest(&old.path);
    let dir = f.root.join("target");
    let receipt = dir.join("last-desktop-backup.json");
    let original_record = digest(&receipt);
    // Keep the previous record as a fixture artifact and occupy its destination with
    // an empty directory. No ACLs, volume settings or real app paths are involved.
    let prior_record = dir.join("previous-receipt.json");
    fs::rename(&receipt, &prior_record).unwrap();
    fs::create_dir(&receipt).unwrap();
    let saved = db
        .manual_backup(|_| panic!("unavailable success record"))
        .unwrap()
        .unwrap();
    assert!(receipt.is_dir());
    assert_eq!(digest(&old.path), prior_hash);
    assert_eq!(digest(&prior_record), original_record);
    assert_eq!(db.list_backups().unwrap().len(), 2);
    assert!(!fs::read_dir(&dir).unwrap().any(|item| item
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".tmp")));
    let checked = read_snapshot(&saved.path);
    integrity(&checked, 16);
    assert_eq!(business(&checked), before);
    drop(checked);
    let saved_hash = digest(&saved.path);
    // Remove only the empty test obstruction we just created.
    fs::remove_dir(&receipt).unwrap();
    let next = db
        .manual_backup(|_| panic!("unrecorded backup must not prompt"))
        .unwrap()
        .unwrap();
    let mut prompted = false;
    assert!(db
        .manual_backup(|last| {
            prompted = true;
            assert_eq!(last.path, next.path);
            false
        })
        .unwrap()
        .is_none());
    assert!(prompted);
    assert_eq!(digest(&saved.path), saved_hash);
    assert_eq!(current_business(db), before);
    ro4_evidence(
        serde_json::json!({"event":"receiptBlocked","priorSha256":prior_hash,
        "savedSha256":saved_hash,"files":db.list_backups().unwrap().len(),"valid":true,
        "falsePrompt":false,"promptRestored":prompted,"temporaryFiles":0}),
    );

    // Exercise the same metadata round trip as the webview without deleting anything.
    let wire = serde_json::to_vec(&db.list_backups().unwrap()).unwrap();
    let approved: Vec<BackupInfo> = serde_json::from_slice(&wire).unwrap();
    assert_eq!(approved.len(), 3);
    let unchanged = db.cleanup_backups_checked(Some(&approved)).unwrap();
    assert_eq!(unchanged.deleted_count, 0);
    assert_eq!(unchanged.backups, approved);
    for _ in 0..3 {
        db.create_backup("manual").unwrap();
    }
    let preview = db.list_backups().unwrap();
    assert_eq!(preview.len(), 6);
    db.create_backup("manual").unwrap();
    let current = db.list_backups().unwrap();
    assert_eq!(current.len(), 7);
    let hashes: Vec<_> = current.iter().map(|b| digest(&b.path)).collect();
    let mut changed = current.clone();
    changed[0].size += 1;
    let mut reordered = current.clone();
    reordered.swap(0, 6);
    for stale in [&preview, &changed, &reordered] {
        let Err(reason) = db.cleanup_backups_checked(Some(stale)) else {
            panic!("accepted stale list");
        };
        assert!(reason.contains("备份列表已变化"));
        assert_eq!(db.list_backups().unwrap(), current);
        assert!(current
            .iter()
            .zip(&hashes)
            .all(|(file, hash)| &digest(&file.path) == hash));
    }
    assert_eq!(current_business(db), before);
    ro4_evidence(serde_json::json!({"event":"previewChanged","rejected":3,
        "before":preview.len(),"current":current.len(),"unchanged":true}));
}

#[cfg(windows)]
#[test]
fn ro4_v16_desktop_and_redacted_replay_preserve_recovery_points() {
    use std::time::Instant;
    let _clock = TestClock::at("2026-10-02T10:00:00+08:00");
    let f = Fixture::new();
    let item = f.source.save_task(sample("合同附件复核")).unwrap();
    f.source.add_log(item.id, "已完成附件核对".into()).unwrap();
    f.source.set_association_enabled(false).unwrap();
    let source_rows = current_business(&f.source);
    let redacted_target = Database::open_at(f.root.join("redacted/inline.db")).unwrap();
    for (redacted, target) in [(false, &f.target), (true, &redacted_target)] {
        let started = Instant::now();
        let file = if redacted {
            let path = f.root.join("排除关联学习的副本.db");
            f.source
                .with_conn(|c| contact_state::write_mcp_backup(c, &path))
                .unwrap();
            backup_info(&path).unwrap()
        } else {
            f.source.create_backup("manual").unwrap()
        };
        let create_ms = started.elapsed().as_millis();
        let hash = digest(&file.path);
        let source = read_snapshot(&file.path);
        integrity(&source, 16);
        assert_eq!(business(&source), source_rows);
        let marker: i64 = source
            .query_row("SELECT COUNT(*) FROM f4_archive_marker", [], |r| r.get(0))
            .unwrap();
        let settings: i64 = source
            .query_row("SELECT COUNT(*) FROM f4_settings", [], |r| r.get(0))
            .unwrap();
        assert_eq!((marker, settings), if redacted { (1, 0) } else { (0, 1) });
        drop(source);

        let ordinary = target.create_backup("manual").unwrap();
        let ordinary_hash = digest(&ordinary.path);
        let receipt = target.backup_dir.with_file_name("last-desktop-backup.json");
        let receipt_hash = digest(&receipt);
        let imported = target.import_backup(file.path.clone()).unwrap();
        let mut protected = HashMap::new();
        for pass in 1..=2 {
            let before = current_business(target);
            let old_generation = target.with_conn(|c| Ok(generation(c))).unwrap();
            let start = Instant::now();
            let result = counts(target.restore_backup(imported.path.clone()).unwrap());
            let elapsed = start.elapsed().as_millis();
            assert_eq!(result, if pass == 1 { (1, 0, 0) } else { (0, 1, 0) });
            let after = current_business(target);
            assert_eq!(after[0].len(), 1);
            assert_eq!(after[6].len(), source_rows[6].len());
            if pass == 2 {
                assert_eq!(after, before);
            }
            assert_eq!(target.association_enabled().unwrap(), redacted);
            target
                .with_conn(|c| {
                    integrity(c, 16);
                    assert_eq!(generation(c), old_generation + 1);
                    Ok(())
                })
                .unwrap();
            let mut snapshots =
                target.list_backups().unwrap().into_iter().filter(|b| {
                    b.name.contains("-before-restore") && !protected.contains_key(&b.path)
                });
            let snapshot = snapshots.next().unwrap();
            assert!(snapshots.next().is_none());
            drop(snapshots);
            let saved = read_snapshot(&snapshot.path);
            integrity(&saved, 16);
            assert_eq!(business(&saved), before);
            assert_eq!(generation(&saved), old_generation);
            drop(saved);
            let emergency_hash = digest(&snapshot.path);
            protected.insert(snapshot.path, emergency_hash.clone());
            for (path, expected) in &protected {
                assert_eq!(&digest(path), expected);
            }
            assert_eq!(digest(&imported.path), hash);
            assert_eq!(digest(&file.path), hash);
            assert_eq!(digest(&ordinary.path), ordinary_hash);
            assert_eq!(digest(&receipt), receipt_hash);
            staged_files_cleared(target);
            ro4_evidence(
                serde_json::json!({"event":"replay","version":16,"redacted":redacted,
                "pass":pass,"counts":result,"sourceSha256":hash,"bytes":file.size,
                "backupMs":create_ms,"restoreMs":elapsed,"generationBefore":old_generation,
                "generationAfter":old_generation+1,"emergencySha256":emergency_hash,
                "emergencyBytes":snapshot.size,"protected":protected.len(),"receiptUnchanged":true,
                "marker":marker,"settings":settings,"logs":after[6].len()}),
            );
        }
    }
    assert_eq!(current_business(&f.source), source_rows);
}

#[cfg(windows)]
#[test]
fn ro4_mixed_retention_reports_candidates_without_cleanup() {
    use std::time::{Duration, UNIX_EPOCH};
    let f = Fixture::new();
    f.source.save_task(sample("备份目录顺序验证")).unwrap();
    let regular = f.source.create_backup("manual").unwrap();
    let portable = f.root.join("历史合成副本.db");
    f.source
        .with_conn(|c| contact_state::write_mcp_backup(c, &portable))
        .unwrap();
    for ordinary in [5usize, 3] {
        let db = Database::open_at(f.root.join(format!("mix-{ordinary}/inline.db"))).unwrap();
        let mcp = db.backup_dir.join("mcp-created");
        fs::create_dir(&mcp).unwrap();
        let mut files = Vec::new();
        for i in 0..8 {
            let (from, to) = if i < ordinary {
                (
                    Path::new(&regular.path),
                    db.backup_dir
                        .join(format!("InLine-backup-20261001-10000{i}-manual.db.gz")),
                )
            } else {
                (
                    portable.as_path(),
                    mcp.join(format!("manual-mcp-{i:064x}.db")),
                )
            };
            fs::copy(from, &to).unwrap();
            files.push((to, digest(from)));
        }
        for ordinary_newer in [true, false] {
            for (i, (path, _)) in files.iter().enumerate() {
                let t = if ordinary_newer { 8 - i } else { i + 1 };
                fs::File::options()
                    .write(true)
                    .open(path)
                    .unwrap()
                    .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000 + t as u64))
                    .unwrap();
            }
            let listed = db.list_backups().unwrap();
            let mut expected: Vec<_> = files.iter().map(|(p, _)| p.clone()).collect();
            if !ordinary_newer {
                expected.reverse();
            }
            assert_eq!(
                listed
                    .iter()
                    .map(|b| PathBuf::from(&b.path))
                    .collect::<Vec<_>>(),
                expected
            );
            // Mirror only the existing cutoff in cleanup_backups. Never call the deletion API.
            let candidates: Vec<_> = listed.iter().skip(5).map(|b| b.name.clone()).collect();
            assert_eq!(candidates.len(), 3);
            assert!(candidates
                .iter()
                .all(|n| n.starts_with("manual-mcp-") == ordinary_newer));
            for (path, hash) in &files {
                assert_eq!(&digest(path), hash);
            }
            ro4_evidence(
                serde_json::json!({"event":"mixed","ordinary":ordinary,"historical":8-ordinary,
                "ordinaryNewer":ordinary_newer,"candidates":candidates,"remaining":db.list_backups().unwrap().len(),
                "unchanged":true}),
            );
        }
    }
}

#[test]
fn ro4_prior_day_and_recent_manual_do_not_suppress_protection() {
    let f = Fixture::new();
    let dir = f.root.join("source");
    f.source.save_task(sample("升级前送审材料")).unwrap();
    // Model an older schema on an isolated synthetic database, without touching a user's file.
    f.source
        .with_conn(|c| {
            c.execute_batch(
                "
        DROP TABLE f4_evidence; DROP TABLE f4_pauses; DROP TABLE f4_task_samples;
        DROP TABLE f4_name_resets; DROP TABLE f4_seen_epochs; DROP TABLE f4_task_origin;
        DROP TABLE f4_archive_marker; DROP TABLE f4_settings; DROP TABLE f4_import_identity;
        UPDATE schema_meta SET version=15;",
            )
            .map_err(display_error)
        })
        .unwrap();
    let older = f
        .source
        .backup_dir
        .join("InLine-backup-20251001-120000-auto.db");
    f.source
        .with_conn(|c| Database::vacuum_into(c, &older))
        .unwrap();
    let old_hash = digest(&older);
    let manual = f.source.create_backup("manual").unwrap();
    let manual_hash = digest(&manual.path);
    let rows = current_business(&f.source);
    drop(f.source);
    let upgraded = Database::open_root(dir.clone()).unwrap();
    let backups = upgraded.list_backups().unwrap();
    assert_eq!(backups.len(), 4);
    for name in ["-before-migration.db.gz", "-auto.db.gz"] {
        let matching: Vec<_> = backups
            .iter()
            .filter(|b| b.name.ends_with(name) && Path::new(&b.path) != older.as_path())
            .collect();
        assert_eq!(matching.len(), 1);
        let saved = read_snapshot(&matching[0].path);
        let version = if name == "-auto.db.gz" { 16 } else { 15 };
        integrity(&saved, version);
        assert_eq!(business(&saved), rows);
        ro4_evidence(
            serde_json::json!({"event":"startup","version":version,"kind":name,
            "sha256":digest(&matching[0].path),"bytes":matching[0].size}),
        );
    }
    assert_eq!(current_business(&upgraded), rows);
    drop(upgraded);
    let reopened = Database::open_root(dir).unwrap();
    assert_eq!(reopened.list_backups().unwrap().len(), 4);
    assert_eq!(digest(older), old_hash);
    assert_eq!(digest(manual.path), manual_hash);
    ro4_evidence(
        serde_json::json!({"event":"reopen","ordinaryBefore":2,"afterMigration":4,"afterReopen":4,
        "oldSha256":old_hash,"manualSha256":manual_hash}),
    );
}
