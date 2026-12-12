//! Drives `LidMcpServer` through the MCP protocol, the way a client does.
//!
//! The tests in `integration.rs` call the tool functions directly. These go
//! through JSON-RPC over an in-memory duplex stream, so they also cover the
//! `ServerHandler` dispatch that decides which tools a client can see and call.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use lid_mcp::server::LidMcpServer;
use rmcp::{
    RoleClient, ServiceError, ServiceExt,
    model::{CallToolRequestParams, CallToolResult},
    service::RunningService,
};
use serde_json::{Value, json};

async fn connect() -> RunningService<RoleClient, ()> {
    let (server_end, client_end) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let server = LidMcpServer::new().serve(server_end).await.unwrap();
        server.waiting().await.unwrap();
    });
    ().serve(client_end).await.unwrap()
}

async fn call(
    client: &RunningService<RoleClient, ()>,
    name: &'static str,
    arguments: Value,
) -> Result<CallToolResult, ServiceError> {
    let Value::Object(arguments) = arguments else {
        panic!("tool arguments must be a JSON object");
    };
    client
        .call_tool(CallToolRequestParams::new(name).with_arguments(arguments))
        .await
}

fn text(result: &CallToolResult) -> &str {
    result
        .content
        .first()
        .and_then(|c| c.as_text())
        .map(|t| t.text.as_str())
        .expect("tool returned no text content")
}

fn error_of(result: Result<CallToolResult, ServiceError>) -> rmcp::ErrorData {
    match result {
        Err(ServiceError::McpError(error)) => error,
        other => panic!("expected an MCP error, got {other:?}"),
    }
}

#[tokio::test]
async fn tools_list_returns_every_tool() {
    let client = connect().await;
    let mut names: Vec<String> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "lid_add_segment",
            "lid_add_spec",
            "lid_append_to_design_doc",
            "lid_check",
            "lid_discover",
            "lid_find_spec_references",
            "lid_fix",
            "lid_get_decision",
            "lid_get_segment",
            "lid_impact",
            "lid_init",
            "lid_list_decisions",
            "lid_list_segments",
            "lid_list_specs",
            "lid_next_spec_id",
            "lid_read_file",
            "lid_search",
            "lid_stamp",
            "lid_status",
            "lid_update_segment",
            "lid_update_spec_status",
            "lid_update_spec_text",
        ]
    );
}

/// docs/mcp.md's tool tables list every registered tool, once, and its
/// stated tool count is right.
#[tokio::test]
async fn the_mcp_docs_list_exactly_the_registered_tools() {
    let client = connect().await;
    let mut registered: Vec<String> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.into_owned())
        .collect();
    registered.sort();

    let doc = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/mcp.md"),
    )
    .unwrap();
    let tools = &doc[doc.find("\n## Tools\n").unwrap()..];
    let tools = &tools[..tools[1..].find("\n## ").map_or(tools.len(), |i| i + 1)];
    let mut documented: Vec<String> = tools
        .lines()
        .filter_map(|l| l.strip_prefix("| `"))
        .filter_map(|l| l.split_once('`'))
        .map(|(name, _)| name.to_owned())
        .filter(|name| name.starts_with("lid_"))
        .collect();
    documented.sort();
    assert_eq!(documented, registered, "docs/mcp.md tool tables");

    let count = format!("`lid-mcp` has {} tools.", registered.len());
    assert!(tools.contains(&count), "docs/mcp.md should say {count}");
}

#[tokio::test]
async fn server_info_names_lid_mcp() {
    let client = connect().await;
    let info = client
        .peer_info()
        .expect("server sent no initialize result");
    assert_eq!(info.server_info.name, "lid-mcp");
    assert_eq!(info.server_info.version, env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn init_discover_status_over_protocol() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_string_lossy().into_owned();
    let client = connect().await;

    let init = call(
        &client,
        "lid_init",
        json!({ "path": path, "segment": "core" }),
    )
    .await
    .unwrap();
    assert!(
        !text(&init).starts_with("error:"),
        "lid_init: {}",
        text(&init)
    );

    let discover = call(&client, "lid_discover", json!({ "path": path }))
        .await
        .unwrap();
    let root = serde_json::from_str::<Value>(text(&discover)).unwrap()["root"]
        .as_str()
        .unwrap()
        .to_owned();

    let status = call(&client, "lid_status", json!({ "project_root": root }))
        .await
        .unwrap();
    let status: Value = serde_json::from_str(text(&status)).unwrap();
    let segments = status["segments"].as_array().unwrap();
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0]["id"], "core");
}

#[tokio::test]
async fn tool_before_discover_reports_an_error_result() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let client = connect().await;
    let calls = [
        ("lid_status", json!({ "project_root": root })),
        ("lid_discover", json!({ "path": root })),
        ("lid_list_segments", json!({ "project_root": root })),
        ("lid_list_specs", json!({ "project_root": root })),
        ("lid_list_decisions", json!({ "project_root": root })),
        ("lid_check", json!({ "project_root": root })),
        ("lid_stamp", json!({ "project_root": root })),
    ];
    for (tool, args) in calls {
        let result = call(&client, tool, args).await.unwrap();
        assert!(
            text(&result).starts_with("error:"),
            "{tool}: {}",
            text(&result)
        );
        assert_eq!(result.is_error, Some(true), "{tool}: {result:?}");
    }
}

#[tokio::test]
async fn unknown_tool_is_invalid_params() {
    let client = connect().await;
    let error = error_of(call(&client, "lid_nope", json!({})).await);
    assert_eq!(error.code.0, -32602);
    assert_eq!(error.message, "tool not found");
}

#[tokio::test]
async fn missing_argument_is_invalid_params() {
    let client = connect().await;
    let error = error_of(call(&client, "lid_get_segment", json!({ "bogus": 1 })).await);
    assert_eq!(error.code.0, -32602);
    assert!(
        error.message.contains("missing field `project_root`"),
        "{}",
        error.message
    );
}

#[tokio::test]
async fn wrong_argument_type_is_invalid_params() {
    let client = connect().await;
    let error = error_of(
        call(
            &client,
            "lid_get_segment",
            json!({ "project_root": 5, "segment_id": "core" }),
        )
        .await,
    );
    assert_eq!(error.code.0, -32602);
    assert!(error.message.contains("invalid type"), "{}", error.message);
}

// @spec MCP-072
#[tokio::test]
async fn an_index_that_does_not_load_is_reported_as_invalid_not_as_a_missing_project() {
    let dir = tempfile::tempdir().unwrap();
    let arrows = dir.path().join("docs/arrows");
    std::fs::create_dir_all(&arrows).unwrap();
    std::fs::write(
        arrows.join("index.yaml"),
        "schema_version: 2\narrows:\n  - id: auth\n",
    )
    .unwrap();
    let client = connect().await;
    let result = call(
        &client,
        "lid_check",
        json!({ "project_root": dir.path().to_string_lossy() }),
    )
    .await
    .unwrap();
    let message = text(&result);
    assert_eq!(result.is_error, Some(true), "{message}");
    assert!(message.starts_with("error: invalid index: "), "{message}");
    assert!(!message.contains("not a LID repository"), "{message}");
    assert!(message.contains("`arrows` must be a map"), "{message}");
}
