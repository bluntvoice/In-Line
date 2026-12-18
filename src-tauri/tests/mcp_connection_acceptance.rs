//! P2-D acceptance uses only fresh synthetic stores and test-owned stdio children.
//! Never opens a real Codex home, installs software, or performs an allowed MCP write.
#![cfg(windows)]
use in_line_lib::{
    database::Database,
    mcp::{
        contract::Credentials,
        ipc,
        onboarding::{self, PrepareArgs},
        platform,
        security::{Grant, Permissions, Scope, Security},
        service,
    },
    models::TaskInput,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
};

// Write only explicit metadata fields, never raw requests, responses, config or stores.
// Direct stdout keeps these records in ordinary CI logs without changing the Workflow
// or requiring --nocapture. Normal test assertions and failure behavior are unchanged.
fn record(event: &str, fields: Value) {
    use std::io::Write;
    let row = json!({"schema":1,"event":event,"fields":fields});
    let mut output = std::io::stdout().lock();
    writeln!(output, "P2D_EVIDENCE {row}").unwrap();
}
fn creation_time(child: &Child) -> u64 {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
    let mut created: FILETIME = unsafe { std::mem::zeroed() };
    let mut exit = created;
    let mut kernel = created;
    let mut user = created;
    let result = unsafe {
        GetProcessTimes(
            child.raw_handle().unwrap(),
            &mut created,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    assert_ne!(result, 0, "test-owned process creation time unavailable");
    ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64
}

// Keep protocol/process ownership explicit: EOF and wait() prove the old child exited.
// Deadlines fail the test; they are not product timeouts or forced termination rules.
struct Connection {
    child: Child,
    input: Option<ChildStdin>,
    lines: Lines<BufReader<ChildStdout>>,
    sequence: u64,
    case: &'static str,
    created: u64,
}
impl Connection {
    async fn open(f: &Fixture, credentials: Option<&Credentials>) -> Self {
        let mut command = f.command();
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(c) = credentials {
            command
                .env("IN_LINE_MCP_CLIENT_ID", &c.client_id)
                .env("IN_LINE_MCP_TOKEN", &c.token);
        }
        let mut child = command.spawn().expect("spawn synthetic sidecar");
        let created = creation_time(&child);
        record(
            "connection_start",
            json!({"case":f.case,"pid":child.id(),"created":created,
            "sidecarSha256":format!("{:x}",Sha256::digest(std::fs::read(env!("CARGO_BIN_EXE_in-line-mcp")).unwrap()))}),
        );
        let input = child.stdin.take();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut connection = Self {
            child,
            input,
            lines,
            sequence: 0,
            case: f.case,
            created,
        };
        let initialized = connection
            .request(
                "initialize",
                json!({
                    "protocolVersion":"2025-11-25", "capabilities":{},
                    "clientInfo":{"name":"isolated-p2d-acceptance","version":"1"}
                }),
            )
            .await;
        assert!(
            initialized.get("result").is_some(),
            "initialize result missing"
        );
        connection
            .send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        connection
    }
    async fn send(&mut self, message: Value) {
        let bytes = serde_json::to_vec(&message).unwrap();
        let input = self.input.as_mut().unwrap();
        input.write_all(&bytes).await.unwrap();
        input.write_all(b"\n").await.unwrap();
        input.flush().await.unwrap();
    }
    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.sequence += 1;
        let id = self.sequence;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await;
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let line = self
                    .lines
                    .next_line()
                    .await
                    .expect("protocol read")
                    .expect("unexpected EOF");
                // Do not include raw responses/arguments in diagnostics, even on failure.
                let response: Value =
                    serde_json::from_str(&line).expect("JSON protocol output required");
                assert_eq!(response["jsonrpc"], "2.0");
                if response["id"] == id {
                    return response;
                }
                assert!(
                    response.get("method").is_some(),
                    "unexpected protocol response id"
                );
            }
        })
        .await
        .expect("synthetic protocol deadline exceeded")
    }
    async fn call(&mut self, name: &str, arguments: Value) -> Value {
        let response = self
            .request("tools/call", json!({"name":name,"arguments":arguments}))
            .await;
        assert!(response.get("error").is_none(), "unexpected JSON-RPC error");
        let result = &response["result"];
        let body = result["structuredContent"].clone();
        assert!(body.is_object(), "structured MCP envelope required");
        assert_eq!(result["isError"], body["status"] == "error");
        let mut fields = json!({"case":self.case,"pid":self.child.id(),"tool":name,
            "status":body["status"],"errorCode":body["error"]["code"]});
        if name == "get_capabilities" && body["status"] == "ok" {
            for field in [
                "permissions",
                "scope",
                "credentialResolution",
                "verificationScope",
                "softwareVersion",
                "mcpVersion",
                "schemaVersion",
                "commit",
            ] {
                fields[field] = body["data"][field].clone();
            }
        }
        if name == "query_tasks" && body["status"] == "ok" {
            fields["returnedItems"] = json!(body["data"]["items"].as_array().map(Vec::len));
            fields["total"] = body["data"]["total"].clone();
        }
        record("tool_result", fields);
        body
    }
    fn still_running(&mut self, original_pid: u32) {
        assert_eq!(self.child.id(), Some(original_pid));
        assert!(
            self.child.try_wait().unwrap().is_none(),
            "original sidecar ended"
        );
        assert_eq!(creation_time(&self.child), self.created);
        record(
            "same_process_alive",
            json!({"case":self.case,"pid":original_pid,"created":self.created}),
        );
    }
    async fn eof(mut self) {
        let pid = self.child.id().unwrap();
        drop(self.input.take());
        let status = tokio::time::timeout(Duration::from_secs(30), self.child.wait())
            .await
            .expect("test-owned sidecar did not exit after EOF")
            .unwrap();
        assert!(status.success(), "sidecar EOF exit was not successful");
        assert!(
            self.child.try_wait().unwrap().is_some(),
            "exit not observed on original child handle"
        );
        assert!(
            self.lines.next_line().await.unwrap().is_none(),
            "extra protocol output after EOF"
        );
        let mut stderr = Vec::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_end(&mut stderr)
            .await
            .unwrap();
        assert!(stderr.is_empty(), "unexpected sidecar stderr (redacted)");
        record(
            "connection_eof_exit",
            json!({"case":self.case,"pid":pid,"created":self.created,"exitCode":status.code(),"stdoutEof":true,"stderrEmpty":true}),
        );
    }
}

struct Fixture {
    case: &'static str,
    root: PathBuf,
    security: Arc<Security>,
    db: Arc<Database>,
}
impl Fixture {
    fn new(case: &'static str) -> Self {
        let root =
            std::env::temp_dir().join(format!("inline-p2d-{}", platform::random_secret().unwrap()));
        Self::at_root(case, root)
    }

    fn at_root(case: &'static str, root: PathBuf) -> Self {
        std::fs::create_dir_all(root.join("codex")).unwrap();
        let security = Arc::new(Security::open_at(root.join("security")).unwrap());
        let db = Arc::new(Database::open_at(root.join("synthetic.db")).unwrap());
        let sec = security.clone();
        let database = db.clone();
        ipc::start(
            security.clone(),
            Arc::new(move |c, t, a| service::execute(&sec, &database, c, t, a)),
        )
        .unwrap();
        Self {
            root,
            security,
            db,
            case,
        }
    }
    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_in-line-mcp"));
        c.env("IN_LINE_MCP_TEST_SECURITY_ROOT", self.root.join("security"))
            .env("IN_LINE_MCP_TEST_CODEX_HOME", self.root.join("codex"))
            .env(
                "IN_LINE_MCP_TEST_HOST_EXE",
                std::env::current_exe().unwrap(),
            )
            .env(
                "IN_LINE_MCP_TEST_CLIENT_EXE",
                std::env::current_exe().unwrap(),
            )
            .env_remove("IN_LINE_MCP_CLIENT_ID")
            .env_remove("IN_LINE_MCP_TOKEN")
            .creation_flags(0x08000000);
        c
    }
    fn prepare(&self, permissions: Permissions, scope: Scope) -> onboarding::Receipt {
        onboarding::prepare_at(
            &self.security,
            &self.root.join("security"),
            std::path::Path::new(env!("CARGO_BIN_EXE_in-line-mcp")),
            PrepareArgs {
                client: "codex".into(),
                permissions,
                scope,
            },
            chrono::Utc::now().timestamp(),
        )
        .unwrap()
    }
    async fn import(&self, receipt: &onboarding::Receipt) -> Value {
        let output = tokio::time::timeout(
            Duration::from_secs(30),
            self.command()
                .args(["--import-client", &receipt.package_id])
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        // Do not print the package, config, credential, token digest or raw stdout.
        assert!(
            output.status.success(),
            "synthetic importer failed; output redacted"
        );
        assert!(output.stderr.is_empty(), "importer stderr redacted");
        let result: Value = serde_json::from_slice(&output.stdout).expect("importer JSON required");
        assert_eq!(result["status"], "ok");
        assert_eq!(result["data"]["configurationVerified"], true);
        assert_eq!(result["data"]["currentSessionVerified"], false);
        assert!(
            result["data"]["clientId"] == receipt.client_id,
            "imported identity mismatch"
        );
        record(
            "import_result",
            json!({"case":self.case,"exitCode":output.status.code(),
            "configurationChanged":result["data"]["configurationChanged"],
            "configurationVerified":true,"currentSessionVerified":false,"identityMatches":true}),
        );
        result
    }
    fn config(&self) -> PathBuf {
        self.root.join("codex/config.toml")
    }
    fn credentials(&self) -> Credentials {
        let config = std::fs::read_to_string(self.config())
            .unwrap()
            .parse::<toml_edit::DocumentMut>()
            .unwrap();
        let env = &config["mcp_servers"]["in_line"]["env"];
        Credentials {
            client_id: env["IN_LINE_MCP_CLIENT_ID"].as_str().unwrap().into(),
            token: env["IN_LINE_MCP_TOKEN"].as_str().unwrap().into(),
        }
    }
    fn seed(&self, title: &str, department: &str) -> i64 {
        // Fixture provisioning through the existing database API, never a positive MCP write.
        let input: TaskInput = serde_json::from_value(json!({
            "title":title,"department":department,"departments":[department],
            "contact":"synthetic contact","contacts":["synthetic contact"],"taskType":"T",
            "details":"synthetic private detail","internalNotes":"synthetic private note",
            "status":"pending","priority":"normal","workload":"standard","isUrgent":false,
            "urgentRequester":"","urgentReason":""
        }))
        .unwrap();
        self.db.save_task(input).unwrap().id
    }
}
fn ok(body: Value) -> Value {
    assert_eq!(body["status"], "ok");
    body["data"].clone()
}
fn denied(body: Value, code: &str) {
    assert_eq!(body["status"], "error");
    assert_eq!(body["error"]["code"], code);
    assert!(
        body["data"].is_null(),
        "error must not disclose business data"
    );
}
async fn titles(connection: &mut Connection, ids: &[i64]) -> Vec<String> {
    let data = ok(connection
        .call(
            "query_tasks",
            json!({"filters":{"ids":ids},"projection":["id","title"]}),
        )
        .await);
    data["items"]
        .as_array()
        .expect("query page items")
        .iter()
        .map(|v| v["title"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn p2d_d01_first_import_authorized_sentinel_credentials_and_d05_eof_reconnect() {
    let f = Fixture::new("D01-first-D05");
    let sentinel = f.seed("p2d-first-sentinel", "A");
    assert!(f.security.view().unwrap().clients.is_empty());
    let receipt = f.prepare(Permissions::default(), Scope::default());
    assert_eq!(f.security.view().unwrap().clients.len(), 1);
    assert!(receipt.expires_at > chrono::Utc::now().timestamp());
    f.import(&receipt).await;
    let credentials = f.credentials();
    assert!(
        credentials.client_id == receipt.client_id,
        "config identity mismatch"
    );
    let mut original = Connection::open(&f, Some(&credentials)).await;
    let caps = ok(original.call("get_capabilities", json!({})).await);
    assert!(
        caps["clientId"] == receipt.client_id,
        "protocol identity mismatch"
    );
    assert_eq!(caps["verificationScope"], "thisToolCall");
    assert_eq!(caps["sidecarBuild"]["exactCommit"], caps["commit"]);
    if let Ok(expected) = std::env::var("GITHUB_SHA") {
        assert_eq!(caps["commit"], expected);
    }
    assert_eq!(
        titles(&mut original, &[sentinel]).await,
        vec!["p2d-first-sentinel"]
    );
    original.eof().await; // Held Child handle confirms old process exit, not just cancellation.
    let mut reconnected = Connection::open(&f, Some(&credentials)).await;
    assert_eq!(
        titles(&mut reconnected, &[sentinel]).await,
        vec!["p2d-first-sentinel"]
    );
    reconnected.eof().await; // Driver-created connection, never Codex automatic recovery.
}

#[tokio::test]
async fn p2d_d01_unbound_missing_invalid_and_mismatched_credentials_are_rejected() {
    // No import/runtime binding in this fresh fixture: an explicitly authorized
    // binding refresh is a separate case, not a credential-rejection bypass.
    let f = Fixture::new("D01-rejected");
    f.seed("p2d-inaccessible-sentinel", "A");
    let issued = f
        .security
        .grant(Grant {
            name: "synthetic credential rejection".into(),
            permissions: Permissions::default(),
            scope: Scope::default(),
        })
        .unwrap();
    let credentials = Credentials {
        client_id: issued.client_id,
        token: issued.token,
    };
    let other = f
        .security
        .grant(Grant {
            name: "synthetic mismatch".into(),
            permissions: Permissions::default(),
            scope: Scope::default(),
        })
        .unwrap();
    let invalid = Credentials {
        client_id: credentials.client_id.clone(),
        token: "not-a-valid-token".into(),
    };
    let mismatched = Credentials {
        client_id: credentials.client_id.clone(),
        token: other.token,
    };
    for creds in [None, Some(&invalid), Some(&mismatched)] {
        let mut rejected = Connection::open(&f, creds).await;
        denied(
            rejected.call("get_capabilities", json!({})).await,
            "unauthenticated",
        );
        denied(
            rejected.call("query_tasks", json!({})).await,
            "unauthenticated",
        );
        rejected.eof().await;
    }
}

#[tokio::test]
async fn p2d_d03_equivalent_import_preserves_active_transport_host_policy_and_loaded_credentials() {
    let f = Fixture::new("D03");
    let sentinel = f.seed("p2d-active-sentinel", "A");
    std::fs::write(f.config(), "# synthetic host policy\nmodel='keep-model'\n[mcp_servers.other]\ncommand='keep-other'\nargs=[]\n").unwrap();
    let receipt = f.prepare(Permissions::default(), Scope::default());
    f.import(&receipt).await;
    let credentials = f.credentials();
    let mut original = Connection::open(&f, Some(&credentials)).await;
    let pid = original.child.id().unwrap();
    ok(original.call("get_capabilities", json!({})).await);
    let mut document = std::fs::read_to_string(f.config())
        .unwrap()
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    document["mcp_servers"]["other"]["command"] = toml_edit::value("updated-other");
    document["mcp_servers"]["in_line"]["default_tools_approval_mode"] = toml_edit::value("prompt");
    let before = document.to_string();
    std::fs::write(f.config(), &before).unwrap();
    platform::Descriptor::new(false)
        .unwrap()
        .apply(&f.config())
        .unwrap();
    let location = platform::file_location(&f.config()).unwrap().1;
    let auth = std::fs::read(f.root.join("security/authorization.dpapi")).unwrap();
    for _ in 0..2 {
        let reused = onboarding::reuse_at(
            &f.security,
            &f.root.join("security"),
            std::path::Path::new(env!("CARGO_BIN_EXE_in-line-mcp")),
            &f.root.join("codex"),
            &receipt.client_id,
            chrono::Utc::now().timestamp(),
        )
        .unwrap();
        assert_eq!(
            f.import(&reused).await["data"]["configurationChanged"],
            false
        );
        assert!(
            std::fs::read_to_string(f.config()).unwrap() == before,
            "equivalent import changed config"
        );
        assert_eq!(platform::file_location(&f.config()).unwrap().1, location);
        original.still_running(pid);
        let caps = ok(original.call("get_capabilities", json!({})).await);
        assert_eq!(caps["credentialResolution"]["changed"], false);
        assert_eq!(
            titles(&mut original, &[sentinel]).await,
            vec!["p2d-active-sentinel"]
        );
    }
    assert_eq!(f.security.view().unwrap().clients.len(), 1);
    assert!(
        std::fs::read(f.root.join("security/authorization.dpapi")).unwrap() == auth,
        "equivalent import changed authorization"
    );
    // A disk-only credential edit must not be reported as a change in loaded credentials.
    document["mcp_servers"]["in_line"]["env"]["IN_LINE_MCP_TOKEN"] =
        toml_edit::value("0".repeat(64));
    std::fs::write(f.config(), document.to_string()).unwrap();
    assert!(
        f.credentials().token != credentials.token,
        "synthetic disk edit missing"
    );
    let failed = onboarding::reuse_at(
        &f.security,
        &f.root.join("security"),
        std::path::Path::new(env!("CARGO_BIN_EXE_in-line-mcp")),
        &f.root.join("codex"),
        &receipt.client_id,
        chrono::Utc::now().timestamp(),
    );
    assert_eq!(
        failed.err().unwrap().code,
        "onboarding_credentials_unavailable"
    );
    original.still_running(pid);
    let caps = ok(original.call("get_capabilities", json!({})).await);
    assert_eq!(caps["credentialResolution"]["changed"], false);
    assert_eq!(
        titles(&mut original, &[sentinel]).await,
        vec!["p2d-active-sentinel"]
    );
    assert_eq!(f.security.view().unwrap().clients.len(), 1);
    assert!(
        std::fs::read(f.root.join("security/authorization.dpapi")).unwrap() == auth,
        "failed reuse changed authorization"
    );
    std::fs::write(f.config(), before).unwrap();
    original.eof().await;
}

#[tokio::test]
async fn p2d_d04_original_connection_enforces_live_intersection_scope_pause_and_revocation() {
    let f = Fixture::new("D04");
    let a = f.seed("p2d-A-sentinel", "A");
    let b = f.seed("p2d-B-sentinel", "B");
    let receipt = f.prepare(
        Permissions {
            regular_read: true,
            full_read: true,
            write: true,
        },
        Scope::default(),
    );
    // Global defaults limit the broader client grant. No positively authorized write is sent.
    f.import(&receipt).await;
    let credentials = f.credentials();
    let other = f
        .security
        .grant(Grant {
            name: "synthetic unaffected client".into(),
            permissions: Permissions::default(),
            scope: Scope::default(),
        })
        .unwrap();
    let other_credentials = Credentials {
        client_id: other.client_id,
        token: other.token,
    };
    let mut original = Connection::open(&f, Some(&credentials)).await;
    let mut control = Connection::open(&f, Some(&other_credentials)).await;
    let pid = original.child.id().unwrap();
    let caps = ok(original.call("get_capabilities", json!({})).await);
    assert_eq!(
        caps["permissions"],
        json!({"regularRead":true,"fullRead":false,"write":false})
    );
    assert_eq!(titles(&mut original, &[a, b]).await.len(), 2);
    denied(
        original
            .call("query_tasks", json!({"projection":["id","details"]}))
            .await,
        "forbidden",
    );
    let write_args = json!({"action":"create","task":{"title":"must-not-exist","departments":["A"],"contacts":["synthetic"],"taskType":"T"},
        "idempotencyKey":"p2d-denied-write","intent":{"summary":"synthetic denied request","explicitUserRequest":true},"reason":"synthetic negative test"});
    denied(
        original.call("mutate_task", write_args.clone()).await,
        "forbidden",
    );
    f.security
        .update_client(
            &receipt.client_id,
            Permissions::default(),
            Scope {
                departments: Some(vec!["A".into()]),
                task_types: Some(vec!["T".into()]),
            },
        )
        .unwrap();
    f.security
        .set_groups(Permissions {
            regular_read: true,
            full_read: true,
            write: true,
        })
        .unwrap();
    original.still_running(pid);
    let caps = ok(original.call("get_capabilities", json!({})).await);
    assert_eq!(
        caps["permissions"],
        json!({"regularRead":true,"fullRead":false,"write":false})
    );
    assert_eq!(titles(&mut original, &[a, b]).await, vec!["p2d-A-sentinel"]);
    denied(
        original
            .call("query_tasks", json!({"projection":["id","details"]}))
            .await,
        "forbidden",
    );
    assert!(
        titles(&mut original, &[b]).await.is_empty(),
        "out-of-scope id leaked"
    );
    denied(original.call("mutate_task", write_args).await, "forbidden");
    let control_before = ok(control.call("get_capabilities", json!({})).await);
    assert_eq!(titles(&mut control, &[a, b]).await.len(), 2);
    f.security
        .update_client(
            &receipt.client_id,
            Permissions {
                regular_read: false,
                full_read: false,
                write: false,
            },
            Scope::default(),
        )
        .unwrap();
    // P3-A: capabilities requires authentication, not regularRead.
    let no_read = ok(original.call("get_capabilities", json!({})).await);
    assert_eq!(
        no_read["permissions"],
        json!({"regularRead":false,"fullRead":false,"write":false})
    );
    record(
        "p3a_capabilities_without_regular_read",
        json!({"status":"ok","permissions":no_read["permissions"],"verifiedScope":no_read["verificationScope"]}),
    );
    denied(original.call("query_tasks", json!({})).await, "forbidden");
    assert_eq!(titles(&mut control, &[a, b]).await.len(), 2);
    f.security.pause(true).unwrap();
    denied(original.call("get_capabilities", json!({})).await, "paused");
    f.security.pause(false).unwrap();
    f.security.revoke(&receipt.client_id).unwrap();
    denied(
        original.call("get_capabilities", json!({})).await,
        "revoked",
    );
    denied(original.call("query_tasks", json!({})).await, "revoked");
    original.still_running(pid);
    let control_after = ok(control.call("get_capabilities", json!({})).await);
    assert!(
        control_after["clientId"] == control_before["clientId"],
        "other identity changed"
    );
    assert_eq!(control_after["permissions"], control_before["permissions"]);
    assert_eq!(control_after["scope"], control_before["scope"]);
    assert_eq!(titles(&mut control, &[a, b]).await.len(), 2);
    // Both denied write requests left exactly the two provisioned synthetic tasks.
    assert_eq!(ok(control.call("query_tasks", json!({})).await)["total"], 2);
    original.eof().await;
    control.eof().await;
}

fn ro1_fixture(case: &'static str) -> (Fixture, Credentials, i64) {
    let f = Fixture::new(case);
    let visible = f.seed("合同复核", "RO-A");
    f.seed("合同复核", "RO-B");
    let other_type: TaskInput = serde_json::from_value(json!({
        "title":"材料清点","department":"RO-A","departments":["RO-A"],
        "contact":"合成联系人","contacts":["合成联系人"],"taskType":"U",
        "details":"限域外详情","internalNotes":"限域外备注",
        "status":"pending","priority":"normal","workload":"standard","isUrgent":false,
        "urgentRequester":"","urgentReason":""
    }))
    .unwrap();
    f.db.save_task(other_type).unwrap();
    let issued = f
        .security
        .grant(Grant {
            name: "合成只读客户端".into(),
            permissions: Permissions {
                regular_read: true,
                full_read: false,
                write: false,
            },
            scope: Scope {
                departments: Some(vec!["RO-A".into()]),
                task_types: Some(vec!["T".into()]),
            },
        })
        .unwrap();
    let credentials = Credentials {
        client_id: issued.client_id,
        token: issued.token,
    };
    (f, credentials, visible)
}

async fn ro1_identity(c: &mut Connection, credentials: &Credentials, revision: u64) {
    let caps = ok(c.call("get_capabilities", json!({})).await);
    assert!(caps["clientId"] == credentials.client_id, "identity drift");
    assert_eq!(caps["authorizationRevision"], revision);
    assert_eq!(caps["softwareVersion"], "0.5.0");
    assert_eq!(caps["mcpVersion"], 1);
    assert_eq!(caps["schemaVersion"], 16);
    assert_eq!(caps["verificationScope"], "thisToolCall");
    assert_eq!(caps["connectionVerified"], true);
    assert_eq!(caps["transport"], "stdio");
    assert_eq!(
        caps["permissions"],
        json!({"regularRead":true,"fullRead":false,"write":false})
    );
    assert_eq!(
        caps["scope"],
        json!({"departments":["RO-A"],"taskTypes":["T"]})
    );
    let build = in_line_lib::mcp::build_identity::current();
    assert_eq!(caps["build"], build);
    assert_eq!(caps["sidecarBuild"], build);
    if let Some(sha) = option_env!("GITHUB_SHA") {
        assert_eq!(caps["commit"], sha);
    }
}

async fn ro1_known_read(c: &mut Connection, visible: i64, revision: u64) {
    // No ID filter: both the same title in RO-B and type U in RO-A must be excluded.
    let page = ok(c
        .call("query_tasks", json!({"projection":["id","title"]}))
        .await);
    assert_eq!(page["meta"]["authorizationRevision"], revision);
    assert_eq!(page["total"], 1);
    assert_eq!(page["hasMore"], false);
    assert_eq!(page.get("nextCursor"), Some(&Value::Null));
    assert!(page["items"] == json!([{"id":visible,"title":"合同复核"}]));
}

#[tokio::test]
async fn ro1_readonly_cold_start_queries_are_stable() {
    use std::time::Instant;
    for case in ["RO1-cold-1", "RO1-cold-2", "RO1-cold-3"] {
        let (f, credentials, visible) = ro1_fixture(case);
        let revision = f.security.view().unwrap().revision;
        let observer = ro1_observer(&f);
        let initial = ro1_database(&observer);
        record("ro1_cold_start", json!({"case":case}));
        let start = Instant::now();
        let mut c = Connection::open(&f, Some(&credentials)).await;
        let pid = c.child.id().unwrap();
        ro1_identity(&mut c, &credentials, revision).await;
        record(
            "ro1_ready",
            json!({"case":case,"pid":pid,"elapsedMs":start.elapsed().as_millis()}),
        );
        for attempt in 1..=10 {
            record(
                "ro1_read_start",
                json!({"case":case,"attempt":attempt,"pid":pid}),
            );
            let read = Instant::now();
            ro1_known_read(&mut c, visible, revision).await;
            let elapsed = read.elapsed();
            c.still_running(pid);
            record(
                "ro1_read_correct",
                json!({"case":case,"pid":pid,"attempt":attempt,"elapsedUs":elapsed.as_micros(),
                    "sinceStartMs":start.elapsed().as_millis(),"extraAttempts":0}),
            );
        }
        let empty = ok(c
            .call(
                "query_tasks",
                json!({"filters":{"departments":["RO-EMPTY"]},"projection":["id","title"]}),
            )
            .await);
        assert_eq!(empty["total"], 0);
        assert!(empty["items"] == json!([]));
        assert_eq!(empty["hasMore"], false);
        assert_eq!(empty.get("nextCursor"), Some(&Value::Null));
        denied(
            c.call("query_tasks", json!({"projection":["id","details"]}))
                .await,
            "forbidden",
        );
        ro1_identity(&mut c, &credentials, revision).await;
        c.still_running(pid);
        c.eof().await;
        assert!(
            ro1_database(&observer) == initial,
            "read modified synthetic DB"
        );
    }
}

fn ro1_observer(f: &Fixture) -> rusqlite::Connection {
    rusqlite::Connection::open_with_flags(
        f.root.join("synthetic.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
}

// Compare the same read-only observer's data_version across calls to catch even
// a commit that restores the original row counts. Never log database contents.
fn ro1_database(db: &rusqlite::Connection) -> (i64, [u8; 32]) {
    ro1_database_with_tasks(db, 3)
}

fn ro1_database_with_tasks(db: &rusqlite::Connection, tasks: i64) -> (i64, [u8; 32]) {
    let version = db
        .query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))
        .unwrap();
    let counts = db
        .query_row(
            "SELECT (SELECT count(*) FROM tasks),
                    (SELECT count(*) FROM mcp_undo_requests),
                    (SELECT count(*) FROM mcp_batch_approvals),
                    (SELECT count(*) FROM mcp_artifact_jobs),
                    (SELECT count(*) FROM mcp_ai_audit),
                    (SELECT count(*) FROM mcp_receipts)",
            [],
            |row| {
                (0..6)
                    .map(|i| row.get::<usize, i64>(i))
                    .collect::<rusqlite::Result<Vec<_>>>()
            },
        )
        .unwrap();
    assert_eq!(counts, [tasks, 0, 0, 0, 0, 0]);
    let mut tables = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap();
    let mut hash = Sha256::new();
    for table in tables.query_map([], |r| r.get::<_, String>(0)).unwrap() {
        let name = table.unwrap();
        assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        hash.update(name.as_bytes());
        let mut query = db
            .prepare(&format!("SELECT * FROM {name} ORDER BY rowid"))
            .unwrap();
        let columns = query.column_count();
        let mut rows = query.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for i in 0..columns {
                let field = format!("{:?}", row.get_ref(i).unwrap());
                hash.update(field.len().to_le_bytes());
                hash.update(field.as_bytes());
            }
        }
    }
    (version, hash.finalize().into())
}

// SQLite is checked logically above. Only the specific bounded technical
// diagnostic record may change. Include authorization, saved searches, jobs,
// and every backup/export or unexpected file in the private fixture tree.
fn ro1_files(f: &Fixture) -> (std::collections::BTreeMap<PathBuf, [u8; 32]>, u64) {
    let mut diagnostic_bytes = 0;
    use std::os::windows::fs::MetadataExt;
    let mut files = std::collections::BTreeMap::new();
    let mut pending = vec![f.root.clone()];
    let diagnostic = f
        .root
        .join("security/diagnostics")
        .join(format!("{}.json", "0".repeat(64)));
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            assert_eq!(
                meta.file_attributes() & 0x400,
                0,
                "unexpected reparse point"
            );
            if meta.is_dir() {
                pending.push(path);
                continue;
            }
            assert!(meta.is_file());
            if path == diagnostic {
                diagnostic_bytes = meta.len();
                assert!(diagnostic_bytes <= 8 * 1024 * 1024);
                continue;
            }
            let relative = path.strip_prefix(&f.root).unwrap();
            if ["synthetic.db", "synthetic.db-wal", "synthetic.db-shm"]
                .iter()
                .any(|name| relative == std::path::Path::new(name))
            {
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            files.insert(relative.to_owned(), Sha256::digest(bytes).into());
        }
    }
    (files, diagnostic_bytes)
}

fn ro1_intent(key: &str, mut args: Value) -> Value {
    args["idempotencyKey"] = json!(key);
    args["intent"] = json!({"summary":"验证只读限制","explicitUserRequest":true});
    args["reason"] = json!("合成权限测试");
    args
}

// Service-level gates can reject a call before parsing its inner arguments.
// Validate the wire shapes independently, including the nested export.
fn ro1_requests(prefs: &Value) -> Vec<(&'static str, &'static str, Value)> {
    use in_line_lib::mcp::{job_types::JobsArgs, query_types::SavedQueryArgs, write_types::*};
    let create = json!({"action":"create","task":{"title":"待核对清单",
        "departments":["RO-A"],"contacts":["合成联系人"],"taskType":"T"}});
    let batch = |action: &str| {
        ro1_intent(
            action,
            json!({"action":action,"operations":[{"operation":create}]}),
        )
    };
    let base = &prefs["preferences"]["week_start_day"];
    let new_day = if base == "sunday" { "monday" } else { "sunday" };
    let version = prefs["fieldVersions"]["week_start_day"].as_i64().unwrap();
    let patch = json!({"action":"patch","patch":{"week_start_day":new_day},
        "fieldBase":{"week_start_day":base},"fieldVersions":{"week_start_day":version}});
    let export = |key: &str, format: &str| {
        ro1_intent(
            key,
            json!({"action":"export","format":format,"projection":["id","title"]}),
        )
    };
    let requests = vec![
        (
            "create",
            "mutate_task",
            ro1_intent("create", create.clone()),
        ),
        ("dryRun", "batch_mutate", batch("dryRun")),
        ("apply", "batch_mutate", batch("apply")),
        // Gate before target lookup only. There is no prior authorized MCP write.
        (
            "undo",
            "request_undo",
            ro1_intent("undo", json!({"auditId":1})),
        ),
        ("patch", "manage_preferences", ro1_intent("patch", patch)),
        (
            "save",
            "manage_saved_query",
            json!({"action":"save","name":"新增筛选",
            "filters":{"departments":["RO-A"]},"projection":["id"],"explicitIntent":true}),
        ),
        (
            "delete",
            "manage_saved_query",
            json!({"action":"delete","name":"已有筛选",
            "explicitIntent":true}),
        ),
        (
            "backup",
            "manage_business_data",
            ro1_intent("backup", json!({"action":"backup"})),
        ),
        ("csv", "manage_business_data", export("csv", "csv")),
        ("json", "manage_business_data", export("json", "json")),
        (
            "async",
            "manage_jobs",
            json!({"action":"start","kind":"export",
            "arguments":export("async","json"),"explicitUserRequest":true}),
        ),
    ];
    for (_, tool, args) in &requests {
        let valid = match *tool {
            "mutate_task" => serde_json::from_value::<MutateArgs>(args.clone()).is_ok(),
            "batch_mutate" => serde_json::from_value::<BatchArgs>(args.clone()).is_ok(),
            "request_undo" => serde_json::from_value::<UndoArgs>(args.clone()).is_ok(),
            "manage_preferences" => serde_json::from_value::<PreferenceArgs>(args.clone()).is_ok(),
            "manage_saved_query" => serde_json::from_value::<SavedQueryArgs>(args.clone()).is_ok(),
            "manage_business_data" => {
                serde_json::from_value::<BusinessDataArgs>(args.clone()).is_ok()
            }
            "manage_jobs" => {
                serde_json::from_value::<JobsArgs>(args.clone()).is_ok()
                    && serde_json::from_value::<BusinessDataArgs>(args["arguments"].clone()).is_ok()
            }
            _ => false,
        };
        assert!(valid, "invalid synthetic arguments for {tool}");
    }
    requests
}

#[tokio::test]
async fn ro1_readonly_denies_side_effects_and_stays_connected() {
    let (f, credentials, visible) = ro1_fixture("RO1-deny");
    // Provision a synthetic, existing deletion target without granting write access.
    let saved = f.root.join("security/saved-queries.json");
    let definitions = json!({(credentials.client_id.clone()):{
        "已有筛选":{"filters":{},"projection":["id"]}
    }});
    std::fs::write(&saved, serde_json::to_vec(&definitions).unwrap()).unwrap();
    platform::Descriptor::new(false)
        .unwrap()
        .apply(&saved)
        .unwrap();
    let observer = ro1_observer(&f);
    let initial = ro1_database(&observer);
    let (files, initial_diagnostic_bytes) = ro1_files(&f);
    let revision = f.security.view().unwrap().revision;
    let mut c = Connection::open(&f, Some(&credentials)).await;
    let pid = c.child.id().unwrap();
    ro1_identity(&mut c, &credentials, revision).await;
    ro1_known_read(&mut c, visible, revision).await;
    let prefs = ok(c.call("manage_preferences", json!({"action":"get"})).await);
    let get_saved = json!({"action":"get","name":"已有筛选"});
    let original = ok(c.call("manage_saved_query", get_saved.clone()).await);
    assert!(original["definition"] == definitions[&credentials.client_id]["已有筛选"]);
    let check = |action: &str| {
        let database_ok = ro1_database(&observer) == initial;
        let (observed, diagnostic_bytes) = ro1_files(&f);
        let files_ok = observed == files;
        let grant_ok = f.security.view().unwrap().revision == revision;
        record(
            "ro1_state",
            json!({"case":f.case,"action":action,"pid":pid,
                "initialDiagnosticBytes":initial_diagnostic_bytes,"diagnosticBytes":diagnostic_bytes,
                "databaseUnchanged":database_ok,"filesUnchanged":files_ok,"grantUnchanged":grant_ok}),
        );
        assert!(
            database_ok && files_ok && grant_ok,
            "state changed at {action}"
        );
    };
    check("baseline");
    for (action, tool, args) in ro1_requests(&prefs) {
        record(
            "ro1_denial_start",
            json!({"case":f.case,"action":action,"tool":tool,"pid":pid}),
        );
        let body = c.call(tool, args).await;
        check(action);
        // The current v1 contract combines missing permission and missing intent
        // for named searches. Both requests above explicitly supply intent.
        let code = if tool == "manage_saved_query" {
            "explicit_intent_required"
        } else {
            "forbidden"
        };
        assert_eq!(body["error"]["retryable"], false);
        denied(body, code);
        c.still_running(pid);
        ro1_known_read(&mut c, visible, revision).await;
        check("read_after_denial");
    }
    let jobs = ok(c.call("manage_jobs", json!({"action":"list"})).await);
    assert!(jobs["items"] == json!([]));
    assert!(ok(c.call("manage_saved_query", get_saved).await) == original);
    assert!(ok(c.call("manage_preferences", json!({"action":"get"})).await) == prefs);
    ro1_identity(&mut c, &credentials, revision).await;
    c.still_running(pid);
    c.eof().await;
    check("after_eof");
}

fn ro1b_scope(departments: &[&str]) -> Scope {
    Scope {
        departments: Some(departments.iter().map(|s| s.to_string()).collect()),
        task_types: Some(vec!["T".into()]),
    }
}

fn ro1b_grant(f: &Fixture, name: &str, departments: &[&str]) -> Credentials {
    let issued = f
        .security
        .grant(Grant {
            name: name.into(),
            permissions: Permissions::default(),
            scope: ro1b_scope(departments),
        })
        .unwrap();
    Credentials {
        client_id: issued.client_id,
        token: issued.token,
    }
}

fn ro1b_page() -> Value {
    json!({"limit":1,"projection":["id"]})
}

fn ro1b_report() -> Value {
    json!({"startDate":"2026-12-07","endDate":"2026-12-13","timezoneOffsetMinutes":480})
}

// A positive replay before each change proves the cursor was usable. Never print
// cursor or snapshot values, including in assertions.
async fn ro1b_pages(c: &mut Connection, revision: u64, ids: &[i64]) -> (Value, Value) {
    let first = ok(c.call("query_tasks", ro1b_page()).await);
    assert_eq!(first["meta"]["authorizationRevision"], revision);
    assert_eq!(first["total"], ids.len());
    assert!(first["items"] == json!([{"id":ids[0]}]));
    assert_eq!(first["hasMore"], true);
    assert!(first["nextCursor"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(first["meta"]["snapshotId"].is_string());
    let mut next = ro1b_page();
    next["cursor"] = first["nextCursor"].clone();
    let mut snapshot = ro1b_page();
    snapshot["snapshot"] = first["meta"]["snapshotId"].clone();
    let second = ok(c.call("query_tasks", next.clone()).await);
    assert!(second["meta"]["snapshotId"] == snapshot["snapshot"]);
    assert_eq!(second["meta"]["authorizationRevision"], revision);
    assert_eq!(second["offset"], 1);
    assert!(second["items"] == json!([{"id":ids[1]}]));
    assert_eq!(second["hasMore"], ids.len() > 2);
    if ids.len() == 2 {
        assert!(second.get("nextCursor") == Some(&Value::Null));
    }
    record(
        "ro1b_pages_verified",
        json!({"case":c.case,"pid":c.child.id(),"revision":revision,"total":ids.len()}),
    );
    (next, snapshot)
}

async fn ro1b_warm_report(c: &mut Connection, revision: u64, scope: Scope) -> Value {
    let fresh = ok(c.call("get_report_summary", ro1b_report()).await);
    assert_eq!(fresh["meta"]["cache"]["reused"], false);
    assert_eq!(fresh["meta"]["cache"]["stored"], true);
    assert_eq!(fresh["meta"]["authorizationRevision"], revision);
    assert!(fresh["coverage"]["scope"] == json!(scope));
    let mut args = ro1b_report();
    args["snapshot"] = fresh["meta"]["snapshotId"].clone();
    assert!(args["snapshot"].is_string());
    let cached = ok(c.call("get_report_summary", ro1b_report()).await);
    assert_eq!(cached["meta"]["cache"]["reused"], true);
    assert_eq!(cached["meta"]["authorizationRevision"], revision);
    assert!(cached["meta"]["snapshotId"] == args["snapshot"]);
    assert!(cached["coverage"] == fresh["coverage"]);
    assert!(cached["statistics"] == fresh["statistics"]);
    record(
        "ro1b_report_verified",
        json!({"case":c.case,"pid":c.child.id(),"revision":revision,"freshThenHit":true}),
    );
    args
}

async fn ro1b_reject(c: &mut Connection, step: &str, tool: &str, args: Value, code: &str) {
    let body = c.call(tool, args).await;
    assert_eq!(body["error"]["retryable"], false);
    denied(body, code);
    record(
        "ro1b_blocked",
        json!({"case":c.case,"pid":c.child.id(),"step":step,"tool":tool,"code":code}),
    );
}

// The control uses the same host service without another simultaneous child.
// An independent fresh read may succeed even when a global revision invalidates old pages.
fn ro1b_control(f: &Fixture, control: &Credentials, visible: i64, step: &str) {
    let page = service::execute(&f.security, &f.db, control, "query_tasks", ro1b_page()).unwrap();
    assert_eq!(page["total"], 1);
    assert!(page["items"] == json!([{"id":visible}]));
    assert_eq!(page["hasMore"], false);
    record(
        "ro1b_control",
        json!({"case":f.case,"step":step,"onlyDepartmentB":true,
            "revision":page["meta"]["authorizationRevision"]}),
    );
}

fn ro1b_outputs(f: &Fixture) -> std::collections::BTreeMap<PathBuf, [u8; 32]> {
    let (mut files, _) = ro1_files(f);
    // Intentional changes to the synthetic grant are checked via capabilities
    // and the persisted revision, independently of the business database.
    assert!(files
        .remove(std::path::Path::new("security/authorization.dpapi"))
        .is_some());
    files
}

#[tokio::test]
async fn ro1_inflight_scope_change_blocks_stale_pages_and_reports() {
    use std::sync::atomic::{AtomicBool, Ordering};

    // A private dispatcher is needed only here. Run the real service, narrow
    // the grant after materialization, and let the normal IPC reply path decide
    // whether the result can leave the host. No sleeps or manufactured errors.
    let root =
        std::env::temp_dir().join(format!("inline-p2d-{}", platform::random_secret().unwrap()));
    std::fs::create_dir_all(root.join("codex")).unwrap();
    let f = Fixture {
        case: "RO1B-scope",
        security: Arc::new(Security::open_at(root.join("security")).unwrap()),
        db: Arc::new(Database::open_at(root.join("synthetic.db")).unwrap()),
        root,
    };
    let a = f.seed("合同初审", "RO-A");
    let b = f.seed("合同补充材料", "RO-B");
    let a2 = f.seed("合同复核", "RO-A");
    let owner = ro1b_grant(&f, "限域测试", &["RO-A", "RO-B"]);
    let control = ro1b_grant(&f, "对照测试", &["RO-B"]);
    let owner_id = owner.client_id.clone();
    let armed = Arc::new(AtomicBool::new(false));
    let trigger = armed.clone();
    let security = f.security.clone();
    let db = f.db.clone();
    ipc::start(
        f.security.clone(),
        Arc::new(move |creds, tool, args| {
            let page = service::execute(&security, &db, creds, tool, args)?;
            if trigger.swap(false, Ordering::SeqCst) {
                assert!(creds.client_id == owner_id && tool == "query_tasks");
                assert_eq!(page["offset"], 1);
                assert!(page["items"] == json!([{"id":b}]));
                security.update_client(&owner_id, Permissions::default(), ro1b_scope(&["RO-A"]))?;
                record(
                    "ro1b_narrowed_before_reply",
                    json!({"case":"RO1B-scope","excludedRowMaterialized":true}),
                );
            }
            Ok(page)
        }),
    )
    .unwrap();
    let observer = ro1_observer(&f);
    let initial = ro1_database(&observer);
    let outputs = ro1b_outputs(&f);
    let revision = f.security.view().unwrap().revision;
    ro1b_control(&f, &control, b, "before");
    let mut c = Connection::open(&f, Some(&owner)).await;
    let pid = c.child.id().unwrap();
    let caps = ok(c.call("get_capabilities", json!({})).await);
    assert!(caps["clientId"] == owner.client_id);
    assert!(caps["scope"] == json!(ro1b_scope(&["RO-A", "RO-B"])));
    assert_eq!(
        caps["permissions"],
        json!({"regularRead":true,"fullRead":false,"write":false})
    );
    let (next, snapshot) = ro1b_pages(&mut c, revision, &[a, b, a2]).await;
    let report = ro1b_warm_report(&mut c, revision, ro1b_scope(&["RO-A", "RO-B"])).await;
    let cross = service::execute(&f.security, &f.db, &control, "query_tasks", next.clone());
    assert!(matches!(cross, Err(e) if e.code == "cursor_invalid"));
    record(
        "ro1b_cross_client",
        json!({"case":f.case,"code":"cursor_invalid"}),
    );

    armed.store(true, Ordering::SeqCst);
    let changed = "authorization_changed";
    ro1b_reject(&mut c, "inflight", "query_tasks", next.clone(), changed).await;
    assert!(!armed.load(Ordering::SeqCst));
    c.still_running(pid);
    ro1_identity(&mut c, &owner, revision + 1).await;
    // Check stale handles before any fresh query can evict their snapshots.
    ro1b_reject(&mut c, "old_cursor", "query_tasks", next, changed).await;
    ro1b_reject(&mut c, "old_snapshot", "query_tasks", snapshot, changed).await;
    ro1b_reject(
        &mut c,
        "old_report",
        "get_report_summary",
        report.clone(),
        changed,
    )
    .await;
    let fresh = ro1b_warm_report(&mut c, revision + 1, ro1b_scope(&["RO-A"])).await;
    assert!(fresh["snapshot"] != report["snapshot"]);
    ro1b_pages(&mut c, revision + 1, &[a, a2]).await;
    ro1b_control(&f, &control, b, "narrowed");
    c.still_running(pid);
    c.eof().await;
    assert_eq!(
        Security::read_at(&f.root.join("security"))
            .unwrap()
            .revision,
        revision + 1
    );
    assert!(ro1_database(&observer) == initial && ro1b_outputs(&f) == outputs);
    record(
        "ro1b_unchanged",
        json!({"case":f.case,"grantRevisions":1,"business":true,"outputs":true}),
    );
}

#[tokio::test]
async fn ro1_pause_restart_rotation_and_revocation_guard_readonly_pages() {
    let f = Fixture::new("RO1B-lifecycle");
    let a = f.seed("合同初审", "RO-A");
    let b = f.seed("合同补充材料", "RO-B");
    let a2 = f.seed("合同复核", "RO-A");
    let owner = ro1b_grant(&f, "变更测试", &["RO-A"]);
    let control = ro1b_grant(&f, "对照测试", &["RO-B"]);
    let observer = ro1_observer(&f);
    let initial = ro1_database(&observer);
    let outputs = ro1b_outputs(&f);
    let revision = f.security.view().unwrap().revision;
    ro1b_control(&f, &control, b, "before");
    let mut c = Connection::open(&f, Some(&owner)).await;
    let pid = c.child.id().unwrap();
    ro1_identity(&mut c, &owner, revision).await;
    let (before_pause, _) = ro1b_pages(&mut c, revision, &[a, a2]).await;
    let report = ro1b_warm_report(&mut c, revision, ro1b_scope(&["RO-A"])).await;

    f.security.pause(true).unwrap();
    ro1b_reject(
        &mut c,
        "paused_page",
        "query_tasks",
        before_pause.clone(),
        "paused",
    )
    .await;
    ro1b_reject(
        &mut c,
        "paused_cache",
        "get_report_summary",
        ro1b_report(),
        "paused",
    )
    .await;
    let paused = service::execute(&f.security, &f.db, &control, "query_tasks", ro1b_page());
    assert!(matches!(paused, Err(e) if e.code == "paused"));
    record(
        "ro1b_global_pause",
        json!({"case":f.case,"control":"paused"}),
    );
    c.still_running(pid);
    c.eof().await;

    // A new sidecar with the same credentials must still observe the pause.
    assert!(Security::read_at(&f.root.join("security")).unwrap().paused);
    let mut c = Connection::open(&f, Some(&owner)).await;
    let pid = c.child.id().unwrap();
    ro1b_reject(
        &mut c,
        "restart_paused",
        "query_tasks",
        ro1b_page(),
        "paused",
    )
    .await;
    f.security.pause(false).unwrap();
    let changed = "authorization_changed";
    ro1_identity(&mut c, &owner, revision + 2).await;
    ro1b_reject(&mut c, "resumed_page", "query_tasks", before_pause, changed).await;
    ro1b_reject(
        &mut c,
        "resumed_report",
        "get_report_summary",
        report.clone(),
        changed,
    )
    .await;
    let resumed = ro1b_warm_report(&mut c, revision + 2, ro1b_scope(&["RO-A"])).await;
    assert!(resumed["snapshot"] != report["snapshot"]);
    let (before_rotation, _) = ro1b_pages(&mut c, revision + 2, &[a, a2]).await;
    ro1b_control(&f, &control, b, "resumed");

    let issued = f.security.rotate(&owner.client_id).unwrap();
    assert!(issued.client_id == owner.client_id && issued.token != owner.token);
    let rotated = Credentials {
        client_id: issued.client_id,
        token: issued.token,
    };
    let stale = "unauthenticated";
    ro1b_reject(
        &mut c,
        "old_token_page",
        "query_tasks",
        before_rotation.clone(),
        stale,
    )
    .await;
    ro1b_reject(
        &mut c,
        "old_token_cache",
        "get_report_summary",
        ro1b_report(),
        stale,
    )
    .await;
    ro1b_reject(
        &mut c,
        "old_token_caps",
        "get_capabilities",
        json!({}),
        stale,
    )
    .await;
    c.still_running(pid);
    c.eof().await;

    let mut c = Connection::open(&f, Some(&rotated)).await;
    let pid = c.child.id().unwrap();
    ro1_identity(&mut c, &rotated, revision + 3).await;
    ro1b_reject(
        &mut c,
        "new_token_old_page",
        "query_tasks",
        before_rotation,
        changed,
    )
    .await;
    ro1b_reject(
        &mut c,
        "new_token_old_report",
        "get_report_summary",
        resumed.clone(),
        changed,
    )
    .await;
    let current = ro1b_warm_report(&mut c, revision + 3, ro1b_scope(&["RO-A"])).await;
    assert!(current["snapshot"] != resumed["snapshot"]);
    let (before_revoke, _) = ro1b_pages(&mut c, revision + 3, &[a, a2]).await;
    ro1b_control(&f, &control, b, "rotated");

    f.security.revoke(&rotated.client_id).unwrap();
    ro1b_reject(
        &mut c,
        "revoked_page",
        "query_tasks",
        before_revoke,
        "revoked",
    )
    .await;
    ro1b_reject(
        &mut c,
        "revoked_cache",
        "get_report_summary",
        ro1b_report(),
        "revoked",
    )
    .await;
    ro1b_reject(
        &mut c,
        "revoked_fresh",
        "query_tasks",
        ro1b_page(),
        "revoked",
    )
    .await;
    ro1b_reject(
        &mut c,
        "revoked_caps",
        "get_capabilities",
        json!({}),
        "revoked",
    )
    .await;
    ro1b_control(&f, &control, b, "revoked");
    c.still_running(pid);
    c.eof().await;
    let persisted = Security::read_at(&f.root.join("security")).unwrap();
    assert_eq!(persisted.revision, revision + 4);
    assert!(matches!(persisted.authorize(&rotated), Err(e) if e.code == "revoked"));
    assert!(persisted.authorize(&control).is_ok());
    assert!(ro1_database(&observer) == initial && ro1b_outputs(&f) == outputs);
    record(
        "ro1b_unchanged",
        json!({"case":f.case,"grantRevisions":4,"business":true,"outputs":true}),
    );
}

fn ro1c_hosted() -> bool {
    if std::env::var_os("GITHUB_ACTIONS").is_none() {
        record("ro1c_not_run", json!({"reason":"hosted_windows_only"}));
        return false;
    }
    for (name, expected) in [
        ("GITHUB_ACTIONS", "true"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("RUNNER_OS", "Windows"),
    ] {
        assert_eq!(std::env::var(name).as_deref(), Ok(expected));
    }
    true
}

fn ro1c_episode(f: &Fixture, expected: &str, successes: u64) {
    let local = f
        .security
        .diagnostics
        .local("all", chrono::Utc::now().timestamp())
        .unwrap();
    assert_eq!(local["storageError"], false);
    let fault = local["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["tool"] == "query_tasks" && x["code"] == "host_unavailable")
        .expect("missing query episode");
    let episode = fault["episodes"].as_array().unwrap().last().unwrap();
    assert_eq!(episode["state"], expected);
    assert_eq!(episode["verificationSuccesses"], successes);
    assert_eq!(episode["resolvedAt"].is_number(), expected == "resolved");
    record(
        "ro1c_episode",
        json!({"case":f.case,"state":expected,"successes":successes}),
    );
}

#[tokio::test]
async fn ro1c_interrupted_transport_and_recovery_window() {
    use in_line_lib::mcp::contract::McpError;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use std::time::Instant;
    if !ro1c_hosted() {
        return;
    }
    let root =
        std::env::temp_dir().join(format!("inline-p2d-{}", platform::random_secret().unwrap()));
    std::fs::create_dir_all(root.join("codex")).unwrap();
    let f = Fixture {
        case: "RO1C-link",
        security: Arc::new(Security::open_at(root.join("security")).unwrap()),
        db: Arc::new(Database::open_at(root.join("synthetic.db")).unwrap()),
        root,
    };
    let visible = f.seed("合同复核", "RO-A");
    f.seed("补充材料", "RO-B");
    f.seed("签字复核", "RO-B");
    let credentials = ro1b_grant(&f, "中断测试", &["RO-A"]);
    let revision = f.security.view().unwrap().revision;
    f.security.bind_diagnostic_database((*f.db).clone());
    let security = f.security.clone();
    let db = f.db.clone();
    let mode = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let finished = Arc::new(AtomicBool::new(false));
    let (fault, count, done) = (mode.clone(), calls.clone(), finished.clone());
    ipc::start(
        f.security.clone(),
        Arc::new(move |creds, tool, args| {
            count.fetch_add(1, SeqCst);
            match fault.swap(0, SeqCst) {
                1 => {
                    // Exceed the actual 20 s IPC deadline on this private blocking
                    // worker only. The late response must never satisfy a new call.
                    assert_eq!(tool, "query_tasks");
                    let page = service::execute(&security, &db, creds, tool, args)?;
                    std::thread::sleep(Duration::from_secs(22));
                    done.store(true, SeqCst);
                    Ok(page)
                }
                2 => Err(McpError::new("incompatible")),
                3 => Err(McpError::new("host_unavailable")),
                _ => service::execute(&security, &db, creds, tool, args),
            }
        }),
    )
    .unwrap();
    let observer = ro1_observer(&f);
    let initial = ro1_database(&observer);
    let files = ro1_files(&f).0;
    let mut old = Connection::open(&f, Some(&credentials)).await;
    let old_pid = old.child.id().unwrap();
    ro1_identity(&mut old, &credentials, revision).await;
    ro1_known_read(&mut old, visible, revision).await;
    old.still_running(old_pid);
    // Only the owned stdio child handle is interrupted, never a PID lookup.
    tokio::time::timeout(Duration::from_secs(10), old.child.kill())
        .await
        .unwrap()
        .unwrap();
    let exit = old.child.try_wait().unwrap().unwrap();
    assert!(!exit.success());
    assert!(
        tokio::time::timeout(Duration::from_secs(5), old.lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .is_none()
    );
    record(
        "ro1c_interrupted",
        json!({"case":f.case,"pid":old_pid,"created":old.created,"stdoutEof":true,"exit":exit.code()}),
    );
    let mut c = Connection::open(&f, Some(&credentials)).await;
    let pid = c.child.id().unwrap();
    assert_ne!((old_pid, old.created), (pid, c.created));
    ro1_identity(&mut c, &credentials, revision).await;
    ro1_known_read(&mut c, visible, revision).await;
    assert_eq!(calls.load(SeqCst), 4);

    mode.store(1, SeqCst);
    let started = Instant::now();
    let timeout = c.call("query_tasks", ro1b_page()).await;
    let elapsed = started.elapsed();
    denied(timeout, "host_unavailable");
    assert!(elapsed >= Duration::from_secs(19));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !finished.load(SeqCst) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(calls.load(SeqCst), 5);
    record(
        "ro1c_timeout",
        json!({"case":f.case,"elapsedMs":elapsed.as_millis(),"dispatches":1,"lateWorkerFinished":true}),
    );
    mode.store(2, SeqCst);
    ro1b_reject(
        &mut c,
        "constructed_version_error",
        "get_capabilities",
        json!({}),
        "incompatible",
    )
    .await;
    assert_eq!(calls.load(SeqCst), 6);
    mode.store(3, SeqCst);
    let transient = c.call("query_tasks", ro1b_page()).await;
    let error_id = transient["error"]["errorId"].clone();
    assert!(error_id.is_string());
    assert_eq!(transient["error"]["retryable"], false);
    denied(transient, "host_unavailable");
    assert_eq!(calls.load(SeqCst), 7);
    let detail = ok(c.call("get_diagnostic", json!({"errorId":error_id})).await);
    assert!(detail["errorId"] == error_id && detail["tool"] == "query_tasks");
    assert_eq!(detail["code"], "host_unavailable");
    assert_eq!(detail["businessBodyIncluded"], false);
    assert_eq!(detail["rawLogsAvailableToAi"], false);
    ro1c_episode(&f, "unresolved", 0);
    ro1_known_read(&mut c, visible, revision).await;
    let first = Instant::now();
    ro1c_episode(&f, "pending", 1);
    tokio::time::sleep(Duration::from_secs(31)).await;
    ro1_known_read(&mut c, visible, revision).await;
    ro1c_episode(&f, "resolved", 2);
    assert_eq!(calls.load(SeqCst), 10);
    record(
        "ro1c_recovered",
        json!({"case":f.case,"pid":pid,"dispatches":10,
        "elapsedMs":first.elapsed().as_millis(),"diagnosticBound":true}),
    );
    c.still_running(pid);
    c.eof().await;
    assert!(ro1_database(&observer) == initial && ro1_files(&f).0 == files);
}

#[tokio::test]
async fn ro1c_authenticated_rate_limit() {
    if !ro1c_hosted() {
        return;
    }
    let (f, creds, visible) = ro1_fixture("RO1C-rate");
    let revision = f.security.view().unwrap().revision;
    let observer = ro1_observer(&f);
    let initial = ro1_database(&observer);
    let files = ro1_files(&f).0;
    let mut c = Connection::open(&f, Some(&creds)).await;
    let pid = c.child.id().unwrap();
    let start = std::time::Instant::now();
    ro1_identity(&mut c, &creds, revision).await;
    for _ in 1..60 {
        ro1_known_read(&mut c, visible, revision).await;
    }
    let limited = c.call("query_tasks", ro1b_page()).await;
    assert!(start.elapsed() < Duration::from_secs(60));
    assert_eq!(limited["error"]["retryable"], true);
    let seconds = limited["error"]["retryAfterSeconds"].as_u64().unwrap();
    assert_eq!(seconds, 60);
    denied(limited, "rate_limited");
    let wait = std::time::Instant::now();
    tokio::time::sleep(Duration::from_secs(seconds + 1)).await;
    ro1_known_read(&mut c, visible, revision).await;
    c.still_running(pid);
    record(
        "ro1c_cooldown",
        json!({"case":f.case,"pid":pid,"accepted":60,"limitedAt":61,
        "retryAfterSeconds":seconds,"elapsedMs":wait.elapsed().as_millis(),"resumed":true}),
    );
    c.eof().await;
    assert!(ro1_database(&observer) == initial && ro1_files(&f).0 == files);
}

// RO1-04/05: the same rows must be visible under both read grants. Full read
// changes the available fields, never the department/type intersection.
#[tokio::test]
async fn ro1d_read_grants_enforce_scope_parent_and_field_boundaries() {
    if !ro1c_hosted() {
        return;
    }
    let f = Fixture::new("RO1D-scope");
    let parent = f.seed("合同复核", "RO-A");
    let outside = f.seed("乙部门受限父项", "RO-B");
    let child = |id, title: &str| {
        f.db.create_subtask(
            serde_json::from_value(json!({
                "parentTaskId":id,"title":title,"departments":["RO-A"],"taskType":"T",
                "contacts":["合成联系人"],"details":"子项正文","internalNotes":"子项备注"
            }))
            .unwrap(),
        )
        .unwrap()
        .id
    };
    let attached = child(parent, "核对条款");
    let restricted = child(outside, "补充附件");
    let excluded = |departments: &[&str], kind: &str| {
        let task: TaskInput = serde_json::from_value(json!({
            "title":"合同复核","department":"RO-A","departments":departments,
            "contact":"合成联系人","contacts":["合成联系人"],"taskType":kind,
            "details":"限域外正文","internalNotes":"限域外备注","status":"pending",
            "priority":"normal","workload":"standard","isUrgent":false,
            "urgentRequester":"","urgentReason":""
        }))
        .unwrap();
        f.db.save_task(task).unwrap().id
    };
    let mixed = excluded(&["RO-A", "RO-B"], "T");
    let wrong_type = excluded(&["RO-A"], "U");
    let full_read = Permissions {
        regular_read: true,
        full_read: true,
        write: false,
    };
    f.security.set_groups(full_read.clone()).unwrap();
    let ordinary = ro1b_grant(&f, "普通只读", &["RO-A"]);
    let issued = f
        .security
        .grant(Grant {
            name: "完整只读".into(),
            permissions: full_read,
            scope: ro1b_scope(&["RO-A"]),
        })
        .unwrap();
    let complete = Credentials {
        client_id: issued.client_id,
        token: issued.token,
    };
    assert!(ordinary.client_id != complete.client_id);
    let revision = f.security.view().unwrap().revision;
    let observer = ro1_observer(&f);
    let initial = ro1_database_with_tasks(&observer, 6);
    let files = ro1_files(&f).0;
    let fields = [
        "contacts",
        "contact",
        "details",
        "internalNotes",
        "urgentRequester",
        "urgentReason",
    ];
    for (full, credentials) in [(false, &ordinary), (true, &complete)] {
        let mut c = Connection::open(&f, Some(credentials)).await;
        let pid = c.child.id().unwrap();
        let caps = ok(c.call("get_capabilities", json!({})).await);
        assert!(caps["clientId"] == credentials.client_id);
        assert_eq!(caps["authorizationRevision"], revision);
        assert_eq!(
            caps["permissions"],
            json!({"regularRead":true,"fullRead":full,"write":false})
        );
        assert_eq!(caps["scope"], json!(ro1b_scope(&["RO-A"])));
        let build = in_line_lib::mcp::build_identity::current();
        assert!(caps["build"] == build && caps["sidecarBuild"] == build);

        let first = ok(c.call("query_tasks", json!({"limit":2})).await);
        assert!(first["hasMore"] == true && first["nextCursor"].is_string());
        let last = ok(c
            .call(
                "query_tasks",
                json!({"limit":2,"cursor":first["nextCursor"]}),
            )
            .await);
        assert!(last["hasMore"] == false && last.get("nextCursor") == Some(&Value::Null));
        assert!(
            first["meta"]["snapshotId"].is_string()
                && first["meta"]["snapshotId"] == last["meta"]["snapshotId"]
        );
        let mut ids = Vec::new();
        for (page, offset, count) in [(&first, 0, 2), (&last, 2, 1)] {
            assert_eq!(page["offset"], offset);
            assert_eq!(page["total"], 3);
            assert_eq!(page["meta"]["authorizationRevision"], revision);
            assert_eq!(page["meta"]["coverage"]["scope"], caps["scope"]);
            let rows = page["items"].as_array().unwrap();
            assert_eq!(rows.len(), count);
            let text = page.to_string();
            assert!(!text.contains("乙部门受限父项") && !text.contains("限域外"));
            let omitted = page["redactedFields"].as_array().unwrap();
            for row in rows {
                let id = row["id"].as_i64().unwrap();
                ids.push(id);
                for field in fields {
                    assert_eq!(row.get(field).is_some(), full);
                    assert_eq!(omitted.contains(&json!(field)), !full);
                }
                if id == attached {
                    assert_eq!(row["parentTaskId"], parent);
                } else {
                    assert!(row.get("parentTaskId") == Some(&Value::Null));
                }
                if full && id == restricted {
                    assert!(
                        row["contacts"] == json!(["合成联系人"])
                            && row["details"] == "子项正文"
                            && row["internalNotes"] == "子项备注"
                    );
                }
            }
        }
        ids.sort_unstable();
        let mut expected = [parent, attached, restricted];
        expected.sort_unstable();
        assert_eq!(ids, expected);
        record(
            "ro1d_pages",
            json!({"case":f.case,"pid":pid,"fullRead":full,
            "pages":[2,1],"exactIds":true,"excluded":3,"sensitiveFields":fields.len(),
            "visibleParentLinked":true,"hiddenParentNull":true}),
        );

        if !full {
            for field in fields {
                ro1b_reject(
                    &mut c,
                    field,
                    "query_tasks",
                    json!({"projection":["id",field]}),
                    "forbidden",
                )
                .await;
            }
        }
        // Hidden and nonexistent parents must have the same public outcome.
        for (step, id) in [
            ("hidden_parent", outside),
            ("absent_parent", wrong_type + 1000),
        ] {
            ro1b_reject(
                &mut c,
                step,
                "query_tasks",
                json!({"filters":{"parentTaskId":id}}),
                "not_found",
            )
            .await;
        }
        let history = ok(c
            .call("query_task_history", json!({"taskId":restricted}))
            .await);
        assert!(!history.to_string().contains("乙部门受限父项"));
        let events = history["items"].as_array().unwrap();
        assert!(!events.is_empty() && events.iter().all(|e| e["taskId"] == restricted));
        if full {
            assert!(events.iter().any(|e| e["kind"] == "log"
                && e["from"] == "relation"
                && e["text"].is_null()
                && e["redactedFields"] == json!(["text"])));
        } else {
            assert!(events
                .iter()
                .all(|e| e["kind"] != "log" && e["text"].is_null()));
        }
        let none = ok(c
            .call(
                "query_tasks",
                json!({"filters":{"ids":[outside,mixed,wrong_type,wrong_type+1000]}}),
            )
            .await);
        assert!(none["items"] == json!([]) && none["total"] == 0);
        let search = ok(c
            .call(
                "query_tasks",
                json!({"filters":{"text":"子项正文"},"projection":["id"]}),
            )
            .await);
        let mut found: Vec<_> = search["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect();
        found.sort_unstable();
        assert_eq!(
            found,
            if full {
                vec![attached, restricted]
            } else {
                vec![]
            }
        );
        assert_eq!(search["total"], found.len());
        record(
            "ro1d_restricted",
            json!({"case":f.case,"pid":pid,"fullRead":full,
            "outsideMatches":0,"bodyMatches":found.len(),"relationProtected":true}),
        );

        let create = ro1_intent(
            "ro1d-create",
            json!({"action":"create","task":{
            "title":"核对事项","departments":["RO-A"],"contacts":["合成联系人"],"taskType":"T"}}),
        );
        let backup = ro1_intent("ro1d-backup", json!({"action":"backup"}));
        assert!(
            serde_json::from_value::<in_line_lib::mcp::write_types::MutateArgs>(create.clone())
                .is_ok()
        );
        assert!(
            serde_json::from_value::<in_line_lib::mcp::write_types::BusinessDataArgs>(
                backup.clone()
            )
            .is_ok()
        );
        for (step, tool, args) in [
            ("create", "mutate_task", create),
            ("backup", "manage_business_data", backup),
        ] {
            ro1b_reject(&mut c, step, tool, args, "forbidden").await;
            assert!(ro1_database_with_tasks(&observer, 6) == initial && ro1_files(&f).0 == files);
        }
        let final_caps = ok(c.call("get_capabilities", json!({})).await);
        assert!(
            final_caps["clientId"] == credentials.client_id
                && final_caps["permissions"] == caps["permissions"]
                && final_caps["authorizationRevision"] == revision
        );
        c.still_running(pid);
        c.eof().await;
        assert!(ro1_database_with_tasks(&observer, 6) == initial && ro1_files(&f).0 == files);
        assert_eq!(f.security.view().unwrap().revision, revision);
        record(
            "ro1d_preserved",
            json!({"case":f.case,"pid":pid,"fullRead":full,
            "databaseUnchanged":true,"filesUnchanged":true,"revision":revision}),
        );
    }
}

#[path = "mcp_connection/ro2.rs"]
mod ro2;

#[path = "mcp_connection/ro3.rs"]
mod ro3;

#[path = "mcp_connection/ro4.rs"]
mod ro4;
