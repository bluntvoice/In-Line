pub(crate) mod application;
pub mod cli;
mod contact_association_ui;
pub mod database;
pub mod fonts;
pub mod install_gate;
#[doc(hidden)]
pub mod install_maintenance;
pub mod mcp;
pub mod models;
pub mod recommended_font;
pub mod updater;

#[cfg(windows)]
#[tauri::command]
fn mcp_audit_state(
    window: tauri::WebviewWindow,
    db: tauri::State<database::Database>,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    db.mcp_audit_state()
}
#[cfg(windows)]
#[tauri::command]
fn mcp_batch_state(
    window: tauri::WebviewWindow,
    db: tauri::State<Database>,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    db.mcp_batch_state().map_err(|e| e.to_string())
}
#[cfg(windows)]
#[tauri::command]
fn mcp_set_batch_limit(
    window: tauri::WebviewWindow,
    db: tauri::State<Database>,
    value: usize,
) -> Result<(), String> {
    mcp_local(&window)?;
    db.mcp_set_batch_limit(value).map_err(|e| e.to_string())
}
#[cfg(windows)]
#[tauri::command]
fn mcp_resolve_batch(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    db: tauri::State<Database>,
    security: tauri::State<McpSecurity>,
    request_id: i64,
    approve: bool,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    let store = security
        .store
        .lock()
        .map_err(|_| "安全存储不可用".to_string())?;
    let result = db
        .mcp_resolve_batch(request_id, approve, &store)
        .map_err(|e| e.to_string())?;
    if approve {
        let _ = emit_change(&app);
    }
    let _ = app.emit("mcp-audit-changed", ());
    Ok(result)
}
#[cfg(windows)]
#[tauri::command]
fn mcp_resolve_undo(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    db: tauri::State<database::Database>,
    request_id: i64,
    approve: bool,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    let result = db
        .mcp_resolve_undo(request_id, approve)
        .map_err(|e| e.to_string())?;
    if approve {
        let _ = emit_change(&app);
    }
    Ok(result)
}

use database::Database;
use models::*;
use std::sync::Mutex;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager, State};
use tauri_plugin_autostart::ManagerExt as AutostartManagerExt;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tauri_plugin_window_state::StateFlags;

struct GlobalShortcutStatus(Mutex<GlobalShortcutConfig>);
struct UiScaleState(Mutex<f64>);
#[derive(Default)]
struct QuickAddLayer(Mutex<Option<LayerBeforeQuickAdd>>);
struct LayerBeforeQuickAdd {
    floating_was_topmost: bool,
    previous_focus: Option<&'static str>,
}
struct GlobalShortcutConfig {
    shortcut: String,
    available: bool,
}
const DEFAULT_GLOBAL_SHORTCUT: &str = "Alt+I";

fn validate_global_shortcut(value: &str) -> Result<(), String> {
    if value.len() > 64 || !value.is_ascii() {
        return Err("快捷键格式无效".into());
    }
    let shortcut = value
        .parse::<Shortcut>()
        .map_err(|_| "无法识别该快捷键组合".to_string())?;
    if shortcut.mods.contains(Modifiers::SUPER) {
        return Err("Windows 键组合由系统保留，请改用 Ctrl 或 Alt".into());
    }
    if !shortcut
        .mods
        .intersects(Modifiers::CONTROL | Modifiers::ALT)
    {
        return Err("全局快捷键必须包含 Ctrl 或 Alt".into());
    }
    if shortcut.mods.contains(Modifiers::ALT) && shortcut.key == Code::F4 {
        return Err("Alt+F4 是 Windows 关闭窗口快捷键，不能使用".into());
    }
    Ok(())
}

fn valid_global_shortcut(value: &str) -> bool {
    validate_global_shortcut(value).is_ok()
}

fn emit_change(app: &tauri::AppHandle) -> Result<(), String> {
    app.emit("data-changed", ())
        .map_err(|error| error.to_string())
}
fn emit_floating_visibility(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("floating") {
        if let Ok(visible) = window.is_visible() {
            let _ = app.emit("floating-visibility-changed", visible);
        }
    }
}

fn quit_when_idle(app: &tauri::AppHandle) {
    let Ok(mut drain) = install_maintenance::PROCESS_ADMISSION.begin_drain() else {
        return;
    };
    let app = app.clone();
    let worker = std::thread::Builder::new()
        .name("in-line-drain".into())
        .spawn(move || {
            if !matches!(
                drain.wait_for_idle(std::time::Duration::from_secs(30)),
                Ok(true)
            ) {
                eprintln!("In Line 仍有任务未结束，本次未退出");
                return;
            }
            let exit_app = app.clone();
            if let Err(error) = app.run_on_main_thread(move || {
                if drain.commit_exit().is_ok() {
                    exit_app.exit(0);
                }
            }) {
                eprintln!("无法触发正常退出：{error}");
            }
        });
    if let Err(error) = worker {
        eprintln!("无法等待当前任务结束：{error}");
    }
}

fn with_maintenance_gate(
    handler: impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    move |invoke| {
        let Ok(_operation) = install_maintenance::admit() else {
            invoke.resolver.reject(install_maintenance::MESSAGE);
            return true;
        };
        handler(invoke)
    }
}

#[cfg(windows)]
async fn check_gui_maintenance(app: &tauri::AppHandle, nonce: &str) -> bool {
    if app
        .get_webview_window("quick-add")
        .is_some_and(|window| !matches!(window.is_visible(), Ok(false)))
    {
        return false;
    }
    let (main, floating) = tokio::join!(
        check_maintenance_renderer(app, "main", nonce),
        check_maintenance_renderer(app, "floating", nonce)
    );
    main && floating
}

#[cfg(windows)]
async fn check_maintenance_renderer(app: &tauri::AppHandle, label: &str, nonce: &str) -> bool {
    use tauri::Listener;

    let (send, mut receive) = tokio::sync::oneshot::channel();
    let listener = app.once(
        format!("installer-maintenance-ready-{nonce}-{label}"),
        move |event| {
            let _ = send.send(event.payload() == "true");
        },
    );
    // A newly created WebView can be visible before it has subscribed. Retry only
    // an unanswered request. A renderer that reports a draft still refuses exit.
    let reply = async {
        let mut retry = tokio::time::interval(std::time::Duration::from_millis(250));
        retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                answer = &mut receive => break matches!(answer, Ok(true)),
                _ = retry.tick() => {
                    if app.emit_to(label, "installer-maintenance-check", nonce).is_err() {
                        break false;
                    }
                }
            }
        }
    };
    let accepted = tokio::time::timeout(std::time::Duration::from_secs(4), reply)
        .await
        .unwrap_or(false);
    app.unlisten(listener);
    accepted
}

#[cfg(windows)]
async fn exit_for_installer(app: tauri::AppHandle) {
    loop {
        let Ok(nonce) = mcp::platform::random_secret() else {
            return;
        };
        if install_maintenance::await_cooperative_exit(|| check_gui_maintenance(&app, &nonce)).await
        {
            app.exit(0);
            return;
        }
        let _ = app.emit("installer-maintenance-release", &nonce);
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}
fn hide_quick_add(app: &tauri::AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("quick-add")
        .ok_or("快捷新增窗口尚未创建")?;
    let was_focused = window.is_focused().unwrap_or(false);
    window.hide().map_err(|error| error.to_string())?;

    let state = app.state::<QuickAddLayer>();
    let layer = state.0.lock().map_err(|error| error.to_string())?.take();
    let Some(layer) = layer else {
        return Ok(());
    };

    let quick_result = window.set_always_on_top(false);
    let floating_result = app
        .get_webview_window("floating")
        .ok_or_else(|| "悬浮窗尚未创建".to_owned())
        .and_then(|floating| {
            floating
                .set_always_on_top(layer.floating_was_topmost)
                .map_err(|error| error.to_string())
        });
    let _ = window.emit("quick-add-closed", ());
    if was_focused {
        if let Some(previous) = layer
            .previous_focus
            .and_then(|label| app.get_webview_window(label))
        {
            if previous.is_visible().unwrap_or(false) {
                let _ = previous.set_focus();
            }
        }
    }
    quick_result.map_err(|error| error.to_string())?;
    floating_result
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("floating") {
        let _ = window.hide();
    }
    if let Err(error) = hide_quick_add(app) {
        eprintln!("无法关闭快捷新增窗口：{error}");
    }
    emit_floating_visibility(app);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}
fn show_floating(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("floating") {
        let _ = window.show();
        let _ = window.set_focus();
    }
    emit_floating_visibility(app);
}
fn show_quick_add(app: &tauri::AppHandle) -> Result<(), String> {
    let _operation = install_maintenance::admit()?;
    let window = app
        .get_webview_window("quick-add")
        .ok_or("快捷新增窗口尚未创建")?;
    if window.is_visible().map_err(|error| error.to_string())? {
        // A repeated shortcut brings the existing draft forward.
        return window
            .unminimize()
            .and_then(|_| window.set_focus())
            .map_err(|error| error.to_string());
    }
    let floating = app.get_webview_window("floating").ok_or("悬浮窗尚未创建")?;
    let state = app.state::<QuickAddLayer>();
    let mut active = state.0.lock().map_err(|error| error.to_string())?;
    if active.is_none() {
        let previous_focus = ["floating", "main"].into_iter().find(|label| {
            app.get_webview_window(label)
                .is_some_and(|window| window.is_focused().unwrap_or(false))
        });
        *active = Some(LayerBeforeQuickAdd {
            floating_was_topmost: floating
                .is_always_on_top()
                .map_err(|error| error.to_string())?,
            previous_focus,
        });
    }
    drop(active);

    // Leave floating visibility and geometry under the user's control.
    if let Err(error) = floating
        .set_always_on_top(false)
        .and_then(|_| window.set_always_on_top(true))
        .and_then(|_| window.show())
        .and_then(|_| window.unminimize())
    {
        let _ = hide_quick_add(app);
        return Err(error.to_string());
    }
    let _ = app.emit_to("quick-add", "new-task", ());
    window.set_focus().map_err(|error| error.to_string())
}

#[tauri::command]
fn bootstrap(db: State<Database>) -> Result<BootstrapData, String> {
    db.bootstrap()
}
#[tauri::command]
async fn needs_timeline_upgrade_notice(db: State<'_, Database>) -> Result<bool, String> {
    db.needs_timeline_upgrade_notice()
}
#[tauri::command]
fn list_tasks(db: State<Database>, view: TaskView) -> Result<Vec<LegalTask>, String> {
    db.list_tasks(view)
}
#[tauri::command]
fn save_task(
    app: tauri::AppHandle,
    db: State<Database>,
    task: TaskInput,
) -> Result<LegalTask, String> {
    let value = db.save_task(task)?;
    emit_change(&app)?;
    Ok(value)
}
#[tauri::command]
fn create_subtask(
    app: tauri::AppHandle,
    db: State<Database>,
    input: CreateSubtaskInput,
) -> Result<LegalTask, String> {
    let task = db.create_subtask(input)?;
    emit_change(&app)?;
    Ok(task)
}
#[tauri::command]
fn set_task_ticket_color(
    app: tauri::AppHandle,
    db: State<Database>,
    id: i64,
    color: Option<String>,
) -> Result<(), String> {
    db.set_task_ticket_color(id, color)?;
    emit_change(&app)
}
#[tauri::command]
fn set_task_status(
    app: tauri::AppHandle,
    db: State<Database>,
    id: i64,
    status: String,
) -> Result<(), String> {
    application::set_status(&db, id, status)?;
    emit_change(&app)
}
#[tauri::command]
fn set_task_urgent(
    app: tauri::AppHandle,
    db: State<Database>,
    id: i64,
    is_urgent: bool,
    requester: String,
    reason: String,
) -> Result<(), String> {
    db.set_urgent(id, is_urgent, requester, reason)?;
    emit_change(&app)
}
#[tauri::command]
fn move_task(
    app: tauri::AppHandle,
    db: State<Database>,
    id: i64,
    direction: MoveDirection,
) -> Result<(), String> {
    db.move_task(id, direction)?;
    emit_change(&app)
}
#[tauri::command]
fn delete_task(app: tauri::AppHandle, db: State<Database>, id: i64) -> Result<(), String> {
    db.soft_delete(id)?;
    emit_change(&app)
}
#[tauri::command]
fn restore_task(app: tauri::AppHandle, db: State<Database>, id: i64) -> Result<(), String> {
    db.restore(id)?;
    emit_change(&app)
}
#[tauri::command]
fn permanently_delete_tasks(
    app: tauri::AppHandle,
    db: State<Database>,
    ids: Vec<i64>,
) -> Result<usize, String> {
    let deleted = db.permanently_delete_tasks(ids)?;
    emit_change(&app)?;
    Ok(deleted)
}
#[tauri::command]
fn empty_trash(app: tauri::AppHandle, db: State<Database>) -> Result<usize, String> {
    let deleted = db.empty_trash()?;
    emit_change(&app)?;
    Ok(deleted)
}
#[tauri::command]
fn archive_task(app: tauri::AppHandle, db: State<Database>, id: i64) -> Result<(), String> {
    db.archive(id)?;
    emit_change(&app)
}

#[tauri::command]
fn get_subtask_completion_state(
    db: State<Database>,
    task_id: i64,
) -> Result<Option<SubtaskCompletionState>, String> {
    db.subtask_completion_state(task_id)
}

#[tauri::command]
fn complete_task(
    app: tauri::AppHandle,
    db: State<Database>,
    input: CompleteTaskInput,
) -> Result<CompleteTaskResult, String> {
    let result = db.complete_task(input)?;
    emit_change(&app)?;
    Ok(result)
}

#[tauri::command]
fn archive_task_group(
    app: tauri::AppHandle,
    db: State<Database>,
    input: ArchiveTaskInput,
) -> Result<ArchiveTaskResult, String> {
    let result = db.archive_task_group(input)?;
    emit_change(&app)?;
    Ok(result)
}

#[tauri::command]
fn delete_task_group(
    app: tauri::AppHandle,
    db: State<Database>,
    input: DeleteTaskInput,
) -> Result<DeleteTaskResult, String> {
    let result = db.delete_task_group(input)?;
    emit_change(&app)?;
    Ok(result)
}

fn persisted_window_state_flags() -> StateFlags {
    StateFlags::SIZE
        | StateFlags::POSITION
        | StateFlags::MAXIMIZED
        | StateFlags::DECORATIONS
        | StateFlags::FULLSCREEN
}
#[tauri::command]
fn merge_tasks(
    app: tauri::AppHandle,
    db: State<Database>,
    input: MergeTaskInput,
) -> Result<(), String> {
    db.merge_tasks(input)?;
    emit_change(&app)
}
#[tauri::command]
fn resolve_import_conflict(
    app: tauri::AppHandle,
    db: State<Database>,
    id: i64,
) -> Result<(), String> {
    db.resolve_import_conflict(id)?;
    emit_change(&app)
}
#[tauri::command]
fn list_parent_task_candidates(
    db: State<Database>,
    task_id: i64,
) -> Result<Vec<LegalTask>, String> {
    db.list_parent_task_candidates(task_id)
}
#[tauri::command]
fn list_subtasks(db: State<Database>, parent_task_id: i64) -> Result<Vec<LegalTask>, String> {
    db.list_subtasks(parent_task_id)
}
#[tauri::command]
fn set_parent_task(
    app: tauri::AppHandle,
    db: State<Database>,
    task_id: i64,
    parent_task_id: Option<i64>,
) -> Result<(), String> {
    db.set_parent_task(task_id, parent_task_id)?;
    emit_change(&app)
}
#[tauri::command]
fn reorder_subtasks(
    app: tauri::AppHandle,
    db: State<Database>,
    input: ReorderSubtasksInput,
) -> Result<(), String> {
    db.reorder_subtasks(input)?;
    emit_change(&app)
}
#[tauri::command]
fn get_logs(db: State<Database>, task_id: i64) -> Result<Vec<TaskLog>, String> {
    db.get_logs(task_id)
}
#[tauri::command]
fn get_work_events(db: State<Database>, task_id: i64) -> Result<Vec<TaskWorkEvent>, String> {
    db.list_work_events(task_id)
}
#[tauri::command]
fn void_work_event(
    app: tauri::AppHandle,
    db: State<Database>,
    id: i64,
    confirm_historical_impact: bool,
) -> Result<(), String> {
    db.void_work_event(id, confirm_historical_impact)?;
    emit_change(&app)
}
#[tauri::command]
fn process_round(app: tauri::AppHandle, db: State<Database>, id: i64) -> Result<(), String> {
    db.process_round(id)?;
    emit_change(&app)
}
#[tauri::command]
fn complete_round(app: tauri::AppHandle, db: State<Database>, id: i64) -> Result<(), String> {
    db.complete_round(id)?;
    emit_change(&app)
}
#[tauri::command]
fn enqueue_task(
    app: tauri::AppHandle,
    db: State<Database>,
    input: QueueInput,
) -> Result<(), String> {
    db.enqueue_task(input)?;
    emit_change(&app)
}
#[tauri::command]
fn reopen_task(
    app: tauri::AppHandle,
    db: State<Database>,
    input: QueueInput,
) -> Result<(), String> {
    db.reopen_task(input)?;
    emit_change(&app)
}
#[tauri::command]
fn get_statistics(
    db: State<Database>,
    start: String,
    end: String,
    timezone_offset_minutes: i32,
) -> Result<StatisticsResult, String> {
    application::statistics(
        &db,
        start,
        end,
        timezone_offset_minutes,
        mcp::scope::Scope::default(),
    )
}
#[tauri::command]
fn get_work_calendar(
    db: State<Database>,
    start: String,
    end: String,
) -> Result<WorkCalendarResult, String> {
    db.work_calendar(start, end)
}
#[tauri::command]
fn get_statistics_details(
    db: State<Database>,
    start: String,
    end: String,
    task_type: String,
) -> Result<Vec<StatisticsDetail>, String> {
    db.statistics_details(start, end, task_type)
}
#[tauri::command]
fn get_statistics_trend_details(
    db: State<Database>,
    start: String,
    end: String,
    result_status: Option<String>,
) -> Result<Vec<StatisticsDetail>, String> {
    db.statistics_trend_details(start, end, result_status)
}
#[tauri::command]
fn add_log(
    app: tauri::AppHandle,
    db: State<Database>,
    task_id: i64,
    content: String,
) -> Result<(), String> {
    db.add_log(task_id, content)?;
    emit_change(&app)
}
#[tauri::command]
fn update_log(
    app: tauri::AppHandle,
    db: State<Database>,
    log_id: i64,
    content: String,
) -> Result<(), String> {
    db.update_log(log_id, content)?;
    emit_change(&app)
}
#[tauri::command]
fn delete_log(app: tauri::AppHandle, db: State<Database>, log_id: i64) -> Result<(), String> {
    db.delete_log(log_id)?;
    emit_change(&app)
}
#[tauri::command]
fn add_master(db: State<Database>, kind: String, name: String) -> Result<MasterData, String> {
    db.add_master(kind, name)
}
#[tauri::command]
fn delete_master(
    app: tauri::AppHandle,
    db: State<Database>,
    kind: String,
    name: String,
) -> Result<MasterData, String> {
    let values = db.delete_master(kind, name)?;
    emit_change(&app)?;
    Ok(values)
}
#[tauri::command]
fn move_master(
    app: tauri::AppHandle,
    db: State<Database>,
    kind: String,
    name: String,
    direction: MoveDirection,
) -> Result<MasterData, String> {
    let values = db.move_master(kind, name, direction)?;
    emit_change(&app)?;
    Ok(values)
}
#[tauri::command]
fn queue_ahead(db: State<Database>, id: i64) -> Result<i64, String> {
    db.queue_ahead(id)
}
#[tauri::command]
fn ticket_snapshot(db: State<Database>, id: i64) -> Result<TicketSnapshot, String> {
    db.ticket_snapshot(id)
}
#[tauri::command]
fn list_backups(db: State<Database>) -> Result<Vec<BackupInfo>, String> {
    db.list_backups()
}
#[tauri::command]
fn backup_overview(db: State<Database>) -> database::BackupOverview {
    db.backup_overview()
}
#[tauri::command]
async fn create_backup(app: tauri::AppHandle) -> Result<Option<BackupInfo>, String> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    let operation = install_maintenance::admit()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _operation = operation;
        // Do not block the event loop, or allow tray and settings to race the prompt.
        static REQUEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _request = REQUEST.try_lock().map_err(|_| "已有手动备份请求，请稍后再试".to_owned())?;
        let db = app.try_state::<Database>().ok_or("数据库尚未打开")?;
        db.manual_backup(|last| {
            let kind = if last.name.contains("-auto") { "自动" } else { "手动" };
            let time = chrono::DateTime::parse_from_rfc3339(&last.modified_at)
                .map(|t| t.format("%m 月 %d 日 %H:%M:%S").to_string())
                .unwrap_or_default();
            app.dialog()
                .message(format!("5 分钟内已于 {time} 成功生成一份{kind}备份。\n继续将另存一份，取消将保留现有备份。"))
                .title("还要再备份一次吗？")
                .buttons(MessageDialogButtons::OkCancelCustom("继续备份".into(), "取消".into()))
                .blocking_show()
        })
    })
    .await
    .map_err(|_| "备份结果未确认，请刷新备份列表后核对".to_owned())?
}
#[tauri::command]
fn import_backup(
    app: tauri::AppHandle,
    db: State<Database>,
    path: String,
) -> Result<BackupInfo, String> {
    let backup = db.import_backup(path)?;
    emit_change(&app)?;
    Ok(backup)
}
#[tauri::command]
fn open_backup_directory(db: State<Database>) -> Result<(), String> {
    std::process::Command::new("explorer.exe")
        .arg(db.backup_directory())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("无法打开备份目录：{error}"))
}
fn mcp_executable() -> Result<std::path::PathBuf, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("无法定位软件安装目录：{error}"))?
        .with_file_name("in-line-mcp.exe");
    if !executable.is_file() {
        return Err("未找到 MCP 服务程序，请重新安装包含 MCP 功能的新版本".into());
    }
    Ok(executable)
}
#[tauri::command]
fn mcp_connection_guide() -> Result<String, String> {
    let executable = mcp_executable()?;
    Ok(format!(
        "In Line MCP（本机stdio）\n服务程序：{}\n\n接入流程：选择AI客户端与权限，授权并复制提示词，发送给所选AI。安全授权与配置导入可先执行；当前会话连接须另外实测，不会因配置写入成功而标记接入成功。长期凭证只由本机程序处理，不在提示词中显示。既有授权可管理或撤销。\n\n工具（{}个）：{}。每页最多100；统一返回status/data/error。常规读取不返回办理自由文本；完整读取需全局及客户端双方启用。写入需独立授权与明确用户指令，历史撤销须在软件内批准。\n\n配置与授权验证、当前AI会话连接验证分别记录；禁止用另起实例冒充当前会话自动重载成功。",
        executable.display(),
        mcp::contract::TOOLS.len(),
        mcp::contract::TOOLS.join("、")
    ))
}

type McpSecurity = std::sync::Arc<mcp::security::Security>;
fn mcp_local(window: &tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在主界面软件设置管理MCP授权".into());
    }
    Ok(())
}
fn mcp_error(error: mcp::contract::McpError) -> String {
    format!("{}：{}", error.code, error.message)
}

#[cfg(windows)]
#[tauri::command]
fn mcp_acknowledge_sensitive_notice(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
) -> Result<(), String> {
    mcp_local(&window)?;
    security.acknowledge_sensitive_notice().map_err(mcp_error)
}
#[cfg(windows)]
#[tauri::command]
fn mcp_fault_state(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    filter: String,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    match security
        .diagnostics
        .local(&filter, chrono::Utc::now().timestamp())
    {
        Ok(v) => Ok(v),
        Err(_) => Ok(
            serde_json::json!({"items":[],"latestClients":[],"storageError":true,"unavailable":true}),
        ),
    }
}
#[cfg(windows)]
#[tauri::command]
fn mcp_fault_action(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    id: String,
    action: String,
) -> Result<(), String> {
    mcp_local(&window)?;
    security
        .diagnostics
        .action(&id, &action, chrono::Utc::now().timestamp())
        .map_err(mcp_error)
}
#[cfg(windows)]
#[tauri::command]
fn mcp_maintenance_preview(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    db: State<Database>,
    source: String,
    action: String,
    format: String,
    filter: String,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    security
        .previews
        .preview(
            &security,
            &db,
            &source,
            &action,
            &format,
            &filter,
            chrono::Utc::now().timestamp(),
        )
        .map_err(mcp_error)
}
#[cfg(windows)]
#[tauri::command]
fn mcp_maintenance_cancel(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    nonce: String,
) -> Result<(), String> {
    mcp_local(&window)?;
    security.previews.cancel(&nonce);
    Ok(())
}
#[cfg(windows)]
#[tauri::command]
fn mcp_maintenance_confirm(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    security: State<McpSecurity>,
    db: State<Database>,
    nonce: String,
    path: Option<String>,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    let result = security
        .previews
        .confirm(
            &security,
            &db,
            &nonce,
            path.as_deref(),
            chrono::Utc::now().timestamp(),
        )
        .map_err(mcp_error)?;
    if result["removed"].as_u64().is_some_and(|n| n > 0) {
        security
            .diagnostics
            .maintenance("audit_cleared", db.mcp_basis().ok());
        let _ = app.emit("mcp-audit-changed", ());
    }
    Ok(result)
}

#[cfg(windows)]
#[tauri::command]
fn mcp_security_state(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    let mut view = serde_json::to_value(security.view().map_err(mcp_error)?)
        .map_err(|_| "无法读取授权状态".to_string())?;
    let mut presets = mcp::onboarding::presets();
    presets.extend(cli::authorization::presets());
    view["onboardingClients"] =
        serde_json::to_value(presets).map_err(|_| "无法读取客户端状态".to_string())?;
    Ok(view)
}
#[tauri::command]
fn mcp_storage_state(window: tauri::WebviewWindow) -> Result<mcp::storage::StorageState, String> {
    mcp_local(&window)?;
    mcp::storage::state().map_err(mcp_error)
}
#[tauri::command]
async fn mcp_migrate_storage(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    expected_file_identity: String,
    confirmed: bool,
) -> Result<mcp::storage::MigrationReceipt, String> {
    mcp_local(&window)?;
    let maintenance_operation = install_maintenance::admit()?;
    if app.try_state::<McpSecurity>().is_some() {
        return Err(mcp_error(mcp::contract::McpError::new(
            "storage_migration_conflict",
        )));
    }
    let worker_operation = maintenance_operation.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _operation = worker_operation;
        mcp::storage::migrate(&expected_file_identity, confirmed)
    })
    .await
    .map_err(|_| "迁移检查异常，未确认完成，请保留现场".to_string())?
    .map_err(mcp_error)?;
    tauri::async_runtime::spawn(async move {
        let _operation = maintenance_operation;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        app.restart();
    });
    Ok(result)
}
#[tauri::command]
async fn mcp_authorization_diagnostic(
    window: tauri::WebviewWindow,
    security: State<'_, McpSecurity>,
    id: Option<String>,
) -> Result<mcp::authorization_diagnostic::Comparison, String> {
    mcp_local(&window)?;
    let _operation = install_maintenance::admit()?;
    mcp::authorization_diagnostic::collect(&security, &mcp_executable()?, id.as_deref())
        .await
        .map_err(mcp_error)
}
#[tauri::command]
fn mcp_jobs_state(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    security.jobs.local_list().map_err(mcp_error)
}
#[tauri::command]
fn mcp_cache_state(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    db: State<Database>,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    Ok(
        serde_json::json!({"cache":security.cache.lock().map_err(|_|"缓存状态不可用")?.info(None),"health":db.mcp_quality_health().map_err(mcp_error)?}),
    )
}
#[tauri::command]
fn mcp_clear_cache(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    let result = security
        .cache
        .lock()
        .map_err(|_| "缓存状态不可用")?
        .clear(None);
    security.diagnostics.maintenance("cache_cleared", None);
    Ok(result)
}
#[tauri::command]
fn mcp_rebuild_index(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    db: State<Database>,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    let result = db.mcp_repair_derived();
    security.diagnostics.maintenance(
        if result.is_ok() {
            "index_rebuilt"
        } else {
            "resync_required"
        },
        db.mcp_basis().ok(),
    );
    result.map_err(mcp_error)
}
#[tauri::command]
fn mcp_cancel_job(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    id: String,
) -> Result<(), String> {
    mcp_local(&window)?;
    security.jobs.local_cancel(&id).map_err(mcp_error)
}
#[tauri::command]
fn mcp_cleanup_jobs(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
) -> Result<serde_json::Value, String> {
    mcp_local(&window)?;
    security
        .jobs
        .local_cleanup(chrono::Utc::now().timestamp())
        .map_err(mcp_error)
}
#[tauri::command]
fn mcp_prepare_onboarding(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    args: mcp::onboarding::PrepareArgs,
) -> Result<mcp::onboarding::Receipt, String> {
    mcp_local(&window)?;
    security
        .require_sensitive_notice(&args.permissions)
        .map_err(mcp_error)?;
    if cli::authorization::is_cli(&args.client) {
        return cli::authorization::prepare_at(
            &security,
            &mcp::platform::root().map_err(mcp_error)?,
            &cli::authorization::executable().map_err(mcp_error)?,
            args,
            chrono::Utc::now().timestamp(),
        )
        .map_err(mcp_error);
    }
    mcp::onboarding::require_authorization_available(&args.client).map_err(mcp_error)?;
    mcp::onboarding::prepare_at(
        &security,
        &mcp::platform::root().map_err(mcp_error)?,
        &mcp_executable()?,
        args,
        chrono::Utc::now().timestamp(),
    )
    .map_err(mcp_error)
}
#[tauri::command]
fn mcp_reuse_onboarding(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    id: String,
) -> Result<mcp::onboarding::Receipt, String> {
    mcp_local(&window)?;
    let view = security.view().map_err(mcp_error)?;
    let kind = view
        .clients
        .iter()
        .find(|c| c.id == id)
        .and_then(|c| c.kind.as_deref())
        .unwrap_or_default();
    mcp::onboarding::reuse_at(
        &security,
        &mcp::platform::root().map_err(mcp_error)?,
        &mcp_executable()?,
        &mcp::codex_import::config_home(kind).map_err(mcp_error)?,
        &id,
        chrono::Utc::now().timestamp(),
    )
    .map_err(mcp_error)
}
#[tauri::command]
fn mcp_rotate_onboarding(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    id: String,
) -> Result<mcp::onboarding::Receipt, String> {
    mcp_local(&window)?;
    if security
        .view()
        .map_err(mcp_error)?
        .clients
        .iter()
        .any(|c| c.id == id && c.kind.as_deref() == Some("cli"))
    {
        return cli::authorization::rotate_at(
            &security,
            &mcp::platform::root().map_err(mcp_error)?,
            &cli::authorization::executable().map_err(mcp_error)?,
            &id,
            chrono::Utc::now().timestamp(),
        )
        .map_err(mcp_error);
    }
    mcp::onboarding::rotate_at(
        &security,
        &mcp::platform::root().map_err(mcp_error)?,
        &mcp_executable()?,
        &id,
        chrono::Utc::now().timestamp(),
    )
    .map_err(mcp_error)
}
#[tauri::command]
fn mcp_revoke_client(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    id: String,
) -> Result<(), String> {
    mcp_local(&window)?;
    security.revoke(&id).map_err(mcp_error)
}
#[tauri::command]
fn mcp_delete_revoked_client(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    id: String,
) -> Result<(), String> {
    mcp_local(&window)?;
    security.delete_revoked_client(&id).map_err(mcp_error)
}
#[tauri::command]
fn mcp_update_client(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    id: String,
    permissions: mcp::security::Permissions,
    scope: mcp::scope::Scope,
) -> Result<(), String> {
    mcp_local(&window)?;
    security
        .require_sensitive_notice(&permissions)
        .map_err(mcp_error)?;
    security
        .update_client(&id, permissions, scope)
        .map_err(mcp_error)
}
#[tauri::command]
fn mcp_set_groups(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    groups: mcp::security::Permissions,
) -> Result<(), String> {
    mcp_local(&window)?;
    security
        .require_sensitive_notice(&groups)
        .map_err(mcp_error)?;
    security.set_groups(groups).map_err(mcp_error)
}
#[tauri::command]
fn mcp_set_paused(
    window: tauri::WebviewWindow,
    security: State<McpSecurity>,
    paused: bool,
) -> Result<(), String> {
    mcp_local(&window)?;
    security.pause(paused).map_err(mcp_error)
}
#[tauri::command]
fn delete_backup(app: tauri::AppHandle, db: State<Database>, path: String) -> Result<(), String> {
    db.delete_backup(path)?;
    emit_change(&app)
}
#[tauri::command]
fn cleanup_backups(
    app: tauri::AppHandle,
    db: State<Database>,
    expected: Vec<BackupInfo>,
) -> Result<BackupCleanupResult, String> {
    let result = db.cleanup_backups_checked(Some(&expected))?;
    emit_change(&app)?;
    Ok(result)
}
#[tauri::command]
async fn set_setting(
    app: tauri::AppHandle,
    db: State<'_, Database>,
    key: String,
    value: String,
) -> Result<(), String> {
    let _operation = install_maintenance::admit()?;
    let value = if key == "ui_font_family" {
        let root = recommended_font::root(&app)?;
        tauri::async_runtime::spawn_blocking(move || {
            if value == recommended_font::FAMILY {
                if recommended_font::is_ready(&root) {
                    Ok(value)
                } else {
                    Err("请先下载推荐字体".into())
                }
            } else {
                fonts::validate_selection(&value)
            }
        })
        .await
        .map_err(|error| error.to_string())??
    } else {
        value
    };
    if key == "ui_scale" {
        if !matches!(
            value.as_str(),
            "100" | "110" | "120" | "130" | "140" | "150"
        ) {
            return Err("界面大小仅支持 100% 至 150% 的六档设置".into());
        }
        let previous = db
            .settings()?
            .remove("ui_scale")
            .unwrap_or_else(|| "100".into());
        db.set_setting(key, value.clone())?;
        if let Err(error) = apply_ui_scale(&app, &value) {
            let _ = db.set_setting("ui_scale".into(), previous.clone());
            let _ = apply_ui_scale(&app, &previous);
            return Err(error);
        }
        return emit_change(&app);
    }
    if key == "ui_font_family" {
        recommended_font::save_selection(&app, &db, value)?;
    } else {
        db.set_setting(key, value)?;
    }
    emit_change(&app)
}
#[tauri::command]
fn get_ticket_colors(db: State<Database>) -> Result<Option<String>, String> {
    Ok(db.settings()?.remove("ticket_colors"))
}
fn resize_auxiliary_window(
    window: &tauri::WebviewWindow,
    mut width: f64,
    mut height: f64,
) -> Result<(), String> {
    let monitor = window
        .current_monitor()
        .map_err(|_| "无法读取窗口所在显示器")?;
    let dpi = window.scale_factor().map_err(|_| "无法读取窗口缩放")?;
    if let Some(monitor) = &monitor {
        width = width.min(monitor.work_area().size.width as f64 / dpi);
        height = height.min(monitor.work_area().size.height as f64 / dpi);
    }
    window
        .set_size(tauri::LogicalSize::new(width, height))
        .map_err(|_| "无法调整辅助窗口大小")?;
    if let Some(monitor) = monitor {
        let area = monitor.work_area();
        let position = window.outer_position().map_err(|_| "无法读取窗口位置")?;
        let max_x = (area.position.x + area.size.width as i32 - (width * dpi).ceil() as i32)
            .max(area.position.x);
        let max_y = (area.position.y + area.size.height as i32 - (height * dpi).ceil() as i32)
            .max(area.position.y);
        window
            .set_position(tauri::PhysicalPosition::new(
                position.x.clamp(area.position.x, max_x),
                position.y.clamp(area.position.y, max_y),
            ))
            .map_err(|_| "无法调整窗口位置")?;
    }
    Ok(())
}
#[tauri::command]
fn resize_floating(app: tauri::AppHandle, mini: bool) -> Result<(), String> {
    let state = app.state::<UiScaleState>();
    let factor = *state.0.lock().map_err(|_| "界面大小设置不可用")?;
    let window = app.get_webview_window("floating").ok_or("悬浮窗尚未创建")?;
    resize_auxiliary_window(
        &window,
        444. * factor,
        (if mini { 72. } else { 564. }) * factor,
    )
}
fn apply_ui_scale(app: &tauri::AppHandle, value: &str) -> Result<(), String> {
    let factor = value
        .parse::<f64>()
        .ok()
        .filter(|value| [100., 110., 120., 130., 140., 150.].contains(value))
        .unwrap_or(100.)
        / 100.;
    let state = app.state::<UiScaleState>();
    let mut previous = state.0.lock().map_err(|_| "界面大小设置不可用")?;
    if (*previous - factor).abs() < f64::EPSILON {
        return Ok(());
    }
    let old_factor = *previous;
    // Small fixed-size windows need enough space for their scaled controls.
    if let Some(window) = app.get_webview_window("floating") {
        let height = window
            .inner_size()
            .map_err(|_| "无法读取悬浮窗大小")?
            .height as f64
            / window.scale_factor().map_err(|_| "无法读取悬浮窗缩放")?
            / old_factor;
        let base_height = if height <= 120. { 72. } else { 564. };
        resize_auxiliary_window(&window, 444. * factor, base_height * factor)?;
    }
    if let Some(window) = app.get_webview_window("update-progress") {
        resize_auxiliary_window(&window, 360. * factor, 188. * factor)?;
    }
    for window in app.webview_windows().values() {
        window
            .set_zoom(factor)
            .map_err(|_| "无法调整界面大小，请重试")?;
    }
    *previous = factor;
    Ok(())
}
#[tauri::command]
fn get_ui_scale(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    db: State<Database>,
) -> Result<String, String> {
    let value = db
        .settings()?
        .remove("ui_scale")
        .unwrap_or_else(|| "100".into());
    apply_ui_scale(&app, &value)?;
    // Every WebView needs its own zoom, even when another window already
    // applied this factor while this one was still initializing.
    window
        .set_zoom(
            value
                .parse::<f64>()
                .ok()
                .filter(|value| [100., 110., 120., 130., 140., 150.].contains(value))
                .unwrap_or(100.)
                / 100.,
        )
        .map_err(|_| "无法恢复当前窗口的界面大小，请重试")?;
    Ok(value)
}
#[tauri::command]
async fn list_system_fonts() -> Result<Vec<fonts::SystemFont>, String> {
    tauri::async_runtime::spawn_blocking(fonts::system_fonts)
        .await
        .map_err(|error| error.to_string())?
}
#[tauri::command]
async fn get_ui_font_selection(
    app: tauri::AppHandle,
    db: State<'_, Database>,
) -> Result<fonts::UiFontSelection, String> {
    let requested = db.settings()?.remove("ui_font_family").unwrap_or_default();
    let root = recommended_font::root(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        if requested == recommended_font::FAMILY {
            let ready = recommended_font::is_ready(&root);
            Ok(fonts::UiFontSelection {
                requested,
                effective: if ready {
                    recommended_font::FAMILY.into()
                } else {
                    String::new()
                },
                missing: !ready,
            })
        } else {
            fonts::resolve_selection(requested)
        }
    })
    .await
    .map_err(|error| error.to_string())?
}
#[tauri::command]
fn get_launch_at_login(app: tauri::AppHandle, db: State<Database>) -> Result<bool, String> {
    let actual = app
        .autolaunch()
        .is_enabled()
        .map_err(|error| error.to_string())?;
    let stored = db
        .settings()?
        .get("launch_at_login")
        .and_then(|value| value.parse::<bool>().ok());
    let Some(desired) = stored else {
        db.set_setting("launch_at_login".into(), actual.to_string())?;
        return Ok(actual);
    };
    if desired != actual {
        if desired {
            app.autolaunch().enable()
        } else {
            app.autolaunch().disable()
        }
        .map_err(|error| error.to_string())?;
    }
    Ok(desired)
}
#[tauri::command]
fn set_launch_at_login(
    app: tauri::AppHandle,
    db: State<Database>,
    enabled: bool,
) -> Result<(), String> {
    if enabled {
        app.autolaunch().enable()
    } else {
        app.autolaunch().disable()
    }
    .map_err(|error| error.to_string())?;
    db.set_setting("launch_at_login".into(), enabled.to_string())?;
    emit_change(&app)
}
#[tauri::command]
fn restore_backup(
    app: tauri::AppHandle,
    db: State<Database>,
    path: String,
) -> Result<BackupMergeResult, String> {
    let result = db.restore_backup(path)?;
    if let Ok(enabled) = db.association_enabled() {
        let _ = app.emit(contact_association_ui::SETTING_EVENT, enabled);
    }
    if let Some(enabled) = db
        .settings()?
        .get("launch_at_login")
        .and_then(|value| value.parse::<bool>().ok())
    {
        let _ = if enabled {
            app.autolaunch().enable()
        } else {
            app.autolaunch().disable()
        };
    }
    emit_change(&app)?;
    Ok(result)
}
#[tauri::command]
fn copy_ticket_card(db: State<Database>, id: i64) -> Result<LegalTask, String> {
    db.get_task(id)
}
#[tauri::command]
fn open_task_action(
    app: tauri::AppHandle,
    db: State<Database>,
    request: OpenTaskAction,
) -> Result<(), String> {
    match request.action.as_str() {
        "view" | "edit" | "status" | "urgent" | "complete" | "addSubtask" => {
            db.get_task(request.id)?;
            show_main(&app);
            app.emit("task-ui-action", request)
                .map_err(|error| error.to_string())?;
            return Ok(());
        }
        "archive" => db.archive(request.id)?,
        "delete" => db.soft_delete(request.id)?,
        "restore" => db.restore(request.id)?,
        _ => return Err("不支持的事项操作".into()),
    }
    emit_change(&app)
}
#[tauri::command]
fn toggle_floating(app: tauri::AppHandle) -> Result<bool, String> {
    let visible = get_floating_visible(app.clone())?;
    set_floating_visible(app, !visible)
}
#[tauri::command]
fn get_floating_visible(app: tauri::AppHandle) -> Result<bool, String> {
    let window = app.get_webview_window("floating").ok_or("悬浮窗尚未创建")?;
    window.is_visible().map_err(|error| error.to_string())
}
#[tauri::command]
fn set_floating_visible(app: tauri::AppHandle, visible: bool) -> Result<bool, String> {
    let window = app.get_webview_window("floating").ok_or("悬浮窗尚未创建")?;
    if visible {
        window.show()
    } else {
        window.hide()
    }
    .map_err(|error| error.to_string())?;
    let actual = window.is_visible().map_err(|error| error.to_string())?;
    let _ = app.emit("floating-visibility-changed", actual);
    Ok(actual)
}
#[tauri::command]
fn show_main_window(app: tauri::AppHandle) {
    show_main(&app);
}
#[tauri::command]
fn request_new_task(app: tauri::AppHandle) -> Result<(), String> {
    show_quick_add(&app)
}
#[tauri::command]
fn close_quick_add(window: tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "quick-add" {
        return Err("只允许从快捷新增窗口关闭本窗口".into());
    }
    hide_quick_add(window.app_handle())
}

#[tauri::command]
fn global_shortcut_available(status: State<GlobalShortcutStatus>) -> bool {
    status
        .0
        .lock()
        .map(|value| value.available)
        .unwrap_or(false)
}

#[tauri::command]
fn set_global_shortcut(
    app: tauri::AppHandle,
    db: State<Database>,
    status: State<GlobalShortcutStatus>,
    shortcut: String,
) -> Result<(), String> {
    validate_global_shortcut(&shortcut)?;
    let mut current = status.0.lock().map_err(|_| "快捷键状态暂时不可用")?;
    if current.shortcut == shortcut && current.available {
        return Ok(());
    }
    let previous = current.shortcut.clone();
    let previous_available = current.available;
    if previous_available {
        app.global_shortcut()
            .unregister(previous.as_str())
            .map_err(|error| error.to_string())?;
    }
    if let Err(error) = app.global_shortcut().register(shortcut.as_str()) {
        current.available =
            previous_available && app.global_shortcut().register(previous.as_str()).is_ok();
        return Err(format!(
            "快捷键 {shortcut} 已被其他程序占用或无法注册：{error}"
        ));
    }
    if let Err(error) = db.set_setting("global_shortcut".into(), shortcut.clone()) {
        let _ = app.global_shortcut().unregister(shortcut.as_str());
        current.available = app.global_shortcut().register(previous.as_str()).is_ok();
        return Err(format!("保存快捷键设置失败：{error}"));
    }
    current.shortcut = shortcut;
    current.available = true;
    emit_change(&app)
}

#[tauri::command]
fn save_chart_export(path: String, bytes: Vec<u8>) -> Result<(), String> {
    let target = std::path::PathBuf::from(path);
    let is_png = target
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("png"));
    if !is_png {
        return Err("统计图表只能保存为 PNG 文件".into());
    }
    if bytes.len() < 8 || bytes[..8] != [137, 80, 78, 71, 13, 10, 26, 10] {
        return Err("统计图表文件无效".into());
    }
    std::fs::write(&target, bytes).map_err(|error| format!("保存统计图表失败：{error}"))
}

pub fn run() {
    let background = std::env::args().any(|arg| arg == "--mcp-background");
    let context = tauri::generate_context!();
    #[cfg(debug_assertions)]
    let context = {
        let mut context = context;
        if let Some(root) = std::env::var_os("IN_LINE_MCP_TEST_DATA_ROOT") {
            use sha2::{Digest, Sha256};
            let suffix = Sha256::digest(root.to_string_lossy().as_bytes())
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect::<String>();
            context.config_mut().identifier =
                format!("io.github.bluntvoice.inline.test.{}", &suffix[..16]);
            for window in &mut context.config_mut().app.windows {
                window.data_directory = Some(
                    std::path::PathBuf::from(&root)
                        .join("webviews")
                        .join(&window.label),
                );
            }
        }
        context
    };
    // Invisible windows still default to focus=true in Tauri's WindowConfig.
    // Set both flags before window creation; hiding later cannot undo focus theft.
    let mut context = context;
    if background {
        for window in &mut context.config_mut().app.windows {
            window.visible = false;
            window.focus = false;
        }
    }
    #[cfg(windows)]
    let host_gate = std::sync::Arc::new(
        mcp::platform::HostGate::enter(&context.config().identifier)
            .expect("主程序单实例协调失败，未打开业务库"),
    );
    #[cfg(windows)]
    let setup_gate = host_gate.clone();
    tauri::Builder::default()
        .manage(UiScaleState(Mutex::new(1.)))
        .manage(QuickAddLayer::default())
        .manage(contact_association_ui::AssociationReceipts::default())
        .manage(recommended_font::FontManager::default())
        .register_uri_scheme_protocol("recommended-font", |context, request| {
            let root = recommended_font::root(context.app_handle()).unwrap_or_default();
            recommended_font::serve(&root, request.uri().path())
        })
        .manage(updater::UpdateManager::default())
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|arg| arg == "--mcp-background") {
                show_main(app);
            }
        }))
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _, event| {
                    if event.state == ShortcutState::Pressed {
                        if let Err(error) = show_quick_add(app) {
                            eprintln!("无法打开快捷新增窗口：{error}");
                        }
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(persisted_window_state_flags())
                .build(),
        )
        .setup(move |app| {
            // Single-instance plugin has already resolved secondary launches before opening DB.
            #[cfg(windows)]
            if !setup_gate.owns_database() {
                return Err(
                    std::io::Error::other("已有主程序占有业务库，第二实例未打开数据库").into(),
                );
            }
            let database = Database::open().map_err(std::io::Error::other)?;
            let initial_shortcut = database
                .settings()
                .ok()
                .and_then(|values| values.get("global_shortcut").cloned())
                .filter(|value| valid_global_shortcut(value))
                .unwrap_or_else(|| DEFAULT_GLOBAL_SHORTCUT.into());
            app.manage(database);
            #[cfg(windows)]
            {
                // Corrupt authorization fails closed for MCP while keeping the local UI available.
                if let Ok(security) = mcp::security::Security::open() {
                    let security = std::sync::Arc::new(security);
                    let handle = app.handle().clone();
                    let fault_handle = handle.clone();
                    security
                        .diagnostics
                        .set_notice(std::sync::Arc::new(move || {
                            let _ = fault_handle.emit("mcp-operation-notice", "attention");
                        }));
                    let notice_handle = handle.clone();
                    security
                        .jobs
                        .set_terminal_notice(std::sync::Arc::new(move |state| {
                            let _ = notice_handle.emit("mcp-operation-notice", state);
                        }));
                    let job_handle = handle.clone();
                    if security
                        .jobs
                        .initialize(
                            &handle.state::<Database>(),
                            Some(std::sync::Arc::new(move || {
                                let _ = job_handle.emit("mcp-jobs-changed", ());
                            })),
                        )
                        .is_err()
                    {
                        eprintln!("MCP后台检查点不可用，任务恢复已拒绝");
                    }
                    security.bind_diagnostic_database(handle.state::<Database>().inner().clone());
                    let service_security = security.clone();
                    if mcp::ipc::start(
                        security.clone(),
                        std::sync::Arc::new(move |credentials, tool, args| {
                            let result = mcp::service::execute(
                                &service_security,
                                &handle.state::<Database>(),
                                credentials,
                                tool,
                                args,
                            );
                            if let Ok(v) = &result {
                                if v["replayed"] != true && v["dryRun"] != true {
                                    let status =
                                        v["commitStatus"].as_str().or(v["status"].as_str());
                                    if let Some(kind) = match status {
                                        Some("committed" | "artifact_created") => Some("write"),
                                        Some("needs_user_approval") => Some("approval"),
                                        _ => None,
                                    } {
                                        let _ = handle.emit("mcp-operation-notice", kind);
                                    }
                                }
                            }
                            if matches!(
                                tool,
                                "mutate_task"
                                    | "manage_preferences"
                                    | "request_undo"
                                    | "batch_mutate"
                                    | "manage_business_data"
                                    | "cli_complete_task"
                                    | "cli_create_subtask"
                            ) && result.is_ok()
                            {
                                let _ = handle.emit("data-changed", ());
                                let _ = handle.emit("mcp-audit-changed", ());
                            }
                            result
                        }),
                    )
                    .is_err()
                    {
                        eprintln!("MCP本机协调服务不可用，已拒绝客户端访问");
                    }
                    app.manage(security);
                } else {
                    eprintln!("MCP安全存储不可用，已拒绝客户端访问；请在软件内检查");
                }
            }
            let shortcut_available = match app.global_shortcut().register(initial_shortcut.as_str())
            {
                Ok(()) => true,
                Err(error) => {
                    eprintln!("无法注册全局快捷键 {initial_shortcut}：{error}");
                    false
                }
            };
            app.manage(GlobalShortcutStatus(Mutex::new(GlobalShortcutConfig {
                shortcut: initial_shortcut.clone(),
                available: shortcut_available,
            })));
            let open = MenuItem::with_id(app, "open", "打开主界面", true, None::<&str>)?;
            let add = MenuItem::with_id(app, "add", "新增事项", true, None::<&str>)?;
            let float = MenuItem::with_id(app, "floating", "显示悬浮窗", true, None::<&str>)?;
            let backup = MenuItem::with_id(app, "backup", "立即备份", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&add, &open, &float, &backup, &quit])?;
            let app_icon = app.default_window_icon().cloned();
            if let Some(icon) = app_icon.clone() {
                if let Some(window) = app.get_webview_window("main") {
                    window.set_icon(icon.clone())?;
                }
                if let Some(window) = app.get_webview_window("floating") {
                    window.set_icon(icon.clone())?;
                }
                if let Some(window) = app.get_webview_window("quick-add") {
                    window.set_icon(icon.clone())?;
                }
                if let Some(window) = app.get_webview_window("update-progress") {
                    window.set_icon(icon.clone())?;
                }
            }
            let mut tray_builder = TrayIconBuilder::new();
            if let Some(icon) = app_icon {
                tray_builder = tray_builder.icon(icon);
            }
            let _tray = tray_builder
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_main(app),
                    "add" => {
                        if let Err(error) = show_quick_add(app) {
                            eprintln!("无法打开快捷新增窗口：{error}");
                        }
                    }
                    "floating" => show_floating(app),
                    "backup" => {
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(reason) = create_backup(app.clone()).await {
                                use tauri_plugin_dialog::DialogExt;
                                app.dialog()
                                    .message(reason)
                                    .title("备份未完成")
                                    .show(|_| {});
                            }
                        });
                    }
                    "quit" => quit_when_idle(app),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_floating(tray.app_handle());
                    }
                })
                .build(app)?;
            #[cfg(windows)]
            setup_gate
                .mark_ready()
                .map_err(|e| std::io::Error::other(e.message))?;
            if !background {
                show_main(app.handle());
            }
            #[cfg(windows)]
            tauri::async_runtime::spawn(exit_for_installer(app.handle().clone()));
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                    show_floating(window.app_handle());
                }
            }
            if window.label() == "quick-add" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    if let Err(error) = hide_quick_add(window.app_handle()) {
                        eprintln!("无法关闭快捷新增窗口：{error}");
                    }
                }
            }
            if window.label() == "update-progress" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(with_maintenance_gate(tauri::generate_handler![
            bootstrap,
            needs_timeline_upgrade_notice,
            list_tasks,
            save_task,
            contact_association_ui::contact_association_enabled,
            contact_association_ui::set_contact_association_enabled,
            contact_association_ui::suggest_contact_departments,
            contact_association_ui::save_associated_task,
            contact_association_ui::create_associated_subtask,
            set_task_ticket_color,
            create_subtask,
            set_task_status,
            set_task_urgent,
            move_task,
            delete_task,
            restore_task,
            permanently_delete_tasks,
            empty_trash,
            archive_task,
            get_subtask_completion_state,
            complete_task,
            archive_task_group,
            delete_task_group,
            merge_tasks,
            resolve_import_conflict,
            list_parent_task_candidates,
            list_subtasks,
            set_parent_task,
            reorder_subtasks,
            get_logs,
            get_work_events,
            void_work_event,
            process_round,
            complete_round,
            enqueue_task,
            reopen_task,
            get_work_calendar,
            get_statistics,
            get_statistics_details,
            get_statistics_trend_details,
            add_log,
            update_log,
            delete_log,
            add_master,
            delete_master,
            move_master,
            queue_ahead,
            ticket_snapshot,
            list_backups,
            backup_overview,
            create_backup,
            import_backup,
            open_backup_directory,
            mcp_connection_guide,
            mcp_security_state,
            mcp_storage_state,
            mcp_migrate_storage,
            mcp_authorization_diagnostic,
            mcp_acknowledge_sensitive_notice,
            mcp_fault_state,
            mcp_fault_action,
            mcp_maintenance_preview,
            mcp_maintenance_cancel,
            mcp_maintenance_confirm,
            mcp_jobs_state,
            mcp_cache_state,
            mcp_clear_cache,
            mcp_rebuild_index,
            mcp_cancel_job,
            mcp_cleanup_jobs,
            mcp_prepare_onboarding,
            mcp_reuse_onboarding,
            mcp_rotate_onboarding,
            mcp_revoke_client,
            mcp_delete_revoked_client,
            mcp_update_client,
            mcp_set_groups,
            mcp_set_paused,
            mcp_audit_state,
            mcp_resolve_undo,
            mcp_batch_state,
            mcp_set_batch_limit,
            mcp_resolve_batch,
            delete_backup,
            cleanup_backups,
            set_setting,
            get_ticket_colors,
            list_system_fonts,
            get_ui_font_selection,
            get_ui_scale,
            recommended_font::get_recommended_font_status,
            recommended_font::download_recommended_font,
            get_launch_at_login,
            set_launch_at_login,
            restore_backup,
            copy_ticket_card,
            open_task_action,
            toggle_floating,
            get_floating_visible,
            set_floating_visible,
            resize_floating,
            show_main_window,
            request_new_task,
            close_quick_add,
            global_shortcut_available,
            set_global_shortcut,
            save_chart_export,
            updater::check_for_update,
            updater::get_update_progress,
            updater::show_update_progress,
            updater::hide_update_progress
        ]))
        .run(context)
        .expect("In Line 启动失败");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_visibility_is_not_restored_on_startup() {
        assert!(!persisted_window_state_flags().contains(StateFlags::VISIBLE));
    }

    #[test]
    fn global_shortcut_validation_accepts_custom_combinations_and_rejects_reserved_ones() {
        assert!(valid_global_shortcut("Ctrl+Alt+K"));
        assert!(valid_global_shortcut("Alt+Shift+8"));
        assert!(valid_global_shortcut("Ctrl+F10"));
        assert!(!valid_global_shortcut("I"));
        assert!(!valid_global_shortcut("Shift+I"));
        assert!(!valid_global_shortcut("Super+I"));
        assert!(!valid_global_shortcut("Alt+F4"));
    }

    #[test]
    fn chart_export_only_writes_png_data_to_png_paths() {
        let path =
            std::env::temp_dir().join(format!("in-line-chart-export-{}.png", std::process::id()));
        let png = vec![137, 80, 78, 71, 13, 10, 26, 10, 1, 2, 3];
        save_chart_export(path.to_string_lossy().into_owned(), png.clone()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), png);
        std::fs::remove_file(path).unwrap();
        assert!(save_chart_export("report.txt".into(), vec![1, 2, 3]).is_err());
        assert!(save_chart_export("report.png".into(), vec![1, 2, 3]).is_err());
    }
}
