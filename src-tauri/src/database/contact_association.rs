use super::{display_error, parse_contacts};
use chrono::DateTime;
use rusqlite::{params, Connection};
use std::collections::{BTreeMap, BTreeSet};

const SAMPLE_LIMIT: usize = 10;
const MIN_MATCHES: usize = 5;
const RECENT_SAMPLES: &str = "
    SELECT samples.task_id, tasks.department
    FROM f4_task_samples AS samples
    CROSS JOIN tasks ON tasks.id = samples.task_id
    WHERE samples.contact = ?1
    ORDER BY samples.created_seconds DESC, samples.created_nanos DESC, samples.task_id DESC
    LIMIT ?2";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Sample {
    pub task_id: i64,
    pub departments: Vec<String>,
}

pub(super) fn single_contact(stored: &str) -> Option<String> {
    let mut contacts = parse_contacts(stored);
    (contacts.len() == 1).then(|| contacts.remove(0))
}

pub(super) fn creation_order(stored: &str) -> (Option<i64>, u32) {
    DateTime::parse_from_rfc3339(stored)
        .map(|value| (Some(value.timestamp()), value.timestamp_subsec_nanos()))
        .unwrap_or((None, 0))
}

pub(super) fn recent_samples(
    connection: &Connection,
    contact: &str,
) -> Result<Vec<Sample>, String> {
    let mut statement = connection
        .prepare_cached(RECENT_SAMPLES)
        .map_err(display_error)?;
    let rows = statement
        .query_map(params![contact, SAMPLE_LIMIT], |row| {
            let stored: String = row.get(1)?;
            Ok(Sample {
                task_id: row.get(0)?,
                departments: parse_contacts(&stored),
            })
        })
        .map_err(display_error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(display_error)
}

pub(super) fn option_is_active(
    connection: &Connection,
    kind: &str,
    name: &str,
) -> Result<bool, String> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM master_values WHERE kind=?1 AND name=?2 AND is_active=1)",
            params![kind, name],
            |row| row.get(0),
        )
        .map_err(display_error)
}

pub(super) fn meets_threshold(matches: usize, samples: usize) -> bool {
    matches >= MIN_MATCHES && matches * 5 >= samples * 4
}

pub(super) fn associate(samples: &[Sample], allowed: impl Fn(&str) -> bool) -> Vec<String> {
    let mut combinations = BTreeMap::new();
    let mut departments = BTreeMap::new();
    for sample in samples {
        let names: BTreeSet<&str> = sample.departments.iter().map(String::as_str).collect();
        for name in &names {
            *departments.entry(*name).or_insert(0) += 1;
        }
        if !names.is_empty() {
            *combinations.entry(names).or_insert(0) += 1;
        }
    }
    let count = samples.len();
    if let Some((names, _)) = combinations
        .into_iter()
        .find(|(_, matches)| meets_threshold(*matches, count))
    {
        return names
            .into_iter()
            .filter(|name| allowed(name))
            .map(str::to_owned)
            .collect();
    }
    departments
        .into_iter()
        .filter(|(name, matches)| meets_threshold(*matches, count) && allowed(name))
        .map(|(name, _)| name.to_owned())
        .collect()
}

pub(super) fn combine(suggestions: impl IntoIterator<Item = Vec<String>>) -> Vec<String> {
    suggestions
        .into_iter()
        .flatten()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTACT: &str = "张三";
    const SEA: &str = "海运业务部";
    const AIR: &str = "空运业务部";
    const RISK: &str = "风控部";

    fn samples(rows: &[&[&str]]) -> Vec<Sample> {
        rows.iter()
            .enumerate()
            .map(|(index, names)| Sample {
                task_id: index as i64,
                departments: names.iter().map(|name| name.to_string()).collect(),
            })
            .collect()
    }

    #[test]
    fn f4_threshold_is_exact_for_every_window_size() {
        let minimum = [
            None,
            None,
            None,
            None,
            None,
            Some(5),
            Some(5),
            Some(6),
            Some(7),
            Some(8),
            Some(8),
        ];
        for (count, expected) in minimum.into_iter().enumerate() {
            let actual = (0..=count).find(|matches| meets_threshold(*matches, count));
            assert_eq!(actual, expected, "有效样本数 {count}");
        }
    }

    #[test]
    fn f4_complete_combination_is_preferred_and_order_does_not_matter() {
        let records = samples(&[
            &[SEA, AIR],
            &[AIR, SEA, SEA],
            &[SEA, AIR],
            &[AIR, SEA],
            &[SEA, AIR],
            &[SEA, AIR, RISK],
        ]);
        assert_eq!(associate(&records, |_| true), [SEA, AIR]);
        assert_eq!(associate(&records, |name| name != SEA), [AIR]);
    }

    #[test]
    fn f4_each_department_can_qualify_in_the_same_denominator() {
        let records = samples(&[
            &[SEA, AIR],
            &[AIR, RISK, SEA],
            &[SEA, AIR],
            &[AIR, SEA],
            &[SEA],
            &[AIR],
        ]);
        assert_eq!(associate(&records, |_| true), [SEA, AIR]);
        assert_eq!(associate(&records, |name| name != AIR), [SEA]);
        assert_eq!(
            combine([
                vec![SEA.into(), AIR.into()],
                vec![],
                vec![SEA.into(), RISK.into()]
            ]),
            [SEA, AIR, RISK]
        );
    }

    #[test]
    fn f4_blank_and_newly_different_samples_reduce_the_match_rate() {
        let mut records = samples(&[&[SEA][..]; 5]);
        assert_eq!(associate(&records, |_| true), [SEA]);
        records.extend(samples(&[&[], &[AIR]]));
        assert!(associate(&records, |_| true).is_empty());
    }

    fn indexed_fixture() -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "
            CREATE TABLE tasks(id INTEGER PRIMARY KEY, contact TEXT NOT NULL,
                department TEXT NOT NULL, created_at TEXT NOT NULL, deleted_at TEXT);
            CREATE TABLE master_values(kind TEXT NOT NULL, name TEXT NOT NULL,
                is_active INTEGER NOT NULL, PRIMARY KEY(kind, name));
            CREATE TABLE f4_task_samples(
                task_id INTEGER PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
                contact TEXT NOT NULL, created_seconds INTEGER, created_nanos INTEGER NOT NULL);
            CREATE INDEX f4_recent_by_contact ON f4_task_samples(
                contact, created_seconds DESC, created_nanos DESC, task_id DESC);
        ",
            )
            .unwrap();
        connection
    }

    // The fixture projects only qualifying rows. The production lifecycle projection
    // is installed with the v16 migration in the next stage.
    fn write_fixture(
        connection: &Connection,
        id: i64,
        contact: &str,
        department: &str,
        created: &str,
        deleted: bool,
    ) {
        connection
            .execute(
                "INSERT INTO tasks VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET contact=excluded.contact, department=excluded.department,
                 deleted_at=excluded.deleted_at",
                params![id, contact, department, created, deleted.then_some(created)],
            )
            .unwrap();
        connection
            .execute("DELETE FROM f4_task_samples WHERE task_id=?1", [id])
            .unwrap();
        let original: String = connection
            .query_row("SELECT created_at FROM tasks WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .unwrap();
        if let Some(name) = single_contact(contact).filter(|_| !deleted) {
            let (seconds, nanos) = creation_order(&original);
            connection
                .execute(
                    "INSERT INTO f4_task_samples VALUES(?1, ?2, ?3, ?4)",
                    params![id, name, seconds, nanos],
                )
                .unwrap();
        }
    }

    #[test]
    fn f4_index_orders_actual_creation_and_limits_only_eligible_samples() {
        let db = indexed_fixture();
        for id in 1..=12 {
            write_fixture(
                &db,
                id,
                CONTACT,
                if id <= 4 { AIR } else { SEA },
                "2026-11-26T20:00:00+08:00",
                false,
            );
        }
        write_fixture(
            &db,
            13,
            "[\"张三\",\"李四\"]",
            AIR,
            "2026-11-27T12:00:00Z",
            false,
        );
        write_fixture(&db, 14, CONTACT, AIR, "2026-11-27T12:00:00Z", true);
        write_fixture(&db, 15, CONTACT, AIR, "2026-11-26T11:59:59Z", false);
        write_fixture(
            &db,
            16,
            "[\" 张三 \",\"张三\"]",
            SEA,
            "2026-11-26T12:00:00.000000001Z",
            false,
        );
        write_fixture(&db, 17, CONTACT, AIR, "不能解析", false);
        let latest = recent_samples(&db, CONTACT).unwrap();
        assert_eq!(
            latest.iter().map(|row| row.task_id).collect::<Vec<_>>(),
            [16, 12, 11, 10, 9, 8, 7, 6, 5, 4]
        );
        assert_eq!(associate(&latest, |_| true), [SEA]);
        assert!(recent_samples(&db, "李四").unwrap().is_empty());

        write_fixture(&db, 1, CONTACT, SEA, "2026-12-01T00:00:00Z", false);
        assert_eq!(recent_samples(&db, CONTACT).unwrap(), latest);
        write_fixture(&db, 16, CONTACT, AIR, "2026-12-01T00:00:00Z", false);
        write_fixture(&db, 12, CONTACT, AIR, "2026-12-01T00:00:00Z", false);
        assert!(associate(&recent_samples(&db, CONTACT).unwrap(), |_| true).is_empty());
        write_fixture(
            &db,
            11,
            "[\"张三\",\"李四\"]",
            AIR,
            "2026-12-01T00:00:00Z",
            false,
        );
        let after = recent_samples(&db, CONTACT).unwrap();
        assert_eq!(after.len(), 10);
        assert!(after.iter().all(|row| row.task_id != 11));
    }

    #[test]
    fn f4_availability_uses_active_exact_name_options() {
        let db = indexed_fixture();
        for (kind, name, active) in [
            ("contact", CONTACT, true),
            ("department", SEA, false),
            ("department", AIR, true),
        ] {
            db.execute(
                "INSERT INTO master_values VALUES(?1, ?2, ?3)",
                params![kind, name, active],
            )
            .unwrap();
        }
        assert!(option_is_active(&db, "contact", CONTACT).unwrap());
        assert!(!option_is_active(&db, "contact", "张三丰").unwrap());
        let records = samples(&[&[SEA, AIR][..]; 5]);
        assert_eq!(
            associate(&records, |name| option_is_active(&db, "department", name)
                .unwrap()),
            [AIR]
        );
        db.execute(
            "UPDATE master_values SET is_active=0 WHERE kind='contact' AND name=?1",
            [CONTACT],
        )
        .unwrap();
        assert!(!option_is_active(&db, "contact", CONTACT).unwrap());
    }

    #[test]
    fn f4_index_uses_a_bounded_range_in_large_unrelated_history() {
        let db = indexed_fixture();
        db.execute_batch(
            "
            WITH RECURSIVE n(id) AS (VALUES(1) UNION ALL SELECT id+1 FROM n WHERE id<100000)
            INSERT INTO tasks SELECT id, '王五', '风控部', '2026-11-30T01:00:00Z', NULL FROM n;
            INSERT INTO f4_task_samples SELECT id, contact, id, 0 FROM tasks;
        ",
        )
        .unwrap();
        for id in 100001..=100012 {
            write_fixture(&db, id, CONTACT, SEA, "2026-11-30T02:00:00Z", false);
        }
        let plan = db
            .prepare(&format!("EXPLAIN QUERY PLAN {RECENT_SAMPLES}"))
            .unwrap()
            .query_map(params![CONTACT, SAMPLE_LIMIT], |row| {
                row.get::<_, String>(3)
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(plan
            .iter()
            .any(|step| step.contains("SEARCH samples USING COVERING INDEX f4_recent_by_contact")));
        assert!(plan
            .iter()
            .any(|step| step.contains("SEARCH tasks USING INTEGER PRIMARY KEY")));
        assert!(!plan
            .iter()
            .any(|step| step.contains("SCAN") || step.contains("TEMP B-TREE")));
        let mut query = db.prepare(RECENT_SAMPLES).unwrap();
        let rows = query
            .query_map(params![CONTACT, SAMPLE_LIMIT], |row| row.get::<_, i64>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(rows.len(), SAMPLE_LIMIT);
        let vm_steps = query.get_status(rusqlite::StatementStatus::VmStep);
        assert!(vm_steps < 256, "query used {vm_steps} SQLite VM steps");
        eprintln!("F4 indexed query used {vm_steps} SQLite VM steps");
        let started = std::time::Instant::now();
        for _ in 0..100 {
            assert_eq!(recent_samples(&db, CONTACT).unwrap().len(), SAMPLE_LIMIT);
        }
        eprintln!(
            "100 indexed F4 lookups over 100012 synthetic rows: {:?}",
            started.elapsed()
        );
    }
}
