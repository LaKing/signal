//! The tools (ADR 0029 §2; `docs/agent-interface.md` "Tools") and the
//! resources. Each tool has a JSON Schema, a plain description, a
//! structured result and a short text summary. Those that observe or change
//! the running project send UI-protocol messages (`docs/ui-protocol.md`);
//! `render`, `check`, `ui_check`, `library` and `replay` run the same code as
//! `signal render`, `signal ui check`, `signal modules` and `signal replay`,
//! reading the project's files and writing only under `--out`.

use serde_json::{Map, Value, json};
use signal_project::{SourceFile, read_sources};

use super::Context;

mod control;
mod guards;
mod look;
mod metering;
mod patching;
mod rendering;
mod resources;
mod sessions;
mod snapshots;
mod table;
#[cfg(test)]
mod tests;

pub(crate) use resources::{read_resource, resources};
use table::TOOLS;

/// What a tool's group allows under `--read-only`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Inspect,
    Adjust,
    Patch,
    Text,
    Observe,
    Render,
    Check,
    Session,
}

impl Group {
    fn read_only(self) -> bool {
        matches!(self, Group::Inspect | Group::Observe | Group::Render)
    }
}

/// A tool's answer: its structured result and text summary, or why it was
/// refused (with the server's error, a conflict's current text, …).
type Outcome = Result<(Value, String), Refused>;

struct Refused {
    message: String,
    detail: Value,
}

fn refused(message: impl Into<String>) -> Refused {
    Refused {
        message: message.into(),
        detail: Value::Null,
    }
}

/// A UI-protocol error as a refusal: its code and message, the whole error
/// as detail (a `conflict`'s current `base` and `text`, `diagnostics`, …).
fn protocol(error: Value) -> Refused {
    let code = error["code"].as_str().unwrap_or("error");
    let message = error["message"].as_str().unwrap_or("");
    Refused {
        message: format!("{code}: {message}"),
        detail: error,
    }
}

struct Tool {
    name: &'static str,
    group: Group,
    description: &'static str,
    schema: fn() -> Value,
    run: fn(&Context, &Value) -> Outcome,
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn none() -> Value {
    json!({"type": "object", "additionalProperties": false})
}

/// Whether `tool` is offered here: `--read-only` keeps the inspect, observe
/// and render tools; the session tools need the in-process host.
fn offered(context: &Context, tool: &Tool) -> bool {
    if context.read_only && !tool.group.read_only() {
        return false;
    }
    tool.group != Group::Session || lock(context).control.is_some()
}

fn lock<'c>(context: &'c Context) -> std::sync::MutexGuard<'c, super::Link> {
    context
        .link
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `tools/list`.
pub(crate) fn list(context: &Context) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|tool| offered(context, tool))
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": (tool.schema)(),
            })
        })
        .collect()
}

/// `tools/call`: `None` for a tool not offered here.
pub(crate) fn call(context: &Context, name: &str, arguments: &Value) -> Option<Value> {
    let tool = TOOLS
        .iter()
        .find(|tool| tool.name == name && offered(context, tool))?;
    let outcome = match validate(&(tool.schema)(), arguments, "arguments") {
        Err(message) => Err(refused(format!("invalid arguments: {message}"))),
        Ok(()) => (tool.run)(context, arguments),
    };
    Some(match outcome {
        Ok((structured, summary)) => {
            let (structured, text) = capped(name, structured);
            let mut content = vec![json!({"type": "text", "text": summary})];
            if let Some(text) = text {
                content.push(json!({"type": "text", "text": text}));
            }
            json!({
                "content": content,
                "structuredContent": structured,
                "isError": false,
            })
        }
        Err(Refused { message, detail }) => {
            let mut result = json!({
                "content": [{"type": "text", "text": message}],
                "isError": true,
            });
            if !detail.is_null() {
                result["structuredContent"] = json!({"error": detail});
                if let Some(content) = result["content"].as_array_mut() {
                    content.push(json!({"type": "text", "text": detail.to_string()}));
                }
            }
            result
        }
    })
}

/// The most bytes of JSON a tool's `structuredContent` holds
/// (`docs/agent-interface.md` "Limits"): a larger result keeps its small
/// fields, and each large one is replaced by `{"omitted": true, "bytes",
/// "items"}`, with `truncated: true` and how to ask for less.
pub(crate) const MAX_RESULT: usize = 256 << 10;

/// The most bytes of JSON also given as text in `content`, after the
/// summary (for clients that read no `structuredContent`).
pub(crate) const MAX_RESULT_TEXT: usize = 32 << 10;

/// `structured` within [`MAX_RESULT`], and its JSON text when that is
/// within [`MAX_RESULT_TEXT`].
fn capped(tool: &str, structured: Value) -> (Value, Option<String>) {
    let text = structured.to_string();
    let bytes = text.len();
    let structured = if bytes <= MAX_RESULT {
        structured
    } else {
        let mut fields: Vec<(String, Value, usize)> = match structured {
            Value::Object(fields) => fields
                .into_iter()
                .map(|(key, value)| {
                    let size = value.to_string().len();
                    (key, value, size)
                })
                .collect(),
            other => vec![("result".to_owned(), other, bytes)],
        };
        // The smallest fields are kept first, until the cap.
        fields.sort_by_key(|(_, _, size)| *size);
        let mut kept = Map::new();
        let mut used = 512;
        for (key, value, size) in fields {
            if used + size + key.len() + 4 <= MAX_RESULT {
                used += size + key.len() + 4;
                kept.insert(key, value);
            } else {
                let items = match &value {
                    Value::Array(items) => items.len(),
                    Value::Object(fields) => fields.len(),
                    _ => 1,
                };
                kept.insert(key, json!({"omitted": true, "bytes": size, "items": items}));
            }
        }
        kept.insert("truncated".to_owned(), json!(true));
        kept.insert("bytes".to_owned(), json!(bytes));
        kept.insert("limit".to_owned(), json!(MAX_RESULT));
        kept.insert(
            "guidance".to_owned(),
            json!(match tool {
                "graph" => "the graph is larger than the limit: ask for one `level` at a time",
                "modules" => "narrow the list with `category` or `query`",
                "describe_instance" => "describe a narrower address (an instance inside it)",
                _ => "the result is larger than the limit: ask for less (read_file reads one file whole)",
            }),
        );
        Value::Object(kept)
    };
    let text = if bytes <= MAX_RESULT_TEXT {
        Some(text)
    } else {
        None
    };
    (structured, text)
}

/// Checks `value` against the subset of JSON Schema the tools use.
fn validate(schema: &Value, value: &Value, at: &str) -> Result<(), String> {
    if let Some(kinds) = schema.get("type") {
        let kinds: Vec<&str> = match kinds {
            Value::String(kind) => vec![kind.as_str()],
            Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        let fits = kinds.iter().any(|kind| match *kind {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            "number" => value.as_f64().is_some_and(f64::is_finite),
            "integer" => value.is_u64() || value.is_i64(),
            _ => false,
        });
        if !fits {
            return Err(format!("{at} must be {}", kinds.join(" or ")));
        }
    }
    if let (Some(allowed), false) = (
        schema.get("enum").and_then(Value::as_array),
        value.is_null(),
    ) && !allowed.contains(value)
    {
        return Err(format!(
            "{at} must be one of {}",
            Value::Array(allowed.clone())
        ));
    }
    if let Some(number) = value.as_f64() {
        if let Some(min) = schema.get("minimum").and_then(Value::as_f64)
            && number < min
        {
            return Err(format!("{at} must be at least {min}"));
        }
        if let Some(max) = schema.get("maximum").and_then(Value::as_f64)
            && number > max
        {
            return Err(format!("{at} must be at most {max}"));
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(min) = schema.get("minItems").and_then(Value::as_u64)
            && (items.len() as u64) < min
        {
            return Err(format!("{at} needs at least {min} items"));
        }
        if let Some(max) = schema.get("maxItems").and_then(Value::as_u64)
            && (items.len() as u64) > max
        {
            return Err(format!("{at} takes at most {max} items"));
        }
        if let Some(item) = schema.get("items") {
            for (i, element) in items.iter().enumerate() {
                validate(item, element, &format!("{at}[{i}]"))?;
            }
        }
    }
    if let Some(fields) = value.as_object() {
        let properties = schema.get("properties").and_then(Value::as_object);
        for required in schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !fields.contains_key(required) {
                return Err(format!("{at} needs `{required}`"));
            }
        }
        for (key, field) in fields {
            match properties.and_then(|p| p.get(key)) {
                Some(property) => validate(property, field, &format!("{at}.{key}"))?,
                None if schema.get("additionalProperties") == Some(&json!(false)) => {
                    return Err(format!("{at} has no field `{key}`"));
                }
                None => {}
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Helpers.

/// A UI-protocol request on the current connection.
fn ask(context: &Context, message: Value) -> Result<Value, Refused> {
    lock(context).client.request(message).map_err(protocol)
}

/// The reply without its `type` and `id`.
fn bare(mut reply: Value) -> Value {
    if let Some(fields) = reply.as_object_mut() {
        fields.remove("type");
        fields.remove("id");
    }
    reply
}

fn text_arg<'v>(arguments: &'v Value, key: &str) -> &'v str {
    arguments.get(key).and_then(Value::as_str).unwrap_or("")
}

/// `/name` for `name`: addresses start with a slash.
fn address(arguments: &Value) -> String {
    let address = text_arg(arguments, "address");
    if address.starts_with('/') {
        address.to_owned()
    } else {
        format!("/{address}")
    }
}

/// The instance of a port address (`/a/b.port` → `/a/b`).
fn instance_of(port: &str) -> String {
    port.rsplit_once('.')
        .map_or_else(|| port.to_owned(), |(i, _)| i.to_owned())
}

fn sources(context: &Context) -> Result<Vec<SourceFile>, Refused> {
    read_sources(&context.dir).map_err(|e| refused(e.to_string()))
}
