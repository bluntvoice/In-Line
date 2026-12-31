//! RO4-05: compare actual v16 backups, never a user's database or backup folder.
use super::*;
use flate2::read::GzDecoder;
use in_line_lib::models::WorkEventInput;
use rusqlite::{Connection as Sqlite, OpenFlags};
use std::{fs, io, os::windows::io::AsRawHandle, path::Path, time::Instant};
use windows_sys::Win32::Storage::FileSystem::{
    FileStandardInfo, GetFileInformationByHandleEx, FILE_STANDARD_INFO,
};

fn number(db: &Sqlite, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn allocated(path: &Path) -> i64 {
    let file = fs::File::open(path).unwrap();
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: the open handle and the correctly sized output live through this call.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStandardInfo,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    };
    assert_ne!(ok, 0);
    assert_eq!(info.EndOfFile, file.metadata().unwrap().len() as i64);
    info.AllocationSize
}

fn events(db: &Sqlite) -> i64 {
    number(db, "SELECT count(*) FROM mcp_change_events")
}

fn snapshot(f: &Fixture, label: &str, tasks: i64, updates: usize) -> PathBuf {
    let dir = f.root.join("backups");
    assert_eq!(f.db.backup_directory(), dir);
    let start = Instant::now();
    let backup = f.db.create_backup("manual").unwrap();
    let elapsed = start.elapsed().as_millis();
    let path = PathBuf::from(backup.path);
    assert_eq!(path.parent(), Some(dir.as_path()));
    assert!(path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .ends_with(".db.gz"));
    let unpacked = f.root.join(format!(
        "ro4-unpacked-{}.db",
        platform::random_secret().unwrap()
    ));
    let unpacked_bytes = {
        let mut decoder = GzDecoder::new(fs::File::open(&path).unwrap());
        let mut out = fs::File::create(&unpacked).unwrap();
        io::copy(&mut decoder, &mut out).unwrap()
    };
    let db = Sqlite::open_with_flags(&unpacked, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    assert_eq!(number(&db, "SELECT max(version) FROM schema_meta"), 16);
    assert_eq!(number(&db, "SELECT count(*) FROM tasks"), tasks);
    assert_eq!(events(&db), 0);
    assert_eq!(
        events(&db),
        number(&db, "SELECT total_events FROM mcp_change_index")
    );
    let page = number(&db, "PRAGMA page_size");
    let pages = number(&db, "PRAGMA page_count");
    let free = number(&db, "PRAGMA freelist_count");
    assert_eq!(page * pages, unpacked_bytes as i64);
    if tasks > 0 {
        assert!(backup.size < unpacked_bytes);
    }
    let mut objects = db
        .prepare(
            "SELECT coalesce(s.tbl_name,d.name), d.name, sum(d.pgsize), sum(d.unused)
         FROM dbstat d LEFT JOIN sqlite_schema s ON s.name=d.name
         GROUP BY d.name ORDER BY 1,2",
        )
        .unwrap();
    let mut accounted = free * page;
    let mut rows = objects.query([]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        let table: String = row.get(0).unwrap();
        let name: String = row.get(1).unwrap();
        let bytes: i64 = row.get(2).unwrap();
        let unused: i64 = row.get(3).unwrap();
        accounted += bytes;
        let count = (table == name).then(|| {
            assert!(table.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
            number(&db, &format!("SELECT count(*) FROM {table}"))
        });
        record(
            "ro4_object",
            json!({"case":label,"table":table,"object":name,
            "bytes":bytes,"unused":unused,"rows":count}),
        );
    }
    assert_eq!(accounted, page * pages);
    let mut total = 0u64;
    let mut disk = 0i64;
    let mut files = 0;
    for item in fs::read_dir(dir).unwrap() {
        let item = item.unwrap();
        assert!(item.file_type().unwrap().is_file());
        assert!(item.file_name().to_string_lossy().ends_with(".db.gz"));
        total += item.metadata().unwrap().len();
        disk += allocated(&item.path());
        files += 1;
    }
    record(
        "ro4_backup",
        json!({"case":label,"updates":updates,"tasks":tasks,
        "events":events(&db),"sequence":number(&db,"SELECT commit_sequence FROM mcp_data_basis"),
        "generation":number(&db,"SELECT data_generation FROM mcp_data_basis"),
        "work":number(&db,"SELECT count(*) FROM task_work_events"),
        "logs":number(&db,"SELECT count(*) FROM task_logs"),
        "pageSize":page,"pages":pages,"free":free,"bytes":backup.size,"unpackedBytes":unpacked_bytes,
        "allocated":allocated(&path),"directoryFiles":files,"directoryBytes":total,
        "directoryAllocated":disk,"backupMs":elapsed,"quickCheck":"ok"}),
    );
    drop(rows);
    drop(objects);
    drop(db);
    let _ = fs::remove_file(&unpacked);
    path
}

fn fork(case: &'static str, source: &Path) -> Fixture {
    let root =
        std::env::temp_dir().join(format!("inline-p2d-{}", platform::random_secret().unwrap()));
    fs::create_dir(&root).unwrap();
    let path = root.join("synthetic.db");
    let seed = fs::read(source).unwrap();
    fs::write(&path, &seed).unwrap();
    assert!(fs::read(&path).unwrap() == seed);
    record(
        "ro4_copy",
        json!({"case":case,"sourceSha256":format!("{:x}",Sha256::digest(seed))}),
    );
    Fixture::at_root(case, root)
}

fn add_work(f: &Fixture, ids: &[i64], n: usize, note: &str) {
    f.db.record_work_event(WorkEventInput {
        task_id: ids[n % ids.len()],
        result_status: "waiting_confirmation".into(),
        handled_at: format!("2026-12-07T09:{:02}:{:02}+08:00", n / 60, n % 60),
        note: note.into(),
        sync_status: false,
    })
    .unwrap();
}

async fn read_arm(f: &Fixture, queries: usize) {
    let owner = ro1b_grant(f, "容量核对", &["RO-A"]);
    let observer = ro1_observer(f);
    let before = ro1_database_with_tasks(&observer, 500);
    let (files, diagnostics) = ro1_files(f);
    let mut client = Connection::open(f, Some(&owner)).await;
    ro1_identity(&mut client, &owner, f.security.view().unwrap().revision).await;
    let mut first = None;
    for batch in 0..2 {
        // Keep both arms open over one rate window without changing the limiter.
        if batch == 1 {
            tokio::time::sleep(Duration::from_secs(61)).await;
        }
        for _ in 0..queries / 2 {
            let result = ok(client.call("query_tasks", ro1b_page()).await);
            assert_eq!(result["total"], 500);
            assert_eq!(result["items"].as_array().unwrap().len(), 1);
            let id = result["items"][0]["id"].as_i64().unwrap();
            assert_eq!(*first.get_or_insert(id), id);
        }
    }
    client.eof().await;
    let after = ro1_database_with_tasks(&observer, 500);
    let (current, technical) = ro1_files(f);
    record(
        "ro4_read",
        json!({"case":f.case,"queries":queries,"before":before.0,"after":after.0,
        "equal":before.1==after.1,"filesEqual":files==current,
        "diagnosticBefore":diagnostics,"diagnosticAfter":technical}),
    );
    assert!(files == current && before == after);
    snapshot(f, f.case, 500, 0);
}

#[tokio::test]
async fn ro4_backup_growth_controls() {
    if !ro1c_hosted() {
        return;
    }
    let f = Fixture::new("RO4-base");
    snapshot(&f, "RO4-empty", 0, 0);
    let ids: Vec<_> = (1..=500)
        .map(|i| f.seed(&format!("合成合同复核 {i}"), "RO-A"))
        .collect();
    let observer = ro1_observer(&f);
    let initial = events(&observer);
    let mut filled = 0;
    let short = "核对条款并等待确认。";
    while events(&observer) < 6100 {
        assert!(filled < 1900);
        add_work(&f, &ids, filled, short);
        filled += 1;
    }
    let baseline = events(&observer);
    record(
        "ro4_seed",
        json!({"case":f.case,"created":500,"initialEvents":initial,
        "activities":filled,"events":baseline}),
    );
    assert!((6100..6110).contains(&baseline));
    snapshot(&f, f.case, 500, filled);
    let source = f.root.join("ro4-live-seed.db");
    observer
        .execute("VACUUM INTO ?1", [source.to_string_lossy().as_ref()])
        .unwrap();
    let long = short.repeat(150);
    let mut deltas = Vec::new();
    for (label, count, note) in [
        ("RO4-standard", 210, short),
        ("RO4-high", 2100, short),
        ("RO4-long", 210, long.as_str()),
    ] {
        let sample = fork(label, &source);
        let db = ro1_observer(&sample);
        assert_eq!(events(&db), baseline);
        for n in 0..count {
            add_work(&sample, &ids, n, note);
        }
        deltas.push(events(&db) - baseline);
        snapshot(&sample, label, 500, count);
    }
    assert!(deltas[0] > 0 && deltas[1] == 10 * deltas[0] && deltas[2] == deltas[0]);

    let control = fork("RO4-zero", &source);
    let queried = fork("RO4-reads", &source);
    tokio::join!(read_arm(&control, 0), read_arm(&queried, 100));
    let zero = ro1_observer(&control);
    let reads = ro1_observer(&queried);
    for db in [&zero, &reads] {
        assert_eq!(events(db), baseline);
    }
    assert!(ro1_database_with_tasks(&zero, 500).1 == ro1_database_with_tasks(&reads, 500).1);
    record(
        "ro4_complete",
        json!({"case":"RO4-base","sameRows":true,"eventDeltas":deltas,
        "operations":500+filled+210+2100+210}),
    );
}
