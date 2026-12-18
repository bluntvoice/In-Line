use super::*;

fn recent(last: &BackupInfo, now: chrono::DateTime<Utc>) -> bool {
    chrono::DateTime::parse_from_rfc3339(&last.modified_at).is_ok_and(|t| {
        let age = now.signed_duration_since(t);
        (chrono::Duration::zero()..=chrono::Duration::seconds(300)).contains(&age)
    })
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackupOverview {
    pub backups: Vec<BackupInfo>,
    other_bytes: u64,
    other_files: usize,
    incomplete: bool,
    latest: Option<BackupInfo>,
}

impl Database {
    pub(crate) fn manual_backup(
        &self,
        confirm: impl FnOnce(&BackupInfo) -> bool,
    ) -> Result<Option<BackupInfo>, String> {
        if let Some(last) = self.latest_backup().filter(|file| recent(file, Utc::now())) {
            if !confirm(&last) {
                return Ok(None);
            }
        }
        self.create_backup("manual").map(Some)
    }

    // This best-effort inventory must never be used to choose files to delete.
    pub(crate) fn backup_overview(&self) -> BackupOverview {
        let mut scan = BackupOverview::default();
        let mut values = Vec::new();
        let mcp = self.backup_dir.join("mcp-created");
        for dir in [&self.backup_dir, &mcp] {
            if crate::mcp::platform::check_path(dir).is_err() {
                scan.incomplete = true;
                continue;
            }
            let entries = match fs::read_dir(dir) {
                Ok(entries) => entries,
                Err(e) if dir == &mcp && e.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {
                    scan.incomplete = true;
                    continue;
                }
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    scan.incomplete = true;
                    continue;
                };
                let path = entry.path();
                if path == mcp && entry.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    scan.incomplete = true;
                    continue;
                };
                if !regular_backup_file(&meta) {
                    scan.incomplete = true;
                    continue;
                }
                if !path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("db"))
                {
                    scan.other_bytes += meta.len();
                    scan.other_files += 1;
                    continue;
                }
                let Ok(modified) = meta.modified() else {
                    scan.incomplete = true;
                    continue;
                };
                values.push((
                    modified,
                    BackupInfo {
                        name: entry.file_name().to_string_lossy().into_owned(),
                        path: path.to_string_lossy().into_owned(),
                        size: meta.len(),
                        modified_at: chrono::DateTime::<Local>::from(modified).to_rfc3339(),
                    },
                ));
            }
        }
        values.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.name.cmp(&a.1.name)));
        scan.backups = values.into_iter().map(|(_, file)| file).collect();
        scan.latest = self.latest_backup();
        scan
    }
}

// Only the desktop writes this hint after VACUUM INTO succeeds. Never use it for
// recovery, pruning, or a path outside the ordinary backup directory.
#[derive(serde::Serialize, serde::Deserialize)]
struct Receipt {
    name: String,
    size: u64,
    modified: std::time::SystemTime,
    created: std::time::SystemTime,
}

impl Receipt {
    fn read_file(path: &Path) -> Option<Self> {
        crate::mcp::platform::check_path(path).ok()?;
        let meta = fs::symlink_metadata(path).ok()?;
        if !regular_backup_file(&meta) || meta.len() == 0 {
            return None;
        }
        Some(Self {
            name: path.file_name()?.to_str()?.to_owned(),
            size: meta.len(),
            modified: meta.modified().ok()?,
            created: meta.created().ok()?,
        })
    }

    fn ordinary_name(&self) -> bool {
        let Some(stem) = self
            .name
            .strip_prefix("InLine-backup-")
            .and_then(|x| x.strip_suffix(".db"))
        else {
            return false;
        };
        let Some(stamp) = stem.get(..15) else {
            return false;
        };
        if chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S").is_err() {
            return false;
        }
        let suffix = &stem[15..];
        ["-auto", "-manual"].iter().any(|kind| {
            suffix == *kind
                || suffix
                    .strip_prefix(*kind)
                    .and_then(|s| s.strip_prefix('-'))
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
    }
}

impl Database {
    fn receipt_path(&self) -> PathBuf {
        self.backup_dir.with_file_name("last-desktop-backup.json")
    }

    pub(super) fn note_backup(&self, info: &BackupInfo) {
        // Failure to persist optional metadata must not turn a successful backup into a failure.
        if self.write_receipt(info).is_none() {
            eprintln!("备份已生成，无法保存本地备份时间记录");
        }
    }

    fn write_receipt(&self, info: &BackupInfo) -> Option<()> {
        use std::io::Write;
        let receipt = Receipt::read_file(Path::new(&info.path))?;
        let path = self.receipt_path();
        crate::mcp::platform::check_path(&path).ok()?;
        let tmp = path.with_extension(format!(
            "{}.tmp",
            crate::mcp::platform::random_secret().ok()?
        ));
        let mut file = fs::File::create_new(&tmp).ok()?;
        let result = (|| -> Option<()> {
            file.write_all(&serde_json::to_vec(&receipt).ok()?).ok()?;
            file.sync_all().ok()?;
            drop(file);
            fs::rename(&tmp, path).ok()
        })();
        if result.is_none() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    fn latest_backup(&self) -> Option<BackupInfo> {
        use std::io::Read;
        let path = self.receipt_path();
        crate::mcp::platform::check_path(&path).ok()?;
        let meta = fs::symlink_metadata(&path).ok()?;
        if !regular_backup_file(&meta) || meta.len() > 4096 {
            return None;
        }
        let recorded: Receipt =
            serde_json::from_reader(fs::File::open(path).ok()?.take(4097)).ok()?;
        if !recorded.ordinary_name() {
            return None;
        }
        let path = self.backup_dir.join(&recorded.name);
        let current = Receipt::read_file(&path)?;
        if current.modified != recorded.modified
            || current.created != recorded.created
            || current.size != recorded.size
        {
            return None;
        }
        backup_info(&path).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        std::env::temp_dir().join(format!(
            "inline-ro4-{}",
            crate::mcp::platform::random_secret().unwrap()
        ))
    }

    #[test]
    fn ro4_recent_includes_300_seconds_but_not_future_or_invalid_timestamps() {
        let now = Utc::now();
        for (seconds, expected) in [
            (-1, false),
            (0, true),
            (299, true),
            (300, true),
            (301, false),
        ] {
            let file = BackupInfo {
                name: String::new(),
                path: String::new(),
                size: 1,
                modified_at: (now - chrono::Duration::seconds(seconds)).to_rfc3339(),
            };
            assert_eq!(recent(&file, now), expected);
            assert!(!recent(
                &BackupInfo {
                    modified_at: "invalid".into(),
                    ..file
                },
                now
            ));
        }
    }

    #[test]
    fn ro4_manual_choices_preserve_existing_copies() {
        for (choices, expected) in [([true, true], 3), ([false, true], 2), ([false, false], 1)] {
            let db = Database::open_root(root()).unwrap();
            let auto = db.backup_overview().latest.unwrap();
            assert!(auto.name.ends_with("-auto.db"));
            let initial = fs::read(&auto.path).unwrap();
            let mut prompts = 0;
            let mut bytes = auto.size;
            for choice in choices {
                let result = db
                    .manual_backup(|_| {
                        prompts += 1;
                        choice
                    })
                    .unwrap();
                assert_eq!(result.is_some(), choice);
                if let Some(backup) = result {
                    assert!(backup.name.contains("-manual"));
                    bytes += backup.size;
                }
            }
            let scan = db.backup_overview();
            assert_eq!(prompts, 2);
            assert_eq!(scan.backups.len(), expected);
            assert_eq!(scan.backups.iter().map(|b| b.size).sum::<u64>(), bytes);
            assert!(initial == fs::read(&auto.path).unwrap());
            assert!(!scan.incomplete);
            use std::io::Write;
            writeln!(
                std::io::stdout().lock(),
                "RO4 choices={choices:?} prompts={prompts} files={expected} bytes={bytes}"
            )
            .unwrap();
        }
    }

    #[test]
    fn ro4_mixed_inventory_only_counts_regular_files_and_flags_gaps() {
        let db = Database::open_at(root().join("inline.db")).unwrap();
        let dir = db.backup_directory();
        fs::create_dir(dir.join("mcp-created")).unwrap();
        for (name, len) in [
            ("InLine-backup-20261218-100000-manual.db", 11),
            ("InLine-backup-20261218-100000-auto.db", 12),
            ("InLine-backup-20261218-100000-before-restore.db", 13),
            ("InLine-backup-20261218-100000-before-migration.db", 14),
            ("mcp-created/manual-mcp-123.db", 15),
            ("unknown.db", 16),
            ("incomplete.db.tmp", 17),
            ("mcp-created/extra.tmp", 18),
        ] {
            fs::write(dir.join(name), vec![0u8; len]).unwrap();
        }
        let scan = db.backup_overview();
        assert!(!scan.incomplete);
        assert!(scan.latest.is_none());
        assert_eq!(scan.backups.len(), 6);
        assert_eq!(scan.backups.iter().map(|b| b.size).sum::<u64>(), 81);
        assert_eq!((scan.other_files, scan.other_bytes), (2, 35));
        fs::create_dir(dir.join("outside-scan")).unwrap();
        let partial = db.backup_overview();
        assert!(partial.incomplete);
        assert_eq!(partial.backups.len(), 6);
        assert!(db
            .manual_backup(|_| panic!("unverified files must not prompt"))
            .unwrap()
            .is_some());
    }

    #[test]
    fn ro4_two_handles_same_second_never_replace_a_completed_copy() {
        let path = root().join("inline.db");
        let first = Database::open_at(path.clone()).unwrap();
        let second = Database::open_at(path).unwrap();
        let initial = first
            .backup_dir
            .join("InLine-backup-20261218-100000-manual.db");
        let a = first.available_backup_path(initial.clone());
        let stale = second.available_backup_path(initial.clone());
        assert_eq!(a, stale);
        first.with_conn(|c| Database::vacuum_into(c, &a)).unwrap();
        first.note_backup(&backup_info(&a).unwrap());
        let original = fs::read(&a).unwrap();
        assert!(second
            .with_conn(|c| Database::vacuum_into(c, &stale))
            .is_err());
        assert!(second.manual_backup(|_| false).unwrap().is_none());
        let b = second.available_backup_path(initial);
        assert!(b.ends_with("InLine-backup-20261218-100000-manual-2.db"));
        second.with_conn(|c| Database::vacuum_into(c, &b)).unwrap();
        second.note_backup(&backup_info(&b).unwrap());
        assert_eq!(first.latest_backup().unwrap().path, b.to_string_lossy());
        assert!(fs::read(&a).unwrap() == original);
        assert_eq!(first.list_backups().unwrap().len(), 2);
    }

    #[test]
    fn ro4_restart_rechecks_receipt_and_does_not_trust_modified_backup() {
        let dir = root();
        let original = Database::open_root(dir.clone()).unwrap();
        let manual = original.manual_backup(|_| true).unwrap().unwrap();
        drop(original);
        let reopened = Database::open_root(dir.clone()).unwrap();
        assert_eq!(reopened.latest_backup().unwrap().name, manual.name);
        assert!(reopened.manual_backup(|_| false).unwrap().is_none());
        fs::File::options()
            .write(true)
            .open(&manual.path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000))
            .unwrap();
        assert!(reopened.latest_backup().is_none());
        fs::write(reopened.receipt_path(), b"{bad receipt").unwrap();
        assert!(reopened.latest_backup().is_none());
        assert!(reopened
            .manual_backup(|_| panic!("invalid receipt"))
            .unwrap()
            .is_some());
        assert!(reopened.latest_backup().is_some());
    }
}
