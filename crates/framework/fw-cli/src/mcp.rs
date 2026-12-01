//! MCP (`2024-11-05`) JSON-RPC 2.0 stdio bridge keeping `stdout` strictly protocol-pure.

use std::future::Future;

use fw_ipc::{IpcResponse, MAX_IPC_MESSAGE_BYTES, read_bounded_line};
use fw_observe::{
    DebugRequest, ResizeUnit, WindowControlAction, WindowControlRequest, WindowResizeRequest,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader};

#[derive(Debug, Clone, Serialize)]
pub struct McpToolDef {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

#[derive(Debug, Clone)]
pub struct McpServerConfig {
    pub server_name: String,
    pub server_version: String,
}

pub fn mcp_text_result(text: String, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error,
    })
}

pub fn mcp_ipc_result<E: Serialize>(res: Result<IpcResponse<E>, String>) -> Value {
    match res {
        Ok(resp) => {
            let text = serde_json::to_string_pretty(&resp).unwrap_or_default();
            let is_error = matches!(resp, IpcResponse::Error { .. })
                || matches!(&resp, IpcResponse::Command { response } if !response.ok);
            mcp_text_result(text, is_error)
        }
        Err(err) => mcp_text_result(err, true),
    }
}

pub fn window_resize_tool_def(name: &str) -> McpToolDef {
    McpToolDef {
        name: name.to_owned(),
        description: "Resize the GUI window reliably (unmaximizes on Wayland if needed and waits for convergence)".to_owned(),
        input_schema: json!({
            "type": "object",
            "required": ["width", "height"],
            "properties": {
                "width": { "type": "integer", "minimum": 200 },
                "height": { "type": "integer", "minimum": 200 },
                "unit": { "type": "string", "enum": ["px", "pt"], "default": "px" },
                "unmaximize": { "type": "boolean", "default": true },
                "allow_below_min": { "type": "boolean", "default": false },
                "timeout_ms": { "type": "integer" }
            }
        }),
    }
}

pub fn window_control_tool_def(name: &str) -> McpToolDef {
    McpToolDef {
        name: name.to_owned(),
        description:
            "Wake up (focus/raise), restore, unmaximize, maximize, or minimize the GUI window"
                .to_owned(),
        input_schema: json!({
            "type": "object",
            "required": ["action"],
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["wake_up", "restore", "unmaximize", "maximize", "minimize"]
                },
                "activation_token": { "type": "string" },
                "timeout_ms": { "type": "integer" }
            }
        }),
    }
}

pub fn parse_window_resize_args(
    request_id: String,
    args: &Value,
    default_timeout_ms: u64,
) -> Result<DebugRequest, String> {
    let width = args
        .get("width")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| "missing or invalid 'width'".to_owned())?;
    let height = args
        .get("height")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| "missing or invalid 'height'".to_owned())?;
    let unit = match args.get("unit").and_then(Value::as_str).unwrap_or("px") {
        "px" => ResizeUnit::Px,
        "pt" => ResizeUnit::Pt,
        other => return Err(format!("invalid 'unit': {other} (expected 'px' or 'pt')")),
    };
    let unmaximize = args
        .get("unmaximize")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let allow_below_min = args
        .get("allow_below_min")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let timeout_ms = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(default_timeout_ms);
    Ok(DebugRequest::ResizeWindow(WindowResizeRequest {
        request_id,
        width,
        height,
        unit,
        unmaximize,
        allow_below_min,
        timeout_ms,
    }))
}

pub fn parse_window_control_args(
    request_id: String,
    args: &Value,
    default_timeout_ms: u64,
) -> Result<DebugRequest, String> {
    let action_str = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing 'action'".to_owned())?;
    let action = match action_str {
        "wake_up" => WindowControlAction::WakeUp,
        "restore" => WindowControlAction::Restore,
        "unmaximize" => WindowControlAction::Unmaximize,
        "maximize" => WindowControlAction::Maximize,
        "minimize" => WindowControlAction::Minimize,
        other => return Err(format!("invalid window action: {other}")),
    };
    let activation_token = args
        .get("activation_token")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let timeout_ms = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(default_timeout_ms);
    Ok(DebugRequest::WindowControl(WindowControlRequest {
        request_id,
        action,
        activation_token,
        timeout_ms,
    }))
}

/// Process a single JSON-RPC 2.0 line, returning `None` for notifications.
pub async fn handle_mcp_jsonrpc_line<F, Fut>(
    line: &str,
    config: &McpServerConfig,
    tools: &[McpToolDef],
    on_tool_call: &mut F,
) -> Option<Value>
where
    F: FnMut(String, Value) -> Fut,
    Fut: Future<Output = Value>,
{
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("parse error: {e}") }
            }));
        }
    };

    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    if id.is_null() && method.starts_with("notifications/") {
        return None;
    }

    let response = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": config.server_name,
                    "version": config.server_version
                }
            }
        }),
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": tools }
        }),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let result = on_tool_call(name, args).await;
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result,
            })
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("method not found: {method}") }
        }),
    };

    Some(response)
}

pub async fn serve_mcp_stdio<F, Fut>(
    config: McpServerConfig,
    tools: Vec<McpToolDef>,
    mut on_tool_call: F,
) -> Result<(), String>
where
    F: FnMut(String, Value) -> Fut,
    Fut: Future<Output = Value>,
{
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut reader = BufReader::new(stdin);

    while let Some(line) = read_bounded_line(&mut reader, MAX_IPC_MESSAGE_BYTES)
        .await
        .map_err(|e| format!("{}: {}", e.code, e.message))?
    {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle_mcp_jsonrpc_line(&line, &config, &tools, &mut on_tool_call).await
        {
            write_json(&mut stdout, &resp).await?;
        }
    }
    Ok(())
}

async fn write_json(stdout: &mut tokio::io::Stdout, value: &Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    stdout.write_all(&bytes).await.map_err(|e| e.to_string())?;
    stdout.flush().await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mcp_initialize_list_and_call_jsonrpc() {
        let cfg = McpServerConfig {
            server_name: "test-mcp".to_owned(),
            server_version: "0.1.0-dev".to_owned(),
        };
        let tools = vec![McpToolDef {
            name: "echo".to_owned(),
            description: "Echo input".to_owned(),
            input_schema: json!({ "type": "object" }),
        }];
        let mut handler = |name: String, args: Value| async move {
            mcp_text_result(format!("{name}:{args}"), false)
        };

        let init = handle_mcp_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            &cfg,
            &tools,
            &mut handler,
        )
        .await
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");

        let notif = handle_mcp_jsonrpc_line(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            &cfg,
            &tools,
            &mut handler,
        )
        .await;
        assert!(notif.is_none());

        let list = handle_mcp_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            &cfg,
            &tools,
            &mut handler,
        )
        .await
        .unwrap();
        assert_eq!(list["result"]["tools"][0]["name"], "echo");

        let call = handle_mcp_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{"x":1}}}"#,
            &cfg,
            &tools,
            &mut handler,
        )
        .await
        .unwrap();
        assert_eq!(call["result"]["isError"], false);
        assert!(
            call["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("echo:")
        );
    }
}
