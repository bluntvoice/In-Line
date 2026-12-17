//! RO2: synthetic hosted-Windows observations, never a real client configuration.
//! The page checks here are an independent consumer, not part of the shipping client.
use super::*;
use std::collections::HashSet;

const DEFERRED: [&str; 5] = [
    "waiting_materials",
    "waiting_confirmation",
    "waiting_counterparty_confirmation",
    "paused",
    "processed",
];

fn task(title: &str, status: &str, department: &str) -> TaskInput {
    serde_json::from_value(json!({
        "title":title,"department":department,"departments":[department],
        "contact":"合成联系人","contacts":["合成联系人"],"taskType":"T",
        "details":"","internalNotes":"","status":status,"priority":"normal",
        "workload":"standard","isUrgent":false
    }))
    .unwrap()
}

fn args(filters: Value, limit: usize) -> Value {
    json!({"filters":filters,"projection":["id","permanentNumber","title","status"],"limit":limit})
}

// Validate the entire page before committing any progress. The oracle comes
// from the fixture's inserts, never from the pages being checked.
fn accept(
    first: &Value,
    page: &Value,
    expected: &[i64],
    offset: usize,
    limit: usize,
    cursors: &mut HashSet<String>,
) -> Result<usize, &'static str> {
    for key in [
        "snapshotId",
        "dataVersion",
        "authorizationRevision",
        "coverage",
    ] {
        if first["meta"][key].is_null() || first["meta"][key] != page["meta"][key] {
            return Err("basis");
        }
    }
    if page["limit"] != limit || page["projection"] != first["projection"] {
        return Err("shape");
    }
    if page["total"] != expected.len() {
        return Err("total");
    }
    if page["offset"] != offset {
        return Err("offset");
    }
    let rows = page["items"].as_array().ok_or("items")?;
    let end = offset + rows.len();
    if rows.is_empty() && offset < expected.len() {
        return Err("no_progress");
    }
    if end != (offset + limit).min(expected.len()) {
        return Err("length");
    }
    if !rows
        .iter()
        .map(|r| r["id"].as_i64())
        .eq(expected[offset..end].iter().copied().map(Some))
    {
        return Err("ids");
    }
    if page["hasMore"] != (end < expected.len()) {
        return Err("termination");
    }
    if end == expected.len() {
        if page.get("nextCursor") != Some(&Value::Null) {
            return Err("terminal_cursor");
        }
    } else {
        let next = page["nextCursor"]
            .as_str()
            .filter(|x| !x.is_empty())
            .ok_or("missing_cursor")?;
        if !cursors.insert(next.to_owned()) {
            return Err("cycle");
        }
    }
    Ok(end)
}

async fn collect(
    c: &mut Connection,
    filters: Value,
    expected: &[i64],
    limit: usize,
    revision: u64,
) {
    let mut request = args(filters, limit);
    let first = ok(c.call("query_tasks", request.clone()).await);
    assert_eq!(first["meta"]["authorizationRevision"], revision);
    assert_eq!(
        first["meta"]["coverage"]["scope"],
        json!(ro1b_scope(&["RO-A"]))
    );
    assert!(
        first["meta"]["snapshotId"].is_string() && first["projection"] == request["projection"]
    );
    let mut page = first.clone();
    let mut offset = 0;
    let mut cursors = HashSet::new();
    loop {
        let end = accept(&first, &page, expected, offset, limit, &mut cursors).unwrap();
        let ids: Vec<_> = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect();
        record(
            "ro2_page",
            json!({"case":c.case,"pid":c.child.id(),"limit":limit,
            "offset":offset,"total":page["total"],"ids":ids,
            "metaComplete":page["meta"]["complete"],"history":page["meta"]["historicalCompleteness"],
            "hasMore":page["hasMore"],"cursorPresent":page["nextCursor"].is_string(),"accepted":end}),
        );
        if end == expected.len() {
            break;
        }
        offset = end;
        request["cursor"] = page["nextCursor"].clone();
        page = ok(c.call("query_tasks", request.clone()).await);
    }
}

#[tokio::test]
async fn ro2_boundary_sizes_and_snapshot_cap() {
    if !ro1c_hosted() {
        return;
    }
    let f = Fixture::new("RO2-boundary");
    let small = ro1b_grant(&f, "短页对照", &["RO-A"]);
    let large = ro1b_grant(&f, "长页对照", &["RO-A"]);
    let revision = f.security.view().unwrap().revision;
    let mut ids = Vec::new();
    // Each tag belongs to the first N tasks only. Use identical filters at
    // both limits to stay within four distinct snapshots per client.
    let sizes = [0usize, 1, 99, 100, 101, 200, 201];
    for i in 1..=201 {
        let mut title = format!("核对资料第{i}项");
        for n in sizes {
            if i <= n {
                title.push_str(&format!("〔{n}〕"));
            }
        }
        ids.push(
            f.db.save_task(task(&title, "waiting_materials", "RO-A"))
                .unwrap()
                .id,
        );
    }
    assert!(ids.windows(2).all(|w| w[0] < w[1]));
    let observer = ro1_observer(&f);
    let before = ro1_database_with_tasks(&observer, 201);
    let files = ro1_files(&f).0;
    for (credentials, group) in [(&small, &sizes[..4]), (&large, &sizes[4..])] {
        let mut c = Connection::open(&f, Some(credentials)).await;
        ro1_identity(&mut c, credentials, revision).await;
        for &n in group {
            let filters = json!({"text":format!("〔{n}〕"),"statuses":["waiting_materials"]});
            for limit in [100, 17] {
                collect(&mut c, filters.clone(), &ids[..n], limit, revision).await;
            }
        }
        if group.len() == 4 {
            ro1b_reject(
                &mut c,
                "fifth_snapshot",
                "query_tasks",
                args(json!({}), 100),
                "resource_limit",
            )
            .await;
            let again = ok(c
                .call(
                    "query_tasks",
                    args(
                        json!({"text":"〔100〕","statuses":["waiting_materials"]}),
                        100,
                    ),
                )
                .await);
            assert_eq!(again["total"], 100);
            record(
                "ro2_cap",
                json!({"case":f.case,"pid":c.child.id(),"active":4,"reusedAfterRejection":true}),
            );
        }
        c.eof().await;
    }
    assert!(ro1_database_with_tasks(&observer, 201) == before && ro1_files(&f).0 == files);
    record(
        "ro2_preserved",
        json!({"case":f.case,"tasks":201,"revision":revision}),
    );
}

#[tokio::test]
async fn ro2_deferred_163_and_interrupted_collection() {
    if !ro1c_hosted() {
        return;
    }
    let f = Fixture::new("RO2-deferred");
    let owner = ro1b_grant(&f, "暂缓事项整理", &["RO-A"]);
    let revision = f.security.view().unwrap().revision;
    let mut expected = Vec::new();
    let mut numbers = Vec::new();
    for i in 1..=163 {
        let title = if i == 1 || i == 101 {
            "合同复核".to_owned()
        } else {
            format!("材料复核第{i}项")
        };
        let status = DEFERRED[(i - 1) % DEFERRED.len()];
        if i == 1 || i == 101 {
            f.db.save_task(task(&title, status, "RO-B")).unwrap();
        }
        let saved = f.db.save_task(task(&title, status, "RO-A")).unwrap();
        expected.push(saved.id);
        numbers.push(saved.permanent_number);
    }
    assert!(expected.windows(2).all(|w| w[0] < w[1]));
    assert_ne!(numbers[0], numbers[100]);
    let observer = ro1_observer(&f);
    let before = ro1_database_with_tasks(&observer, 165);
    let files = ro1_files(&f).0;
    let mut c = Connection::open(&f, Some(&owner)).await;
    ro1_identity(&mut c, &owner, revision).await;
    let filters = json!({"statuses":DEFERRED,"archive":"active","scheduled":false});
    for n in [100, 17] {
        collect(&mut c, filters.clone(), &expected, n, revision).await;
    }
    let mut waiting = filters.clone();
    waiting["statuses"] = json!(["waiting_confirmation"]);
    let subset = ok(c.call("query_tasks", args(waiting, 100)).await);
    let actual: Vec<_> = subset["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_i64().unwrap())
        .collect();
    assert_eq!(
        actual,
        expected
            .iter()
            .skip(1)
            .step_by(5)
            .copied()
            .collect::<Vec<_>>()
    );
    assert_eq!(subset["total"], 33);
    record(
        "ro2_waiting",
        json!({"case":f.case,"status":"waiting_confirmation","ids":actual}),
    );
    let mut scoped = filters.clone();
    scoped["text"] = json!("合同复核");
    let names = ok(c.call("query_tasks", args(scoped, 100)).await);
    assert_eq!(names["total"], 2);
    for (slot, index) in [(0usize, 0usize), (1, 100)] {
        let item = &names["items"][slot];
        assert!(
            item["id"] == expected[index]
                && item["permanentNumber"] == numbers[index]
                && item["title"] == "合同复核"
        );
    }
    record(
        "ro2_names",
        json!({"case":f.case,"matches":2,"distinctNumbers":true,"excluded":2}),
    );

    let mut request = args(filters, 100);
    let first = ok(c.call("query_tasks", request.clone()).await);
    let mut seen = HashSet::new();
    let offset = accept(&first, &first, &expected, 0, 100, &mut seen).unwrap();
    assert_eq!(offset, 100);
    assert!(first["meta"]["complete"] == true && first["hasMore"] == true);
    // A snapshot without a cursor replays page one. Only the cursor advances.
    request["snapshot"] = first["meta"]["snapshotId"].clone();
    let replay = ok(c.call("query_tasks", request.clone()).await);
    assert!(replay["items"] == first["items"]);
    assert_eq!(
        accept(&first, &replay, &expected, offset, 100, &mut seen),
        Err("offset")
    );
    record(
        "ro2_replay",
        json!({"case":f.case,"accepted":offset,"unread":expected.len()-offset,
        "metaComplete":first["meta"]["complete"],"hasMore":first["hasMore"]}),
    );
    request["cursor"] = first["nextCursor"].clone();
    let last = ok(c.call("query_tasks", request).await);
    let mut broken = last.clone();
    broken["items"][0]["id"] = first["items"][0]["id"].clone();
    assert_eq!(
        accept(&first, &broken, &expected, offset, 100, &mut seen),
        Err("ids")
    );
    for (field, value, reason) in [
        ("offset", json!(101), "offset"),
        ("total", json!(162), "total"),
        ("items", json!([]), "no_progress"),
        ("hasMore", json!(true), "termination"),
        ("nextCursor", first["nextCursor"].clone(), "terminal_cursor"),
    ] {
        let mut changed = last.clone();
        changed[field] = value;
        assert_eq!(
            accept(&first, &changed, &expected, offset, 100, &mut seen),
            Err(reason)
        );
    }
    let mut early = first.clone();
    early["hasMore"] = json!(false);
    early["nextCursor"] = Value::Null;
    assert_eq!(
        accept(&first, &early, &expected, 0, 100, &mut HashSet::new()),
        Err("termination")
    );
    let mut lost = first.clone();
    lost["nextCursor"] = Value::Null;
    assert_eq!(
        accept(&first, &lost, &expected, 0, 100, &mut HashSet::new()),
        Err("missing_cursor")
    );
    let mut drift = last.clone();
    drift["meta"]["snapshotId"] = Value::Null;
    assert_eq!(
        accept(&first, &drift, &expected, offset, 100, &mut seen),
        Err("basis")
    );
    assert_eq!(
        accept(&first, &first, &expected, 0, 100, &mut seen),
        Err("cycle")
    );
    assert_eq!(
        accept(&first, &last, &expected, offset, 100, &mut seen),
        Ok(163)
    );
    record(
        "ro2_anomalies",
        json!({"case":f.case,"layer":"test_consumer","rejected":10,
        "beforeValidTail":offset,"afterValidTail":163}),
    );
    c.eof().await;
    assert!(ro1_database_with_tasks(&observer, 165) == before && ro1_files(&f).0 == files);
    record(
        "ro2_preserved",
        json!({"case":f.case,"tasks":165,"revision":revision}),
    );
}

#[tokio::test]
async fn ro2_edit_between_pages_and_invalid_continuations() {
    if !ro1c_hosted() {
        return;
    }
    let f = Fixture::new("RO2-edit");
    let a = f.seed("复核申请", "RO-A");
    let b = f.seed("旧的材料清单", "RO-A");
    f.seed("外部事项", "RO-B");
    let owner = ro1b_grant(&f, "原连接", &["RO-A"]);
    let control = ro1b_grant(&f, "其他身份", &["RO-A"]);
    let revision = f.security.view().unwrap().revision;
    let mut c = Connection::open(&f, Some(&owner)).await;
    ro1_identity(&mut c, &owner, revision).await;
    let base = args(json!({"statuses":["pending"]}), 1);
    let first = ok(c.call("query_tasks", base.clone()).await);
    assert!(first["total"] == 2 && first["items"][0]["id"] == a && first["nextCursor"].is_string());
    let mut next = base.clone();
    next["cursor"] = first["nextCursor"].clone();
    let observer = ro1_observer(&f);
    let before = ro1_database(&observer);
    let files = ro1_files(&f).0;
    for (field, value) in [
        ("limit", json!(2)),
        ("filters", json!({})),
        ("projection", json!(["id"])),
    ] {
        let mut drift = next.clone();
        drift[field] = value;
        ro1b_reject(&mut c, field, "query_tasks", drift, "cursor_invalid").await;
    }
    let mut other = Connection::open(&f, Some(&control)).await;
    ro1_identity(&mut other, &control, revision).await;
    ro1b_reject(
        &mut other,
        "other_identity",
        "query_tasks",
        next.clone(),
        "cursor_invalid",
    )
    .await;
    other.eof().await;
    assert!(ro1_database(&observer) == before && ro1_files(&f).0 == files);

    // These two synthetic edits use the desktop database API, never an MCP write.
    let mut edit = task("更新的材料清单", "pending", "RO-A");
    edit.id = Some(b);
    f.db.save_task(edit).unwrap();
    let edited = ro1_database(&observer);
    assert_ne!(edited.0, before.0);
    let frozen = ok(c.call("query_tasks", next.clone()).await);
    assert!(frozen["items"][0]["id"] == b && frozen["items"][0]["title"] == "旧的材料清单");
    assert!(
        frozen["meta"]["snapshotId"] == first["meta"]["snapshotId"]
            && frozen["meta"]["dataVersion"] == first["meta"]["dataVersion"]
    );
    let fresh = ok(c
        .call("query_tasks", args(base["filters"].clone(), 100))
        .await);
    assert!(
        fresh["total"] == 2
            && fresh["items"][1]["id"] == b
            && fresh["items"][1]["title"] == "更新的材料清单"
            && fresh["meta"]["snapshotId"] != first["meta"]["snapshotId"]
            && fresh["meta"]["dataVersion"] != first["meta"]["dataVersion"]
    );
    assert!(ro1_database(&observer) == edited);
    let mut moved = task("移出授权范围", "pending", "RO-B");
    moved.id = Some(b);
    f.db.save_task(moved).unwrap();
    let final_state = ro1_database(&observer);
    assert_ne!(final_state.0, edited.0);
    ro1b_reject(
        &mut c,
        "outside_after_edit",
        "query_tasks",
        next,
        "snapshot_invalid",
    )
    .await;
    let current = ok(c.call("query_tasks", base).await);
    assert!(current["total"] == 1 && current["items"][0]["id"] == a && current["hasMore"] == false);
    c.eof().await;
    assert!(ro1_database(&observer) == final_state && ro1_files(&f).0 == files);
    record(
        "ro2_edit",
        json!({"case":f.case,"revision":revision,"oldPageFrozen":true,
        "newQueryUpdated":true,"afterMove":1,"expectedFixtureEdits":2,"preservedBetweenEdits":true}),
    );
}

#[tokio::test]
async fn ro2_pending_priority_union_and_deadline_boundary() {
    if !ro1c_hosted() {
        return;
    }
    let f = Fixture::new("RO2-priority");
    let owner = ro1b_grant(&f, "待办核对", &["RO-A"]);
    let revision = f.security.view().unwrap().revision;
    // Keep all synthetic deadlines after the real join date. Evaluate due
    // dates at a fixed +08:00 instant for this run, without changing any clock.
    let day = chrono::Utc::now().date_naive() + chrono::Duration::days(3);
    let cutoff = format!("{day}T12:00:00+08:00");
    let mut ids = Vec::new();
    for n in 1..=8 {
        let mut input = task(&format!("待核对合同第{n}项"), "pending", "RO-A");
        if n <= 3 {
            input.is_urgent = true;
            input.urgent_requester = "合成申请人".into();
            input.urgent_reason = "合成截止时间核对".into();
        }
        input.requested_deadline = match n {
            1 | 2 | 4 | 5 | 6 => Some(format!("{day}T11:59:59+08:00")),
            3 => Some(cutoff.clone()),
            7 => Some(format!("{day}T12:00:01+08:00")),
            _ => None,
        };
        ids.push(f.db.save_task(input).unwrap().id);
    }
    let mut future = task("计划核对", "pending", "RO-A");
    future.planned_date = Some(day.to_string());
    let scheduled = f.db.save_task(future).unwrap();
    assert!(scheduled.is_scheduled);
    let archived =
        f.db.save_task(task("归档对照", "archived", "RO-A"))
            .unwrap();
    let removed = f.seed("回收站对照", "RO-A");
    f.db.soft_delete(removed).unwrap();
    let observer = ro1_observer(&f);
    let before = ro1_database_with_tasks(&observer, 11);
    let files = ro1_files(&f).0;
    let mut c = Connection::open(&f, Some(&owner)).await;
    ro1_identity(&mut c, &owner, revision).await;
    let base = json!({"statuses":["pending"],"archive":"active","scheduled":false});
    let mut urgent = base.clone();
    urgent["urgent"] = json!(true);
    let mut overdue = base.clone();
    overdue["deadlineTo"] = json!(cutoff);
    let mut both = overdue.clone();
    both["urgent"] = json!(true);
    let mut sets = Vec::new();
    for (filter, expected) in [
        (base, ids.clone()),
        (urgent, ids[..3].to_vec()),
        (overdue, vec![ids[0], ids[1], ids[3], ids[4], ids[5]]),
        (both, ids[..2].to_vec()),
    ] {
        let page = ok(c.call("query_tasks", args(filter, 100)).await);
        assert!(
            page["total"] == expected.len()
                && page["hasMore"] == false
                && page["nextCursor"].is_null()
        );
        let actual: Vec<_> = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect();
        assert_eq!(actual, expected);
        assert!(
            !actual.contains(&scheduled.id)
                && !actual.contains(&removed)
                && !actual.contains(&archived.id)
        );
        let group = ["pending", "urgent", "overdue", "both"][sets.len()];
        record(
            "ro2_bucket",
            json!({"case":f.case,"group":group,"ids":actual}),
        );
        sets.push(actual.into_iter().collect::<HashSet<_>>());
    }
    assert_eq!(
        sets[1]
            .intersection(&sets[2])
            .copied()
            .collect::<HashSet<_>>(),
        sets[3]
    );
    assert_eq!(sets[1].union(&sets[2]).count(), 6);
    ro1b_reject(
        &mut c,
        "trash_requires_full",
        "query_tasks",
        args(json!({"includeTrash":true}), 100),
        "forbidden",
    )
    .await;
    c.eof().await;
    assert!(ro1_database_with_tasks(&observer, 11) == before && ro1_files(&f).0 == files);
    record(
        "ro2_priority",
        json!({"case":f.case,"cutoff":cutoff,"pending":8,"urgent":3,
        "overdue":5,"both":2,"union":6,"equalExcluded":true,"preserved":true}),
    );
}

#[tokio::test]
async fn ro2_tools_list_and_cursor_progress() {
    if !ro1c_hosted() {
        return;
    }
    let f = Fixture::new("RO2B-progress");
    let owner = ro1b_grant(&f, "分页核对", &["RO-A"]);
    let revision = f.security.view().unwrap().revision;
    let ids = ["复核附件", "确认清单", "补充记录", "归纳进度"].map(|title| f.seed(title, "RO-A"));
    let observer = ro1_observer(&f);
    let before = ro1_database_with_tasks(&observer, 4);
    let files = ro1_files(&f).0;
    let mut c = Connection::open(&f, Some(&owner)).await;
    ro1_identity(&mut c, &owner, revision).await;

    // The v1 schema check deliberately excludes natural-language descriptions.
    let list = c.request("tools/list", json!({})).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    let tool = tools.iter().find(|t| t["name"] == "query_tasks").unwrap();
    let description = tool["description"].as_str().unwrap();
    for rule in [
        "hasMore=true",
        "nextCursor 作为 cursor",
        "单传 snapshot 重读首页",
        "meta.complete 不代表读完",
        "hasMore=false",
        "唯一事项 ID 数等于 total",
        "丢弃旧页从头重查一次",
    ] {
        assert!(description.contains(rule), "missing paging rule: {rule}");
    }
    record(
        "ro2b_description",
        json!({"case":f.case,"tools":tools.len(),"descriptionSha256":format!("{:x}",Sha256::digest(description.as_bytes()))}),
    );

    let base = args(json!({"statuses":["pending"]}), 2);
    let first = ok(c.call("query_tasks", base.clone()).await);
    let mut seen = HashSet::new();
    let offset = accept(&first, &first, &ids, 0, 2, &mut seen).unwrap();
    assert_eq!(offset, 2);
    assert_eq!(first["meta"]["authorizationRevision"], revision);
    assert_eq!(first["meta"]["complete"], true);
    assert_eq!(first["meta"]["historicalCompleteness"], "unknown");
    assert!(!first["meta"]["knownGaps"].as_array().unwrap().is_empty());
    c.eof().await;

    // A new transport with the same identity still talks to the original host.
    let mut c = Connection::open(&f, Some(&owner)).await;
    ro1_identity(&mut c, &owner, revision).await;
    let mut replay_request = base.clone();
    replay_request["snapshot"] = first["meta"]["snapshotId"].clone();
    let replay = ok(c.call("query_tasks", replay_request).await);
    assert!(replay["items"] == first["items"] && replay["offset"] == 0);
    assert_eq!(
        accept(&first, &replay, &ids, offset, 2, &mut seen),
        Err("offset")
    );

    let mut next = base;
    next["cursor"] = first["nextCursor"].clone();
    let last = ok(c.call("query_tasks", next).await);
    let end = accept(&first, &last, &ids, offset, 2, &mut seen).unwrap();
    assert_eq!(end, ids.len());
    c.eof().await;
    assert!(ro1_database_with_tasks(&observer, 4) == before && ro1_files(&f).0 == files);
    record(
        "ro2b_progress",
        json!({"case":f.case,"total":first["total"],"first":first["items"].as_array().unwrap().len(),
        "firstComplete":first["meta"]["complete"],"firstMore":first["hasMore"],
        "history":first["meta"]["historicalCompleteness"],"replayOffset":replay["offset"],
        "afterReplay":offset,"lastOffset":last["offset"],"lastMore":last["hasMore"],
        "terminalNull":last["nextCursor"].is_null(),"accepted":end,"preserved":true}),
    );
}
