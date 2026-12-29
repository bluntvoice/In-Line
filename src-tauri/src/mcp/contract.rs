use chrono::{Local, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const API_VERSION: u32 = 1;
pub const TOOLS: [&str; 16] = [
    "get_capabilities",
    "get_report_summary",
    "list_report_items",
    "query_tasks",
    "query_task_history",
    "query_work_calendar",
    "manage_saved_query",
    "mutate_task",
    "manage_preferences",
    "request_undo",
    "batch_mutate",
    "manage_business_data",
    "query_changes",
    "manage_jobs",
    "inspect_data",
    "get_diagnostic",
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Credentials {
    pub client_id: String,
    pub token: String,
}
impl Credentials {
    pub fn from_env() -> Self {
        Self {
            client_id: std::env::var("IN_LINE_MCP_CLIENT_ID").unwrap_or_default(),
            token: std::env::var("IN_LINE_MCP_TOKEN").unwrap_or_default(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct McpError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub retry_after_seconds: Option<u64>,
}
impl McpError {
    pub fn new(code: &str) -> Self {
        let message = match code {
            "unauthenticated" => "请在In Line软件设置中为当前客户端授权并配置环境凭证",
            "revoked" => "客户端授权已撤销，请由用户在软件内重新授权",
            "client_not_revoked" => "请先撤销该客户端授权，再执行删除",
            "paused" => "MCP已由用户暂停，请由用户在软件内恢复",
            "sensitive_notice_required" => "首次启用完整读取或写入须在软件内确认风险提示",
            "forbidden" => "当前客户端没有所需权限或事项超出授权范围",
            "conflict" => "字段、版本或业务状态已改变，请重新读取并由用户确认冲突",
            "idempotency_conflict" => "该请求键已用于不同操作，未重复写入",
            "possible_duplicate" => "发现同名候选事项，请先检索并由用户确认是否仍需新建；未合并或写入",
            "needs_disambiguation" => "存在多个匹配事项，请用户指定稳定ID或永久编号",
            "business_rule" => "操作违反软件业务规则，未提交任何变更",
            "result_unknown" => "提交结果不确定；禁止换新请求键或盲目重放，请用原请求键核验回执",
            "authorization_changed" => "操作期间授权发生变化，结果未释放；写入可能已提交，禁止换键重做，请按当前权限用原幂等键核验",
            "incompatible" => "接口或授权存储版本不兼容，请升级并重新检查连接",
            "rate_limited" => "调用过于频繁，请等待冷却后重试",
            "invalid_arguments" => "参数无效：只接受白名单字段；日期须为YYYY-MM-DD，时间范围为RFC3339；分页1至100，后续offset必须绑定快照且不能与cursor混用",
            "unsupported" => "当前阶段不提供此操作",
            "host_unavailable" => "主程序协调服务不可用，请启动或升级In Line后检查连接",
            "security_unavailable" => "安全存储不可用；请在软件内检查授权，禁止自动恢复旧凭证",
            "authorization_storage_mismatch" => "授权文件与当前窗口状态不一致，已停止签发或显示有效授权；未自动覆盖原授权，请保留现场并检查授权存储",
              "storage_redirected" => "当前环境将安全存储重定向到另一份文件，已停止读取；请在 In Line 中检查存储迁移，不要重复授权或重试旧提示词",
              "storage_migration_required" => "旧版 MCP 安全存储需要由 In Line 软件内确认迁移；未创建空授权、未回退读取旧副本，请先完成软件内迁移",
              "storage_migration_conflict" => "安全存储目标已存在、来源已变化或含未知状态，未覆盖或合并；请保留两边文件并重新核对迁移状态",
            "onboarding_unavailable" => "当前客户端自动接入仍在验证，入口暂未开放",
            "onboarding_credentials_unavailable" => "无法安全复用所选客户端的有效凭证；可由用户明确选择同一客户端“轮换并接入”（旧凭证立即失效）。未新建授权、未自动轮换或更改权限",
            "import_expired" => "接入提示词已过期，请回到软件重新发起接入",
            "import_used" => "本次接入已执行，不能重复使用；请查看已有结果",
            "import_in_doubt" => "接入曾中断，配置结果尚待核验；未自动重试或修改授权",
            "import_conflict" => "客户端配置冲突或发生变化，未覆盖其他配置",
            "import_invalid" => "接入包或客户端配置无效，未读取业务数据",
            "import_authorization_missing" => "接入包对应的 Codex 授权未找到，请在 In Line 中重新授权并复制新提示词；未修改客户端配置，未自动补建权限",
            "import_failed" => "接入验证失败，请在软件内检查；未回显凭证",
            "snapshot_expired" => "查询快照已过期或服务已重启，请重新开始查询",
            "cursor_invalid" => "分页参数、客户端或查询条件与快照不一致，请重新查询",
            "snapshot_invalid" => "数据代际或事项授权范围变化，旧快照结果未释放",
            "resync_required" => "变更游标或派生索引失效，请重新全量同步；缺失历史不能重建为真实事件",
            "waiter_cancelled" => "本次等待已取消，共享任务不受影响",
            "job_not_complete" => "后台任务尚未完整成功，不能领取部分结果为最终结果",
            "result_expired" => "临时任务结果已过7天保留期，请明确重新查询",
            "pause_expired" => "后台任务自首次限流暂停已达30分钟，已停止并释放资源",
            "recovery_expired" => "持久检查点已超过原24小时恢复窗口，未自动续期或重放",
            "clock_invalid" => "本机时钟倒退，无法可靠核验任务有效期，已停止恢复",
            "resource_limit" => "查询资源超过本机安全上限，请缩小范围或结束旧查询",
            "not_found" => "未找到当前授权范围内的事项或查询",
            "explicit_intent_required" => "保存或删除命名查询须有用户明确要求及写入授权",
            _ => "操作失败，请在本机检查软件状态；未自动修改业务数据",
        };
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
            retry_after_seconds: None,
        }
    }
}
impl From<String> for McpError {
    fn from(_: String) -> Self {
        Self::new("internal_error")
    }
}
impl std::fmt::Display for McpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for McpError {}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    pub api_version: u32,
    pub request_id: String,
    pub status: String,
    pub data: Option<Value>,
    pub error: Option<Value>,
}
impl Envelope {
    pub fn result(id: String, result: Result<Value, McpError>) -> Self {
        match result {
            Ok(data) => Self {
                api_version: API_VERSION,
                request_id: id,
                status: "ok".into(),
                data: Some(data),
                error: None,
            },
            Err(error) => {
                let mut detail = serde_json::to_value(error).expect("error serializable");
                detail["errorId"] = serde_json::json!(id);
                detail["diagnosticAvailability"] = serde_json::json!("host_record_if_reached");
                Self {
                    api_version: API_VERSION,
                    request_id: id,
                    status: "error".into(),
                    data: None,
                    error: Some(detail),
                }
            }
        }
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CapabilityArgs {}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DateRangeArgs {
    #[serde(default)]
    pub explicit_requery: bool,
    pub start_date: String,
    pub end_date: String,
    pub filters: Option<super::query_types::QueryFilters>,
    pub snapshot: Option<String>,
    pub timezone_offset_minutes: Option<i32>,
}
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportItemsArgs {
    pub start_date: String,
    pub end_date: String,
    /// 每页1至100条，默认100；超过上限明确拒绝。
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub filters: Option<super::query_types::QueryFilters>,
    pub snapshot: Option<String>,
    pub cursor: Option<String>,
    pub timezone_offset_minutes: Option<i32>,
}
pub fn report_range(start: &str, end: &str) -> Result<(String, String, i32), McpError> {
    let invalid = || McpError::new("invalid_arguments");
    let s = NaiveDate::parse_from_str(start, "%Y-%m-%d").map_err(|_| invalid())?;
    let e = NaiveDate::parse_from_str(end, "%Y-%m-%d").map_err(|_| invalid())?;
    if s.format("%Y-%m-%d").to_string() != start
        || e.format("%Y-%m-%d").to_string() != end
        || e < s
        || (e - s).num_days() > 370
    {
        return Err(invalid());
    }
    let start = Local
        .from_local_datetime(&s.and_hms_opt(0, 0, 0).ok_or_else(invalid)?)
        .single()
        .ok_or_else(invalid)?;
    let end = Local
        .from_local_datetime(
            &e.succ_opt()
                .ok_or_else(invalid)?
                .and_hms_opt(0, 0, 0)
                .ok_or_else(invalid)?,
        )
        .single()
        .ok_or_else(invalid)?;
    Ok((
        start.to_rfc3339(),
        end.to_rfc3339(),
        start.offset().local_minus_utc() / 60,
    ))
}
