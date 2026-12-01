//! Domain-agnostic CLI JSON output and MCP (`2024-11-05`) stdio server bridge.

pub mod args;
pub mod mcp;
pub mod output;

pub use args::CommonCliArgs;

pub use mcp::{
    McpServerConfig, McpToolDef, handle_mcp_jsonrpc_line, mcp_ipc_result, mcp_text_result,
    parse_window_control_args, parse_window_resize_args, serve_mcp_stdio, window_control_tool_def,
    window_resize_tool_def,
};
pub use output::{
    dispatch_and_print, next_req_id, parse_envelope, print_ipc_response, print_json,
    query_and_print,
};
