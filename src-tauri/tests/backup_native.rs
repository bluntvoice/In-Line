//! Temporary RO4 native gate. Never launch a desktop in a local cargo test.
#[cfg(all(windows, debug_assertions))]
#[test]
fn ro4_hosted_backup_ui() {
    use std::{env, process::Command};
    if env::var("GITHUB_REF").as_deref() != Ok("refs/heads/codex/mcp-readonly-20261215")
        || env::var("GITHUB_EVENT_NAME").as_deref() != Ok("push")
        || env::var("GITHUB_REPOSITORY").as_deref() != Ok("bluntvoice/In-Line")
    {
        return;
    }
    for (key, value) in [
        ("GITHUB_ACTIONS", "true"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("RUNNER_OS", "Windows"),
        ("RUNNER_ARCH", "X64"),
    ] {
        assert_eq!(env::var(key).as_deref(), Ok(value));
    }
    // The checkout is shallow. Read the actual parent from the commit object.
    let head = Command::new("git")
        .args(["cat-file", "commit", "HEAD"])
        .output()
        .unwrap();
    assert!(head.status.success());
    let mut headers = head.stdout.split(|b| *b == b'\n');
    if headers.nth(1) != Some(&b"parent 8331bb2f8e29fdf3d352716a8b36caac081df472"[..])
        || headers
            .next()
            .is_some_and(|line| line.starts_with(b"parent "))
    {
        return;
    }
    let status = Command::new("node")
        .current_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap(),
        )
        .args(["scripts/backup-native.mjs", env!("CARGO_BIN_EXE_in-line")])
        .status()
        .unwrap();
    assert!(status.success(), "RO4 native acceptance failed");
}
