//! Explicit, local-only artifact creation. No caller-supplied paths or backup read APIs.
use super::mcp_write::*;
use super::*;
use crate::mcp::{
    contract::McpError,
    platform::{check_path, Descriptor},
    security::Authorization,
    write_types::*,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::io::Write;

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct ArtifactIntegrity {
    bytes: u64,
    content_hash: String,
}

impl ArtifactIntegrity {
    fn read(path: &Path, acl: &Descriptor) -> Result<Self, McpError> {
        check_path(path)?;
        if !path.is_file() {
            return Err(err("result_unknown"));
        }
        acl.verify(path)?;
        let mut file = fs::File::open(path).map_err(|_| err("result_unknown"))?;
        if !file
            .metadata()
            .map_err(|_| err("result_unknown"))?
            .is_file()
        {
            return Err(err("result_unknown"));
        }
        let mut sha = Sha256::new();
        let bytes = io::copy(&mut file, &mut sha).map_err(|_| err("result_unknown"))?;
        Ok(Self {
            bytes,
            content_hash: format!("{:x}", sha.finalize()),
        })
    }

    fn recorded(raw: &Json) -> Result<Self, McpError> {
        serde_json::from_value(raw.clone()).map_err(|_| err("result_unknown"))
    }
}

enum Reservation {
    Fresh,
    Pending(Json),
    Complete(Json),
}

fn job_request(args: &BusinessDataArgs, auth: &Authorization) -> Json {
    json!({"tool":"manage_business_data","args":args,"permissions":auth.permissions,"scope":auth.scope})
}

pub(super) fn strip_artifact_integrity(result: &mut Json) -> Result<(), McpError> {
    result
        .as_object_mut()
        .ok_or_else(|| err("result_unknown"))?
        .remove("contentHash");
    Ok(())
}

fn replay_receipt(
    mut receipt: Json,
    name: &str,
    kind: &str,
    format: &str,
    observed: &ArtifactIntegrity,
) -> Result<Json, McpError> {
    if receipt["commitStatus"] != "artifact_created"
        || receipt["artifactName"] != name
        || receipt["kind"] != kind
        || receipt["format"] != format
        || !receipt["auditId"].as_i64().is_some_and(|id| id > 0)
        || ArtifactIntegrity::recorded(&receipt)? != *observed
    {
        return Err(err("result_unknown"));
    }
    strip_artifact_integrity(&mut receipt)?;
    receipt["replayed"] = json!(true);
    receipt["verificationStatus"] = json!("verified_after_commit");
    Ok(receipt)
}

impl Database {
    pub(crate) fn mcp_validate_artifact_intent(
        auth: &Authorization,
        args: &BusinessDataArgs,
    ) -> Result<(), McpError> {
        if !auth.permissions.write || !auth.permissions.regular_read {
            return Err(err("forbidden"));
        }
        validate_intent(&args.idempotency_key, &args.intent, &args.reason)
    }
    pub fn mcp_artifact(
        &self,
        client: &str,
        auth: &Authorization,
        args: BusinessDataArgs,
        export: impl FnOnce() -> Result<Vec<u8>, McpError>,
    ) -> Result<Json, McpError> {
        self.mcp_artifact_impl(client, auth, args, true, export)
    }
    pub(crate) fn mcp_artifact_receipt(
        &self,
        client: &str,
        auth: &Authorization,
        args: BusinessDataArgs,
    ) -> Result<Json, McpError> {
        self.mcp_artifact_impl(client, auth, args, false, || Err(err("result_unknown")))
    }
    fn mcp_artifact_impl(
        &self,
        client: &str,
        auth: &Authorization,
        args: BusinessDataArgs,
        allow_fresh: bool,
        export: impl FnOnce() -> Result<Vec<u8>, McpError>,
    ) -> Result<Json, McpError> {
        Self::mcp_validate_artifact_intent(auth, &args)?;
        let format = match args.action.as_str() {
            "backup"
                if args.format.is_none() && args.filters.is_none() && args.projection.is_none() =>
            {
                "db"
            }
            "export" => args
                .format
                .as_deref()
                .filter(|value| matches!(*value, "json" | "csv"))
                .ok_or_else(|| err("invalid_arguments"))?,
            _ => return Err(err("invalid_arguments")),
        };
        let request = job_request(&args, auth);
        let hash = fingerprint(&request);
        let directory = self.backup_dir.join("mcp-created");
        check_path(&self.backup_dir)?;
        check_path(&directory)?;
        let acl = Descriptor::new(true)?;
        let read_published = |path: &Path| {
            if !directory.is_dir() {
                return Err(err("result_unknown"));
            }
            acl.verify(&directory)?;
            ArtifactIntegrity::read(path, &acl)
        };
        let name = format!(
            "{}-mcp-{}.{}",
            if args.action == "backup" {
                "manual"
            } else {
                "export"
            },
            fingerprint(&json!([client, args.idempotency_key])),
            format,
        );
        let path = directory.join(&name);
        let reservation = {
            let mut guard = self.connection.lock().map_err(|_| err("internal_error"))?;
            let conn = guard.as_mut().ok_or_else(|| err("host_unavailable"))?;
            let tx = conn.transaction().map_err(sql)?;
            let existing: Option<(String, String, Option<String>)> = tx.query_row(
                "SELECT request_hash,status,result_json FROM mcp_artifact_jobs WHERE client_id=? AND request_key=?",
                params![client, args.idempotency_key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            ).optional().map_err(sql)?;
            if let Some((stored_hash, status, raw)) = existing {
                if stored_hash != hash {
                    return Err(err("idempotency_conflict"));
                }
                let saved = raw
                    .as_deref()
                    .and_then(|value| serde_json::from_str(value).ok())
                    .ok_or_else(|| err("result_unknown"))?;
                match status.as_str() {
                    "complete" => Reservation::Complete(saved),
                    "pending" if path.is_file() => Reservation::Pending(saved),
                    _ => return Err(err("result_unknown")),
                }
            } else {
                if !allow_fresh || path.exists() {
                    return Err(err("result_unknown"));
                }
                tx.execute(
                    "INSERT INTO mcp_artifact_jobs(client_id,request_key,request_hash,kind,path,created_at) VALUES(?,?,?,?,?,?)",
                    params![client, args.idempotency_key, hash, args.action, path.to_string_lossy(), now()],
                ).map_err(sql)?;
                tx.commit().map_err(|_| err("result_unknown"))?;
                Reservation::Fresh
            }
        };
        let (expected, fresh) = match reservation {
            Reservation::Complete(receipt) => {
                let observed = read_published(&path)?;
                return replay_receipt(receipt, &name, &args.action, format, &observed);
            }
            Reservation::Pending(proof) => (ArtifactIntegrity::recorded(&proof)?, false),
            Reservation::Fresh => {
                fs::create_dir_all(&directory).map_err(|_| err("internal_error"))?;
                check_path(&directory)?;
                acl.apply(&directory)?;
                acl.verify(&directory)?;
                let temporary = directory.join(format!("{name}.partial"));
                check_path(&temporary)?;
                if args.action == "backup" {
                    // Only the already sanitized snapshot ever reaches staging.
                    self.with_conn(|conn| contact_state::write_mcp_backup(conn, &temporary))
                        .map_err(|_| err("result_unknown"))?;
                } else {
                    let bytes = export()?;
                    if bytes.len() > 32 * 1024 * 1024 {
                        return Err(err("resource_limit"));
                    }
                    let mut file = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&temporary)
                        .map_err(|_| err("result_unknown"))?;
                    file.write_all(&bytes).map_err(|_| err("result_unknown"))?;
                }
                acl.apply(&temporary)?;
                fs::OpenOptions::new()
                    .write(true)
                    .open(&temporary)
                    .and_then(|file| file.sync_all())
                    .map_err(|_| err("result_unknown"))?;
                let proof = ArtifactIntegrity::read(&temporary, &acl)?;
                let metadata = serde_json::to_string(&proof).map_err(|_| err("internal_error"))?;
                // Make the identity durable before publishing the single final name.
                self.with_conn(|conn| {
                    let count = conn.execute(
                        "UPDATE mcp_artifact_jobs SET result_json=? WHERE client_id=? AND request_key=? AND status='pending'",
                        params![metadata, client, args.idempotency_key],
                    ).map_err(display_error)?;
                    if count != 1 {
                        return Err("产物账本状态已变化".into());
                    }
                    Ok(())
                }).map_err(|_| err("result_unknown"))?;
                if path.exists() {
                    return Err(err("result_unknown"));
                }
                fs::rename(&temporary, &path).map_err(|_| err("result_unknown"))?;
                (proof, true)
            }
        };
        let observed = read_published(&path)?;
        if observed != expected {
            return Err(err("result_unknown"));
        }
        if args.action == "backup" {
            Self::validate_backup_file(&path).map_err(|_| err("result_unknown"))?;
            let backup = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|_| err("result_unknown"))?;
            let bound: bool = backup.query_row(
                "SELECT EXISTS(SELECT 1 FROM mcp_artifact_jobs WHERE client_id=? AND request_key=? AND request_hash=?)",
                params![client, args.idempotency_key, hash],
                |row| row.get(0),
            ).map_err(|_| err("result_unknown"))?;
            if !bound {
                return Err(err("result_unknown"));
            }
        }
        self.mcp_transaction(|conn| {
            let saved: Option<String> = conn.query_row(
                "SELECT result_json FROM mcp_artifact_jobs WHERE client_id=? AND request_key=? AND status='complete'",
                params![client, args.idempotency_key],
                |row| row.get(0),
            ).optional().map_err(sql)?;
            if let Some(saved) = saved {
                let result = serde_json::from_str(&saved).map_err(|_| err("result_unknown"))?;
                return replay_receipt(result, &name, &args.action, format, &observed);
            }
            let mut result = json!({
                "commitStatus": "artifact_created",
                "artifactName": name,
                "location": "软件备份目录/mcp-created",
                "kind": args.action,
                "format": format,
                "bytes": observed.bytes,
                "replayed": !fresh,
            });
            let aid = audit(conn, client, &args.action, None, &args.intent, &args.reason, &Json::Null, &result, &request, None)?;
            result["auditId"] = json!(aid);
            result["contentHash"] = json!(observed.content_hash);
            conn.execute(
                "UPDATE mcp_artifact_jobs SET status='complete',result_json=? WHERE client_id=? AND request_key=?",
                params![result.to_string(), client, args.idempotency_key],
            ).map_err(sql)?;
            strip_artifact_integrity(&mut result)?;
            Ok(result)
        })
    }
}
