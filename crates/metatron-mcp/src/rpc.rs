use metatron_core::runtime::ControlIntent;
use serde_json::{Map, Value, json};

use crate::{
    control::{Command, Control},
    strict_json,
};

const LEGACY: &str = "2025-11-25";
const MODERN: &str = "2026-07-28";
const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const CLIENT_INFO: &str = "io.modelcontextprotocol/clientInfo";
type Object = Map<String, Value>;

#[derive(Default, PartialEq, Eq)]
enum Family {
    #[default]
    Fresh,
    LegacyStarting,
    LegacyReady,
    Modern,
}

pub struct Server {
    family: Family,
    control: Control,
}

impl Server {
    pub fn new(control: Control) -> Self {
        Self {
            family: Family::Fresh,
            control,
        }
    }

    pub fn handle(&mut self, frame: &[u8]) -> Option<Value> {
        let Ok(message) = strict_json::parse(frame) else {
            return Some(parse_error());
        };
        let Some(request) = message.as_object() else {
            return Some(RpcError::INVALID_REQUEST.response(Value::Null));
        };
        let id = match request.get("id") {
            Some(id) if valid_id(id) => Some(id.clone()),
            Some(_) => return Some(RpcError::INVALID_REQUEST.response(Value::Null)),
            None => None,
        };
        let Some(method) = string(request, "method").filter(|s| !s.is_empty()) else {
            return Some(RpcError::INVALID_REQUEST.response(id.unwrap_or(Value::Null)));
        };
        if only(request, &["jsonrpc", "id", "method", "params"]).is_err()
            || string(request, "jsonrpc") != Some("2.0")
        {
            return Some(RpcError::INVALID_REQUEST.response(id.unwrap_or(Value::Null)));
        }
        let empty = Object::new();
        let params = object_field(request, "params").map(|params| params.unwrap_or(&empty));
        if let Some(id) = id {
            let result = params.and_then(|params| self.request(method, params));
            Some(match result {
                Ok(result) => json!({"jsonrpc":"2.0", "id": id, "result": result}),
                Err(error) => error.response(id),
            })
        } else {
            if method == "notifications/initialized"
                && self.family == Family::LegacyStarting
                && params.is_ok_and(|p| {
                    only(p, &["_meta"]).is_ok()
                        && metadata(p).is_ok_and(|version| version.is_none())
                })
            {
                self.family = Family::LegacyReady;
            }
            None
        }
    }

    fn request(&mut self, method: &str, params: &Object) -> Result<Value, RpcError> {
        let version = metadata(params)?;
        let legacy_bound = matches!(self.family, Family::LegacyStarting | Family::LegacyReady);
        if let Some(version) = version
            && (version != MODERN || legacy_bound)
        {
            return Err(RpcError::unsupported(
                version,
                self.family == Family::Modern,
                legacy_bound,
            ));
        }
        match method {
            "initialize" if self.family == Family::Fresh && version.is_none() => {
                only(
                    params,
                    &["protocolVersion", "capabilities", "clientInfo", "_meta"],
                )?;
                string(params, "protocolVersion")
                    .filter(|v| !v.is_empty())
                    .ok_or(RpcError::PARAMS)?;
                client_capabilities(
                    object_field(params, "capabilities")?.ok_or(RpcError::PARAMS)?,
                    true,
                )?;
                client_info(object_field(params, "clientInfo")?.ok_or(RpcError::PARAMS)?)?;
                self.family = Family::LegacyStarting;
                return Ok(json!({
                    "protocolVersion": LEGACY,
                    "capabilities": capabilities(),
                    "serverInfo": server_info(),
                }));
            }
            "server/discover" if !legacy_bound => {
                only(params, &["_meta"])?;
                self.family = Family::Modern;
                return Ok(complete(
                    json!({"supportedVersions": [MODERN, LEGACY], "capabilities": capabilities()}),
                    true,
                ));
            }
            "ping" if version.is_none() && self.family != Family::Modern => {
                only(params, &["_meta"])?;
                return Ok(json!({}));
            }
            "initialize" | "server/discover" => return Err(RpcError::SEQUENCE),
            "tools/list" | "tools/call" => {}
            _ => return Err(RpcError::METHOD),
        }

        let modern = version == Some(MODERN);
        if !modern && self.family != Family::LegacyReady {
            return Err(RpcError::SEQUENCE);
        }
        let result = if method == "tools/list" {
            // This catalog fits in one page and never issues a cursor.
            only(params, &["_meta"])?;
            let count = if self.control.can_mutate() {
                TOOLS.len()
            } else {
                1
            };
            let tools: Vec<_> = TOOLS[..count].iter().map(Tool::schema).collect();
            json!({"tools": tools})
        } else {
            only(params, &["_meta", "name", "arguments"])?;
            let name = string(params, "name");
            let tool = TOOLS
                .iter()
                .find(|tool| Some(tool.name) == name)
                .ok_or(RpcError::PARAMS)?;
            let command =
                tool.command(object_field(params, "arguments")?.unwrap_or(&Object::new()))?;
            tool_result(self.control.execute(command))
        };
        if modern {
            self.family = Family::Modern;
            Ok(complete(result, method == "tools/list"))
        } else {
            Ok(result)
        }
    }
}

fn client_info(info: &Object) -> Result<(), RpcError> {
    for field in ["name", "version"] {
        if string(info, field).is_none_or(str::is_empty) {
            return Err(RpcError::PARAMS);
        }
    }
    for field in ["title", "description", "websiteUrl"] {
        optional_type(info, field, Value::is_string)?;
    }
    if let Some(icons) = info.get("icons") {
        for icon in icons.as_array().ok_or(RpcError::PARAMS)? {
            let icon = icon.as_object().ok_or(RpcError::PARAMS)?;
            string(icon, "src").ok_or(RpcError::PARAMS)?;
            optional_type(icon, "mimeType", Value::is_string)?;
            optional_type(icon, "sizes", |sizes| {
                sizes
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_string))
            })?;
            optional_type(icon, "theme", |theme| {
                matches!(theme.as_str(), Some("light" | "dark"))
            })?;
        }
    }
    Ok(())
}

fn client_capabilities(caps: &Object, legacy: bool) -> Result<(), RpcError> {
    for field in ["experimental", "extensions"] {
        optional_type(caps, field, |value| {
            value
                .as_object()
                .is_some_and(|entries| entries.values().all(Value::is_object))
        })?;
    }
    if let Some(roots) = object_field(caps, "roots")?
        && legacy
    {
        optional_type(roots, "listChanged", Value::is_boolean)?;
    }
    if let Some(sampling) = object_field(caps, "sampling")? {
        object_field(sampling, "context")?;
        object_field(sampling, "tools")?;
    }
    if let Some(elicitation) = object_field(caps, "elicitation")? {
        if let Some(form) = object_field(elicitation, "form")?
            && legacy
        {
            optional_type(form, "applyDefaults", Value::is_boolean)?;
        }
        object_field(elicitation, "url")?;
    }
    if legacy && let Some(tasks) = object_field(caps, "tasks")? {
        object_field(tasks, "list")?;
        object_field(tasks, "cancel")?;
        if let Some(requests) = object_field(tasks, "requests")? {
            if let Some(sampling) = object_field(requests, "sampling")? {
                object_field(sampling, "createMessage")?;
            }
            if let Some(elicitation) = object_field(requests, "elicitation")? {
                object_field(elicitation, "create")?;
            }
        }
    }
    Ok(())
}

fn metadata(params: &Object) -> Result<Option<&str>, RpcError> {
    let Some(meta) = object_field(params, "_meta")? else {
        return Ok(None);
    };
    only(
        meta,
        &[
            VERSION,
            CAPABILITIES,
            CLIENT_INFO,
            "progressToken",
            "io.modelcontextprotocol/logLevel",
        ],
    )?;
    optional_type(meta, "progressToken", valid_id)?;
    if let Some(info) = object_field(meta, CLIENT_INFO)? {
        client_info(info)?;
    }
    if let Some(caps) = object_field(meta, CAPABILITIES)? {
        client_capabilities(caps, false)?;
    }
    optional_type(meta, "io.modelcontextprotocol/logLevel", |level| {
        matches!(
            level.as_str(),
            Some(
                "debug"
                    | "info"
                    | "notice"
                    | "warning"
                    | "error"
                    | "critical"
                    | "alert"
                    | "emergency"
            )
        )
    })?;
    match meta.get(VERSION) {
        None if meta.get(CLIENT_INFO).is_none()
            && meta.get(CAPABILITIES).is_none()
            && meta.get("io.modelcontextprotocol/logLevel").is_none() =>
        {
            Ok(None)
        }
        None => Err(RpcError::PARAMS),
        Some(_) => string(meta, VERSION).map(Some).ok_or(RpcError::PARAMS),
    }
}

fn capabilities() -> Value {
    json!({"tools":{"listChanged":false}})
}

fn server_info() -> Value {
    json!({"name":"metatron-mcp", "version":env!("CARGO_PKG_VERSION")})
}

fn complete(mut result: Value, cacheable: bool) -> Value {
    result["resultType"] = json!("complete");
    result["_meta"] = json!({"io.modelcontextprotocol/serverInfo": server_info()});
    if cacheable {
        result["ttlMs"] = json!(0);
        result["cacheScope"] = json!("private");
    }
    result
}

fn tool_result(result: Result<Value, crate::control::ControlError>) -> Value {
    let (value, is_error) = match result {
        Ok(value) => (value, false),
        Err(crate::control::ControlError(code, message)) => {
            (json!({"code":code, "message":message}), true)
        }
    };
    json!({
        "content": [{"type":"text", "text":value.to_string()}],
        "structuredContent": value,
        "isError": is_error,
    })
}

struct Tool {
    name: &'static str,
    description: &'static str,
}

const TOOLS: [Tool; 6] = [
    Tool {
        name: "status",
        description: "Read bounded ledger status and optionally one task.",
    },
    Tool {
        name: "reserve",
        description: "Reserve ledger capacity for a task. Does not dispatch a worker.",
    },
    Tool {
        name: "pause",
        description: "Pause new reservations without stopping open attempts.",
    },
    Tool {
        name: "resume",
        description: "Resume reservations if recovery does not require reconciliation.",
    },
    Tool {
        name: "cancel",
        description: "Cancel the run ledger, not its workers or scope holds.",
    },
    Tool {
        name: "retry",
        description: "Mark a settled, eligible task for retry without dispatching it.",
    },
];

impl Tool {
    fn schema(&self) -> Value {
        let mut properties = json!({});
        let mut required = Vec::new();
        if self.name != "status" {
            properties["expectedRevision"] = json!({"type":"integer", "minimum":0});
            required.push("expectedRevision");
        }
        if matches!(self.name, "status" | "reserve" | "retry") {
            properties["task"] =
                json!({"type":"string", "pattern":"^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$"});
            if self.name != "status" {
                required.push("task");
            }
        }
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": {
                "type":"object", "properties":properties, "required":required, "additionalProperties":false,
            },
            "annotations":{"readOnlyHint":self.name == "status", "openWorldHint":false},
        })
    }

    fn command(&self, args: &Object) -> Result<Command, RpcError> {
        let task = || {
            let task = string(args, "task").ok_or(RpcError::PARAMS)?;
            let mut bytes = task.bytes();
            if task.len() > 64
                || !bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
                || !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            {
                return Err(RpcError::PARAMS);
            }
            Ok(task.to_owned())
        };
        if self.name == "status" {
            only(args, &["task"])?;
            return Ok(Command::Status(
                args.get("task").map(|_| task()).transpose()?,
            ));
        }
        let with_task = matches!(self.name, "reserve" | "retry");
        only(
            args,
            if with_task {
                &["expectedRevision", "task"]
            } else {
                &["expectedRevision"]
            },
        )?;
        let revision = args
            .get("expectedRevision")
            .and_then(Value::as_u64)
            .ok_or(RpcError::PARAMS)?;
        let intent = match self.name {
            "reserve" => return Ok(Command::Reserve(revision, task()?)),
            "pause" => ControlIntent::Pause,
            "resume" => ControlIntent::Resume,
            "cancel" => ControlIntent::Cancel,
            "retry" => ControlIntent::Retry(task()?),
            _ => return Err(RpcError::METHOD),
        };
        Ok(Command::Control(revision, intent))
    }
}

fn valid_id(id: &Value) -> bool {
    match id {
        Value::String(value) => value.len() <= 128,
        Value::Number(_) => id.as_i64().is_some_and(|n| n.unsigned_abs() < (1 << 53)),
        _ => false,
    }
}

fn only(object: &Object, fields: &[&str]) -> Result<(), RpcError> {
    if object.keys().all(|key| fields.contains(&key.as_str())) {
        Ok(())
    } else {
        Err(RpcError::PARAMS)
    }
}

fn optional_type(
    object: &Object,
    field: &str,
    valid: impl FnOnce(&Value) -> bool,
) -> Result<(), RpcError> {
    if object.get(field).is_none_or(valid) {
        Ok(())
    } else {
        Err(RpcError::PARAMS)
    }
}

fn string<'a>(object: &'a Object, field: &str) -> Option<&'a str> {
    object.get(field)?.as_str()
}

fn object_field<'a>(object: &'a Object, field: &str) -> Result<Option<&'a Object>, RpcError> {
    object
        .get(field)
        .map(|value| value.as_object().ok_or(RpcError::PARAMS))
        .transpose()
}

struct RpcError(i32, &'static str, Option<Value>);

impl RpcError {
    const INVALID_REQUEST: Self = Self(-32600, "Invalid Request", None);
    const METHOD: Self = Self(-32601, "Method not found", None);
    const PARAMS: Self = Self(-32602, "Invalid params", None);
    const SEQUENCE: Self = Self(
        -32000,
        "Request does not match the connection's protocol sequence",
        None,
    );

    fn unsupported(version: &str, modern_bound: bool, legacy_bound: bool) -> Self {
        let supported: &[&str] = if legacy_bound {
            &[LEGACY]
        } else if modern_bound {
            &[MODERN]
        } else {
            &[MODERN, LEGACY]
        };
        let mut data = json!({"supported":supported});
        if version.len() == 10
            && version.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 4 | 7) {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            })
        {
            data["requested"] = json!(version);
        }
        Self(-32022, "Unsupported protocol version", Some(data))
    }

    fn response(self, id: Value) -> Value {
        let mut error = json!({"code":self.0, "message":self.1});
        if let Some(data) = self.2 {
            error["data"] = data;
        }
        json!({"jsonrpc":"2.0", "id":id, "error":error})
    }
}

pub fn parse_error() -> Value {
    RpcError(-32700, "Parse error", None).response(Value::Null)
}
