use super::*;

const PERSON: &str = "张三";
const SEA: &str = "海运业务部";
const AIR: &str = "空运业务部";
const TYPE: &str = "协议审核";

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "inline-f4-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn open(&self) -> Database {
        Database::open_root(self.0.clone()).unwrap()
    }

    fn checked_import(&self, target: &Database, source: &BackupInfo) -> (BackupInfo, String) {
        let before = snapshot_identity(Path::new(&source.path)).unwrap();
        let imported = target.import_backup(source.path.clone()).unwrap();
        assert_eq!(
            before,
            snapshot_identity(Path::new(&imported.path)).unwrap()
        );
        (imported, before)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn input(title: &str, departments: &[&str]) -> TaskInput {
    TaskInput {
        id: None,
        contact: PERSON.into(),
        contacts: vec![PERSON.into()],
        department: departments.first().copied().unwrap_or_default().into(),
        departments: departments.iter().map(|name| (*name).into()).collect(),
        title: title.into(),
        task_type: TYPE.into(),
        details: String::new(),
        status: "pending".into(),
        priority: "normal".into(),
        workload: "standard".into(),
        is_urgent: false,
        urgent_requester: String::new(),
        urgent_reason: String::new(),
        requested_deadline: None,
        requested_deadline_label: None,
        internal_notes: String::new(),
        planned_date: None,
        confirm_schedule_change: false,
    }
}

fn seed(db: &Database, prefix: &str, count: usize, departments: &[&str]) -> Vec<LegalTask> {
    (1..=count)
        .map(|index| {
            db.save_task(input(&format!("{prefix}{index}"), departments))
                .unwrap()
        })
        .collect()
}

fn gui_create(db: &Database, title: &str, departments: &[&str]) -> LegalTask {
    db.save_gui_association_task(input(title, departments), &[], &[])
        .unwrap()
}

fn suggest(db: &Database) -> Vec<String> {
    db.department_suggestions(PERSON)
        .unwrap()
        .into_iter()
        .map(|info| info.department)
        .collect()
}

fn suggest_intent(db: &Database, department: &str) -> PauseIntent {
    let suggestion = db
        .department_suggestions(PERSON)
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.department == department)
        .unwrap();
    PauseIntent {
        contact: PERSON.into(),
        suggestion,
    }
}

fn pause(db: &Database, original: &LegalTask, removed: &str, remaining: &[&str]) {
    let intent = suggest_intent(db, removed);
    let mut edit = input(&original.title, remaining);
    edit.id = Some(original.id);
    db.save_gui_association_task(edit, &[intent], &[]).unwrap();
}

fn evidence(db: &Database, department: &str) -> Vec<i64> {
    db.with_conn(|connection| {
        query_rows(
            connection,
            "SELECT task_id FROM f4_evidence e JOIN f4_pauses p ON p.token=e.pause_token
             WHERE p.department=?1 AND e.matched=1 ORDER BY task_id",
            [department],
            |row| row.get::<_, i64>(0),
        )
    })
    .unwrap()
}

fn sample_count(db: &Database) -> i64 {
    db.with_conn(|c| {
        c.query_row(
            "SELECT count(*) FROM f4_task_samples WHERE contact=?1",
            [PERSON],
            |row| row.get(0),
        )
        .map_err(display_error)
    })
    .unwrap()
}

fn legacy_v15(db: &Database) {
    db.with_conn(|c| {
        c.execute_batch(
            "
        DROP TABLE f4_evidence; DROP TABLE f4_pauses; DROP TABLE f4_task_samples;
        DROP TABLE f4_name_resets; DROP TABLE f4_seen_epochs; DROP TABLE f4_task_origin;
        DROP TABLE f4_archive_marker; DROP TABLE f4_settings; DROP TABLE f4_import_identity;
        UPDATE schema_meta SET version=15;
    ",
        )
        .map_err(display_error)
    })
    .unwrap();
}

#[test]
fn f4_v15_initial_learning_preserves_business_data_and_creates_usable_paired_backup() {
    let tmp = Workspace::new();
    let db = tmp.open();
    let tasks = seed(&db, "升级前货运协议", 6, &[SEA]);
    db.merge_tasks(MergeTaskInput {
        target_task_id: tasks[0].id,
        source_task_id: tasks[5].id,
        deduplicate_records: false,
        trash_source: false,
    })
    .unwrap();
    let before_task = serde_json::to_value(db.get_task(tasks[0].id).unwrap()).unwrap();
    let before_logs = serde_json::to_value(db.get_logs(tasks[0].id).unwrap()).unwrap();
    legacy_v15(&db);
    drop(db);
    let db = tmp.open();
    assert_eq!(db.with_conn(Database::schema_version).unwrap(), 16);
    assert_eq!(sample_count(&db), 5);
    assert_eq!(suggest(&db), [SEA]);
    assert_eq!(
        serde_json::to_value(db.get_task(tasks[0].id).unwrap()).unwrap(),
        before_task
    );
    assert_eq!(
        serde_json::to_value(db.get_logs(tasks[0].id).unwrap()).unwrap(),
        before_logs
    );
    db.with_conn(Database::check_integrity).unwrap();
    let backup = db
        .list_backups()
        .unwrap()
        .into_iter()
        .find(|backup| backup.name.ends_with("before-migration.db"))
        .unwrap();
    let paired =
        Connection::open_with_flags(&backup.path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(Database::schema_version(&paired).unwrap(), 15);
    assert_eq!(
        paired
            .query_row("SELECT count(*) FROM tasks", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        6
    );
    Database::check_integrity(&paired).unwrap();
}

#[test]
fn f4_failed_migration_rolls_back_projection_and_schema_version() {
    let tmp = Workspace::new();
    let db = tmp.open();
    seed(&db, "迁移事务验证", 5, &[SEA]);
    legacy_v15(&db);
    db.with_conn(|c| {
        c.execute_batch(
            "
        CREATE TRIGGER reject_v16 BEFORE INSERT ON schema_meta WHEN NEW.version=16
        BEGIN SELECT RAISE(ABORT,'F4 injected migration failure'); END;
    ",
        )
        .map_err(display_error)
    })
    .unwrap();
    drop(db);
    let failure = Database::open_root(tmp.0.clone()).err().unwrap();
    assert!(failure.contains("F4 injected migration failure"));
    let raw = Connection::open(tmp.0.join("inline.db")).unwrap();
    assert_eq!(Database::schema_version(&raw).unwrap(), 15);
    assert_eq!(
        raw.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name LIKE 'f4_%'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        raw.query_row("SELECT count(*) FROM tasks", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        5
    );
    Database::check_integrity(&raw).unwrap();
}

#[test]
fn f4_pause_needs_real_gui_creations_and_revalidates_actual_evidence() {
    let tmp = Workspace::new();
    let db = tmp.open();
    let tasks = seed(&db, "跨境货运代理协议", 5, &[SEA, AIR]);
    assert_eq!(suggest(&db), [SEA, AIR]);
    pause(&db, &tasks[0], SEA, &[SEA, AIR]);
    assert_eq!(suggest(&db), [AIR]);

    seed(&db, "命令行已有组合", 2, &[SEA, AIR]);
    let mut edited = input("校订协议标题", &[SEA, AIR]);
    edited.id = Some(tasks[1].id);
    db.save_gui_association_task(edited, &[], &[]).unwrap();
    assert!(evidence(&db, SEA).is_empty());
    gui_create(&db, "海路供应商核查", &[SEA, AIR]);
    gui_create(&db, "海路承运合同复核", &[SEA, AIR]);
    let break_row = db.save_task(input("仅空运部门复核", &[AIR])).unwrap();
    assert_eq!(suggest(&db), [AIR]);
    let match_one = gui_create(&db, "运输特别条款复核", &[SEA, AIR]);
    let match_two = gui_create(&db, "运输资质归档", &[SEA, AIR]);
    assert_eq!(suggest(&db), [AIR]);
    let match_three = gui_create(&db, "境外承运人复核", &[SEA, AIR]);
    assert_eq!(suggest(&db), [SEA, AIR]);
    db.soft_delete(match_one.id).unwrap();
    assert_eq!(suggest(&db), [AIR]);
    db.restore(match_one.id).unwrap();
    assert_eq!(suggest(&db), [AIR]);
    assert!(!evidence(&db, SEA).contains(&match_one.id));

    let mut changed = input(&match_two.title, &[AIR]);
    changed.id = Some(match_two.id);
    db.save_gui_association_task(changed, &[], &[]).unwrap();
    assert_eq!(suggest(&db), [AIR]);
    assert_eq!(evidence(&db, SEA).last(), Some(&match_three.id));
    db.soft_delete(break_row.id).unwrap();
    db.permanently_delete_tasks(vec![break_row.id]).unwrap();
    db.with_conn(Database::check_integrity).unwrap();
}

#[test]
fn f4_transaction_failure_preserves_items_and_pause_state() {
    let tmp = Workspace::new();
    let db = tmp.open();
    seed(&db, "备选协议", 5, &[SEA]);
    let pause = suggest_intent(&db, SEA);
    assert!(db
        .save_gui_association_task(input("", &[SEA]), std::slice::from_ref(&pause), &[])
        .is_err());
    let error = db
        .with_transaction::<()>(|tx| {
            save_task_on(tx, input("回滚前创建", &[AIR]))?;
            pause_on(tx, &pause)?;
            Err("合成事务失败".into())
        })
        .unwrap_err();
    assert_eq!(error, "合成事务失败");
    assert_eq!(sample_count(&db), 5);
    assert_eq!(suggest(&db), [SEA]);
    db.with_conn(Database::check_integrity).unwrap();
}

#[test]
fn f4_edits_and_lifecycle_reproject_without_double_counting() {
    let tmp = Workspace::new();
    let db = tmp.open();
    let tasks = seed(&db, "运输合同", 5, &[SEA]);
    db.archive(tasks[4].id).unwrap();
    assert_eq!(suggest(&db), [SEA]);
    db.soft_delete(tasks[0].id).unwrap();
    assert!(suggest(&db).is_empty());
    db.restore(tasks[0].id).unwrap();
    assert_eq!(suggest(&db), [SEA]);

    let mut update = input("多岗位共同确认", &[SEA]);
    update.id = Some(tasks[1].id);
    update.contacts.push("李四".into());
    db.save_task(update.clone()).unwrap();
    assert_eq!(sample_count(&db), 4);
    update.contacts.pop();
    db.save_task(update.clone()).unwrap();
    db.save_task(update).unwrap();
    assert_eq!(sample_count(&db), 5);

    db.merge_tasks(MergeTaskInput {
        target_task_id: tasks[0].id,
        source_task_id: tasks[1].id,
        deduplicate_records: true,
        trash_source: false,
    })
    .unwrap();
    assert_eq!(db.get_task(tasks[1].id).unwrap().status, "archived");
    assert_eq!(sample_count(&db), 4);
    assert!(suggest(&db).is_empty());
}

#[test]
fn f4_reset_and_private_switch_survive_reopen_and_reject_stale_pauses() {
    let tmp = Workspace::new();
    let db = tmp.open();
    let tasks = seed(&db, "新旧名称边界", 5, &[SEA, AIR]);
    let stale = suggest_intent(&db, SEA);
    db.delete_master(DEPARTMENT.into(), SEA.into()).unwrap();
    assert_eq!(suggest(&db), [AIR]);
    db.add_master(DEPARTMENT.into(), SEA.into()).unwrap();
    let mut edit = input(&tasks[0].title, &[SEA, AIR]);
    edit.id = Some(tasks[0].id);
    db.save_gui_association_task(edit, &[stale], &[]).unwrap();
    assert_eq!(suggest(&db), [AIR]);
    seed(&db, "重新添加后海运学习", 9, &[SEA, AIR]);
    assert_eq!(suggest(&db), [SEA, AIR]);

    db.delete_master(CONTACT.into(), PERSON.into()).unwrap();
    assert!(suggest(&db).is_empty());
    db.set_association_enabled(false).unwrap();
    assert!(!db.settings().unwrap().contains_key("contact_association"));
    assert!(db
        .set_setting("contact_association".into(), "true".into())
        .is_err());
    drop(db);
    let db = tmp.open();
    assert!(!db.association_enabled().unwrap());
    assert_eq!(sample_count(&db), 0);
    seed(&db, "人员重新学习", 5, &[SEA, AIR]);
    assert!(suggest(&db).is_empty());
    db.set_association_enabled(true).unwrap();
    assert_eq!(suggest(&db), [SEA, AIR]);
}

#[test]
fn f4_gui_subtasks_create_recovery_evidence_with_legacy_inheritance() {
    let tmp = Workspace::new();
    let db = tmp.open();
    let rows = seed(&db, "承运协议主事项", 5, &[SEA]);
    pause(&db, &rows[0], SEA, &[SEA]);
    for index in 0..3 {
        let child: CreateSubtaskInput = serde_json::from_value(serde_json::json!({
            "parentTaskId": rows[1].id, "title": format!("承运资质审核子项 {index}"),
            "enqueueToday": false
        }))
        .unwrap();
        db.create_gui_association_subtask(child, &[], &[]).unwrap();
    }
    assert_eq!(evidence(&db, SEA).len(), 3);
    assert_eq!(suggest(&db), [SEA]);
}

#[test]
fn f4_manual_snapshot_progress_restores_only_to_pristine_target() {
    let origin = Workspace::new();
    let source = origin.open();
    let rows = seed(&source, "现有海运事项", 5, &[SEA]);
    pause(&source, &rows[0], SEA, &[SEA]);
    gui_create(&source, "复核运单", &[SEA]);
    gui_create(&source, "复核运费", &[SEA]);
    let backup = source.create_backup("manual").unwrap();

    let fresh = Workspace::new();
    let empty = fresh.open();
    let (imported, hash) = fresh.checked_import(&empty, &backup);
    empty.restore_backup(imported.path.clone()).unwrap();
    assert_eq!(evidence(&empty, SEA).len(), 2);
    assert!(suggest(&empty).is_empty());
    empty.restore_backup(imported.path.clone()).unwrap();
    assert_eq!(evidence(&empty, SEA).len(), 2);
    assert_eq!(sample_count(&empty), 7);
    gui_create(&empty, "报关合规初核", &[SEA]);
    assert_eq!(suggest(&empty), [SEA]);
    empty.restore_backup(imported.path.clone()).unwrap();
    assert_eq!(sample_count(&empty), 8);
    assert_eq!(suggest(&empty), [SEA]);
    assert_eq!(snapshot_identity(Path::new(&backup.path)).unwrap(), hash);
    assert_eq!(snapshot_identity(Path::new(&imported.path)).unwrap(), hash);

    let other = Workspace::new();
    let target = other.open();
    seed(&target, "其他数据库同名联系人", 5, &[SEA]);
    let (incoming, _) = other.checked_import(&target, &backup);
    target.restore_backup(incoming.path.clone()).unwrap();
    assert!(evidence(&target, SEA).is_empty());
    assert!(suggest(&target).is_empty());
    for title in ["独立新签协议", "补充条款审核", "联合约定复核"] {
        gui_create(&target, title, &[SEA]);
    }
    target.restore_backup(incoming.path).unwrap();
    assert_eq!(evidence(&target, SEA).len(), 3);
    assert_eq!(suggest(&target), [SEA]);
    target.with_conn(Database::check_integrity).unwrap();
}

#[test]
fn f4_old_backups_respect_reset_and_exact_replay_does_not_count_reimported_items() {
    let original = Workspace::new();
    let source = original.open();
    seed(&source, "旧版生效事项", 5, &[SEA]);
    legacy_v15(&source);
    let old = source.create_backup("manual").unwrap();
    let fresh = Workspace::new();
    let target = fresh.open();
    let (imported, hash) = fresh.checked_import(&target, &old);
    target.restore_backup(imported.path.clone()).unwrap();
    assert_eq!(suggest(&target), [SEA]);
    let first = target
        .list_tasks(TaskView::Queue)
        .unwrap()
        .into_iter()
        .find(|row| row.title == "旧版生效事项1")
        .unwrap();
    let mut renamed = input("已改名的生效事项", &[SEA]);
    renamed.id = Some(first.id);
    target.save_task(renamed).unwrap();
    target.restore_backup(imported.path.clone()).unwrap();
    assert_eq!(sample_count(&target), 5);
    target.delete_master(CONTACT.into(), PERSON.into()).unwrap();
    target.restore_backup(imported.path.clone()).unwrap();
    assert!(suggest(&target).is_empty());
    assert_eq!(sample_count(&target), 0);
    assert_eq!(snapshot_identity(Path::new(&old.path)).unwrap(), hash);
    assert_eq!(snapshot_identity(Path::new(&imported.path)).unwrap(), hash);
}

#[test]
fn f4_cross_database_reset_takes_precedence_and_restore_retry_preserves_new_learning() {
    let original = Workspace::new();
    let source = original.open();
    seed(&source, "源库原有历史", 5, &[SEA]);
    source.delete_master(CONTACT.into(), PERSON.into()).unwrap();
    source.add_master(CONTACT.into(), PERSON.into()).unwrap();
    seed(&source, "源库名称重置后", 5, &[SEA]);
    let backup = source.create_backup("manual").unwrap();

    let receiver = Workspace::new();
    let target = receiver.open();
    seed(&target, "目标库既有历史", 5, &[SEA]);
    let (imported, _) = receiver.checked_import(&target, &backup);
    target.restore_backup(imported.path.clone()).unwrap();
    assert_eq!(sample_count(&target), 0);
    assert!(suggest(&target).is_empty());
    seed(&target, "目标库重学", 5, &[SEA]);
    target.restore_backup(imported.path).unwrap();
    assert_eq!(sample_count(&target), 5);
    assert_eq!(suggest(&target), [SEA]);
    target.with_conn(Database::check_integrity).unwrap();
}

#[cfg(windows)]
#[test]
fn f4_application_auto_backup_and_mcp_artifact_have_distinct_private_state() {
    let tmp = Workspace::new();
    let db = tmp.open();
    let rows = seed(&db, "备份权限分层", 5, &[SEA]);
    pause(&db, &rows[0], SEA, &[SEA]);
    gui_create(&db, "复核运输合同", &[SEA]);
    db.set_association_enabled(false).unwrap();
    let basis = db.mcp_basis().unwrap();
    let manual = db.create_backup("manual").unwrap();
    let automatic = db.create_backup("auto").unwrap();
    for backup in [manual, automatic] {
        let saved =
            Connection::open_with_flags(backup.path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert!(!enabled_on(&saved).unwrap());
        assert!(pause_token(&saved, PERSON, SEA).unwrap().is_some());
        assert_eq!(
            saved
                .query_row("SELECT count(*) FROM f4_evidence", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        Database::check_integrity(&saved).unwrap();
    }
    let path = tmp.0.join("合成授权备份.db");
    db.with_conn(|c| write_mcp_backup(c, &path)).unwrap();
    let saved = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    for table in [
        "f4_evidence",
        "f4_pauses",
        "f4_name_resets",
        "f4_task_samples",
        "f4_settings",
        "f4_seen_epochs",
        "f4_task_origin",
        "f4_import_identity",
    ] {
        assert_eq!(
            saved
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    assert_eq!(
        saved
            .query_row("SELECT count(*) FROM f4_archive_marker", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        saved
            .query_row("SELECT count(*) FROM tasks", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        6
    );
    Database::check_integrity(&saved).unwrap();
    assert_eq!(db.mcp_basis().unwrap(), basis);
    assert!(db.with_conn(|c| write_mcp_backup(c, &path)).is_err());
}

#[test]
fn f4_failed_restore_rolls_back_accepted_tasks_and_preserves_source() {
    let original = Workspace::new();
    let source = original.open();
    let rows = seed(&source, "失败回滚来源", 5, &[SEA]);
    pause(&source, &rows[0], SEA, &[SEA]);
    let backup = source.create_backup("manual").unwrap();

    let receiver = Workspace::new();
    let target = receiver.open();
    seed(&target, "失败回滚目标", 5, &[SEA]);
    let (imported, hash) = receiver.checked_import(&target, &backup);
    target
        .with_conn(|connection| {
            connection
                .execute_batch(
                    "
        CREATE TRIGGER abort_f4_restore BEFORE INSERT ON f4_pauses
        BEGIN SELECT RAISE(ABORT,'F4 injected restore failure'); END;
    ",
                )
                .map_err(display_error)
        })
        .unwrap();
    assert!(target
        .restore_backup(imported.path.clone())
        .unwrap_err()
        .contains("F4 injected restore failure"));
    assert_eq!(sample_count(&target), 5);
    assert_eq!(suggest(&target), [SEA]);
    assert_eq!(target.list_tasks(TaskView::Queue).unwrap().len(), 5);
    assert!(target
        .list_backups()
        .unwrap()
        .iter()
        .any(|backup| backup.name.contains("before-restore")));
    assert_eq!(snapshot_identity(Path::new(&backup.path)).unwrap(), hash);
    assert_eq!(snapshot_identity(Path::new(&imported.path)).unwrap(), hash);
    target.with_conn(Database::check_integrity).unwrap();
}

#[test]
fn f4_committed_pause_survives_process_exit_with_incomplete_transaction() {
    const CHILD_ROOT: &str = "IN_LINE_F4_UNIT_TEST_CRASH_ROOT";
    if let Some(path) = std::env::var_os(CHILD_ROOT) {
        let root = PathBuf::from(path);
        assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
        assert!(root
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("inline-f4-"));
        let db = Database::open_root(root).unwrap();
        let _: Result<(), String> = db.with_transaction(|connection| {
            set_enabled_on(connection, false)?;
            let task = save_task_on(connection, input("退出前未提交", &[SEA]))?;
            record_creation(connection, &task, true)?;
            std::process::exit(77);
        });
        panic!("child reached the end of its transaction");
    }

    let root = Workspace::new();
    let db = root.open();
    let rows = seed(&db, "持久化退出测试", 5, &[SEA]);
    pause(&db, &rows[0], SEA, &[SEA]);
    drop(db);
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "database::contact_state::tests::f4_committed_pause_survives_process_exit_with_incomplete_transaction"])
        .env(CHILD_ROOT, &root.0)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(77));
    let db = root.open();
    assert!(db.association_enabled().unwrap());
    assert_eq!(sample_count(&db), 5);
    assert!(suggest(&db).is_empty());
    assert!(evidence(&db, SEA).is_empty());
    db.with_conn(Database::check_integrity).unwrap();
}

#[test]
fn f4_gui_save_cannot_reactivate_a_removed_automatic_department() {
    let tmp = Workspace::new();
    let db = tmp.open();
    seed(&db, "已有合成组合", 5, &[SEA, AIR]);
    db.delete_master(DEPARTMENT.into(), SEA.into()).unwrap();
    let saved = db
        .save_gui_association_task(input("含待复核自动部门", &[AIR, SEA]), &[], &[SEA.into()])
        .unwrap();
    assert_eq!(saved.departments, [AIR]);
    assert!(!db.masters().unwrap().departments.contains(&SEA.into()));
    assert!(db
        .save_gui_association_task(input("只剩停用自动部门", &[SEA]), &[], &[SEA.into()])
        .is_err());
    let manually_selected = db
        .save_gui_association_task(input("用户明确手动选择", &[SEA]), &[], &[])
        .unwrap();
    assert_eq!(manually_selected.departments, [SEA]);
}
