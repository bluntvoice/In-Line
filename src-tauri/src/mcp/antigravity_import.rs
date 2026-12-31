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

fn document(bytes: &[u8]) -> Result<(&str, Fields<'_>), McpError> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| configuration_conflict("json_invalid_utf8"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let text = if text.trim().is_empty() { "{}" } else { text };
    // Validate the entire document, including strings in unrelated raw values.
    serde_json::from_str::<Value>(text)
        .map_err(|_| configuration_conflict("json_syntax_invalid"))?;
    Ok((text, fields(text, "json_structure_invalid")?))
}

// Borrow the exact value spans. Reject duplicate decoded keys instead of
// silently letting one service (or credential) shadow another.
type Fields<'a> = BTreeMap<String, &'a RawValue>;
fn fields<'a>(source: &'a str, invalid: &'static str) -> Result<Fields<'a>, McpError> {
    struct Object;
    impl<'de> Visitor<'de> for Object {
        type Value = (Fields<'de>, bool);
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("JSON object")
        }
        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut result = Fields::new();
            let mut duplicate = false;
            while let Some((key, value)) = map.next_entry()? {
                duplicate |= result.insert(key, value).is_some();
            }
            Ok((result, duplicate))
        }
    }
    let mut parser = serde_json::Deserializer::from_str(source);
    let (result, duplicate) = parser
        .deserialize_map(Object)
        .map_err(|_| configuration_conflict(invalid))?;
    parser
        .end()
        .map_err(|_| configuration_conflict("json_syntax_invalid"))?;
    if duplicate {
        return Err(configuration_conflict("json_duplicate_key"));
    }
    Ok(result)
}

fn validate(entry: &RawValue, command: &Path) -> Result<Option<Credentials>, McpError> {
    let keys = fields(entry.get(), "json_entry_invalid")?;
    let config: Value = serde_json::from_str(entry.get())
        .map_err(|_| configuration_conflict("json_syntax_invalid"))?;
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
        let env = fields(env.get(), "unsafe_environment")?;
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
    let (_, root) = document(bytes)?;
    let missing = || configuration_conflict("missing_credentials");
    let raw = root
        .get("mcpServers")
        .filter(|v| v.get() != "null")
        .ok_or_else(missing)?;
    let servers = fields(raw.get(), "json_structure_invalid")?;
    validate(servers.get("in_line").ok_or_else(missing)?, command)?.ok_or_else(missing)
}

pub(super) fn merge(original: Option<&[u8]>, ticket: &Ticket) -> Result<Vec<u8>, McpError> {
    let (text, root) = document(original.unwrap_or_default())?;
    let entry = serde_json::json!({
        "command": ticket.command,
        "args": [],
        "env": {
            "IN_LINE_MCP_CLIENT_ID": ticket.credentials.client_id,
            "IN_LINE_MCP_TOKEN": ticket.credentials.token
        }
    });
    let mut result = text.to_owned();
    // Each RawValue borrows a contiguous substring of the BOM-free input.
    let span = |raw: &RawValue| {
        let start = raw.get().as_ptr() as usize - text.as_ptr() as usize;
        start..start + raw.get().len()
    };
    match root.get("mcpServers") {
        Some(raw) if raw.get() == "null" => {
            result.replace_range(span(raw), &format!(r#"{{"in_line":{entry}}}"#));
        }
        Some(raw) => {
            let servers = fields(raw.get(), "json_structure_invalid")?;
            if let Some(old) = servers.get("in_line") {
                if !validate(old, &ticket.command)?.is_some_and(|c| {
                    c.client_id == ticket.credentials.client_id
                        && c.token == ticket.credentials.token
                }) {
                    result.replace_range(span(old), &entry.to_string());
                }
            } else {
                let end = span(raw).end - 1;
                let comma = if servers.is_empty() { "" } else { "," };
                result.insert_str(end, &format!(r#"{comma}"in_line":{entry}"#));
            }
        }
        None => {
            let comma = if root.is_empty() { "" } else { "," };
            result.insert_str(
                text.trim_end().len() - 1,
                &format!(r#"{comma}"mcpServers":{{"in_line":{entry}}}"#),
            );
        }
    }
    if result.len() > 1024 * 1024 {
        return Err(configuration_conflict("config_too_large"));
    }
    credentials(result.as_bytes(), &ticket.command)?;
    Ok(result.into_bytes())
}
