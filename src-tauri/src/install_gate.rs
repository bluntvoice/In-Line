//! Read-only launch barrier for an incomplete installer file-group transaction.
pub const MESSAGE: &str = "In Line 安装事务尚未完成；已停止启动。请保留安装目录内的恢复备份，重新运行安装器或联系维护人员恢复。";

pub fn ready_at(directory: &std::path::Path) -> bool {
    #[cfg(windows)]
    if !crate::install_maintenance::launch_lock_clear(directory) {
        return false;
    }
    matches!(
        directory.join(".in-line-install-transaction").try_exists(),
        Ok(false)
    )
}

pub fn ready() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(ready_at))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_or_unrecognized_transaction_blocks_launch_without_reading_its_contents() {
        let root = std::env::temp_dir().join(format!(
            "inline-install-gate-{}",
            crate::mcp::platform::random_secret().unwrap()
        ));
        std::fs::create_dir(&root).unwrap();
        assert!(ready_at(&root));
        let pending = root.join(".in-line-install-transaction");
        std::fs::create_dir(&pending).unwrap();
        assert!(!ready_at(&root));
        std::fs::remove_dir(&pending).unwrap();
        std::fs::write(&pending, b"not a trusted journal").unwrap();
        assert!(!ready_at(&root));
        std::fs::remove_file(&pending).unwrap();
        assert!(ready_at(&root));
        std::fs::remove_dir(&root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn exclusive_install_preparation_blocks_launch_until_the_handle_closes() {
        use std::os::windows::fs::OpenOptionsExt;

        let root = std::env::temp_dir().join(format!(
            "inline-preparation-gate-{}",
            crate::mcp::platform::random_secret().unwrap()
        ));
        std::fs::create_dir(&root).unwrap();
        let lock_path = root.join(".in-line-install.lock");
        let live = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&lock_path)
            .unwrap();
        assert!(!ready_at(&root));
        drop(live);
        assert!(ready_at(&root));
        std::fs::write(&lock_path, b"unknown").unwrap();
        assert!(!ready_at(&root));
        std::fs::remove_file(lock_path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
