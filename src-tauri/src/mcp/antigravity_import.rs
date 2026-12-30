//! Antigravity global JSON. Only the in_line value is owned by In-Line.
use super::{
    codex_import::{configuration_conflict, same_command},
    contract::{Credentials, McpError},
    onboarding::Ticket,
};
use serde::de::{MapAccess, Visitor};
use serde::Deserializer;
use serde_json::{value::RawValue, Value};
use std::{collections::BTreeMap, path::Path};

fn conflict() -> McpError {
    McpError::new("import_conflict")
}

// Borrow the exact value spans. Reject duplicate decoded keys instead of
// silently letting one service (or credential) shadow another.
type Fields<'a> = BTreeMap<String, &'a RawValue>;
fn fields(source: &str) -> Result<Fields<'_>, McpError> {
    struct Object;
    impl<'de> Visitor<'de> for Object {
        type Value = Fields<'de>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("JSON object")
        }
        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut result = Fields::new();
            while let Some((key, value)) = map.next_entry()? {
                if result.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate key"));
                }
            }
            Ok(result)
        }
    }
    let mut parser = serde_json::Deserializer::from_str(source);
    let result = parser.deserialize_map(Object).map_err(|_| conflict())?;
    parser.end().map_err(|_| conflict())?;
    Ok(result)
}

fn validate(entry: &RawValue, command: &Path) -> Result<Option<Credentials>, McpError> {
    let keys = fields(entry.get())?;
    let config: Value = serde_json::from_str(entry.get()).map_err(|_| conflict())?;
    if config
        .get("disabled")
        .is_some_and(|v| v.as_bool() != Some(false))
    {
        return Err(configuration_conflict("agy_disabled_or_invalid"));
    }
    if keys
        .keys()
        .any(|key| !matches!(key.as_str(), "command" | "args" | "env" | "disabled"))
    {
        return Err(configuration_conflict("unsupported_option"));
    }
    if !config["command"]
        .as_str()
        .is_some_and(|s| same_command(s, command))
    {
        return Err(configuration_conflict("command_mismatch"));
    }
    if config
        .get("args")
        .is_some_and(|args| !args.as_array().is_some_and(Vec::is_empty))
    {
        return Err(configuration_conflict("unexpected_arguments"));
    }
    if let Some(env) = keys.get("env") {
        let env = fields(env.get())?;
        if env.keys().any(|key| {
            !matches!(key.as_str(), "IN_LINE_MCP_CLIENT_ID" | "IN_LINE_MCP_TOKEN")
                || !config["env"][key].is_string()
        }) {
            return Err(configuration_conflict("unsafe_environment"));
        }
    }
    let env = &config["env"];
    Ok(env["IN_LINE_MCP_CLIENT_ID"]
        .as_str()
        .zip(env["IN_LINE_MCP_TOKEN"].as_str())
        .map(|(id, token)| Credentials {
            client_id: id.into(),
            token: token.into(),
        }))
}

pub(super) fn credentials(bytes: &[u8], command: &Path) -> Result<Credentials, McpError> {
    let text = std::str::from_utf8(bytes).map_err(|_| conflict())?;
    let root = fields(text)?;
    let servers = fields(root.get("mcpServers").ok_or_else(conflict)?.get())?;
    validate(servers.get("in_line").ok_or_else(conflict)?, command)?.ok_or_else(conflict)
}

pub(super) fn merge(original: Option<&[u8]>, ticket: &Ticket) -> Result<Vec<u8>, McpError> {
    let text = std::str::from_utf8(original.unwrap_or(b"{}")).map_err(|_| conflict())?;
    // Validate the entire document, including strings in unrelated raw values.
    serde_json::from_str::<Value>(text).map_err(|_| conflict())?;
    let root = fields(text)?;
    let entry = serde_json::json!({
        "command": ticket.command,
        "args": [],
        "env": {
            "IN_LINE_MCP_CLIENT_ID": ticket.credentials.client_id,
            "IN_LINE_MCP_TOKEN": ticket.credentials.token
        }
    });
    let mut result = text.to_owned();
    if let Some(raw) = root.get("mcpServers") {
        let servers = fields(raw.get())?;
        if let Some(old) = servers.get("in_line") {
            if validate(old, &ticket.command)?.is_some_and(|c| {
                c.client_id == ticket.credentials.client_id && c.token == ticket.credentials.token
            }) {
                return Ok(text.as_bytes().to_vec());
            }
            // RawValue borrows a contiguous substring of the original input.
            let start = old.get().as_ptr() as usize - text.as_ptr() as usize;
            result.replace_range(start..start + old.get().len(), &entry.to_string());
        } else {
            let end = raw.get().as_ptr() as usize - text.as_ptr() as usize + raw.get().len() - 1;
            let comma = if servers.is_empty() { "" } else { "," };
            result.insert_str(end, &format!(r#"{comma}"in_line":{entry}"#));
        }
    } else {
        let comma = if root.is_empty() { "" } else { "," };
        result.insert_str(
            text.trim_end().len() - 1,
            &format!(r#"{comma}"mcpServers":{{"in_line":{entry}}}"#),
        );
    }
    if result.len() > 1024 * 1024 {
        return Err(conflict());
    }
    credentials(result.as_bytes(), &ticket.command)?;
    Ok(result.into_bytes())
}
