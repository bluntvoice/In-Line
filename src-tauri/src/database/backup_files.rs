use super::*;
use flate2::{bufread::GzDecoder, write::GzEncoder, Compression};
use std::io::{BufRead, BufReader, Read};

const MAX_BYTES: u64 = 256 * 1024 * 1024;

pub(super) fn is_gzip_backup(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gz"))
        && path
            .file_stem()
            .and_then(|s| Path::new(s).extension())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("db"))
}

pub(super) fn is_backup_file_name(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("db"))
        || is_gzip_backup(path)
}

pub(super) fn backup_suffix(path: &Path) -> &'static str {
    if is_gzip_backup(path) {
        ".db.gz"
    } else {
        ".db"
    }
}

pub(super) fn backup_stem(path: &Path) -> Option<&str> {
    if !is_backup_file_name(path) {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    Some(&name[..name.len() - backup_suffix(path).len()])
}

// A staging file is never a list/cleanup candidate, even while SQLite has it open.
pub(super) struct Staged(pub PathBuf);

impl Drop for Staged {
    fn drop(&mut self) {
        for suffix in ["-wal", "-shm", "-journal", ""] {
            let mut path = self.0.as_os_str().to_owned();
            path.push(suffix);
            let _ = fs::remove_file(path);
        }
    }
}

impl Staged {
    fn new(dir: &Path, prefix: &str) -> Result<Self, String> {
        let nonce = crate::mcp::platform::random_secret().map_err(|e| e.message)?;
        let path = dir.join(format!(".{prefix}-{nonce}.tmp"));
        let mut options = fs::File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&path).map_err(display_error)?;
        let file = Self(path);
        #[cfg(windows)]
        crate::mcp::platform::Descriptor::new(false)
            .and_then(|sd| sd.apply(&file.0))
            .map_err(|e| e.message)?;
        Ok(file)
    }

    pub(super) fn unpack(path: &Path, dir: &Path) -> Result<Self, String> {
        let file = Self::new(dir, "merge-source")?;
        let mut out = fs::File::options()
            .write(true)
            .open(&file.0)
            .map_err(display_error)?;
        let mut input = fs::File::open(path).map_err(display_error)?;
        if is_gzip_backup(path) {
            decode(&mut input, &mut out)?;
        } else {
            io::copy(&mut input, &mut out).map_err(display_error)?;
        }
        Ok(file)
    }
}

fn decode(input: impl Read, out: &mut impl io::Write) -> Result<(), String> {
    let mut reader = BufReader::new(input);
    // Keep the buffered reader to reject a second member or trailing garbage.
    let mut gzip = GzDecoder::new(&mut reader);
    let invalid = "压缩备份校验失败";
    io::copy(&mut gzip.by_ref().take(MAX_BYTES), out).map_err(|_| invalid)?;
    let mut extra = [0];
    if gzip.read(&mut extra).map_err(|_| invalid)? != 0 {
        return Err("压缩备份解压后超过 256 MiB 上限".into());
    }
    if !reader.fill_buf().map_err(display_error)?.is_empty() {
        return Err(invalid.into());
    }
    Ok(())
}

impl Database {
    pub(super) fn backup_connection(connection: &Connection, path: &Path) -> Result<(), String> {
        let dir = path.parent().ok_or("无效的备份路径")?;
        let mut snapshot = Connection::open_in_memory().map_err(display_error)?;
        rusqlite::backup::Backup::new(connection, &mut snapshot)
            .map_err(display_error)?
            .run_to_completion(128, std::time::Duration::from_millis(1), None)
            .map_err(display_error)?;
        // Older, pre-migration snapshots may lack some or all of these indexes.
        for table in [
            "mcp_change_events",
            "mcp_field_versions",
            "mcp_task_versions",
            "f4_task_samples",
        ] {
            if snapshot.table_exists(None, table).map_err(display_error)? {
                snapshot
                    .execute(&format!("DELETE FROM {table}"), [])
                    .map_err(display_error)?;
            }
        }
        if snapshot
            .column_exists(None, "mcp_change_index", "total_events")
            .map_err(display_error)?
        {
            snapshot
                .execute("UPDATE mcp_change_index SET total_events=0", [])
                .map_err(display_error)?;
        }
        let raw = Staged::new(dir, "backup-tmp")?;
        Self::vacuum_into(&snapshot, &raw.0)?;
        drop(snapshot);
        let mut input = fs::File::open(&raw.0).map_err(display_error)?;
        if input.metadata().map_err(display_error)?.len() > MAX_BYTES {
            return Err("备份数据库超过 256 MiB 上限".into());
        }
        let compressed = Staged::new(dir, "backup-gzip")?;
        let file = fs::File::options()
            .write(true)
            .open(&compressed.0)
            .map_err(display_error)?;
        let mut gzip = GzEncoder::new(file, Compression::default());
        io::copy(&mut input, &mut gzip).map_err(display_error)?;
        gzip.finish()
            .and_then(|f| f.sync_all())
            .map_err(display_error)?;
        // Publish atomically without replacing another writer's file. Drop unlinks the temp name.
        fs::hard_link(&compressed.0, path).map_err(display_error)
    }
}

#[cfg(test)]
pub(super) fn read_snapshot(path: &str) -> Connection {
    let file = Staged::unpack(Path::new(path), &std::env::temp_dir()).unwrap();
    let source = Connection::open_with_flags(&file.0, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut saved = Connection::open_in_memory().unwrap();
    rusqlite::backup::Backup::new(&source, &mut saved)
        .unwrap()
        .run_to_completion(128, std::time::Duration::from_millis(1), None)
        .unwrap();
    saved
}
