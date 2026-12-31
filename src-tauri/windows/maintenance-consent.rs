#![windows_subsystem = "windows"]

use std::{
    ffi::{c_void, OsString},
    fs::OpenOptions,
    io::{self, Read, Write},
    os::windows::{ffi::OsStringExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr::null_mut,
    time::{Duration, Instant},
};

#[repr(C)]
struct FileTime {
    lo: u32,
    hi: u32,
}

type Handle = *mut c_void;

#[link(name = "kernel32")]
extern "system" {
    fn GetNamedPipeServerProcessId(pipe: Handle, pid: *mut u32) -> i32;
    fn PeekNamedPipe(
        pipe: Handle,
        buffer: Handle,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        remaining: *mut u32,
    ) -> i32;
    fn OpenProcess(access: u32, inheritable: i32, pid: u32) -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
    fn WaitForSingleObject(handle: Handle, timeout: u32) -> u32;
    fn GetProcessTimes(
        handle: Handle,
        created: *mut FileTime,
        exited: *mut FileTime,
        kernel: *mut FileTime,
        user: *mut FileTime,
    ) -> i32;
    fn QueryFullProcessImageNameW(handle: Handle, flags: u32, buf: *mut u16, len: *mut u32) -> i32;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(owner: Handle, message: *const u16, title: *const u16, flags: u32) -> i32;
    fn SetForegroundWindow(hwnd: Handle) -> i32;
}

// CommCtrl.h declares TASKDIALOGCONFIG under #pragma pack(1), including on x64.
#[repr(C, packed)]
#[derive(Default)]
struct TaskDialogConfig {
    size: u32,
    parent: Handle,
    instance: Handle,
    flags: u32,
    common_buttons: u32,
    window_title: *const u16,
    main_icon: *const u16,
    main_instruction: *const u16,
    content: *const u16,
    button_count: u32,
    buttons: *const c_void,
    default_button: i32,
    radio_count: u32,
    radio_buttons: *const c_void,
    default_radio: i32,
    verification_text: *const u16,
    expanded_information: *const u16,
    expanded_control_text: *const u16,
    collapsed_control_text: *const u16,
    footer_icon: *const u16,
    footer: *const u16,
    callback: Option<extern "system" fn(Handle, u32, usize, isize, isize) -> i32>,
    callback_data: isize,
    width: u32,
}

#[link(name = "comctl32")]
extern "system" {
    fn TaskDialogIndirect(
        config: *const TaskDialogConfig,
        button: *mut i32,
        radio: *mut i32,
        checked: *mut i32,
    ) -> i32;
}

extern "system" fn dialog_callback(
    hwnd: Handle,
    notification: u32,
    _: usize,
    _: isize,
    _: isize,
) -> i32 {
    const TDN_CREATED: u32 = 0;
    if notification == TDN_CREATED {
        unsafe { SetForegroundWindow(hwnd) };
    }
    0
}

struct Process(Handle);
impl Drop for Process {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn display_root(root: &Path) -> String {
    let path = root.to_string_lossy();
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}");
    }
    path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
}

#[test]
fn display_root_formats_drive_and_unc_paths() {
    for (root, expected) in [
        (r"\\?\D:\Application\In Line", r"D:\Application\In Line"),
        (r"\\?\UNC\server\share\应用", r"\\server\share\应用"),
        (r"\\server\share", r"\\server\share"),
        (r"D:\应用", r"D:\应用"),
    ] {
        assert_eq!(display_root(Path::new(root)), expected);
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn confirm(root: &Path, operation: &str) -> bool {
    const IDYES: i32 = 6;
    const IDNO: i32 = 7;
    const TDF_ALLOW_DIALOG_CANCELLATION: u32 = 0x0008;
    const TDCBF_YES_BUTTON: u32 = 0x0002;
    const TDCBF_NO_BUTTON: u32 = 0x0004;
    const TD_INFORMATION_ICON: *const u16 = (-3i16 as u16) as usize as *const u16;

    let title = wide("In Line 安装维护");
    let heading = format!("正在{operation} In Line，请确认安全退出");
    let message = format!(
        "请确认安全结束此安装目录中正在运行的程序和连接：\n\n{}\n\n正在处理的任务会先完成。若无法安全退出，本次{operation}将停止。",
        display_root(root)
    );
    let instruction = wide(&heading);
    let content = wide(&message);
    let config = TaskDialogConfig {
        size: std::mem::size_of::<TaskDialogConfig>() as u32,
        flags: TDF_ALLOW_DIALOG_CANCELLATION,
        common_buttons: TDCBF_YES_BUTTON | TDCBF_NO_BUTTON,
        window_title: title.as_ptr(),
        main_icon: TD_INFORMATION_ICON,
        main_instruction: instruction.as_ptr(),
        content: content.as_ptr(),
        default_button: IDNO,
        callback: Some(dialog_callback),
        ..Default::default()
    };
    let mut button = 0;
    let hr = unsafe { TaskDialogIndirect(&config, &mut button, null_mut(), null_mut()) };
    if hr == 0 {
        return button == IDYES;
    }

    // Yes/No, information icon, default No, foreground.
    let fallback = wide(&format!("{heading}\n\n{message}"));
    unsafe { MessageBoxW(null_mut(), fallback.as_ptr(), title.as_ptr(), 0x0001_0144) == IDYES }
}

fn matches_target(pid: u32, created: u64, root: &Path) -> Option<Process> {
    let mut current = 0;
    let mut target = 0;
    unsafe {
        if ProcessIdToSessionId(std::process::id(), &mut current) == 0
            || ProcessIdToSessionId(pid, &mut target) == 0
            || current != target
        {
            return None;
        }
        let handle = OpenProcess(0x101000, 0, pid);
        if handle.is_null() {
            return None;
        }
        let process = Process(handle);
        let mut start = FileTime { lo: 0, hi: 0 };
        let mut exit = FileTime { lo: 0, hi: 0 };
        let mut kernel = FileTime { lo: 0, hi: 0 };
        let mut user = FileTime { lo: 0, hi: 0 };
        if WaitForSingleObject(handle, 0) != 258
            || GetProcessTimes(handle, &mut start, &mut exit, &mut kernel, &mut user) == 0
            || (u64::from(start.hi) << 32 | u64::from(start.lo)) != created
        {
            return None;
        }
        let mut image = vec![0; 32768];
        let mut len = image.len() as u32;
        if QueryFullProcessImageNameW(handle, 0, image.as_mut_ptr(), &mut len) == 0 {
            return None;
        }
        let image = PathBuf::from(OsString::from_wide(&image[..len as usize]))
            .canonicalize()
            .ok()?;
        let name = image.file_name()?.to_str()?.to_ascii_lowercase();
        if image.parent()? != root
            || !matches!(
                name.as_str(),
                "in-line.exe" | "in-line-mcp.exe" | "in-line-cli.exe"
            )
        {
            return None;
        }
        Some(process)
    }
}

fn send(root: &Path, attempt: &str, pid: u32, started: u64) -> io::Result<()> {
    let _process = matches_target(pid, started, root)
        .ok_or_else(|| io::Error::other("Target identity unavailable"))?;
    let mut pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!(r"\\.\pipe\in-line-maintenance-{pid}"))?;
    let mut peer = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut peer) } == 0 || peer != pid {
        return Err(io::Error::other("Target pipe changed"));
    }
    let proof = format!("InLineF5.Consent/v1{attempt}");
    pipe.write_all(proof.as_bytes())?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let mut available = 0;
        if unsafe {
            PeekNamedPipe(
                pipe.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if available != 0 {
            let mut accepted = [0];
            pipe.read_exact(&mut accepted)?;
            return if accepted == [1] {
                Ok(())
            } else {
                Err(io::Error::other("Consent not accepted"))
            };
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "Consent not acknowledged",
    ))
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(operation) = args.next() else {
        std::process::exit(3)
    };
    let operation = match operation.to_str() {
        Some("install") => "安装",
        Some("uninstall") => "卸载",
        _ => std::process::exit(3),
    };
    let Some(root) = args
        .next()
        .and_then(|p| PathBuf::from(p).canonicalize().ok())
    else {
        std::process::exit(3)
    };
    let Some(attempt) = args
        .next()
        .and_then(|value| value.into_string().ok())
        .filter(|value| value.len() == 64 && value.bytes().all(|value| value.is_ascii_hexdigit()))
    else {
        std::process::exit(3)
    };
    let targets: Option<Vec<(u32, u64)>> = args
        .map(|a| {
            let text = a.to_str()?;
            let (pid, time) = text.split_once(':')?;
            Some((pid.parse().ok()?, time.parse().ok()?))
        })
        .collect();
    let Some(targets) = targets.filter(|targets| !targets.is_empty() && targets.len() <= 128)
    else {
        std::process::exit(3)
    };
    // Reject before requesting user consent if any of the exact targets cannot be verified.
    if targets
        .iter()
        .any(|&(pid, created)| matches_target(pid, created, &root).is_none())
    {
        std::process::exit(3);
    }
    if !confirm(&root, operation) {
        std::process::exit(2);
    }
    let mut failed = false;
    for (pid, started) in targets {
        failed |= send(&root, &attempt, pid, started).is_err();
    }
    std::process::exit(i32::from(failed));
}
