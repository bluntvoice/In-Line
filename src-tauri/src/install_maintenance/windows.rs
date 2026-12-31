use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
};
use windows_sys::Win32::{
    Foundation::{ERROR_SHARING_VIOLATION, FILETIME, WAIT_TIMEOUT},
    Security::SECURITY_ATTRIBUTES,
    Storage::FileSystem::FILE_SHARE_READ,
    System::{
        Pipes::GetNamedPipeClientProcessId,
        Threading::{
            GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        },
    },
};

use crate::mcp::platform;

const PROOF: &[u8] = b"InLineF5.Consent/v1";
const ATTEMPT_LEN: usize = 64;
const HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/inline-maintenance-consent.exe"));
const HELPER_NAME: &str = "inline-maintenance-consent.exe";
const CONFIRM_ARG: &str = "--install-maintenance-confirm";

fn app_root() -> io::Result<PathBuf> {
    std::env::current_exe()?
        .parent()
        .ok_or_else(|| io::Error::other("Installation directory unavailable"))?
        .canonicalize()
}

pub(crate) fn installer_lock_held(root: &Path) -> bool {
    OpenOptions::new()
        .read(true)
        .open(root.join(".in-line-install.lock"))
        .is_err_and(|e| e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32))
}

pub(crate) fn launch_lock_clear(root: &Path) -> bool {
    match File::open(root.join(".in-line-install.lock")) {
        Ok(file) => file.metadata().is_ok_and(|metadata| metadata.len() == 0),
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

fn active_attempt(root: &Path) -> Option<String> {
    if !installer_lock_held(root) {
        return None;
    }
    let path = root.join(".in-line-install-preparation");
    platform::require_unredirected(&path).ok()?;
    let mut bytes = Vec::with_capacity(ATTEMPT_LEN + 1);
    File::open(path)
        .ok()?
        .take((ATTEMPT_LEN + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() != ATTEMPT_LEN || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Only the installed application can extract its embedded confirmation program to
/// its private temporary directory. The program always obtains interactive consent.
pub fn run_confirmation_if_requested() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(CONFIRM_ARG)) {
        return None;
    }
    let Ok(root) = app_root() else { return Some(3) };
    let Some(attempt) = active_attempt(&root) else {
        return Some(3);
    };
    let Some(operation) = args
        .next()
        .filter(|value| value == "install" || value == "uninstall")
    else {
        return Some(3);
    };
    let result = (|| -> io::Result<i32> {
        let nonce = platform::random_secret().map_err(io::Error::other)?;
        let directory = std::env::temp_dir().join(format!("inline-maintenance-{nonce}"));
        let descriptor = platform::Descriptor::new(true).map_err(io::Error::other)?;
        fs::create_dir(&directory)?;
        let path = directory.join(HELPER_NAME);
        let result = (|| -> io::Result<i32> {
            descriptor.apply(&directory).map_err(io::Error::other)?;
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            output.write_all(HELPER)?;
            output.sync_all()?;
            drop(output);
            let readonly = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&path)?;
            let result = std::process::Command::new(&path)
                .arg(operation)
                .arg(root)
                .arg(attempt)
                .args(args)
                .status();
            drop(readonly);
            Ok(result?.code().unwrap_or(3))
        })();
        let _ = fs::remove_file(path);
        let _ = fs::remove_dir(directory);
        result
    })();
    Some(result.unwrap_or(3))
}

fn trusted_peer(pipe: &NamedPipeServer) -> bool {
    let mut pid = 0;
    // The pipe DACL already restricts clients to the current Windows logon SID.
    // Use the kernel-reported PID, and keep that exact process handle while verifying.
    if unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid) } == 0 || pid == 0 {
        return false;
    }
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return false;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    let start = |process: &OwnedHandle| {
        let mut created: FILETIME = unsafe { std::mem::zeroed() };
        let mut exited: FILETIME = unsafe { std::mem::zeroed() };
        let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
        let mut user: FILETIME = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            GetProcessTimes(
                process.as_raw_handle(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        };
        (ok != 0 && unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } == WAIT_TIMEOUT)
            .then_some((created.dwLowDateTime, created.dwHighDateTime))
    };
    let Some(created) = start(&process) else {
        return false;
    };
    let mut path = vec![0; 32768];
    let mut len = path.len() as u32;
    if unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut len)
    } == 0
    {
        return false;
    }
    let path = PathBuf::from(OsString::from_wide(&path[..len as usize]));
    if path.file_name() != Some(OsStr::new(HELPER_NAME)) || platform::check_path(&path).is_err() {
        return false;
    }
    let Ok(image) = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
    else {
        return false;
    };
    let mut bytes = Vec::with_capacity(HELPER.len() + 1);
    if (&image)
        .take((HELPER.len() + 1) as u64)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes != HELPER
    {
        return false;
    }
    let mut confirmed_pid = 0;
    (unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut confirmed_pid) != 0 })
        && confirmed_pid == pid
        && start(&process) == Some(created)
}

fn consent_pipe() -> io::Result<NamedPipeServer> {
    let name = format!(r"\\.\pipe\in-line-maintenance-{}", std::process::id());
    let descriptor = platform::Descriptor::for_pipe().map_err(io::Error::other)?;
    let mut attributes = descriptor.attributes();
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .max_instances(1)
            .create_with_security_attributes_raw(
                &name,
                (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
            )
    }
}

async fn wait_for_consent(root: &Path) -> io::Result<(NamedPipeServer, String)> {
    let mut pipe = consent_pipe()?;
    loop {
        pipe.connect().await?;
        let mut proof = [0; PROOF.len() + ATTEMPT_LEN];
        let read = tokio::time::timeout(Duration::from_secs(2), pipe.read_exact(&mut proof)).await;
        if matches!(read, Ok(Ok(_))) && proof.starts_with(PROOF) && trusted_peer(&pipe) {
            if let Some(attempt) =
                active_attempt(root).filter(|value| value.as_bytes() == &proof[PROOF.len()..])
            {
                return Ok((pipe, attempt));
            }
        }
        pipe.disconnect()?;
    }
}

pub async fn await_cooperative_exit<C, F>(check: C) -> bool
where
    C: FnOnce() -> F,
    F: std::future::Future<Output = bool>,
{
    let Ok(root) = app_root() else { return false };
    let Ok((mut pipe, attempt)) = wait_for_consent(&root).await else {
        return false;
    };
    let Ok(mut drain) = super::PROCESS_ADMISSION.begin_drain() else {
        return false;
    };
    if !check().await {
        return false;
    }
    // The sender waits for acceptance only. The installer still has to wait for
    // actual process exit and obtain all exclusive file handles.
    if pipe.write_all(&[1]).await.is_err() {
        return false;
    }
    tokio::task::spawn_blocking(move || {
        matches!(drain.wait_for_idle(Duration::from_secs(30)), Ok(true))
            && active_attempt(&root).as_deref() == Some(attempt.as_str())
            && drain.commit_exit().is_ok()
    })
    .await
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::windows::named_pipe::ClientOptions;

    #[cfg(target_env = "msvc")]
    #[test]
    fn consent_helper_embeds_visual_styles_and_dpi_manifest() {
        assert!(HELPER.starts_with(b"MZ"));
        for name in ["Microsoft.Windows.Common-Controls", "PerMonitorV2"] {
            assert!(
                HELPER
                    .windows(name.len())
                    .any(|bytes| bytes == name.as_bytes()),
                "missing manifest entry: {name}"
            );
        }
    }

    #[test]
    fn preparation_file_has_authority_only_during_the_live_lock() {
        let root = std::env::temp_dir().join(format!(
            "inline-test-consent-{}",
            platform::random_secret().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        let marker = root.join(".in-line-install-preparation");
        let attempt = platform::random_secret().unwrap();
        fs::write(&marker, &attempt).unwrap();
        assert!(active_attempt(&root).is_none());
        let lock = root.join(".in-line-install.lock");
        let live = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&lock)
            .unwrap();
        assert_eq!(active_attempt(&root).as_deref(), Some(attempt.as_str()));
        fs::write(&marker, format!("{attempt}trailing")).unwrap();
        assert!(active_attempt(&root).is_none());
        drop(live);
        fs::remove_file(lock).unwrap();
        fs::remove_file(marker).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[tokio::test]
    async fn regular_same_user_peer_cannot_claim_install_consent() {
        let suffix = platform::random_secret().unwrap();
        let path = format!(r"\\.\pipe\in-line-test-maintenance-{suffix}");
        let server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&path)
            .unwrap();
        let mut client = ClientOptions::new().open(&path).unwrap();
        server.connect().await.unwrap();
        client.write_all(PROOF).await.unwrap();
        assert!(!trusted_peer(&server));
    }
}
