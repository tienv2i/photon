//! `photon_screenshot` multimodal tool handler with zero-dependency base64 encoding.

use std::fs;
use std::time::Duration;

use fw_cli::{mcp_text_result, next_req_id};
use fw_ipc::{IpcRequest, IpcResponse, send_once_timeout};
use fw_observe::{DebugRequest, DebugResponse, ScreenshotRequest};
use serde_json::{Value, json};

use crate::discovery::DiscoveredApp;

pub async fn capture_screenshot_mcp(
    app: &DiscoveredApp,
    args: &Value,
    default_timeout_ms: u64,
) -> Value {
    let timeout_ms = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(default_timeout_ms);
    let wait_thumbnails = args
        .get("wait_thumbnails")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let target_window = args
        .get("target_window")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| wait_thumbnails.then(|| "root+filmstrip".to_owned()));

    let request = DebugRequest::Screenshot(ScreenshotRequest {
        request_id: next_req_id("mcp-shot"),
        target_window,
        min_revision: args.get("min_revision").and_then(Value::as_u64),
        min_generation: args.get("min_generation").and_then(Value::as_u64),
        timeout_ms,
    });
    let req: IpcRequest<Value, Value> = IpcRequest::Debug { request };
    let resp = send_once_timeout::<Value, Value, Value>(
        &app.socket_path,
        &req,
        Duration::from_secs(2),
        Duration::from_millis(timeout_ms + 2_000),
    )
    .await;

    match resp {
        Ok(IpcResponse::Debug {
            response: DebugResponse::Screenshot(artifact),
        }) => {
            let meta_text = serde_json::to_string_pretty(&artifact).unwrap_or_default();
            let include_image = args
                .get("include_image")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let mut content = Vec::new();
            if include_image && let Ok(bytes) = fs::read(&artifact.artifact_path) {
                let mime = match artifact.encoding.to_ascii_lowercase().as_str() {
                    "jpeg" | "jpg" => "image/jpeg",
                    "webp" => "image/webp",
                    _ => "image/png",
                };
                content.push(json!({
                    "type": "image",
                    "data": base64_encode(&bytes),
                    "mimeType": mime,
                }));
            }
            content.push(json!({
                "type": "text",
                "text": meta_text,
            }));
            json!({
                "content": content,
                "isError": false,
            })
        }
        Ok(IpcResponse::Error { error }) => mcp_text_result(
            serde_json::to_string_pretty(&error).unwrap_or_default(),
            true,
        ),
        Ok(other) => mcp_text_result(
            serde_json::to_string_pretty(&other).unwrap_or_default(),
            true,
        ),
        Err(err) => mcp_text_result(err, true),
    }
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_encodes_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }
}
