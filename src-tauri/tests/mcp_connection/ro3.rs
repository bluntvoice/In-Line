//! Stage 3: independent counts and source IDs on hosted Windows synthetic data.
use super::*;
use in_line_lib::models::{QueueInput, WorkEventInput};

const START: &str = "2026-12-07T00:00:00+08:00";
const END: &str = "2026-12-14T00:00:00+08:00";
const LAST: &str = "2026-12-13T23:59:59+08:00";
const WAIT: &str = "2026-12-09T09:00:00+08:00";
const DONE: &str = "2026-12-10T10:00:00+08:00";

fn sample_db(f: &Fixture) -> rusqlite::Connection {
    rusqlite::Connection::open_with_flags(
        f.root.join("synthetic.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .unwrap()
}

fn work(f: &Fixture, task_id: i64, result: &str, at: &str, sync: bool) -> i64 {
    f.db.record_work_event(WorkEventInput {
        task_id,
        result_status: result.into(),
        handled_at: at.into(),
        note: "合成受限备注".into(),
        sync_status: sync,
    })
    .unwrap();
    f.db.list_work_events(task_id)
        .unwrap()
        .into_iter()
        .map(|x| x.id)
        .max()
        .unwrap()
}

async fn open(f: &Fixture, owner: &Credentials) -> Connection {
    let mut c = Connection::open(f, Some(owner)).await;
    ro1_identity(&mut c, owner, f.security.view().unwrap().revision).await;
    c
}

async fn read(c: &mut Connection, tool: &str, args: Value) -> Value {
    let value = ok(c.call(tool, args).await);
    assert!(!value.to_string().contains("合成受限"));
    value
}

fn rate(report: &Value, mode: &str, num: i64, den: i64) {
    let s = &report["statistics"]["summary"];
    assert_eq!(s["rateMode"], mode);
    assert_eq!(s["rateNumerator"], num);
    assert_eq!(s["rateDenominator"], den);
    let expected = if den == 0 {
        0.0
    } else {
        num as f64 / den as f64
    };
    assert!((s["completionRate"].as_f64().unwrap() - expected).abs() < 1e-12);
}

fn same_basis(page: &Value, summary: &Value) {
    for field in ["snapshotId", "dataVersion", "authorizationRevision"] {
        assert!(!summary["meta"][field].is_null() && page["meta"][field] == summary["meta"][field]);
    }
}

// Trace cursors belong on the inspection, while the page size and frozen
// snapshot belong to its nested report. Never put either token in evidence.
async fn sources(
    c: &mut Connection,
    mut range: Value,
    summary: &Value,
    metric: &str,
    expected: &[i64],
) -> Vec<Value> {
    range["snapshot"] = summary["meta"]["snapshotId"].clone();
    range["limit"] = json!(2);
    let mut args = json!({"action":"trace","report":range,"metric":metric});
    let mut rows = Vec::new();
    for _ in 0..expected.len().div_ceil(2).max(1) {
        let page = read(c, "inspect_data", args.clone()).await;
        same_basis(&page, summary);
        assert_eq!(page["complete"], true);
        assert_eq!(page["totalSources"], expected.len());
        assert_eq!(page["value"], summary["statistics"]["summary"][metric]);
        let items = page["items"].as_array().unwrap();
        assert_eq!(items.len(), (expected.len() - rows.len()).min(2));
        rows.extend_from_slice(items);
        if rows.len() < expected.len() {
            assert!(page["nextCursor"].is_string());
            args["cursor"] = page["nextCursor"].clone();
        } else {
            assert_eq!(page.get("nextCursor"), Some(&Value::Null));
        }
    }
    let ids: Vec<_> = rows.iter().map(|r| r["taskId"].as_i64().unwrap()).collect();
    assert_eq!(ids, expected);
    record(
        "ro3_sources",
        json!({"case":c.case,"metric":metric,"ids":ids,
        "winners":rows.iter().map(|r|&r["winningEventId"]).collect::<Vec<_>>(),
        "weights":rows.iter().map(|r|&r["numeratorWeight"]).collect::<Vec<_>>()}),
    );
    rows
}

#[tokio::test]
async fn ro3_hand_checked_week() {
    if !ro1c_hosted() {
        return;
    }
    for mode in ["processing", "closure"] {
        let processing = mode == "processing";
        let f = Fixture::new(if processing {
            "RO3-processing"
        } else {
            "RO3-closure"
        });
        f.db.set_setting("statistics_rate_mode".into(), mode.into())
            .unwrap();
        let a = f.seed("甲 合同复核", "RO-A");
        let b =
            f.db.create_subtask(
                serde_json::from_value(json!({
                    "parentTaskId":a,"title":"乙 核对附件","departments":["RO-A"],"taskType":"T"
                }))
                .unwrap(),
            )
            .unwrap()
            .id;
        let archived = f.seed("丙 已归档", "RO-A");
        let queued = f.seed("丁 仅排队", "RO-A");
        let later = f.seed("戊 期外截止", "RO-A");
        let deleted = f.seed("己 回收站", "RO-A");
        let edge = f.seed("庚 右端点", "RO-A");
        let a1 = work(&f, a, "waiting_materials", START, false);
        let a2 = work(&f, a, "completed", LAST, false);
        let b1 = work(&f, b, "waiting_confirmation", WAIT, false);
        let voided = work(&f, b, "completed", "2026-12-11T11:00:00+08:00", false);
        f.db.void_work_event(voided, true).unwrap();
        let c1 = work(&f, archived, "completed", DONE, true);
        f.db.archive(archived).unwrap();
        work(&f, deleted, "completed", DONE, false);
        f.db.soft_delete(deleted).unwrap();
        work(&f, edge, "completed", END, false);

        // Only the two synthetic queue entries overlap the historical week.
        {
            let db = sample_db(&f);
            assert_eq!(db.execute("UPDATE task_queue_entries SET enqueued_at=? WHERE task_id IN (?,?) AND closed_at IS NULL",
                rusqlite::params![START,queued,later]).unwrap(),2);
            assert_eq!(
                db.execute(
                    "UPDATE tasks SET requested_deadline=? WHERE id=?",
                    rusqlite::params![END, later]
                )
                .unwrap(),
                1
            );
        }
        let owner = ro1b_grant(&f, "周报核对", &["RO-A"]);
        let observer = ro1_observer(&f);
        let before = ro1_database_with_tasks(&observer, 7);
        let files = ro1_files(&f).0;
        let mut c = open(&f, &owner).await;
        let range = ro1b_report();
        let report = read(&mut c, "get_report_summary", range.clone()).await;
        let native =
            f.db.statistics_scoped(START.into(), END.into(), 480, ro1b_scope(&["RO-A"]))
                .unwrap();
        assert_eq!(report["statistics"], serde_json::to_value(native).unwrap());
        let stats = &report["statistics"];
        let s = &stats["summary"];
        for (key, count) in [
            ("handledTasks", 3),
            ("completed", 2),
            ("waitingConfirmation", 1),
            ("topLevelTasks", 2),
            ("subtasks", 1),
            ("waitingMaterials", 0),
            ("processed", 0),
        ] {
            assert_eq!(s[key], count, "{key}");
        }
        let numerator = if processing {
            vec![a, b, archived]
        } else {
            vec![a, archived]
        };
        let denominator = if processing {
            vec![a, b, archived, queued]
        } else {
            vec![a, b, archived]
        };
        rate(
            &report,
            mode,
            numerator.len() as i64,
            denominator.len() as i64,
        );
        let trend_sum: i64 = stats["trend"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["handledTasks"].as_i64().unwrap())
            .sum();
        assert_eq!(trend_sum, 4);
        let handled = sources(
            &mut c,
            range.clone(),
            &report,
            "handledTasks",
            &[a, b, archived],
        )
        .await;
        let mut event_ids = Vec::new();
        for (row, (winning, events)) in
            handled
                .iter()
                .zip([(a2, vec![a1, a2]), (b1, vec![b1]), (c1, vec![c1])])
        {
            assert_eq!(row["winningEventId"], winning);
            let valid: Vec<_> = row["validEvents"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["id"].as_i64().unwrap())
                .collect();
            assert_eq!(valid, events);
            event_ids.extend(valid);
        }
        sources(&mut c, range.clone(), &report, "completed", &[a, archived]).await;
        sources(&mut c, range.clone(), &report, "rateNumerator", &numerator).await;
        sources(
            &mut c,
            range.clone(),
            &report,
            "rateDenominator",
            &denominator,
        )
        .await;
        let weights = sources(
            &mut c,
            range.clone(),
            &report,
            "completionRate",
            &denominator,
        )
        .await;
        for (row, id) in weights.iter().zip(&denominator) {
            assert_eq!(row["denominatorWeight"], 1);
            assert_eq!(row["numeratorWeight"], i64::from(numerator.contains(id)));
            if *id == queued {
                assert!(row["winningEventId"].is_null());
                assert_eq!(row["queueIntervals"].as_array().unwrap().len(), 1);
            }
        }

        let mut detail = range.clone();
        detail["snapshot"] = report["meta"]["snapshotId"].clone();
        detail["limit"] = json!(1);
        let mut order = Vec::new();
        for (i, (id, expected)) in [
            (a, vec![START, LAST]),
            (archived, vec![DONE]),
            (b, vec![WAIT]),
        ]
        .into_iter()
        .enumerate()
        {
            let data = read(&mut c, "list_report_items", detail.clone()).await;
            same_basis(&data, &report);
            let page = &data["page"];
            assert_eq!(page["offset"], i);
            assert_eq!(page["total"], 3);
            assert_eq!(page["hasMore"], i < 2);
            assert_eq!(page["items"].as_array().unwrap().len(), 1);
            let item = &page["items"][0];
            assert_eq!(item["taskId"], id);
            order.push(id);
            let events = item["workEvents"].as_array().unwrap();
            assert!(events.iter().all(|e| e.get("note").is_none()));
            assert_eq!(
                events
                    .iter()
                    .map(|r| r["handledAt"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                expected
            );
            if i < 2 {
                assert!(data["nextCursor"].is_string());
                detail["cursor"] = data["nextCursor"].clone();
            } else {
                assert_eq!(data.get("nextCursor"), Some(&Value::Null));
            }
        }
        let cal = read(&mut c, "query_work_calendar", range.clone()).await;
        assert!(cal["meta"]["dataVersion"] == report["meta"]["dataVersion"]);
        assert_eq!(cal["summary"]["handledTasks"], 3);
        assert_eq!(cal["summary"]["handlingRounds"], 4);
        assert_eq!(cal["summary"]["completedTasks"], 2);
        assert_eq!(cal["hasMore"], false);
        let mut calendar_ids: Vec<_> = cal["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["kind"] == "workEvent")
            .map(|r| r["eventId"].as_i64().unwrap())
            .collect();
        calendar_ids.sort_unstable();
        event_ids.sort_unstable();
        assert_eq!(event_ids, calendar_ids);
        record(
            "ro3_week",
            json!({"case":f.case,"summary":s,"numerator":numerator,"denominator":denominator,
            "detailOrder":order,"events":event_ids,"voided":voided,"calendar":cal["summary"],"calendarIds":calendar_ids,
            "trendSum":trend_sum,"nativeEqual":true}),
        );

        // Remain within the four-snapshot limit for this identity.
        for (label, ids, num, den) in [
            ("empty", vec![later, edge], 0, 0),
            (
                "zero",
                if processing { vec![queued] } else { vec![b] },
                0,
                1,
            ),
        ] {
            let mut r = range.clone();
            r["filters"] = json!({"ids":ids});
            let sub = read(&mut c, "get_report_summary", r.clone()).await;
            rate(&sub, mode, num, den);
            let members = if den == 0 { vec![] } else { ids };
            sources(&mut c, r, &sub, "completionRate", &members).await;
            record(
                "ro3_denominator",
                json!({"case":f.case,"label":label,"members":members,
                "summary":sub["statistics"]["summary"]}),
            );
        }
        c.eof().await;
        assert!(ro1_database_with_tasks(&observer, 7) == before && ro1_files(&f).0 == files);
        record("ro3_preserved", json!({"case":f.case,"tasks":7}));
    }
}

#[tokio::test]
async fn ro3_same_second_cache_and_correction() {
    if !ro1c_hosted() {
        return;
    }
    let f = Fixture::new("RO3-tie");
    f.db.set_setting("statistics_rate_mode".into(), "closure".into())
        .unwrap();
    let id = f.seed("同秒办理", "RO-A");
    let first = work(&f, id, "completed", DONE, true);
    f.db.reopen_task(QueueInput {
        id,
        inherit_deadline: false,
        reason: "补充材料".into(),
    })
    .unwrap();
    assert_eq!(f.db.list_work_events(id).unwrap().len(), 1);
    let second = work(&f, id, "processed", DONE, false);
    let owner = ro1b_grant(&f, "同秒检查", &["RO-A"]);
    let observer = ro1_observer(&f);
    let files = ro1_files(&f).0;
    let before = ro1_database_with_tasks(&observer, 1);
    let mut c = open(&f, &owner).await;
    let r = ro1b_report();
    let initial = read(&mut c, "get_report_summary", r.clone()).await;
    rate(&initial, "closure", 0, 1);
    let cached = read(&mut c, "get_report_summary", r.clone()).await;
    same_basis(&cached, &initial);
    assert_eq!(cached["meta"]["cache"]["reused"], true);
    assert_eq!(cached["statistics"], initial["statistics"]);
    let original = sources(&mut c, r.clone(), &initial, "handledTasks", &[id]).await;
    assert_eq!(original[0]["winningEventId"], second);
    assert_eq!(original[0]["validEvents"].as_array().unwrap().len(), 2);
    assert!(ro1_database_with_tasks(&observer, 1) == before);

    f.db.void_work_event(second, true).unwrap();
    let after_void = ro1_database_with_tasks(&observer, 1);
    assert_ne!(after_void.0, before.0);
    let revised = read(&mut c, "get_report_summary", r.clone()).await;
    rate(&revised, "closure", 1, 1);
    assert!(revised["meta"]["dataVersion"] != initial["meta"]["dataVersion"]);
    assert_eq!(revised["meta"]["cache"]["reused"], false);
    let remaining = sources(&mut c, r.clone(), &revised, "handledTasks", &[id]).await;
    assert_eq!(remaining[0]["winningEventId"], first);
    assert_eq!(remaining[0]["validEvents"].as_array().unwrap().len(), 1);
    let frozen = sources(&mut c, r.clone(), &initial, "handledTasks", &[id]).await;
    assert!(frozen == original);
    assert!(ro1_database_with_tasks(&observer, 1) == after_void);

    // Simulate an already-linked replacement, without calling an MCP write.
    let corrected = work(&f, id, "waiting_confirmation", DONE, false);
    assert!(first < second && second < corrected);
    let linked=sample_db(&f).execute(
        "UPDATE task_work_events SET correction_of=? WHERE id=? AND task_id=? AND correction_of IS NULL",
        [second,corrected,id]).unwrap();
    assert_eq!(linked, 1);
    let final_state = ro1_database_with_tasks(&observer, 1);
    assert_ne!(final_state.0, after_void.0);
    let current = read(&mut c, "get_report_summary", r.clone()).await;
    rate(&current, "closure", 0, 1);
    assert_eq!(current["statistics"]["summary"]["waitingConfirmation"], 1);
    assert!(current["meta"]["dataVersion"] != revised["meta"]["dataVersion"]);
    let rows = sources(&mut c, r.clone(), &current, "handledTasks", &[id]).await;
    assert_eq!(rows[0]["winningEventId"], corrected);
    let valid: Vec<_> = rows[0]["validEvents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_i64().unwrap())
        .collect();
    assert_eq!(valid, [first, corrected]);
    let recomputed = read(
        &mut c,
        "inspect_data",
        json!({"action":"recompute","report":r}),
    )
    .await;
    assert_eq!(
        recomputed["meta"]["cache"]["source"],
        "explicit_recomputation"
    );
    assert_eq!(recomputed["meta"]["cache"]["reused"], false);
    assert_eq!(recomputed["statistics"], current["statistics"]);
    assert!(current["meta"]["dataVersion"] == recomputed["meta"]["dataVersion"]);
    c.eof().await;
    assert!(ro1_database_with_tasks(&observer, 1) == final_state && ro1_files(&f).0 == files);
    record(
        "ro3_tie",
        json!({"case":f.case,"winners":[second,first,corrected],"active":valid,
        "closed":[initial["statistics"]["summary"]["completed"],revised["statistics"]["summary"]["completed"],
        current["statistics"]["summary"]["completed"]],"cached":true,"frozen":true,
        "reopenedWithoutExtraWork":true,"recomputed":true,"preserved":true}),
    );
}

#[tokio::test]
async fn ro3_department_overlap_and_scope() {
    if !ro1c_hosted() {
        return;
    }
    let f = Fixture::new("RO3-scope");
    let a = f.seed("本部门", "RO-A");
    let shared: TaskInput = serde_json::from_value(json!({
        "title":"会签","department":"RO-A","departments":["RO-A","RO-B"],"contact":"合成联系人",
        "contacts":["合成联系人"],"taskType":"T","status":"pending","priority":"normal",
        "workload":"standard","details":"","internalNotes":"","isUrgent":false
    }))
    .unwrap();
    let b = f.db.save_task(shared).unwrap().id;
    let outside = f.seed("合成受限事项", "RO-X");
    for id in [a, b, outside] {
        work(&f, id, "completed", DONE, false);
    }
    let owner = ro1b_grant(&f, "跨部门统计", &["RO-A", "RO-B"]);
    let revision = f.security.view().unwrap().revision;
    let observer = ro1_observer(&f);
    let before = ro1_database(&observer);
    let files = ro1_files(&f).0;
    let mut c = Connection::open(&f, Some(&owner)).await;
    let caps = read(&mut c, "get_capabilities", json!({})).await;
    assert!(
        caps["clientId"] == owner.client_id
            && caps["scope"] == json!(ro1b_scope(&["RO-A", "RO-B"]))
    );
    assert_eq!(
        caps["permissions"],
        json!({"regularRead":true,"fullRead":false,"write":false})
    );
    assert_eq!(caps["authorizationRevision"], revision);
    let r = ro1b_report();
    let wide = read(&mut c, "get_report_summary", r.clone()).await;
    let stats = &wide["statistics"];
    assert_eq!(stats["summary"]["handledTasks"], 2);
    let buckets = stats["byDepartment"].as_array().unwrap();
    assert_eq!(buckets.len(), 2);
    for (dep, count) in [("RO-A", 2), ("RO-B", 1)] {
        assert_eq!(
            buckets.iter().find(|v| v["department"] == dep).unwrap()["handledTasks"],
            count
        );
    }
    sources(&mut c, r.clone(), &wide, "handledTasks", &[a, b]).await;
    let mut old = r.clone();
    old["snapshot"] = wide["meta"]["snapshotId"].clone();
    assert!(ro1_files(&f).0 == files && ro1_database(&observer) == before);
    f.security
        .update_client(
            &owner.client_id,
            Permissions::default(),
            ro1b_scope(&["RO-A"]),
        )
        .unwrap();
    let restricted = ro1_files(&f).0;
    ro1_identity(&mut c, &owner, revision + 1).await;
    ro1b_reject(
        &mut c,
        "old_report",
        "get_report_summary",
        old.clone(),
        "authorization_changed",
    )
    .await;
    ro1b_reject(
        &mut c,
        "old_trace",
        "inspect_data",
        json!({"action":"trace","report":old,"metric":"handledTasks"}),
        "authorization_changed",
    )
    .await;
    let narrow = read(&mut c, "get_report_summary", r.clone()).await;
    assert_eq!(narrow["meta"]["cache"]["reused"], false);
    assert_eq!(narrow["statistics"]["summary"]["handledTasks"], 1);
    sources(&mut c, r, &narrow, "handledTasks", &[a]).await;
    c.eof().await;
    assert!(ro1_files(&f).0 == restricted && ro1_database(&observer) == before);
    record(
        "ro3_scope",
        json!({"case":f.case,"unique":stats["summary"]["handledTasks"],
        "buckets":buckets,"narrow":narrow["statistics"]["summary"]["handledTasks"],
        "excluded":outside,"preserved":true}),
    );
}

#[tokio::test]
async fn ro3_calendar_edges_and_offsets() {
    if !ro1c_hosted() {
        return;
    }
    let f = Fixture::new("RO3-time");
    let a = f.seed("起点前", "RO-A");
    let b = f.seed("区间内", "RO-A");
    let d = f.seed("终点后", "RO-A");
    // Known 23-hour local day [05:00Z,04:00Z). A single fixed offset
    // necessarily includes a different extra half-hour sample at one edge.
    work(&f, a, "processed", "2025-03-09T04:30:00Z", false);
    work(&f, b, "completed", "2025-03-09T07:30:00Z", false);
    work(&f, d, "processed", "2025-03-10T04:30:00Z", false);
    work(&f, b, "completed", "2025-03-02T12:00:00Z", false);
    work(&f, b, "completed", "2024-02-29T00:00:00+08:00", false);
    work(&f, d, "processed", "2024-03-01T00:00:00+08:00", false);
    let day = chrono::Utc::now().date_naive() + chrono::Duration::days(4);
    let mut planned = Vec::new();
    for i in 0..3 {
        let mut input:TaskInput=serde_json::from_value(json!({
            "title":format!("未来计划{i}"),"department":"RO-A","departments":["RO-A"],"contact":"合成联系人",
            "contacts":["合成联系人"],"taskType":"T","status":"pending","priority":"normal",
            "workload":"standard","details":"","internalNotes":"","isUrgent":false
        })).unwrap();
        input.planned_date = Some((day + chrono::Duration::days(i)).to_string());
        planned.push(f.db.save_task(input).unwrap().id);
    }
    let one = ro1b_grant(&f, "日期核对", &["RO-A"]);
    let two = ro1b_grant(&f, "趋势核对", &["RO-A"]);
    let observer = ro1_observer(&f);
    let before = ro1_database_with_tasks(&observer, 6);
    let files = ro1_files(&f).0;
    let mut c = open(&f, &one).await;
    for (step, start, end, tz) in [
        ("bad_leap", "2025-02-29", "2025-03-01", 480),
        ("inverted", "2024-03-01", "2024-02-29", 480),
        ("bad_offset", "2024-02-29", "2024-02-29", 841),
    ] {
        ro1b_reject(
            &mut c,
            step,
            "get_report_summary",
            json!({"startDate":start,"endDate":end,"timezoneOffsetMinutes":tz}),
            "invalid_arguments",
        )
        .await;
    }
    let leap = json!({"startDate":"2024-02-29","endDate":"2024-02-29","timezoneOffsetMinutes":480});
    let summary = read(&mut c, "get_report_summary", leap.clone()).await;
    sources(&mut c, leap, &summary, "handledTasks", &[b]).await;
    let planned_range = json!({"filters":{"plannedFrom":day.to_string(),
        "plannedTo":(day+chrono::Duration::days(1)).to_string()},"projection":["id"]});
    let plan = read(&mut c, "query_tasks", planned_range).await;
    assert_eq!(plan["items"], json!([{"id":planned[0]},{"id":planned[1]}]));
    let local = read(
        &mut c,
        "get_report_summary",
        json!({"startDate":"2025-03-02","endDate":"2025-03-02"}),
    )
    .await;
    let minutes = chrono::Local::now().offset().local_minus_utc() / 60;
    assert_eq!(local["timezoneOffsetMinutes"], minutes);
    let explicit = read(
        &mut c,
        "get_report_summary",
        json!({"startDate":"2025-03-02","endDate":"2025-03-02","timezoneOffsetMinutes":minutes}),
    )
    .await;
    assert_eq!(local["statistics"], explicit["statistics"]);
    c.eof().await;
    record(
        "ro3_dates",
        json!({"case":f.case,"leapId":b,"plan":plan["items"],"excluded":planned[2],"runnerMinutes":minutes}),
    );

    let mut c = open(&f, &two).await;
    for (days, end, unit, bucket) in [
        (62, "2025-03-03", "day", "2025-03-02"),
        (63, "2025-03-04", "week", "2025-02-24"),
    ] {
        let r = json!({"startDate":"2025-01-01","endDate":end,"timezoneOffsetMinutes":0});
        let data = read(&mut c, "get_report_summary", r).await;
        let stats = &data["statistics"];
        assert_eq!(stats["trendGranularity"], unit);
        assert_eq!(stats["trend"].as_array().unwrap().len(), 1);
        assert_eq!(stats["trend"][0]["periodStart"], bucket);
        assert_eq!(stats["trend"][0]["handledTasks"], 1);
        record(
            "ro3_trend",
            json!({"case":f.case,"days":days,"unit":unit,"bucket":bucket}),
        );
    }
    let civil =
        f.db.statistics_scoped(
            "2025-03-09T05:00:00Z".into(),
            "2025-03-10T04:00:00Z".into(),
            -300,
            ro1b_scope(&["RO-A"]),
        )
        .unwrap();
    assert_eq!(
        (civil.summary.handled_tasks, civil.summary.completed),
        (1, 1)
    );
    for (tz, ids) in [(-300, [b, d]), (-240, [a, b])] {
        let r = json!({"startDate":"2025-03-09","endDate":"2025-03-09","timezoneOffsetMinutes":tz});
        let data = read(&mut c, "get_report_summary", r.clone()).await;
        let rows = sources(&mut c, r, &data, "handledTasks", &ids).await;
        let observed: Vec<_> = rows
            .iter()
            .map(|row| row["taskId"].as_i64().unwrap())
            .collect();
        record(
            "ro3_fixed_offset",
            json!({"case":f.case,"minutes":tz,"civilIds":[b],"fixedIds":observed,
            "range":data["statistics"]["range"],"matchesCivil":observed==[b]}),
        );
    }
    c.eof().await;
    assert!(ro1_database_with_tasks(&observer, 6) == before && ro1_files(&f).0 == files);
    record("ro3_preserved", json!({"case":f.case,"tasks":6}));
}
