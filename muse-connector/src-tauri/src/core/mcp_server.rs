//! 本地受控 Streamable HTTP MCP Server（仅绑定 127.0.0.1 + 独立本地 Bearer Token）。
//! 为 Antigravity、Cursor、Codex、Claude Code 及第三方多 Agent 编排器（如 Orca）提供统一任务接入通道。
//! 安全边界：
//! - 仅回环监听，绝不经 Tailscale / Cloudflare 隧道暴露；
//! - 本地 Token（`mcp_...`）与远程 `mfa_` 令牌及 `/approval` `mas_` Cookie 严格三向隔离；
//! - 校验 Host 与 Origin 防 DNS Rebinding / 浏览器跨站请求；
//! - 绝不暴露未过审批（`awaiting_approval`）的任务或 MuseLink 凭证。

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use tokio::sync::watch;

use super::agent_tasks::model::{
    MAX_CONTEXT_POINTERS, MAX_FAILED_ATTEMPTS, MAX_SIDE_EFFECTS, MAX_UNVERIFIED_ITEMS,
};
use super::agent_tasks::{
    AgentTaskRuntime, AgentTaskStatus, ChecklistItem, ContextPointer, EvidenceSource,
    FailedAttempt, PlanSubmitInput, ReleaseDetails, ResultSubmitInput, SideEffectRecord, TaskError,
    VerificationRun, WorkerIdentity,
};
use super::token;

pub const DEFAULT_MCP_PORT: u16 = 18796;
pub const DEV_MCP_PORT: u16 = 18797;
pub const LOCAL_MCP_TOKEN_PREFIX: &str = "mcp_";
const LOCAL_MCP_TOKEN_FILE: &str = "local-mcp-token";
// Allow eight 64 KiB text artifacts, including JSON escape expansion.
const MAX_MCP_BODY_BYTES: usize = 4 * 1024 * 1024;
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const MCP_SESSION_HEADER: &str = "mcp-session-id";
const MAX_MCP_SESSIONS: usize = 64;

#[derive(Clone)]
struct McpSessionInfo {
    name: String,
    version: Option<String>,
    capability_eligible: bool,
}

#[derive(Clone)]
pub struct LocalMcpState {
    tasks: Arc<AgentTaskRuntime>,
    token_secret: Arc<RwLock<String>>,
    token_path: PathBuf,
    sessions: Arc<RwLock<HashMap<String, McpSessionInfo>>>,
}

impl LocalMcpState {
    pub fn open(bridge_home: &Path, tasks: Arc<AgentTaskRuntime>) -> Self {
        let token_path = bridge_home.join(LOCAL_MCP_TOKEN_FILE);
        let secret = load_or_create_token(&token_path);
        Self {
            tasks,
            token_secret: Arc::new(RwLock::new(secret)),
            token_path,
            sessions: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    fn register_session(
        &self,
        name: String,
        version: Option<String>,
        capability_eligible: bool,
    ) -> String {
        let session_id = format!("mcps_{}", token::generate());
        let mut map = self.sessions.write().unwrap();
        if map.len() >= MAX_MCP_SESSIONS
            && let Some(first_key) = map.keys().next().cloned()
        {
            map.remove(&first_key);
        }
        map.insert(
            session_id.clone(),
            McpSessionInfo {
                name,
                version,
                capability_eligible,
            },
        );
        session_id
    }

    fn session_from_headers(&self, headers: &HeaderMap) -> Option<McpSessionInfo> {
        let sid = headers
            .get(MCP_SESSION_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        self.sessions.read().unwrap().get(sid).cloned()
    }

    fn remove_session_from_headers(&self, headers: &HeaderMap) {
        let Some(sid) = headers
            .get(MCP_SESSION_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        let removed_name = {
            let mut map = self.sessions.write().unwrap();
            let removed = map.remove(sid);
            removed.and_then(|info| {
                let still_active = map
                    .values()
                    .any(|other| other.name.eq_ignore_ascii_case(&info.name));
                (!still_active).then_some(info.name)
            })
        };
        if let Some(name) = removed_name {
            self.tasks.remove_mcp_client(&name);
        }
    }

    pub fn token_secret(&self) -> String {
        self.token_secret.read().unwrap().clone()
    }

    pub fn token_hint(&self) -> String {
        mask_mcp_token(&self.token_secret())
    }

    pub fn rotate_token(&self) -> Result<String, String> {
        let next = format!("{LOCAL_MCP_TOKEN_PREFIX}{}", token::generate());
        token::save_bytes(&self.token_path, next.as_bytes())
            .map_err(|e| format!("failed to persist local MCP token: {e}"))?;
        *self.token_secret.write().unwrap() = next.clone();
        self.sessions.write().unwrap().clear();
        Ok(next)
    }

    fn verify_bearer(&self, headers: &HeaderMap) -> bool {
        let Some(raw) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        else {
            return false;
        };
        let Some(provided) = raw.strip_prefix("Bearer ").map(str::trim) else {
            return false;
        };
        let expected = self.token_secret.read().unwrap();
        let a = provided.as_bytes();
        let b = expected.as_bytes();
        a.len() == b.len() && bool::from(a.ct_eq(b))
    }
}

fn load_or_create_token(path: &Path) -> String {
    if let Ok(existing) = token::load_limited(path, 128)
        && existing.starts_with(LOCAL_MCP_TOKEN_PREFIX)
        && existing.len() >= 24
    {
        return existing;
    }
    let fresh = format!("{LOCAL_MCP_TOKEN_PREFIX}{}", token::generate());
    let _ = token::save_bytes(path, fresh.as_bytes());
    fresh
}

pub fn mask_mcp_token(secret: &str) -> String {
    let body = secret
        .strip_prefix(LOCAL_MCP_TOKEN_PREFIX)
        .unwrap_or(secret);
    if body.len() >= 8 {
        format!(
            "{LOCAL_MCP_TOKEN_PREFIX}{}…{}",
            &body[..4],
            &body[body.len() - 4..]
        )
    } else {
        format!("{LOCAL_MCP_TOKEN_PREFIX}…")
    }
}

pub fn router(state: LocalMcpState) -> Router {
    Router::new()
        .route(
            "/mcp",
            post(handle_mcp_post)
                .get(handle_mcp_get)
                .delete(handle_mcp_delete),
        )
        .route("/health", get(handle_health))
        .with_state(state)
}

/// Bind exclusively to loopback `127.0.0.1` (trying `preferred_port`, then falling back to an OS-assigned port).
pub async fn bind_loopback(preferred_port: u16) -> std::io::Result<(tokio::net::TcpListener, u16)> {
    match tokio::net::TcpListener::bind(("127.0.0.1", preferred_port)).await {
        Ok(listener) => {
            let port = listener.local_addr()?.port();
            Ok((listener, port))
        }
        Err(_) => {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
            let port = listener.local_addr()?.port();
            Ok((listener, port))
        }
    }
}

pub async fn serve_listener(
    state: LocalMcpState,
    listener: tokio::net::TcpListener,
    mut shutdown: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = shutdown.changed().await;
        })
        .await
}

fn validate_loopback_headers(headers: &HeaderMap) -> Result<(), Response> {
    if let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
        let host_only = host.split(':').next().unwrap_or(host);
        let is_local = host_only.eq_ignore_ascii_case("127.0.0.1")
            || host_only.eq_ignore_ascii_case("localhost")
            || host.starts_with("[::1]");
        if !is_local {
            return Err(json_resp(
                StatusCode::FORBIDDEN,
                json!({"error": "host_not_loopback"}),
            ));
        }
    }
    // Reject browser cross-origin calls (DNS rebinding / CSRF defense).
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let is_local_origin = origin.starts_with("http://127.0.0.1")
            || origin.starts_with("http://localhost")
            || origin.starts_with("http://[::1]");
        if !is_local_origin {
            return Err(json_resp(
                StatusCode::FORBIDDEN,
                json!({"error": "origin_forbidden"}),
            ));
        }
    }
    Ok(())
}

async fn handle_health(State(state): State<LocalMcpState>, req: Request) -> Response {
    if let Err(resp) = validate_loopback_headers(req.headers()) {
        return resp;
    }
    json_resp(
        StatusCode::OK,
        json!({
            "ok": true,
            "service": "muselink-local-mcp",
            "enabled": state.tasks.is_enabled(),
        }),
    )
}

async fn handle_mcp_get(State(state): State<LocalMcpState>, req: Request) -> Response {
    if let Err(resp) = validate_loopback_headers(req.headers()) {
        return resp;
    }
    if !state.verify_bearer(req.headers()) {
        return unauthorized_resp();
    }
    // Per MCP Streamable HTTP spec, returning 405 when SSE GET is unsupported must NOT
    // terminate the active Mcp-Session-Id; explicit teardown uses DELETE /mcp.
    Response::builder()
        .status(StatusCode::METHOD_NOT_ALLOWED)
        .header(header::ALLOW, "POST, DELETE")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .unwrap()
}

async fn handle_mcp_delete(State(state): State<LocalMcpState>, req: Request) -> Response {
    if let Err(resp) = validate_loopback_headers(req.headers()) {
        return resp;
    }
    if !state.verify_bearer(req.headers()) {
        return unauthorized_resp();
    }
    state.remove_session_from_headers(req.headers());
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .unwrap()
}

async fn handle_mcp_post(State(state): State<LocalMcpState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    if let Err(resp) = validate_loopback_headers(&parts.headers) {
        return resp;
    }
    if !state.verify_bearer(&parts.headers) {
        state.tasks.record_mcp_auth_failure();
        return unauthorized_resp();
    }
    let Ok(bytes) = to_bytes(body, MAX_MCP_BODY_BYTES).await else {
        return json_resp(
            StatusCode::PAYLOAD_TOO_LARGE,
            jsonrpc_error(Value::Null, -32600, "request body too large"),
        );
    };
    let Ok(payload) = serde_json::from_slice::<Value>(&bytes) else {
        return json_resp(
            StatusCode::BAD_REQUEST,
            jsonrpc_error(Value::Null, -32700, "invalid JSON-RPC payload"),
        );
    };

    // Keep the original cap for all other tools.
    if bytes.len() > 256 * 1024
        && !(payload["method"] == "tools/call"
            && payload["params"]["name"] == "muselink_handoff_to_muse")
    {
        return json_resp(
            StatusCode::PAYLOAD_TOO_LARGE,
            jsonrpc_error(Value::Null, -32600, "request body too large"),
        );
    }
    let id = payload.get("id").cloned();
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));

    let session_info = state.session_from_headers(&parts.headers);
    let ua_fallback = infer_client_from_user_agent(&parts.headers);
    let strict_ua_eligible = parts
        .headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|raw| crate::core::cli_runner::infer_mcp_client_target_worker(raw).is_some());

    // JSON-RPC notifications have no "id". Ignore malformed no-id non-notification payloads.
    if id.is_none() || method.starts_with("notifications/") {
        if method.starts_with("notifications/") && !method.chars().any(char::is_control) {
            if let Some(ref sess) = session_info {
                state.tasks.record_mcp_client_activity_with_eligibility(
                    Some(sess.name.as_str()),
                    sess.version.as_deref(),
                    None,
                    false,
                    sess.capability_eligible,
                );
            } else if let Some(ref ua) = ua_fallback {
                state.tasks.record_mcp_client_activity_with_eligibility(
                    Some(ua.as_str()),
                    None,
                    None,
                    false,
                    strict_ua_eligible,
                );
            }
        }
        return Response::builder()
            .status(StatusCode::ACCEPTED)
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::empty())
            .unwrap();
    }
    let rpc_id = id.unwrap_or(Value::Null);

    match method.as_str() {
        "initialize" => {
            let client_info = params.get("clientInfo");
            let client_info_valid = match client_info {
                None | Some(Value::Null) => true,
                Some(Value::Object(_)) => true,
                Some(_) => false,
            };
            let name_res = match client_info.and_then(Value::as_object) {
                Some(obj) => parse_strict_mcp_identity_field(obj, "name"),
                None => Ok(None),
            };
            let title_res = match client_info.and_then(Value::as_object) {
                Some(obj) => parse_strict_mcp_identity_field(obj, "title"),
                None => Ok(None),
            };
            let identity_valid = client_info_valid && name_res.is_ok() && title_res.is_ok();
            let raw_name = name_res.ok().flatten();
            let raw_title = title_res.ok().flatten();
            let from_client_info = if identity_valid {
                resolve_initialize_client_name(raw_name, raw_title)
            } else {
                None
            };
            let cap_eligible = from_client_info.is_some() || (identity_valid && strict_ua_eligible);
            let client_name = if identity_valid {
                from_client_info.or_else(|| ua_fallback.clone())
            } else {
                None
            };
            let client_version = client_info
                .and_then(|c| c.get("version"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if let Some(ref name) = client_name {
                state.tasks.record_mcp_client_activity_with_eligibility(
                    Some(name.as_str()),
                    client_version.as_deref(),
                    None,
                    false,
                    cap_eligible,
                );
            }
            let session_id = client_name.as_ref().map(|name| {
                state.register_session(name.clone(), client_version.clone(), cap_eligible)
            });
            let mut resp = json_resp(
                StatusCode::OK,
                json!({
                    "jsonrpc": "2.0",
                    "id": rpc_id,
                    "result": {
                        "protocolVersion": MCP_PROTOCOL_VERSION,
                        "capabilities": {
                            "tools": { "listChanged": false }
                        },
                        "serverInfo": {
                            "name": "muselink-local-mcp",
                            "version": env!("CARGO_PKG_VERSION")
                        },
                        "instructions": "MuseLink local agent task bridge. Use muselink_list_tasks to discover approved tasks, muselink_claim_task to lock one, follow effective_require_plan_review when enabled unless a plan is already approved, post progress with muselink_post_update, ask clarifications via muselink_ask_clarification instead of guessing, hand off smoothly on quota/interruptions with muselink_release_task, send reverse deliverables via muselink_list_muses + muselink_handoff_to_muse, and finish with muselink_submit_result."
                    }
                }),
            );
            if let Some(sid) = session_id
                && let Ok(val) = axum::http::HeaderValue::from_str(&sid)
            {
                resp.headers_mut().insert(MCP_SESSION_HEADER, val);
            }
            resp
        }
        "ping" => {
            let name = session_info
                .as_ref()
                .map(|s| s.name.as_str())
                .or(ua_fallback.as_deref());
            let cap_eligible = session_info
                .as_ref()
                .map_or(strict_ua_eligible, |s| s.capability_eligible);
            let version = session_info.as_ref().and_then(|s| s.version.as_deref());
            state.tasks.record_mcp_client_activity_with_eligibility(
                name,
                version,
                None,
                false,
                cap_eligible,
            );
            json_resp(
                StatusCode::OK,
                json!({ "jsonrpc": "2.0", "id": rpc_id, "result": {} }),
            )
        }
        "tools/list" => {
            let name = session_info
                .as_ref()
                .map(|s| s.name.as_str())
                .or(ua_fallback.as_deref());
            let cap_eligible = session_info
                .as_ref()
                .map_or(strict_ua_eligible, |s| s.capability_eligible);
            let version = session_info.as_ref().and_then(|s| s.version.as_deref());
            state.tasks.record_mcp_client_activity_with_eligibility(
                name,
                version,
                None,
                false,
                cap_eligible,
            );
            json_resp(
                StatusCode::OK,
                json!({
                    "jsonrpc": "2.0",
                    "id": rpc_id,
                    "result": {
                        "tools": tool_definitions()
                    }
                }),
            )
        }
        "tools/call" => {
            let tool_name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let kind_required = matches!(
                tool_name.as_str(),
                "muselink_claim_task" | "muselink_handoff_to_muse"
            );
            let invalid_worker_kind_arg = match args.get("worker_kind") {
                None => kind_required,
                Some(v) => worker_kind_arg(v).is_err(),
            };
            let validated_worker_kind = args
                .get("worker_kind")
                .and_then(|v| worker_kind_arg(v).ok());
            let worker_name_res = match args.as_object() {
                Some(obj) => parse_strict_mcp_identity_field(obj, "worker_name"),
                None => Ok(None),
            };
            let invalid_worker_name_arg = worker_name_res.is_err();
            let worker_name_arg = worker_name_res.ok().flatten();
            let (inferred_worker, name_cap_eligible) = if let Some(ref s) = session_info {
                (Some(s.name.as_str()), s.capability_eligible)
            } else if let Some(wn) = worker_name_arg {
                (Some(wn), true)
            } else if let Some(wk) = validated_worker_kind {
                (Some(wk), true)
            } else {
                (ua_fallback.as_deref(), strict_ua_eligible)
            };
            let session_target = session_info
                .as_ref()
                .filter(|s| s.capability_eligible)
                .and_then(|s| crate::core::cli_runner::infer_mcp_client_target_worker(&s.name));
            let worker_kind_conflicts_session = session_target.is_some_and(|sess_w| {
                validated_worker_kind
                    .and_then(crate::core::cli_runner::infer_mcp_client_target_worker)
                    .is_some_and(|claimed_w| claimed_w != sess_w)
            });
            let recorded_worker_kind = if worker_kind_conflicts_session {
                None
            } else {
                validated_worker_kind
            };
            let version = session_info.as_ref().and_then(|s| s.version.as_deref());
            if !invalid_worker_kind_arg
                && !invalid_worker_name_arg
                && (inferred_worker.is_some() || recorded_worker_kind.is_some())
            {
                state.tasks.record_mcp_client_activity_with_eligibility(
                    inferred_worker,
                    version,
                    recorded_worker_kind,
                    true,
                    name_cap_eligible,
                );
            }
            let tasks = state.tasks.clone();
            let call_res = tauri::async_runtime::spawn_blocking(move || {
                dispatch_tool_with_session(&tasks, &tool_name, args, session_target)
            })
            .await
            .unwrap_or_else(|_| Err("internal worker thread failure".to_owned()));
            match call_res {
                Ok(value) => {
                    let text = serde_json::to_string(&value).unwrap_or_else(|_| "{}".into());
                    json_resp(
                        StatusCode::OK,
                        json!({
                            "jsonrpc": "2.0",
                            "id": rpc_id,
                            "result": {
                                "content": [{ "type": "text", "text": text }],
                                "structuredContent": value,
                                "isError": false
                            }
                        }),
                    )
                }
                Err(msg) => json_resp(
                    StatusCode::OK,
                    json!({
                        "jsonrpc": "2.0",
                        "id": rpc_id,
                        "result": {
                            "content": [{ "type": "text", "text": msg }],
                            "isError": true
                        }
                    }),
                ),
            }
        }
        _ => json_resp(
            StatusCode::OK,
            jsonrpc_error(rpc_id, -32601, &format!("method not found: {method}")),
        ),
    }
}

#[cfg(test)]
fn dispatch_tool(tasks: &AgentTaskRuntime, name: &str, args: Value) -> Result<Value, String> {
    dispatch_tool_with_session(tasks, name, args, None)
}

fn dispatch_tool_with_session(
    tasks: &AgentTaskRuntime,
    name: &str,
    args: Value,
    session_target: Option<crate::core::cli_runner::TargetWorker>,
) -> Result<Value, String> {
    if !tasks.is_enabled() {
        return Err("MuseLink Agent Tasks are currently disabled.".to_owned());
    }
    match name {
        "muselink_get_task" => {
            let sections: Option<Vec<String>> = match args.get("sections") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    serde_json::from_value(v.clone())
                        .map_err(|e| format!("invalid sections: {e}"))?,
                ),
            };
            tasks
                .get_task_sections_for_mcp(req_str(&args, "task_id")?, sections.as_deref())
                .map_err(map_task_err)
        }
        "muselink_list_muses" => {
            let muses = tasks.list_muses();
            Ok(json!({"count":muses.len(),"muses":muses}))
        }
        "muselink_handoff_to_muse" => {
            let req = serde_json::from_value(args).map_err(|_| "invalid handoff request")?;
            tasks.handoff_to_muse(req).map_err(map_task_err)
        }
        "muselink_release_task" => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Release {
                task_id: String,
                worker_id: String,
                reason: String,
                #[serde(default)]
                progress_summary: Option<String>,
                #[serde(default)]
                next_step: Option<String>,
                #[serde(default, deserialize_with = "deserialize_null_vec")]
                unverified: Vec<String>,
                #[serde(default, deserialize_with = "deserialize_null_vec")]
                pointers: Vec<ContextPointer>,
                #[serde(default, deserialize_with = "deserialize_null_vec")]
                failed_attempts: Vec<FailedAttempt>,
                #[serde(default, deserialize_with = "deserialize_null_vec")]
                side_effects: Vec<SideEffectRecord>,
            }
            let input: Release = serde_json::from_value(args)
                .map_err(|e| format!("invalid release request: {e}"))?;
            validate_handoff_arrays(
                &input.failed_attempts,
                &input.side_effects,
                &input.unverified,
                &input.pointers,
            )?;
            let view = tasks
                .release_claim_with_details(
                    input.task_id.trim(),
                    input.worker_id.trim(),
                    &input.reason,
                    ReleaseDetails {
                        progress_summary: input.progress_summary,
                        next_step: input.next_step,
                        unverified: input.unverified,
                        pointers: input.pointers,
                        failed_attempts: input.failed_attempts,
                        side_effects: input.side_effects,
                    },
                )
                .map_err(map_task_err)?;
            Ok(json!(view))
        }
        "muselink_post_update" => {
            use super::agent_tasks::model::TaskMessageKind;
            let kind = match args.get("kind").map(Value::as_str) {
                None | Some(Some("progress")) => TaskMessageKind::Progress,
                Some(Some("note")) => TaskMessageKind::Note,
                _ => return Err("kind must be progress or note".into()),
            };
            Ok(json!(
                tasks
                    .post_worker_update(
                        req_str(&args, "task_id")?,
                        req_str(&args, "worker_id")?,
                        req_str(&args, "message")?,
                        kind
                    )
                    .map_err(map_task_err)?
            ))
        }
        "muselink_list_tasks" => {
            let space_id = args.get("space_id").and_then(Value::as_str);
            let status_filter = args
                .get("status")
                .and_then(Value::as_str)
                .and_then(|s| serde_json::from_value::<AgentTaskStatus>(json!(s)).ok());
            let items = match args.get("worker_kind") {
                Some(kind) => tasks.list_tasks_for_worker(
                    space_id,
                    status_filter,
                    Some(worker_kind_arg(kind)?),
                ),
                None => tasks.list_tasks_for_mcp(space_id, status_filter),
            };
            Ok(json!({ "tasks": items, "count": items.len() }))
        }
        "muselink_claim_task" => {
            let task_id = req_str(&args, "task_id")?;
            let claimed_kind = worker_kind_arg(&args["worker_kind"])?;
            if let (Some(sess_w), Some(claimed_w)) = (
                session_target,
                crate::core::cli_runner::infer_mcp_client_target_worker(claimed_kind),
            ) && sess_w != claimed_w
            {
                return Err(format!(
                    "worker_kind '{}' conflicts with connected MCP session client '{}'",
                    claimed_w.id(),
                    sess_w.id()
                ));
            }
            let worker = WorkerIdentity {
                worker_kind: claimed_kind.to_owned(),
                worker_id: req_str(&args, "worker_id")?.to_owned(),
                worker_name: args
                    .get("worker_name")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                worker_session_id: args
                    .get("worker_session_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                external_ref: args.get("external_ref").cloned(),
                identity_verified: false,
                identity_source: "self_reported".to_owned(),
            };
            let ext_wt = args.get("external_worktree_path").and_then(Value::as_str);
            let cli_run_id = match args.get("cli_run_id") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
                _ => return Err("cli_run_id must be a non-empty string".to_owned()),
            };
            let payload = tasks
                .claim_with_run(task_id, worker, ext_wt, cli_run_id)
                .map_err(map_task_err)?;
            serde_json::to_value(payload).map_err(|e| e.to_string())
        }
        "muselink_submit_plan" => {
            let task_id = req_str(&args, "task_id")?;
            let worker_id = req_str(&args, "worker_id")?;
            let summary = req_str(&args, "summary")?.to_owned();
            let files_to_touch = string_array(&args, "files_to_touch");
            let risks = string_array(&args, "risks");
            let view = tasks
                .submit_plan(
                    task_id,
                    worker_id,
                    PlanSubmitInput {
                        summary,
                        files_to_touch,
                        risks,
                    },
                )
                .map_err(map_task_err)?;
            serde_json::to_value(view).map_err(|e| e.to_string())
        }
        "muselink_ask_clarification" => {
            let task_id = req_str(&args, "task_id")?;
            let worker_id = req_str(&args, "worker_id")?;
            let question = req_str(&args, "question")?;
            let options = string_array(&args, "options");
            let recommended_index = args
                .get("recommended_index")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok());
            let view = tasks
                .ask_clarification(task_id, worker_id, question, options, recommended_index)
                .map_err(map_task_err)?;
            serde_json::to_value(view).map_err(|e| e.to_string())
        }
        "muselink_poll_reply" => {
            let task_id = req_str(&args, "task_id")?;
            let since_event = args.get("since_event").and_then(Value::as_u64).unwrap_or(0);
            let wait_ms = args
                .get("wait_ms")
                .and_then(Value::as_u64)
                .unwrap_or(15_000);
            let view = tasks
                .wait_for_change(None, task_id, since_event, wait_ms)
                .map_err(map_task_err)?;
            serde_json::to_value(view).map_err(|e| e.to_string())
        }
        "muselink_submit_result" => {
            let task_id = req_str(&args, "task_id")?;
            let worker_id = req_str(&args, "worker_id")?;
            let summary = req_str(&args, "summary")?.to_owned();
            let mut checklist: Vec<ChecklistItem> = match args.get("checklist") {
                None | Some(Value::Null) => Vec::new(),
                Some(v) => serde_json::from_value(v.clone())
                    .map_err(|e| format!("invalid checklist: {e}"))?,
            };
            let mut verification_runs: Vec<VerificationRun> = match args.get("verification_runs") {
                None | Some(Value::Null) => Vec::new(),
                Some(v) => serde_json::from_value(v.clone())
                    .map_err(|e| format!("invalid verification_runs: {e}"))?,
            };
            // 服务端防伪：本机 MCP Worker 提交的检查项与命令结果强制标为 self_reported，绝不采信自报 system_verified / peer_reviewed。
            for item in &mut checklist {
                item.source = EvidenceSource::SelfReported;
            }
            for run in &mut verification_runs {
                run.source = EvidenceSource::SelfReported;
            }
            let failed_attempts: Vec<FailedAttempt> = match args.get("failed_attempts") {
                None | Some(Value::Null) => Vec::new(),
                Some(v) => serde_json::from_value(v.clone())
                    .map_err(|e| format!("invalid failed_attempts: {e}"))?,
            };
            let unverified: Vec<String> = match args.get("unverified") {
                None | Some(Value::Null) => Vec::new(),
                Some(v) => serde_json::from_value(v.clone())
                    .map_err(|e| format!("invalid unverified: {e}"))?,
            };
            let side_effects: Vec<SideEffectRecord> = match args.get("side_effects") {
                None | Some(Value::Null) => Vec::new(),
                Some(v) => serde_json::from_value(v.clone())
                    .map_err(|e| format!("invalid side_effects: {e}"))?,
            };
            validate_handoff_arrays(&failed_attempts, &side_effects, &unverified, &[])?;
            let external_ref = args.get("external_ref").cloned();
            let self_reported_usage = args.get("self_reported_usage").cloned();
            let result = tasks
                .submit_result(
                    task_id,
                    worker_id,
                    ResultSubmitInput {
                        summary,
                        checklist,
                        verification_runs,
                        failed_attempts,
                        unverified,
                        side_effects,
                        external_ref,
                        self_reported_usage,
                    },
                )
                .map_err(map_task_err)?;
            serde_json::to_value(result).map_err(|e| e.to_string())
        }
        _ => Err(format!("unknown MCP tool: {name}")),
    }
}

fn deserialize_null_vec<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Ok(<Option<Vec<T>> as serde::Deserialize>::deserialize(deserializer)?.unwrap_or_default())
}

fn cleaned_single_line_len(raw: &str) -> usize {
    raw.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .count()
}

fn validate_handoff_arrays(
    failed_attempts: &[FailedAttempt],
    side_effects: &[SideEffectRecord],
    unverified: &[String],
    pointers: &[ContextPointer],
) -> Result<(), String> {
    if failed_attempts.len() > MAX_FAILED_ATTEMPTS {
        return Err(format!(
            "failed_attempts exceeds maxItems ({MAX_FAILED_ATTEMPTS}): got {}",
            failed_attempts.len()
        ));
    }
    if side_effects.len() > MAX_SIDE_EFFECTS {
        return Err(format!(
            "side_effects exceeds maxItems ({MAX_SIDE_EFFECTS}): got {}",
            side_effects.len()
        ));
    }
    if unverified.len() > MAX_UNVERIFIED_ITEMS {
        return Err(format!(
            "unverified exceeds maxItems ({MAX_UNVERIFIED_ITEMS}): got {}",
            unverified.len()
        ));
    }
    if pointers.len() > MAX_CONTEXT_POINTERS {
        return Err(format!(
            "pointers exceeds maxItems ({MAX_CONTEXT_POINTERS}): got {}",
            pointers.len()
        ));
    }
    for (idx, item) in failed_attempts.iter().enumerate() {
        let len = cleaned_single_line_len(&item.approach);
        if len == 0 {
            return Err(format!("failed_attempts[{idx}].approach must not be empty"));
        }
        if len > 200 {
            return Err(format!(
                "failed_attempts[{idx}].approach exceeds 200 characters (got {len})"
            ));
        }
    }
    for (idx, item) in side_effects.iter().enumerate() {
        let action_len = cleaned_single_line_len(&item.action);
        if action_len == 0 {
            return Err(format!("side_effects[{idx}].action must not be empty"));
        }
        if action_len > 200 {
            return Err(format!(
                "side_effects[{idx}].action exceeds 200 characters (got {action_len})"
            ));
        }
        let target_len = cleaned_single_line_len(&item.target);
        if target_len > 200 {
            return Err(format!(
                "side_effects[{idx}].target exceeds 200 characters (got {target_len})"
            ));
        }
    }
    for (idx, raw) in unverified.iter().enumerate() {
        if cleaned_single_line_len(raw) == 0 {
            return Err(format!("unverified[{idx}] must not be empty"));
        }
    }
    for (idx, item) in pointers.iter().enumerate() {
        if cleaned_single_line_len(&item.path) == 0 {
            return Err(format!("pointers[{idx}].path must not be empty"));
        }
    }
    Ok(())
}

fn parse_strict_mcp_identity_field<'a>(
    obj: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, ()> {
    let Some(val) = obj.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let raw = val.as_str().ok_or(())?;
    let trimmed = raw.trim();
    if raw.chars().any(char::is_control) || trimmed.is_empty() || trimmed.len() > 64 {
        return Err(());
    }
    Ok(Some(trimmed))
}

fn worker_kind_arg(value: &Value) -> Result<&str, String> {
    let raw = value.as_str().ok_or("worker_kind must be a string")?;
    let trimmed = raw.trim();
    if raw.chars().any(char::is_control) || trimmed.is_empty() || trimmed.len() > 64 {
        return Err("invalid worker_kind".into());
    }
    Ok(trimmed)
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing required string argument: {key}"))
}

fn string_array(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn map_task_err(err: TaskError) -> String {
    err.message().to_owned()
}

fn unauthorized_resp() -> Response {
    json_resp(
        StatusCode::UNAUTHORIZED,
        json!({"error": "unauthorized", "message": "valid local MCP Bearer token required"}),
    )
}

fn jsonrpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
}

fn json_resp(status: StatusCode, body: Value) -> Response {
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .unwrap()
}

fn tool_definitions() -> Value {
    json!([
        {
            "name":"muselink_release_task",
            "description":"Return your claim to the queue and preserve the managed worktree for the next worker. Verify git status before reporting; include next_step, unverified items, pointers, failed_attempts, and side_effects when applicable.",
            "inputSchema":{"type":"object","additionalProperties":false,"required":["task_id","worker_id","reason"],"properties":{
                "task_id":{"type":"string"},"worker_id":{"type":"string"},
                "reason":{"type":"string","minLength":1,"maxLength":300},
                "progress_summary":{"type":"string","maxLength":4000},
                "next_step":{"type":"string","maxLength":500},
                "unverified":{"type":"array","maxItems":8,"items":{"type":"string","minLength":1}},
                "pointers":{"type":"array","maxItems":8,"items":{"type":"object","required":["path"],"properties":{"path":{"type":"string","minLength":1},"note":{"type":"string"}}}},
                "failed_attempts":{"type":"array","maxItems":10,"items":{"type":"object","required":["approach"],"properties":{"approach":{"type":"string","minLength":1,"maxLength":200},"outcome":{"type":"string"},"reason_ruled_out":{"type":"string"}}}},
                "side_effects":{"type":"array","maxItems":12,"items":{"type":"object","required":["action"],"properties":{"action":{"type":"string","minLength":1,"maxLength":200},"target":{"type":"string","maxLength":200},"reversible":{"type":"boolean"}}}}
            }}
        },
        {
            "name":"muselink_get_task","description":"Read an approved, unarchived task; pass optional sections to fetch full history on demand without pulling unrelated fields.",
            "inputSchema":{"type":"object","required":["task_id"],"properties":{
                "task_id":{"type":"string"},
                "sections":{"type":"array","maxItems":11,"items":{"type":"string","enum":["spec","plan","messages","clarifications","assistant_advices","result","events","upstream_contexts","previous_attempt","handoff_files","ledger"]}}
            }}
        },
        {
            "name":"muselink_post_update","description":"Send progress or a note without changing the task state.",
            "inputSchema":{"type":"object","required":["task_id","worker_id","message"],"properties":{
                "task_id":{"type":"string"},"worker_id":{"type":"string"},"message":{"type":"string","maxLength":4000},
                "kind":{"type":"string","enum":["progress","note"],"default":"progress"}}}
        },
        {
            "name":"muselink_list_muses","description":"List eligible Muse recipients without credentials.",
            "inputSchema":{"type":"object","properties":{}}
        },
        {
            "name":"muselink_handoff_to_muse","description":"Send a summary and up to eight artifacts (inline text <= 64 KiB or local source_path <= 10 MiB copied into handoff dir for images/PDFs/files) to a Muse for acknowledgement. Specify target_token_id unless exactly one recipient is eligible. After the user approves it, the Muse reads the summary, acknowledges (muse_ack_note), and can return a result (muse_result); wait for both with muselink_poll_reply or read them with muselink_get_task.",
            "inputSchema":{"type":"object","required":["worker_kind","worker_id","title","summary"],"properties":{
                "worker_kind":{"type":"string"},"worker_id":{"type":"string"},"worker_name":{"type":"string"},
                "target_token_id":{"type":"string"},"title":{"type":"string","maxLength":120},"summary":{"type":"string","description":"Up to 16 KiB"},
                "space":{"type":"string"},"parent_task_id":{"type":"string"},"depends_on":{"type":"array","maxItems":16,"items":{"type":"string"}},
                "idempotency_key":{"type":"string"},"artifacts":{"type":"array","maxItems":8,"items":{"type":"object","required":["rel_path"],
                    "properties":{"rel_path":{"type":"string"},"content":{"type":"string","description":"Inline UTF-8 text up to 64 KiB (mutually exclusive with source_path)"},"source_path":{"type":"string","description":"Absolute local path (authorized root or temp dir, up to 10 MiB) copied into the task handoff folder (images, PDFs, binaries)"}}}}
            }}
        },
        {
            "name": "muselink_list_tasks",
            "description": "List approved Muse tasks waiting in the local MuseLink inbox or currently active. Unapproved tasks are never visible.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "worker_kind": { "type": "string", "description": "Include untargeted tasks and tasks assigned to this worker kind (self-reported anti-misclaim filter, not an authentication credential; standard IDs: claude, codex, antigravity, cursor, omp, opencode, windsurf, cline, workbuddy, codebuddy, dsh)" },
                    "space_id": { "type": "string", "description": "Optional task space ID filter" },
                    "status": { "type": "string", "description": "Optional status filter (e.g. queued, running, planning)" }
                }
            }
        },
        {
            "name": "muselink_claim_task",
            "description": "Atomically claim a queued task (CAS lock). Returns the full task spec, acceptance criteria, boundary notice, and effective_cwd (isolated git worktree when enabled).",
            "inputSchema": {
                "type": "object",
                "required": ["task_id", "worker_kind", "worker_id"],
                "properties": {
                    "task_id": { "type": "string" },
                    "cli_run_id": { "type": ["string", "null"], "minLength": 1, "pattern": "\\S", "description": "Optional non-blank local launch reference (string or null), only when supplied in a MuseLink pickup prompt." },
                    "worker_kind": { "type": "string", "description": "Client kind (self-reported anti-misclaim filter, not an authentication credential; use standard ID when matching a targeted task: claude, codex, antigravity, cursor, omp, opencode, windsurf, cline, workbuddy, codebuddy, dsh)" },
                    "worker_id": { "type": "string", "description": "Unique identifier for this worker session" },
                    "worker_name": { "type": "string", "description": "Human-readable client display name" },
                    "worker_session_id": { "type": "string" },
                    "external_worktree_path": { "type": "string", "description": "Optional path if an external orchestrator (e.g. Orca) manages the worktree" },
                    "external_ref": { "type": "object" }
                }
            }
        },
        {
            "name": "muselink_submit_plan",
            "description": "Submit a concise execution plan before editing files when effective_require_plan_review is true and no plan has been approved yet.",
            "inputSchema": {
                "type": "object",
                "required": ["task_id", "worker_id", "summary", "files_to_touch"],
                "properties": {
                    "task_id": { "type": "string" },
                    "worker_id": { "type": "string" },
                    "summary": { "type": "string" },
                    "files_to_touch": { "type": "array", "items": { "type": "string" } },
                    "risks": { "type": "array", "items": { "type": "string" } }
                }
            }
        },
        {
            "name": "muselink_ask_clarification",
            "description": "Pause execution and ask Muse or the user a concrete question instead of guessing on ambiguous requirements. Order options from most to least recommended when offering choices, and optionally set recommended_index (0-based).",
            "inputSchema": {
                "type": "object",
                "required": ["task_id", "worker_id", "question"],
                "properties": {
                    "task_id": { "type": "string" },
                    "worker_id": { "type": "string" },
                    "question": { "type": "string" },
                    "options": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional answer choices ordered from most to least recommended (up to 8)."
                    },
                    "recommended_index": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Optional 0-based index in options for your recommended choice; MuseLink highlights it and places it first."
                    }
                }
            }
        },
        {
            "name": "muselink_poll_reply",
            "description": "Long-poll a task until plan review decision, clarification answer, acceptance, or revision feedback arrives. For a reverse handoff you sent with muselink_handoff_to_muse, it also waits after the Muse acknowledges (status muse_acked) until the Muse returns its result in muse_result (outcome completed or failed, plus summary); pass the last event_seq as since_event.",
            "inputSchema": {
                "type": "object",
                "required": ["task_id"],
                "properties": {
                    "task_id": { "type": "string" },
                    "since_event": { "type": "integer", "minimum": 0 },
                    "wait_ms": { "type": "integer", "minimum": 0, "maximum": 25000 }
                }
            }
        },
        {
            "name": "muselink_submit_result",
            "description": "Submit structured work results, verification command exit codes, and checklist statuses. If a managed worktree sandbox blocks git commit (.git/worktrees/.../index.lock), do not release the task. Keep verified uncommitted changes and call muselink_submit_result directly. MuseLink independently collects Git evidence and checks scope, sensitive paths and drift before committing locally on the task branch when safe. No merge or push.",
            "inputSchema": {
                "type": "object",
                "required": ["task_id", "worker_id", "summary"],
                "properties": {
                    "task_id": { "type": "string" },
                    "worker_id": { "type": "string" },
                    "summary": { "type": "string" },
                    "verification_runs": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["command", "exit_code"],
                            "properties": {
                                "command": { "type": "string" },
                                "exit_code": { "type": "integer" },
                                "summary": { "type": "string" }
                            }
                        }
                    },
                    "checklist": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["criterion", "status"],
                            "properties": {
                                "criterion": { "type": "string" },
                                "status": { "type": "string", "enum": ["passed", "failed", "blocked"] },
                                "evidence": { "type": "string" }
                            }
                        }
                    },
                    "failed_attempts": {
                        "type": "array",
                        "maxItems": 10,
                        "items": {
                            "type": "object",
                            "required": ["approach"],
                            "properties": {
                                "approach": { "type": "string", "minLength": 1, "maxLength": 200 },
                                "outcome": { "type": "string" },
                                "reason_ruled_out": { "type": "string" }
                            }
                        }
                    },
                    "unverified": {
                        "type": "array",
                        "maxItems": 8,
                        "items": { "type": "string", "minLength": 1 }
                    },
                    "side_effects": {
                        "type": "array",
                        "maxItems": 12,
                        "items": {
                            "type": "object",
                            "required": ["action"],
                            "properties": {
                                "action": { "type": "string", "minLength": 1, "maxLength": 200 },
                                "target": { "type": "string", "maxLength": 200 },
                                "reversible": { "type": "boolean" }
                            }
                        }
                    },
                    "external_ref": { "type": "object" },
                    "self_reported_usage": { "type": "object" }
                }
            }
        }
    ])
}

fn is_generic_mcp_client_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "mcp"
            | "mcp-client"
            | "mcp_client"
            | "client"
            | "unknown"
            | "typescript-sdk"
            | "python-sdk"
            | "rust-sdk"
            | "go-sdk"
            | "modelcontextprotocol"
    )
}

fn resolve_initialize_client_name(name: Option<&str>, title: Option<&str>) -> Option<String> {
    match (name, title) {
        (Some(n), Some(t)) if is_generic_mcp_client_name(n) => Some(t.to_owned()),
        (Some(n), _) => Some(n.to_owned()),
        (None, Some(t)) => Some(t.to_owned()),
        (None, None) => None,
    }
}

fn infer_client_from_user_agent(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::USER_AGENT)?.to_str().ok()?.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    let compact: String = tokens.concat();

    // 具体客户端 / IDE 品牌优先于底层模型厂商名（与前端 resolveAgentBrand 保持一致）
    for (needle, label) in [
        ("claude", "Claude"),
        ("codex", "Codex"),
        ("antigravity", "Antigravity"),
        ("cursor", "Cursor"),
        ("codebuddy", "CodeBuddy"),
        ("workbuddy", "WorkBuddy"),
        ("deepseekharness", "DeepSeek Harness"),
        ("commandcode", "CommandCode"),
        ("opencode", "OpenCode"),
        ("openclaw", "OpenClaw"),
        ("copilot", "Copilot"),
        ("qoder", "Qoder"),
        ("roocline", "Cline"),
        ("hermes", "Hermes"),
        ("ohmypi", "OMP"),
        ("ollama", "Ollama"),
    ] {
        if lower.contains(needle) || compact.contains(needle) {
            return Some(label.to_owned());
        }
    }
    for (token, label) in [
        ("zcode", "ZCode"),
        ("cline", "Cline"),
        ("dsh", "DeepSeek Harness"),
        ("omp", "OMP"),
        ("pi", "Pi"),
    ] {
        if tokens.contains(&token) {
            return Some(label.to_owned());
        }
    }
    for (needle, label) in [
        ("gemini", "Gemini CLI"),
        ("deepseek", "DeepSeek"),
        ("kimi", "Kimi"),
        ("moonshot", "Kimi"),
        ("minimax", "MiniMax"),
        ("grok", "Grok"),
        ("qwen", "Qwen"),
        ("tongyi", "Qwen"),
        ("zhipu", "Zhipu"),
        ("chatglm", "Zhipu"),
        ("autoglm", "Zhipu"),
        ("anthropic", "Anthropic"),
    ] {
        if lower.contains(needle) || compact.contains(needle) {
            return Some(label.to_owned());
        }
    }
    if tokens.contains(&"glm") {
        return Some("Zhipu".to_owned());
    }
    let first = raw.split_whitespace().next().unwrap_or("");
    let product = first.split('/').next().unwrap_or("").trim();
    if product.is_empty()
        || product.eq_ignore_ascii_case("mozilla")
        || product.eq_ignore_ascii_case("node")
        || product.eq_ignore_ascii_case("undici")
        || product.eq_ignore_ascii_case("python-httpx")
        || product.eq_ignore_ascii_case("reqwest")
    {
        return None;
    }
    Some(product.chars().take(48).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tower::ServiceExt;

    use crate::core::access::{AccessPolicy, GrantScope, ScopeMode};
    use crate::core::access_runtime::AccessRuntime;
    use crate::core::agent_tasks::{AgentTaskSubmitRequest, WorkspaceMode};
    use crate::core::agent_tokens::{AgentPrincipal, AgentTaskInboxMode, AgentTokenScopes};
    use crate::profile::{ProfileKind, RuntimeProfile};

    #[test]
    fn worker_kind_rejects_control_chars_before_trimming() {
        let too_long = format!("dsh{}x", " ".repeat(62));
        for raw in ["\tcursor", "cursor\n", "cur\rsor", "ds\0h", "  ", &too_long] {
            assert!(worker_kind_arg(&json!(raw)).is_err(), "{raw:?}");
        }
        assert_eq!(worker_kind_arg(&json!(" cursor ")).unwrap(), "cursor");
        assert_eq!(worker_kind_arg(&json!("curser")).unwrap(), "curser");
    }

    #[tokio::test]
    async fn p4b_invalid_initialize_and_worker_kind_do_not_register_or_refresh_activity() {
        let base = std::env::temp_dir().join(format!("muselink-mcp-p4b-{}", token::generate()));
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (access, _) = AccessRuntime::open(&profile);
        let rt = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::StrictApproval,
            access,
        );
        let mcp_state = LocalMcpState::open(&home, rt.clone());
        let secret = mcp_state.token_secret();
        let app = router(mcp_state);

        let too_long = format!("dsh{}x", " ".repeat(62));
        for bad in ["ds\0h", too_long.as_str()] {
            let init = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "clientInfo": { "name": bad, "title": bad, "version": "1.0" } }
            });
            let _ = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header(header::HOST, "127.0.0.1:18796")
                        .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                        .body(Body::from(serde_json::to_vec(&init).unwrap()))
                        .unwrap(),
                )
                .await
                .unwrap();
        }
        assert!(rt.connected_mcp_workers().is_empty());
        assert!(rt.snapshot().mcp_clients.is_empty());

        let bad_call = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "muselink_list_tasks",
                "arguments": { "worker_kind": too_long }
            }
        });
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                    .body(Body::from(serde_json::to_vec(&bad_call).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let body: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 64 * 1024).await.unwrap()).unwrap();
        assert_eq!(body["result"]["isError"], json!(true));
        assert!(rt.connected_mcp_workers().is_empty());
        assert!(rt.snapshot().mcp_clients.is_empty());

        // Establish a real valid Dsh session, then age it past TTL and verify NONE of the
        // malformed requests (even carrying Mcp-Session-Id + UA) refresh counters or timestamps.
        let good_init = json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "initialize",
            "params": { "clientInfo": { "name": "dsh", "version": "1.0" } }
        });
        let init_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                    .body(Body::from(serde_json::to_vec(&good_init).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let sid = init_resp
            .headers()
            .get(MCP_SESSION_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        rt.backdate_mcp_client_for_test("dsh", "2020-01-01T00:00:00Z");
        let snap_before = rt.snapshot();
        let before_client = snap_before
            .mcp_clients
            .iter()
            .find(|c| c.name == "dsh")
            .unwrap()
            .clone();
        let before_global_seen = snap_before.mcp_last_seen_at.clone();
        assert!(rt.connected_mcp_workers().is_empty());

        let cases = vec![
            (
                json!({
                    "jsonrpc": "2.0",
                    "id": 11,
                    "method": "initialize",
                    "params": { "clientInfo": { "name": "ds\0h", "title": "dsh" } }
                }),
                false,
            ),
            (
                json!({
                    "jsonrpc": "2.0",
                    "id": 12,
                    "method": "tools/call",
                    "params": {
                        "name": "muselink_list_tasks",
                        "arguments": { "worker_kind": null }
                    }
                }),
                true,
            ),
            (
                json!({
                    "jsonrpc": "2.0",
                    "id": 13,
                    "method": "tools/call",
                    "params": {
                        "name": "muselink_claim_task",
                        "arguments": { "task_id": "tsk_missing", "worker_id": "w-1" }
                    }
                }),
                true,
            ),
            (
                json!({
                    "jsonrpc": "2.0",
                    "id": 14,
                    "method": "tools/call",
                    "params": {
                        "name": "muselink_list_tasks",
                        "arguments": { "worker_name": "ds\0h" }
                    }
                }),
                false,
            ),
            (
                json!({
                    "jsonrpc": "2.0",
                    "method": "tools/call",
                    "params": {}
                }),
                false,
            ),
        ];
        for (payload, expect_is_error) in cases {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header(header::HOST, "127.0.0.1:18796")
                        .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                        .header(header::USER_AGENT, "dsh")
                        .header(MCP_SESSION_HEADER, sid.as_str())
                        .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                        .unwrap(),
                )
                .await
                .unwrap();
            if expect_is_error {
                let b: Value =
                    serde_json::from_slice(&to_bytes(resp.into_body(), 64 * 1024).await.unwrap())
                        .unwrap();
                assert_eq!(b["result"]["isError"], json!(true), "{payload}");
            }
        }
        let snap_after = rt.snapshot();
        let after_client = snap_after
            .mcp_clients
            .iter()
            .find(|c| c.name == "dsh")
            .unwrap();
        assert_eq!(after_client.request_count, before_client.request_count);
        assert_eq!(after_client.last_seen_at, before_client.last_seen_at);
        assert_eq!(snap_after.mcp_last_seen_at, before_global_seen);
        assert!(rt.connected_mcp_workers().is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn mcp_jsonrpc_auth_and_end_to_end_task_flow() {
        let base = std::env::temp_dir().join(format!("muselink-mcp-test-{}", token::generate()));
        let home = base.join("home");
        let root_dir = base.join("workspace");
        let proj = root_dir.join("demo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&proj).unwrap();

        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([("work".to_owned(), root_dir)]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (access, _) = AccessRuntime::open(&profile);
        access.save_and_reconcile(policy, true, || {}).unwrap();
        let rt = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            access,
        );
        let mcp_state = LocalMcpState::open(&home, rt.clone());
        let secret = mcp_state.token_secret();
        let app = router(mcp_state);

        // 1. Unauthenticated request is rejected (401).
        let req = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::HOST, "127.0.0.1:18796")
            .body(Body::from(
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 2. Non-loopback Origin is rejected (403).
        let req = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::HOST, "127.0.0.1:18796")
            .header(header::ORIGIN, "https://evil.example")
            .header(header::AUTHORIZATION, format!("Bearer {secret}"))
            .body(Body::from(
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);

        // 3. Submit approved task (notify_direct) & claim via MCP tools/call.
        let principal = AgentPrincipal {
            token_id: "tok_mcp".to_owned(),
            muse_name: Some("Muse".to_owned()),
            previous_muse_name: None,
            note: String::new(),
            token_hint: "mfa_mcp…1234".to_owned(),
            scopes: AgentTokenScopes {
                search: true,
                read: true,
                write: true,
                exec: false,
                agent_tasks: true,
            },
            agent_task_inbox_mode: AgentTaskInboxMode::NotifyDirect,
            roots: None,
            ..Default::default()
        };
        let (_, submitted) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "MCP smoke task".to_owned(),
                    goal: "Verify local MCP tool flow".to_owned(),
                    root: "work".to_owned(),
                    cwd: "demo".to_owned(),
                    acceptance_criteria: vec!["ok".to_owned()],
                    out_of_scope: vec!["none".to_owned()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: None,
                    max_revisions: None,
                    idempotency_key: "mcp-idem-1".to_owned(),
                },
                "127.0.0.1",
            )
            .unwrap();

        let call_body = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "muselink_claim_task",
                "arguments": {
                    "task_id": submitted.task_id,
                    "worker_kind": "antigravity",
                    "worker_id": "agy-session-1",
                    "worker_name": "Antigravity"
                }
            }
        });
        let req = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::HOST, "127.0.0.1:18796")
            .header(header::AUTHORIZATION, format!("Bearer {secret}"))
            .body(Body::from(serde_json::to_vec(&call_body).unwrap()))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let raw = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
        let body_json: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(body_json["result"]["isError"], json!(false));
        assert_eq!(
            body_json["result"]["structuredContent"]["status"],
            json!("running")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn phase1_submit_result_contract_and_tool_count() {
        let defs = tool_definitions();
        let tools = defs.as_array().unwrap();
        assert_eq!(tools.len(), 11);
        let desc = tools
            .iter()
            .find(|t| t["name"] == "muselink_submit_result")
            .unwrap()["description"]
            .as_str()
            .unwrap();
        for phrase in [
            "managed worktree",
            "index.lock",
            "do not release",
            "uncommitted changes",
            "task branch",
            "No merge or push",
        ] {
            assert!(desc.contains(phrase));
        }
    }

    #[test]
    fn collaboration_tool_contracts_are_discoverable() {
        let defs = tool_definitions();
        let schemas = defs.as_array().unwrap();
        for (name, required) in [
            (
                "muselink_release_task",
                json!(["task_id", "worker_id", "reason"]),
            ),
            ("muselink_get_task", json!(["task_id"])),
            (
                "muselink_post_update",
                json!(["task_id", "worker_id", "message"]),
            ),
            (
                "muselink_handoff_to_muse",
                json!(["worker_kind", "worker_id", "title", "summary"]),
            ),
            ("muselink_list_muses", Value::Null),
        ] {
            let tool = schemas.iter().find(|t| t["name"] == name).unwrap();
            assert_eq!(tool["inputSchema"]["required"], required);
        }
        let update = schemas
            .iter()
            .find(|t| t["name"] == "muselink_post_update")
            .unwrap();
        assert_eq!(
            update["inputSchema"]["properties"]["kind"]["enum"],
            json!(["progress", "note"])
        );
    }

    #[tokio::test]
    async fn mcp_tracks_multiple_connected_clients_and_session_disconnect() {
        let base = std::env::temp_dir().join(format!("muselink-mcp-clients-{}", token::generate()));
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();

        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (access, _) = AccessRuntime::open(&profile);
        let rt = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::StrictApproval,
            access,
        );
        let mcp_state = LocalMcpState::open(&home, rt.clone());
        let secret = mcp_state.token_secret();
        let app = router(mcp_state);

        // Client A: Claude Code initializes and gets Mcp-Session-Id
        let init_a = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "clientInfo": { "name": "claude-code", "version": "1.2.0" } }
        });
        let resp_a = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                    .body(Body::from(serde_json::to_vec(&init_a).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_a.status(), StatusCode::OK);
        let sid_a = resp_a
            .headers()
            .get(MCP_SESSION_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap()
            .to_owned();

        // Client B: Codex initializes
        let init_b = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "initialize",
            "params": { "clientInfo": { "name": "codex-mcp-client", "version": "0.9.1" } }
        });
        let resp_b = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                    .body(Body::from(serde_json::to_vec(&init_b).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_b.status(), StatusCode::OK);

        // Client A pings with its Mcp-Session-Id -> increments request_count
        let ping_a = json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" });
        let resp_ping = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                    .header(MCP_SESSION_HEADER, &sid_a)
                    .body(Body::from(serde_json::to_vec(&ping_a).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_ping.status(), StatusCode::OK);

        let snap = rt.snapshot();
        assert_eq!(snap.mcp_clients.len(), 2);
        let claude = snap
            .mcp_clients
            .iter()
            .find(|c| c.name == "claude-code")
            .unwrap();
        assert_eq!(claude.version.as_deref(), Some("1.2.0"));
        assert_eq!(claude.request_count, 2);
        assert!(
            snap.mcp_clients
                .iter()
                .any(|c| c.name == "codex-mcp-client")
        );

        // Client A disconnects via DELETE /mcp with Mcp-Session-Id -> removed
        let resp_del = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                    .header(MCP_SESSION_HEADER, &sid_a)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_del.status(), StatusCode::NO_CONTENT);
        let snap_after = rt.snapshot();
        assert_eq!(snap_after.mcp_clients.len(), 1);
        assert_eq!(snap_after.mcp_clients[0].name, "codex-mcp-client");

        // Ephemeral probe client on initialize must not pollute mcp_clients.
        let init_probe = json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "initialize",
            "params": { "clientInfo": { "name": "codex-local-config-check", "version": "1.0" } }
        });
        let resp_probe = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                    .body(Body::from(serde_json::to_vec(&init_probe).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_probe.status(), StatusCode::OK);
        assert_eq!(rt.snapshot().mcp_clients.len(), 1);

        // Clearing MCP clients resets both the list and mcp_last_seen_at.
        rt.clear_mcp_clients();
        let snap_cleared = rt.snapshot();
        assert!(snap_cleared.mcp_clients.is_empty());
        assert!(snap_cleared.mcp_last_seen_at.is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn client_name_and_user_agent_detection_match_brands_without_short_token_collisions() {
        assert_eq!(
            resolve_initialize_client_name(Some("mcp-client"), Some("CodeBuddy")),
            Some("CodeBuddy".to_owned())
        );
        assert_eq!(
            resolve_initialize_client_name(Some("claude-code"), Some("Claude Code")),
            Some("claude-code".to_owned())
        );
        assert_eq!(
            resolve_initialize_client_name(None, Some("WorkBuddy")),
            Some("WorkBuddy".to_owned())
        );

        let infer = |ua: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::USER_AGENT, ua.parse().unwrap());
            infer_client_from_user_agent(&h)
        };
        assert_eq!(infer("CodeBuddy/1.2.0").as_deref(), Some("CodeBuddy"));
        assert_eq!(infer("WorkBuddy/0.9").as_deref(), Some("WorkBuddy"));
        assert_eq!(infer("Command-Code/1.0").as_deref(), Some("CommandCode"));
        assert_eq!(infer("qwen-code/2.0").as_deref(), Some("Qwen"));
        assert_eq!(infer("zhipu-glm-agent/1.0").as_deref(), Some("Zhipu"));
        assert_eq!(infer("ollama-mcp/0.5").as_deref(), Some("Ollama"));
        assert_eq!(infer("hermes-agent/1.0").as_deref(), Some("Hermes"));
        assert_eq!(infer("oh-my-pi/1.0").as_deref(), Some("OMP"));
        assert_eq!(infer("pi-coding-agent/1.0").as_deref(), Some("Pi"));
        assert_eq!(infer("zcode/1.0").as_deref(), Some("ZCode"));
        // Specific client/IDE names must take priority over underlying model vendor tokens.
        assert_eq!(infer("ZCode GLM/1.0").as_deref(), Some("ZCode"));
        // Must not falsely match short tokens `pi` or `omp` inside unrelated words.
        assert_eq!(infer("github-copilot/1.0").as_deref(), Some("Copilot"));
        assert_ne!(infer("api-companion/1.0").as_deref(), Some("Pi"));
        assert_ne!(infer("api-companion/1.0").as_deref(), Some("OMP"));
    }

    #[tokio::test]
    async fn mcp_release_and_submit_structured_handoff_ledger() {
        let base = std::env::temp_dir().join(format!("muse-mcp-ledger-{}", token::generate()));
        let home = base.join("home");
        let root_dir = base.join("workspace");
        let proj = root_dir.join("demo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&proj).unwrap();

        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([("work".to_owned(), root_dir)]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (access, _) = AccessRuntime::open(&profile);
        access.save_and_reconcile(policy, true, || {}).unwrap();
        let rt = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            access,
        );
        let principal = AgentPrincipal {
            token_id: "tok_mcp_ledger".to_owned(),
            muse_name: Some("Muse".to_owned()),
            previous_muse_name: None,
            note: String::new(),
            token_hint: "mfa_ledg…1234".to_owned(),
            scopes: AgentTokenScopes {
                search: true,
                read: true,
                write: true,
                exec: false,
                agent_tasks: true,
            },
            agent_task_inbox_mode: AgentTaskInboxMode::NotifyDirect,
            roots: None,
            ..Default::default()
        };
        let (_, submitted) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "MCP ledger roundtrip".into(),
                    goal: "Verify release and submit ledger fields".into(),
                    root: "work".into(),
                    cwd: "demo".into(),
                    acceptance_criteria: vec!["ledger works".into()],
                    out_of_scope: vec!["no unrelated files".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: Some(600),
                    max_revisions: Some(3),
                    idempotency_key: "mcp-ledger-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();

        let mcp_state = LocalMcpState::open(&home, rt.clone());
        let secret = mcp_state.token_secret();
        let app = router(mcp_state);

        let call = |id: i64, name: &str, arguments: Value| {
            let app = app.clone();
            let secret = secret.clone();
            let body = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            });
            async move {
                let resp = app
                    .oneshot(
                        Request::builder()
                            .method("POST")
                            .uri("/mcp")
                            .header(header::HOST, "127.0.0.1:18796")
                            .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                            .body(Body::from(serde_json::to_vec(&body).unwrap()))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(resp.status(), StatusCode::OK);
                let bytes = to_bytes(resp.into_body(), 256 * 1024).await.unwrap();
                let rpc: Value = serde_json::from_slice(&bytes).unwrap();
                assert!(
                    !rpc["result"]["isError"].as_bool().unwrap_or(false),
                    "unexpected tool error: {rpc}"
                );
                let text = rpc["result"]["content"][0]["text"].as_str().unwrap();
                serde_json::from_str::<Value>(text).unwrap()
            }
        };

        // 1. Worker A claims and releases with full structured handoff fields.
        let claim1 = call(
            1,
            "muselink_claim_task",
            json!({
                "task_id": submitted.task_id,
                "worker_kind": "codex",
                "worker_id": "mcp-w1"
            }),
        )
        .await;
        assert_eq!(claim1["short_code"], "#1");

        let rel = call(
            2,
            "muselink_release_task",
            json!({
                "task_id": submitted.task_id,
                "worker_id": "mcp-w1",
                "reason": "switching model",
                "progress_summary": "Analyzed schema",
                "next_step": "Wire endpoint handler",
                "unverified": ["e2e smoke test"],
                "pointers": [{"path": "src/api.rs", "note": "router mount"}],
                "failed_attempts": [{"approach": "sync lock", "outcome": "deadlock", "reason_ruled_out": "blocks async"}],
                "side_effects": [{"action": "created temp table", "target": "local-db", "reversible": true}]
            }),
        )
        .await;
        assert_eq!(rel["handoff_count"], 1);
        assert_eq!(rel["failed_attempts"].as_array().unwrap().len(), 1);
        assert_eq!(rel["side_effects"].as_array().unwrap().len(), 1);

        // 2. Worker B claims (sees ledger) and submits result with additional unverified & failed_attempt.
        let claim2 = call(
            3,
            "muselink_claim_task",
            json!({
                "task_id": submitted.task_id,
                "worker_kind": "claude_code",
                "worker_id": "mcp-w2"
            }),
        )
        .await;
        assert_eq!(claim2["failed_attempts"].as_array().unwrap().len(), 1);
        assert_eq!(
            claim2["previous_attempt"]["next_step"],
            "Wire endpoint handler"
        );
        assert_eq!(
            claim2["previous_attempt"]["pointers"][0]["path"],
            "src/api.rs"
        );

        // Malformed side_effects (e.g. string instead of boolean for `reversible`) must return
        // an explicit MCP tool error instead of silently dropping the recorded actions.
        let bad_body = json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": {
                "name": "muselink_submit_result",
                "arguments": {
                    "task_id": submitted.task_id,
                    "worker_id": "mcp-w2",
                    "summary": "Implemented handler",
                    "side_effects": [{"action": "sent webhook", "reversible": "false"}]
                }
            }
        });
        let bad_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                    .body(Body::from(serde_json::to_vec(&bad_body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::OK);
        let bad_bytes = to_bytes(bad_resp.into_body(), 64 * 1024).await.unwrap();
        let bad_rpc: Value = serde_json::from_slice(&bad_bytes).unwrap();
        assert!(bad_rpc["result"]["isError"].as_bool().unwrap_or(false));
        assert!(
            bad_rpc["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains("invalid side_effects")
        );

        let res = call(
            4,
            "muselink_submit_result",
            json!({
                "task_id": submitted.task_id,
                "worker_id": "mcp-w2",
                "summary": "Implemented handler",
                "unverified": ["load test"],
                "failed_attempts": [{"approach": "polling fallback", "outcome": "too slow"}],
                "side_effects": [{"action": "sent webhook", "target": "staging", "reversible": false}]
            }),
        )
        .await;
        assert_eq!(res["unverified"][0], "load test");
        assert_eq!(res["failed_attempts"].as_array().unwrap().len(), 1);
        assert_eq!(res["side_effects"].as_array().unwrap().len(), 1);

        // Task detail accumulates ledger entries from both Worker A and Worker B.
        let detail = rt.get_task_detail(&submitted.task_id).unwrap();
        assert_eq!(detail.failed_attempts.len(), 2);
        assert_eq!(detail.side_effects.len(), 2);

        // #03 + #22: Oversized arrays (>12 side_effects) and >200-char targets must be rejected
        // explicitly without mutating task state, and null arrays must be accepted consistently.
        let req2 = AgentTaskSubmitRequest {
            target_worker: None,
            title: "MCP validation guard".into(),
            goal: "Verify oversized arrays are rejected".into(),
            root: "work".into(),
            cwd: "demo".into(),
            acceptance_criteria: vec!["strict validation".into()],
            out_of_scope: vec!["no unrelated files".into()],
            scope_paths: vec![],
            context_refs: vec![],
            instructions: None,
            require_plan_review: false,
            workspace_mode: Some(WorkspaceMode::Inplace),
            space: None,
            parent_task_id: None,
            depends_on: vec![],
            timeout_sec: Some(600),
            max_revisions: Some(2),
            idempotency_key: "mcp-val-guard-1".into(),
        };
        let (_, t2) = rt.submit_task(&principal, req2, "127.0.0.1").unwrap();
        let _ = call(
            10,
            "muselink_claim_task",
            json!({
                "task_id": t2.task_id,
                "worker_kind": "codex",
                "worker_id": "mcp-val-w1"
            }),
        )
        .await;
        let too_many_effects: Vec<Value> = (1..=13)
            .map(|i| json!({"action": format!("op-{i}"), "target": format!("t-{i}"), "reversible": i != 13}))
            .collect();
        let send_raw = |id: u64, name: &'static str, arguments: Value| {
            let app = app.clone();
            let secret = secret.clone();
            async move {
                let body = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": { "name": name, "arguments": arguments }
                });
                let resp = app
                    .oneshot(
                        Request::builder()
                            .method("POST")
                            .uri("/mcp")
                            .header(header::HOST, "127.0.0.1:18796")
                            .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                            .body(Body::from(serde_json::to_vec(&body).unwrap()))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                let bytes = to_bytes(resp.into_body(), 64 * 1024).await.unwrap();
                serde_json::from_slice::<Value>(&bytes).unwrap()
            }
        };
        let err_rel = send_raw(
            11,
            "muselink_release_task",
            json!({
                "task_id": t2.task_id,
                "worker_id": "mcp-val-w1",
                "reason": "too many side effects",
                "side_effects": too_many_effects.clone()
            }),
        )
        .await;
        assert!(err_rel["result"]["isError"].as_bool().unwrap_or(false));
        assert!(
            err_rel["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains("side_effects exceeds maxItems (12)")
        );
        // State must remain Running (not advanced to Queued).
        assert_eq!(
            rt.get_task_detail(&t2.task_id).unwrap().status,
            AgentTaskStatus::Running
        );

        let err_sub = send_raw(
            12,
            "muselink_submit_result",
            json!({
                "task_id": t2.task_id,
                "worker_id": "mcp-val-w1",
                "summary": "done",
                "side_effects": too_many_effects
            }),
        )
        .await;
        assert!(err_sub["result"]["isError"].as_bool().unwrap_or(false));
        assert_eq!(
            rt.get_task_detail(&t2.task_id).unwrap().status,
            AgentTaskStatus::Running
        );

        // Target > 200 chars must also be rejected explicitly instead of silently colliding.
        let err_target = send_raw(
            13,
            "muselink_release_task",
            json!({
                "task_id": t2.task_id,
                "worker_id": "mcp-val-w1",
                "reason": "overlong target",
                "side_effects": [{"action": "deploy", "target": format!("{}/A", "p".repeat(205))}]
            }),
        )
        .await;
        assert!(err_target["result"]["isError"].as_bool().unwrap_or(false));
        assert_eq!(
            rt.get_task_detail(&t2.task_id).unwrap().status,
            AgentTaskStatus::Running
        );

        // 4.1: Action > 200 chars, NUL-only action, and whitespace-only unverified must be rejected explicitly.
        let err_action_len = send_raw(
            15,
            "muselink_release_task",
            json!({
                "task_id": t2.task_id,
                "worker_id": "mcp-val-w1",
                "reason": "overlong action",
                "side_effects": [{"action": format!("{}A", "a".repeat(200)), "target": "db"}]
            }),
        )
        .await;
        assert!(
            err_action_len["result"]["isError"]
                .as_bool()
                .unwrap_or(false)
        );
        let err_nul_action = send_raw(
            16,
            "muselink_release_task",
            json!({
                "task_id": t2.task_id,
                "worker_id": "mcp-val-w1",
                "reason": "nul action",
                "side_effects": [{"action": "\u{0000}\u{0000}"}]
            }),
        )
        .await;
        assert!(
            err_nul_action["result"]["isError"]
                .as_bool()
                .unwrap_or(false)
        );
        let err_blank_unverified = send_raw(
            17,
            "muselink_submit_result",
            json!({
                "task_id": t2.task_id,
                "worker_id": "mcp-val-w1",
                "summary": "done",
                "unverified": ["   "]
            }),
        )
        .await;
        assert!(
            err_blank_unverified["result"]["isError"]
                .as_bool()
                .unwrap_or(false)
        );
        assert_eq!(
            rt.get_task_detail(&t2.task_id).unwrap().status,
            AgentTaskStatus::Running
        );

        // Null optional arrays on muselink_release_task are accepted cleanly (consistent with submit).
        let ok_null = call(
            14,
            "muselink_release_task",
            json!({
                "task_id": t2.task_id,
                "worker_id": "mcp-val-w1",
                "reason": "clean null arrays",
                "failed_attempts": null,
                "side_effects": null,
                "unverified": null,
                "pointers": null
            }),
        )
        .await;
        assert_eq!(ok_null["status"], "queued");

        // P2-01: muselink_claim_task rejects invalid cli_run_id types or blank strings, while allowing null.
        for bad_run_id in [json!(123), json!({}), json!("   ")] {
            let err_claim = send_raw(
                18,
                "muselink_claim_task",
                json!({
                    "task_id": t2.task_id,
                    "worker_kind": "claude-code",
                    "worker_id": "mcp-val-w1",
                    "cli_run_id": bad_run_id
                }),
            )
            .await;
            assert!(
                err_claim["result"]["isError"].as_bool().unwrap_or(false),
                "expected invalid cli_run_id to be rejected: {err_claim}"
            );
            assert_eq!(
                rt.get_task_detail(&t2.task_id).unwrap().status,
                AgentTaskStatus::Queued
            );
        }
        let ok_null_claim = call(
            19,
            "muselink_claim_task",
            json!({
                "task_id": t2.task_id,
                "worker_kind": "claude-code",
                "worker_id": "mcp-val-w1",
                "cli_run_id": null
            }),
        )
        .await;
        assert_eq!(ok_null_claim["status"], "running");

        // C1: muselink_claim_task schema advertises cli_run_id as ["string", "null"].
        let defs = tool_definitions();
        let claim_tool = defs
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "muselink_claim_task")
            .unwrap();
        assert_eq!(
            claim_tool["inputSchema"]["properties"]["cli_run_id"]["type"],
            json!(["string", "null"])
        );
        assert_eq!(
            claim_tool["inputSchema"]["properties"]["cli_run_id"]["pattern"],
            json!("\\S")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn phase3_mcp_strict_result_arrays_and_ua_capability_eligibility() {
        use crate::core::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::core::agent_tasks::model::{
            AcceptanceMode, AgentTaskStatus, AgentTaskSubmitRequest, DEFAULT_SPACE_ID, SpacePolicy,
            WorkspaceMode,
        };
        use crate::core::agent_tokens::{AgentPrincipal, AgentTaskInboxMode, AgentTokenScopes};
        use crate::core::cli_runner::TargetWorker;
        use crate::profile::{ProfileKind, RuntimeProfile};
        use std::collections::BTreeMap;

        let base =
            std::env::temp_dir().join(format!("ml-mcp-p3-{}", crate::core::token::generate()));
        let home = base.join("home");
        let root_dir = base.join("workspace");
        let proj = root_dir.join("repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&proj).unwrap();

        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([("work".to_owned(), root_dir)]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (access, _) = AccessRuntime::open(&profile);
        access.save_and_reconcile(policy, true, || {}).unwrap();
        let rt = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            access,
        );
        rt.set_space_policy(
            DEFAULT_SPACE_ID,
            Some(SpacePolicy {
                acceptance_mode: Some(AcceptanceMode::AutoWhenClean),
                ..Default::default()
            }),
        )
        .unwrap();
        let principal = AgentPrincipal {
            token_id: "tok_mcp_p3".to_owned(),
            muse_name: Some("Muse".to_owned()),
            previous_muse_name: None,
            note: String::new(),
            token_hint: "mfa_p3__1234".to_owned(),
            scopes: AgentTokenScopes {
                search: true,
                read: true,
                write: true,
                exec: false,
                agent_tasks: true,
            },
            agent_task_inbox_mode: AgentTaskInboxMode::NotifyDirect,
            agent_task_role: Default::default(),
            require_task_approval: false,
            roots: None,
        };
        let (_, view) = rt
            .submit_task(
                &principal,
                serde_json::from_value::<AgentTaskSubmitRequest>(json!({
                    "title": "strict checklist",
                    "goal": "reject malformed checklist",
                    "root": "work",
                    "cwd": "repo",
                    "acceptance_criteria": ["ok"],
                    "out_of_scope": ["no"],
                    "require_plan_review": false,
                    "workspace_mode": "inplace",
                    "idempotency_key": "mcp-p3-strict"
                }))
                .unwrap(),
                "local",
            )
            .unwrap();
        let claim = dispatch_tool(
            &rt,
            "muselink_claim_task",
            json!({
                "task_id": view.task_id,
                "worker_kind": "codex",
                "worker_id": "w-strict"
            }),
        );
        assert!(claim.is_ok(), "{claim:?}");

        // Mixed checklist (one valid failed + one missing criterion) MUST be rejected.
        let mixed_err = dispatch_tool(
            &rt,
            "muselink_submit_result",
            json!({
                "task_id": view.task_id,
                "worker_id": "w-strict",
                "summary": "should fail validation",
                "checklist": [
                    { "criterion": "ok", "status": "failed" },
                    { "status": "passed" }
                ]
            }),
        )
        .unwrap_err();
        assert!(mixed_err.contains("invalid checklist"), "{mixed_err}");

        let enum_err = dispatch_tool(
            &rt,
            "muselink_submit_result",
            json!({
                "task_id": view.task_id,
                "worker_id": "w-strict",
                "summary": "bad status enum",
                "checklist": [
                    { "criterion": "ok", "status": "unknown_status" }
                ]
            }),
        )
        .unwrap_err();
        assert!(enum_err.contains("invalid checklist"), "{enum_err}");

        let bad_verif = dispatch_tool(
            &rt,
            "muselink_submit_result",
            json!({
                "task_id": view.task_id,
                "worker_id": "w-strict",
                "summary": "bad verification runs",
                "verification_runs": [
                    { "command": "cargo test" }
                ]
            }),
        )
        .unwrap_err();
        assert!(
            bad_verif.contains("invalid verification_runs"),
            "{bad_verif}"
        );
        assert_eq!(
            rt.get_task_detail(&view.task_id).unwrap().status,
            AgentTaskStatus::Running
        );

        // P2-04: Tool schemas list all 11 canonical IDs and self-reported disclaimer.
        let defs = tool_definitions();
        for tool_name in ["muselink_list_tasks", "muselink_claim_task"] {
            let desc = defs
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == tool_name)
                .unwrap()["inputSchema"]["properties"]["worker_kind"]["description"]
                .as_str()
                .unwrap();
            for id in ["workbuddy", "codebuddy", "dsh"] {
                assert!(desc.contains(id), "{tool_name} missing {id}: {desc}");
            }
            assert!(
                desc.contains("self-reported"),
                "{tool_name} missing trust note: {desc}"
            );
        }

        // P2-03: Strict UA capability eligibility prevents false positives like `private-dsh-proxy/1.0`.
        for bad_ua in [
            "private-dsh-proxy/1.0",
            "custom-workbuddy-fork/1.0",
            "worddshword/1.0",
        ] {
            assert_eq!(
                crate::core::cli_runner::infer_mcp_client_target_worker(bad_ua),
                None,
                "strict UA check must reject {bad_ua}"
            );
        }
        assert_eq!(
            crate::core::cli_runner::infer_mcp_client_target_worker("WorkBuddy/1.2.0"),
            Some(TargetWorker::Workbuddy)
        );
        assert_eq!(
            crate::core::cli_runner::infer_mcp_client_target_worker("deepseek-harness/0.5.0"),
            Some(TargetWorker::Dsh)
        );
        rt.record_mcp_client_activity_with_eligibility(
            Some("DeepSeek Harness"),
            None,
            None,
            false,
            false,
        );
        assert!(
            !rt.connected_mcp_workers().contains(&TargetWorker::Dsh),
            "loose UA match must not pollute connected_mcp_workers"
        );
        rt.record_mcp_client_activity_with_eligibility(
            Some("WorkBuddy/1.2.0"),
            Some("1.2.0"),
            None,
            false,
            true,
        );
        assert!(
            rt.connected_mcp_workers()
                .contains(&TargetWorker::Workbuddy)
        );

        // P2-04: Session brand conflict check (match allowed, conflict rejected, unknown allowed).
        let (_, t_brand) = rt
            .submit_task(
                &principal,
                serde_json::from_value::<AgentTaskSubmitRequest>(json!({
                    "title": "session brand check",
                    "goal": "reject conflicting worker_kind",
                    "root": "work",
                    "cwd": "repo",
                    "acceptance_criteria": ["ok"],
                    "out_of_scope": ["no"],
                    "require_plan_review": false,
                    "workspace_mode": "inplace",
                    "idempotency_key": "mcp-p3b-brand"
                }))
                .unwrap(),
                "local",
            )
            .unwrap();
        let conflict_err = dispatch_tool_with_session(
            &rt,
            "muselink_claim_task",
            json!({
                "task_id": t_brand.task_id,
                "worker_kind": "claude",
                "worker_id": "w-conflict"
            }),
            Some(TargetWorker::Codex),
        )
        .unwrap_err();
        assert!(
            conflict_err.contains("conflicts with connected MCP session client"),
            "{conflict_err}"
        );
        assert!(
            dispatch_tool_with_session(
                &rt,
                "muselink_claim_task",
                json!({
                    "task_id": t_brand.task_id,
                    "worker_kind": "codex",
                    "worker_id": "w-match"
                }),
                Some(TargetWorker::Codex),
            )
            .is_ok()
        );
        let (_, t_unknown) = rt
            .submit_task(
                &principal,
                serde_json::from_value::<AgentTaskSubmitRequest>(json!({
                    "title": "unknown session allowed",
                    "goal": "allow when session brand is None",
                    "root": "work",
                    "cwd": "repo",
                    "acceptance_criteria": ["ok"],
                    "out_of_scope": ["no"],
                    "require_plan_review": false,
                    "workspace_mode": "inplace",
                    "idempotency_key": "mcp-p3b-unknown"
                }))
                .unwrap(),
                "local",
            )
            .unwrap();
        assert!(
            dispatch_tool_with_session(
                &rt,
                "muselink_claim_task",
                json!({
                    "task_id": t_unknown.task_id,
                    "worker_kind": "workbuddy",
                    "worker_id": "w-unknown"
                }),
                None,
            )
            .is_ok()
        );

        // P2-03: Full session sequence with untrusted UA `private-dsh-proxy/1.0` must NOT promote capability eligibility.
        let mcp_state = LocalMcpState::open(&home, rt.clone());
        let secret = mcp_state.token_secret();
        let auth = format!("Bearer {secret}");
        let app = router(mcp_state);
        let send_json = |sid: Option<String>, payload: Value| {
            let app = app.clone();
            let auth = auth.clone();
            async move {
                let mut builder = Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth)
                    .header(header::USER_AGENT, "private-dsh-proxy/1.0");
                if let Some(s) = sid {
                    builder = builder.header(MCP_SESSION_HEADER, s);
                }
                app.oneshot(
                    builder
                        .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                        .unwrap(),
                )
                .await
                .unwrap()
            }
        };
        let init_resp = send_json(
            None,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        )
        .await;
        assert_eq!(init_resp.status(), StatusCode::OK);
        let sid = init_resp
            .headers()
            .get(MCP_SESSION_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let _ = send_json(
            Some(sid.clone()),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        )
        .await;
        let _ = send_json(
            Some(sid.clone()),
            json!({"jsonrpc":"2.0","id":2,"method":"ping"}),
        )
        .await;
        let _ = send_json(
            Some(sid.clone()),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
        )
        .await;
        // P2-03a: generic tools/call worker_kind on untrusted UA session MUST NOT promote UA display name.
        let list_resp = send_json(
            Some(sid),
            json!({
                "jsonrpc":"2.0",
                "id":4,
                "method":"tools/call",
                "params":{
                    "name":"muselink_list_tasks",
                    "arguments":{"worker_kind":"my-custom-agent"}
                }
            }),
        )
        .await;
        assert_eq!(list_resp.status(), StatusCode::OK);
        assert!(
            !rt.connected_mcp_workers().contains(&TargetWorker::Dsh),
            "untrusted UA session must never gain capability_eligible across notifications/ping/tools/list/tools/call"
        );
        assert!(
            !rt.snapshot()
                .connected_mcp_workers
                .contains(&TargetWorker::Dsh),
            "desktop snapshot must not promote loose UA display name via generic worker_kind"
        );

        // P2-03b: stale trusted Cursor client (with no active task) must NOT renew last_trusted_seen_at on untrusted ping/tools/list.
        rt.record_mcp_client_activity_with_eligibility(
            Some("Cursor/1.0.0"),
            Some("1.0.0"),
            None,
            false,
            true,
        );
        assert!(rt.connected_mcp_workers().contains(&TargetWorker::Cursor));
        rt.backdate_mcp_client_for_test("Cursor/1.0.0", "2020-01-01T00:00:00Z");
        assert!(
            !rt.connected_mcp_workers().contains(&TargetWorker::Cursor),
            "stale client with no active task must expire from connected_mcp_workers"
        );
        rt.record_mcp_client_activity_with_eligibility(
            Some("Cursor/1.0.0"),
            None,
            None,
            false,
            false,
        );
        assert!(
            !rt.connected_mcp_workers().contains(&TargetWorker::Cursor),
            "untrusted activity must never renew stale client's last_trusted_seen_at"
        );

        // P2-04: alias/versioned worker_kind conflict check & zero capability pollution.
        let (_, t_alias) = rt
            .submit_task(
                &principal,
                serde_json::from_value::<AgentTaskSubmitRequest>(json!({
                    "title": "alias conflict check",
                    "goal": "reject claude-desktop and codex-cli/2.0 on WorkBuddy session",
                    "root": "work",
                    "cwd": "repo",
                    "acceptance_criteria": ["ok"],
                    "out_of_scope": ["no"],
                    "require_plan_review": false,
                    "workspace_mode": "inplace",
                    "idempotency_key": "mcp-p3c-alias"
                }))
                .unwrap(),
                "local",
            )
            .unwrap();
        let wb_init = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth.clone())
                    .header(header::USER_AGENT, "mcp-client/1.0")
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc":"2.0",
                            "id":10,
                            "method":"initialize",
                            "params":{"clientInfo":{"name":"WorkBuddy","version":"2.0.0"}}
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let wb_sid = wb_init
            .headers()
            .get(MCP_SESSION_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        for conflicting_kind in ["claude-desktop", "codex/2.0.0"] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header(header::HOST, "127.0.0.1:18796")
                        .header(header::AUTHORIZATION, auth.clone())
                        .header(MCP_SESSION_HEADER, wb_sid.clone())
                        .body(Body::from(
                            serde_json::to_vec(&json!({
                                "jsonrpc":"2.0",
                                "id":11,
                                "method":"tools/call",
                                "params":{
                                    "name":"muselink_claim_task",
                                    "arguments":{
                                        "task_id": t_alias.task_id,
                                        "worker_kind": conflicting_kind,
                                        "worker_id": "w-spoof"
                                    }
                                }
                            }))
                            .unwrap(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(
                &axum::body::to_bytes(resp.into_body(), 1024 * 64)
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(
                body["result"]["isError"], true,
                "{conflicting_kind}: {body}"
            );
            let msg = body["result"]["content"][0]["text"].as_str().unwrap();
            assert!(
                msg.contains("conflicts with connected MCP session client"),
                "{conflicting_kind}: {msg}"
            );
        }
        assert_eq!(
            rt.get_task_detail(&t_alias.task_id).unwrap().status,
            AgentTaskStatus::Queued
        );
        assert_eq!(rt.connected_mcp_workers(), vec![TargetWorker::Workbuddy]);

        // P2-04 (control-char worker_kind): must be rejected before recording, never sanitized into Codex.
        let ctrl_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth.clone())
                    .header(MCP_SESSION_HEADER, wb_sid)
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc":"2.0",
                            "id":12,
                            "method":"tools/call",
                            "params":{
                                "name":"muselink_claim_task",
                                "arguments":{
                                    "task_id": t_alias.task_id,
                                    "worker_kind": "co\u{0000}dex",
                                    "worker_id": "w-ctrl"
                                }
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let ctrl_body: Value = serde_json::from_slice(
            &axum::body::to_bytes(ctrl_resp.into_body(), 1024 * 64)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(ctrl_body["result"]["isError"], true, "{ctrl_body}");
        assert_eq!(
            rt.get_task_detail(&t_alias.task_id).unwrap().status,
            AgentTaskStatus::Queued
        );
        assert_eq!(rt.connected_mcp_workers(), vec![TargetWorker::Workbuddy]);
        assert!(
            !rt.snapshot()
                .connected_mcp_workers
                .contains(&TargetWorker::Codex)
        );

        // P2-03 (per-worker timestamp isolation): expired trusted "DeepSeek Harness" MUST NOT borrow
        // Codex's timestamp when a loose-UA session shares the display name and calls codex -> generic.
        rt.record_mcp_client_activity_with_eligibility(
            Some("DeepSeek Harness"),
            Some("1.0.0"),
            None,
            false,
            true,
        );
        assert!(rt.connected_mcp_workers().contains(&TargetWorker::Dsh));
        rt.backdate_mcp_client_for_test("DeepSeek Harness", "2020-01-01T00:00:00Z");
        assert!(!rt.connected_mcp_workers().contains(&TargetWorker::Dsh));

        let dsh_init = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth.clone())
                    .header(header::USER_AGENT, "private-dsh-proxy/1.0")
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc":"2.0",
                            "id":20,
                            "method":"initialize",
                            "params":{}
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let dsh_sid = dsh_init
            .headers()
            .get(MCP_SESSION_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        for (id, wk) in [(21, "codex"), (22, "my-custom-agent")] {
            let r = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/mcp")
                        .header(header::HOST, "127.0.0.1:18796")
                        .header(header::AUTHORIZATION, auth.clone())
                        .header(header::USER_AGENT, "private-dsh-proxy/1.0")
                        .header(MCP_SESSION_HEADER, dsh_sid.clone())
                        .body(Body::from(
                            serde_json::to_vec(&json!({
                                "jsonrpc":"2.0",
                                "id":id,
                                "method":"tools/call",
                                "params":{
                                    "name":"muselink_list_tasks",
                                    "arguments":{"worker_kind": wk}
                                }
                            }))
                            .unwrap(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK);
        }
        assert!(
            !rt.connected_mcp_workers().contains(&TargetWorker::Dsh),
            "expired Dsh must never borrow Codex's fresh timestamp on shared client name"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn issue75_dsh_mcp_client_handshake_registers_dsh_worker() {
        use crate::core::cli_runner::TargetWorker;

        let base = std::env::temp_dir().join(format!("muselink-mcp-i75-{}", token::generate()));
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (access, _) = AccessRuntime::open(&profile);
        let rt = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::StrictApproval,
            access,
        );
        let mcp_state = LocalMcpState::open(&home, rt.clone());
        let secret = mcp_state.token_secret();
        let app = router(mcp_state);
        let init_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                    .header(header::USER_AGENT, "node")
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "method": "initialize",
                            "params": {
                                "protocolVersion": "2025-03-26",
                                "capabilities": {},
                                "clientInfo": {
                                    "name": "dsh-mcp-client",
                                    "version": "0.0.1"
                                }
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(init_resp.status(), StatusCode::OK);
        assert!(
            rt.connected_mcp_workers().contains(&TargetWorker::Dsh),
            "initialize from @deepseek-ai/dsh-mcp-client must expose dsh in connected_mcp_workers"
        );
        assert!(
            rt.snapshot()
                .connected_mcp_workers
                .contains(&TargetWorker::Dsh),
            "desktop snapshot must expose dsh after dsh-mcp-client initialize"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn issue75_workbuddy_and_codebuddy_real_handshakes_work_end_to_end() {
        use crate::core::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::core::agent_tasks::model::{AgentTaskSubmitRequest, WorkspaceMode};
        use crate::core::agent_tokens::{AgentPrincipal, AgentTaskInboxMode, AgentTokenScopes};
        use crate::core::cli_runner::TargetWorker;

        let base = std::env::temp_dir().join(format!("muselink-mcp-wb-{}", token::generate()));
        let home = base.join("home");
        let root_dir = base.join("workspace");
        let proj = root_dir.join("repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([("work".to_owned(), root_dir)]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (access, _) = AccessRuntime::open(&profile);
        access.save_and_reconcile(policy, true, || {}).unwrap();
        let rt = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            access,
        );
        let principal = AgentPrincipal {
            token_id: "tok_wb_i75".to_owned(),
            muse_name: Some("Muse".to_owned()),
            previous_muse_name: None,
            note: String::new(),
            token_hint: "mfa_wb__1234".to_owned(),
            scopes: AgentTokenScopes {
                search: true,
                read: true,
                write: true,
                exec: false,
                agent_tasks: true,
            },
            agent_task_inbox_mode: AgentTaskInboxMode::NotifyDirect,
            agent_task_role: Default::default(),
            require_task_approval: false,
            roots: None,
        };
        let mcp_state = LocalMcpState::open(&home, rt.clone());
        let auth = format!("Bearer {}", mcp_state.token_secret());
        let app = router(mcp_state);

        // 1. WorkBuddy Desktop RemoteMcpClientController sends clientInfo.name = "WorkBuddy Connector".
        let wb_conn_init = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth.clone())
                    .header(header::USER_AGENT, "node")
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "method": "initialize",
                            "params": {
                                "protocolVersion": "2025-03-26",
                                "capabilities": {},
                                "clientInfo": {
                                    "name": "WorkBuddy Connector",
                                    "version": "5.13.2"
                                }
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wb_conn_init.status(), StatusCode::OK);
        assert!(
            rt.connected_mcp_workers()
                .contains(&TargetWorker::Workbuddy),
            "WorkBuddy Connector initialize must expose workbuddy in connected_mcp_workers"
        );

        // 2. CodeBuddy CLI sends clientInfo.name = "codebuddy-code".
        let cb_init = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth.clone())
                    .header(header::USER_AGENT, "node")
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "method": "initialize",
                            "params": {
                                "protocolVersion": "2025-03-26",
                                "capabilities": {},
                                "clientInfo": {
                                    "name": "codebuddy-code",
                                    "version": "1.0.0"
                                }
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cb_init.status(), StatusCode::OK);
        assert!(
            rt.connected_mcp_workers()
                .contains(&TargetWorker::Codebuddy),
            "codebuddy-code initialize must expose codebuddy in connected_mcp_workers"
        );

        // 3. WorkBuddy Agent Runtime (OverriddenUnderlyingMCPServerStreamableHttp) sends its mcp.json
        // server key ("muselink") as clientInfo.name, then passes worker_kind="workbuddy" on tool calls.
        let (_, task) = rt
            .submit_task(
                &principal,
                serde_json::from_value::<AgentTaskSubmitRequest>(json!({
                    "title": "WorkBuddy real handshake test",
                    "goal": "Verify targeted claim from WorkBuddy runtime",
                    "root": "work",
                    "cwd": "repo",
                    "target_worker": "workbuddy",
                    "acceptance_criteria": ["Claimed by workbuddy"],
                    "out_of_scope": ["Other workers"],
                    "require_plan_review": false,
                    "workspace_mode": "inplace",
                    "idempotency_key": "wb-real-handshake-1"
                }))
                .unwrap(),
                "local",
            )
            .unwrap();
        let rt_init = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth.clone())
                    .header(header::USER_AGENT, "node")
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "id": 3,
                            "method": "initialize",
                            "params": {
                                "protocolVersion": "2025-03-26",
                                "capabilities": {},
                                "clientInfo": {
                                    "name": "muselink",
                                    "version": "1.0.0"
                                }
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rt_init.status(), StatusCode::OK);
        let rt_sid = rt_init
            .headers()
            .get(MCP_SESSION_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();

        // A wrong worker_kind ("claude") must be rejected on the workbuddy-targeted task.
        let wrong_claim = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth.clone())
                    .header(header::USER_AGENT, "node")
                    .header(MCP_SESSION_HEADER, rt_sid.clone())
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "id": 4,
                            "method": "tools/call",
                            "params": {
                                "name": "muselink_claim_task",
                                "arguments": {
                                    "task_id": task.task_id,
                                    "worker_id": "claude-1",
                                    "worker_kind": "claude"
                                }
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let wrong_body: Value = serde_json::from_slice(
            &axum::body::to_bytes(wrong_claim.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(wrong_body["result"]["isError"], json!(true));

        // WorkBuddy passing worker_kind="workbuddy" on the same "muselink" runtime session succeeds.
        let ok_claim = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth)
                    .header(header::USER_AGENT, "node")
                    .header(MCP_SESSION_HEADER, rt_sid)
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "id": 5,
                            "method": "tools/call",
                            "params": {
                                "name": "muselink_claim_task",
                                "arguments": {
                                    "task_id": task.task_id,
                                    "worker_id": "workbuddy-1",
                                    "worker_kind": "workbuddy"
                                }
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let ok_body: Value = serde_json::from_slice(
            &axum::body::to_bytes(ok_claim.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(ok_body["result"]["isError"], json!(false));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn phase6_streamable_http_get_405_preserves_session_brand_and_conflict_guard() {
        use crate::core::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::core::agent_tasks::model::{AgentTaskSubmitRequest, WorkspaceMode};
        use crate::core::agent_tokens::{AgentPrincipal, AgentTaskInboxMode, AgentTokenScopes};
        use crate::core::cli_runner::TargetWorker;

        let base = std::env::temp_dir().join(format!("muselink-mcp-get405-{}", token::generate()));
        let home = base.join("home");
        let root_dir = base.join("workspace");
        let proj = root_dir.join("repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([("work".to_owned(), root_dir)]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (access, _) = AccessRuntime::open(&profile);
        access.save_and_reconcile(policy, true, || {}).unwrap();
        let rt = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            access,
        );
        let principal = AgentPrincipal {
            token_id: "tok_get405".to_owned(),
            muse_name: Some("Muse".to_owned()),
            previous_muse_name: None,
            note: String::new(),
            token_hint: "mfa_g4__1234".to_owned(),
            scopes: AgentTokenScopes {
                search: true,
                read: true,
                write: true,
                exec: false,
                agent_tasks: true,
            },
            agent_task_inbox_mode: AgentTaskInboxMode::NotifyDirect,
            agent_task_role: Default::default(),
            require_task_approval: false,
            roots: None,
        };
        let (_, task) = rt
            .submit_task(
                &principal,
                serde_json::from_value::<AgentTaskSubmitRequest>(json!({
                    "title": "Streamable HTTP GET 405 session survival",
                    "goal": "Ensure GET 405 does not drop session brand or conflict check",
                    "root": "work",
                    "cwd": "repo",
                    "acceptance_criteria": ["Brand preserved after GET 405"],
                    "out_of_scope": ["None"],
                    "require_plan_review": false,
                    "workspace_mode": "inplace",
                    "idempotency_key": "p6-get405-1"
                }))
                .unwrap(),
                "local",
            )
            .unwrap();
        let mcp_state = LocalMcpState::open(&home, rt.clone());
        let auth = format!("Bearer {}", mcp_state.token_secret());
        let app = router(mcp_state);

        // 1. initialize -> 200 OK + Mcp-Session-Id + Workbuddy registered.
        let init_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth.clone())
                    .header(header::USER_AGENT, "node")
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "method": "initialize",
                            "params": {
                                "protocolVersion": "2025-03-26",
                                "capabilities": {},
                                "clientInfo": {
                                    "name": "WorkBuddy Connector",
                                    "version": "5.13.2"
                                }
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(init_resp.status(), StatusCode::OK);
        let sid = init_resp
            .headers()
            .get(MCP_SESSION_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert!(
            rt.connected_mcp_workers()
                .contains(&TargetWorker::Workbuddy)
        );

        // 2. notifications/initialized -> 202 Accepted.
        let notif_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth.clone())
                    .header(header::USER_AGENT, "node")
                    .header(MCP_SESSION_HEADER, sid.clone())
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "method": "notifications/initialized"
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(notif_resp.status(), StatusCode::ACCEPTED);

        // 3. Automatic SDK GET /mcp (SSE probe) -> 405 Method Not Allowed, MUST preserve session & brand.
        let get_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth.clone())
                    .header(header::ACCEPT, "text/event-stream")
                    .header(header::USER_AGENT, "node")
                    .header(MCP_SESSION_HEADER, sid.clone())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(
            get_resp.headers().get(header::ALLOW).unwrap(),
            "POST, DELETE"
        );
        assert!(
            rt.connected_mcp_workers()
                .contains(&TargetWorker::Workbuddy),
            "GET /mcp 405 must NOT evict the active WorkBuddy session from connected_mcp_workers"
        );

        // 4. Subsequent tools/list on same SID succeeds and keeps Workbuddy visible.
        let list_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth.clone())
                    .header(header::USER_AGENT, "node")
                    .header(MCP_SESSION_HEADER, sid.clone())
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "method": "tools/list",
                            "params": {}
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        assert!(
            rt.connected_mcp_workers()
                .contains(&TargetWorker::Workbuddy)
        );

        // 5. Session-level brand conflict guard MUST still fire after GET 405.
        let conflict_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth.clone())
                    .header(header::USER_AGENT, "node")
                    .header(MCP_SESSION_HEADER, sid.clone())
                    .body(Body::from(
                        serde_json::to_vec(&json!({
                            "jsonrpc": "2.0",
                            "id": 3,
                            "method": "tools/call",
                            "params": {
                                "name": "muselink_claim_task",
                                "arguments": {
                                    "task_id": task.task_id,
                                    "worker_id": "spoof-claude",
                                    "worker_kind": "claude"
                                }
                            }
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let conflict_body: Value = serde_json::from_slice(
            &axum::body::to_bytes(conflict_resp.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(conflict_body["result"]["isError"], json!(true));
        assert!(
            conflict_body["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains("conflicts with connected MCP session client"),
            "unexpected conflict body: {conflict_body}"
        );

        // 6. Explicit DELETE /mcp -> 204 No Content removes the session and clears Workbuddy.
        let del_resp = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, auth)
                    .header(header::USER_AGENT, "node")
                    .header(MCP_SESSION_HEADER, sid)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);
        assert!(
            !rt.connected_mcp_workers()
                .contains(&TargetWorker::Workbuddy),
            "explicit DELETE /mcp must remove session and clear WorkBuddy from connected_mcp_workers"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn stage2_m3_mcp_submit_result_forces_self_reported_and_sections_work() {
        let base = std::env::temp_dir().join(format!("muselink-mcp-m3-{}", token::generate()));
        let home = base.join("home");
        let root_dir = base.join("workspace");
        let proj = root_dir.join("demo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&proj).unwrap();

        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([("work".to_owned(), root_dir)]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        let profile = RuntimeProfile {
            kind: ProfileKind::Production,
            onboarding_qa: false,
            home: home.clone(),
        };
        let (access, _) = AccessRuntime::open(&profile);
        access.save_and_reconcile(policy, true, || {}).unwrap();
        let rt = AgentTaskRuntime::new(
            &home,
            true,
            WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            access,
        );
        let mcp_state = LocalMcpState::open(&home, rt.clone());
        let secret = mcp_state.token_secret();
        let app = router(mcp_state);

        // Tool count must remain at baseline 11, with sections schema on muselink_get_task.
        let list_req = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::HOST, "127.0.0.1:18796")
            .header(header::AUTHORIZATION, format!("Bearer {secret}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string(),
            ))
            .unwrap();
        let list_resp = app.clone().oneshot(list_req).await.unwrap();
        let list_val: Value = serde_json::from_slice(
            &axum::body::to_bytes(list_resp.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        let tools = list_val["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 11);
        let get_tool = tools
            .iter()
            .find(|t| t["name"] == "muselink_get_task")
            .unwrap();
        assert!(get_tool["inputSchema"]["properties"]["sections"].is_object());

        let principal = AgentPrincipal {
            token_id: "tok_m3".into(),
            muse_name: Some("Muse".into()),
            previous_muse_name: None,
            note: String::new(),
            token_hint: "mfa_m3".into(),
            scopes: AgentTokenScopes {
                search: true,
                read: true,
                write: true,
                exec: false,
                agent_tasks: true,
            },
            agent_task_inbox_mode: AgentTaskInboxMode::NotifyDirect,
            roots: None,
            ..Default::default()
        };
        let (_, task) = rt
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    target_worker: None,
                    title: "M3 evidence check".into(),
                    goal: "Test source sanitization".into(),
                    root: "work".into(),
                    cwd: "demo".into(),
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    scope_paths: vec![],
                    context_refs: vec![],
                    instructions: None,
                    require_plan_review: false,
                    workspace_mode: Some(WorkspaceMode::Inplace),
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: None,
                    max_revisions: None,
                    idempotency_key: "mcp-m3-1".into(),
                },
                "127.0.0.1",
            )
            .unwrap();

        let call = |id: u64, name: &'static str, args: Value| {
            let app = app.clone();
            let secret = secret.clone();
            async move {
                let req = Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::HOST, "127.0.0.1:18796")
                    .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string(),
                    ))
                    .unwrap();
                let resp = app.oneshot(req).await.unwrap();
                let val: Value = serde_json::from_slice(
                    &axum::body::to_bytes(resp.into_body(), 1024 * 1024)
                        .await
                        .unwrap(),
                )
                .unwrap();
                assert!(!val["result"]["isError"].as_bool().unwrap_or(true), "{val}");
                val["result"]["structuredContent"].clone()
            }
        };

        call(
            2,
            "muselink_claim_task",
            json!({"task_id": task.task_id, "worker_kind": "codex", "worker_id": "mcp-m3-w1"}),
        )
        .await;

        // Untrusted MCP worker tries to forge system_verified / peer_reviewed -> must be forced to self_reported.
        let submitted = call(
            3,
            "muselink_submit_result",
            json!({
                "task_id": task.task_id,
                "worker_id": "mcp-m3-w1",
                "summary": "All done",
                "verification_runs": [{
                    "command": "cargo test",
                    "exit_code": 0,
                    "summary": "ok",
                    "source": "system_verified"
                }],
                "checklist": [{
                    "criterion": "ok",
                    "status": "passed",
                    "evidence": "checked",
                    "source": "peer_reviewed"
                }]
            }),
        )
        .await;
        assert!(submitted["verification_runs"][0].get("source").is_none());
        assert!(submitted["checklist"][0].get("source").is_none());

        // On-demand sections fetch via MCP returns only requested sections.
        let sections = call(
            4,
            "muselink_get_task",
            json!({"task_id": task.task_id, "sections": ["result", "ledger"]}),
        )
        .await;
        assert_eq!(sections["latest_result"]["summary"], "All done");
        assert!(sections.get("failed_attempts").is_some());
        assert!(sections.get("messages").is_none());
        assert!(sections.get("plan").is_none());

        let _ = std::fs::remove_dir_all(&base);
    }
}
