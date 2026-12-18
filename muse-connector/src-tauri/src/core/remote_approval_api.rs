//! 跨设备远程审批 Web 控制台与独立 HTTP API（挂载于 `/approval`）。
//! 安全边界：
//! - 默认关闭：未启用时所有路径统一返回 404；
//! - 凭证完全隔离：拒绝携带 `Authorization` 头的请求，只接受独立 `HttpOnly` 会话 Cookie (`mas_...`)；
//! - 严格 CSRF 与安全响应头：校验 `X-MuseLink-CSRF` + `Sec-Fetch-Site` + `Origin`，禁用内联脚本与 iframe 嵌入；
//! - 仅提供审批、限时免审批、状态观测与 L1 紧急撤销，禁止远程修改本机 `AccessPolicy`。

use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

use super::api::ApiState;
use super::audit::{AuditEntry, now_iso};
use super::exec_policy::RiskTier;
use super::exec_runtime::{ApprovalActor, ApprovalDecision, TimedGrantTier, TimedRevokeTarget};
use super::remote_approval::{
    APPROVAL_COOKIE_NAME, APPROVAL_CSRF_HEADER, AuthenticatedRemoteDevice, PairError,
    PinVerifyError,
};

const INDEX_HTML: &str = include_str!("remote_approval_assets/index.html");
const APP_CSS: &str = include_str!("remote_approval_assets/app.css");
const APP_JS: &str = include_str!("remote_approval_assets/app.js");
const APP_ICON_PNG: &[u8] = include_bytes!("../../icons/128x128.png");

const MAX_JSON_BODY: usize = 8 * 1024;
const DEFAULT_POLL_WAIT_MS: u64 = 20_000;
const MIN_POLL_WAIT_MS: u64 = 500;
const MAX_POLL_WAIT_MS: u64 = 25_000;

const CSP_HEADER: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

pub(crate) fn router(state: ApiState) -> Router {
    Router::new()
        .route("/", get(serve_index))
        .route("/app.css", get(serve_css))
        .route("/app.js", get(serve_js))
        .route("/icon.png", get(serve_icon))
        .route("/api/state", get(api_state))
        .route("/api/poll", get(api_poll))
        .route("/api/pair", post(api_pair))
        .route("/api/device-name", post(api_rename_device))
        .route("/api/logout", post(api_logout))
        .route("/api/approvals/{id}/decide", post(api_decide_approval))
        .route(
            "/api/task-approvals/{id}/decide",
            post(api_decide_task_approval),
        )
        .route("/api/timed-grants", post(api_grant_timed))
        .route("/api/timed-grants/revoke", post(api_revoke_timed))
        .route("/api/sessions/revoke", post(api_revoke_sessions))
        .route("/api/tokens/{id}/disable", post(api_disable_token))
        .fallback(not_found)
        .method_not_allowed_fallback(not_found)
        .with_state(state)
}

fn security_headers(
    builder: axum::http::response::Builder,
    is_html: bool,
) -> axum::http::response::Builder {
    let builder = builder
        .header(header::CACHE_CONTROL, "no-store")
        .header("referrer-policy", "no-referrer")
        .header("x-content-type-options", "nosniff")
        .header("x-frame-options", "DENY");
    if is_html {
        builder.header("content-security-policy", CSP_HEADER)
    } else {
        builder
    }
}

fn json_response(status: StatusCode, body: Value) -> Response {
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    security_headers(
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "application/json; charset=utf-8"),
        false,
    )
    .body(Body::from(bytes))
    .unwrap()
}

fn asset_response(content_type: &'static str, body: &'static str, is_html: bool) -> Response {
    security_headers(
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, content_type),
        is_html,
    )
    .body(Body::from(body))
    .unwrap()
}

fn reject_if_disabled_or_bearer(state: &ApiState, headers: &HeaderMap) -> Result<(), Response> {
    if headers.contains_key(header::AUTHORIZATION) {
        return Err(json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "agent_token_not_allowed", "message": "Authorization bearer tokens are forbidden on /approval"}),
        ));
    }
    let Some(remote) = state.remote_approval() else {
        return Err(json_response(
            StatusCode::NOT_FOUND,
            json!({"error": "not found"}),
        ));
    };
    if !remote.is_enabled() {
        return Err(json_response(
            StatusCode::NOT_FOUND,
            json!({"error": "not found"}),
        ));
    }
    Ok(())
}

fn reject_cross_site(headers: &HeaderMap) -> Result<(), Response> {
    if let Some(sfs) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok())
        && sfs.eq_ignore_ascii_case("cross-site")
    {
        return Err(json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "cross_site_rejected"}),
        ));
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok())
    {
        let origin_host = origin
            .strip_prefix("https://")
            .or_else(|| origin.strip_prefix("http://"))
            .map(|rest| rest.split('/').next().unwrap_or(rest))
            .unwrap_or("");
        if !origin_host.eq_ignore_ascii_case(host) {
            return Err(json_response(
                StatusCode::FORBIDDEN,
                json!({"error": "origin_mismatch"}),
            ));
        }
    }
    Ok(())
}

fn authenticate_request(
    state: &ApiState,
    headers: &HeaderMap,
) -> Result<AuthenticatedRemoteDevice, Response> {
    reject_if_disabled_or_bearer(state, headers)?;
    let remote = state.remote_approval().unwrap();
    let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
    if let Some(device) = remote.authenticate_cookie(cookie) {
        return Ok(device);
    }
    if !remote.allow_unauth_attempt() {
        return Err(json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"error": "rate_limited"}),
        ));
    }
    Err(json_response(
        StatusCode::UNAUTHORIZED,
        json!({"error": "unauthorized"}),
    ))
}

fn authenticate_mutation(
    state: &ApiState,
    headers: &HeaderMap,
) -> Result<AuthenticatedRemoteDevice, Response> {
    reject_cross_site(headers)?;
    let device = authenticate_request(state, headers)?;
    let supplied = headers
        .get(APPROVAL_CSRF_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if supplied.len() != device.csrf_token.len()
        || supplied
            .as_bytes()
            .ct_eq(device.csrf_token.as_bytes())
            .unwrap_u8()
            != 1
    {
        return Err(json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "csrf_invalid"}),
        ));
    }
    Ok(device)
}

fn is_https_request(headers: &HeaderMap) -> bool {
    if headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|p| p.split(',').next())
        .map(str::trim)
        .is_some_and(|p| p.eq_ignore_ascii_case("https"))
    {
        return true;
    }
    if let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
        let host = host.trim();
        // A bracketed IPv6 literal contains colons itself: require a matching
        // closing bracket followed only by an optional `:port`.
        let valid_port = |suffix: &str| {
            suffix.is_empty()
                || suffix
                    .strip_prefix(':')
                    .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        };
        let is_loopback = if let Some(rest) = host.strip_prefix('[') {
            rest.split_once(']')
                .is_some_and(|(addr, tail)| addr == "::1" && valid_port(tail))
        } else {
            let (addr, tail) = match host.find(':') {
                Some(idx) => (&host[..idx], &host[idx..]),
                None => (host, ""),
            };
            (addr == "127.0.0.1" || addr.eq_ignore_ascii_case("localhost")) && valid_port(tail)
        };
        if !is_loopback {
            return true;
        }
    }
    false
}

fn build_session_cookie(secret: &str, secure: bool) -> String {
    if secure {
        format!(
            "{APPROVAL_COOKIE_NAME}={secret}; Path=/approval; HttpOnly; SameSite=Strict; Secure; Max-Age=2592000"
        )
    } else {
        format!(
            "{APPROVAL_COOKIE_NAME}={secret}; Path=/approval; HttpOnly; SameSite=Strict; Max-Age=2592000"
        )
    }
}

fn clear_session_cookie(secure: bool) -> String {
    if secure {
        format!(
            "{APPROVAL_COOKIE_NAME}=; Path=/approval; HttpOnly; SameSite=Strict; Secure; Max-Age=0"
        )
    } else {
        format!("{APPROVAL_COOKIE_NAME}=; Path=/approval; HttpOnly; SameSite=Strict; Max-Age=0")
    }
}

fn record_audit(
    state: &ApiState,
    method: &str,
    endpoint: &str,
    authed: bool,
    path: Option<String>,
    code: u16,
    actor: Option<String>,
) {
    state.audit().record(&AuditEntry {
        ts: now_iso(),
        client: "remote_approval".into(),
        method: method.into(),
        endpoint: Some(endpoint.into()),
        authed,
        root: None,
        path,
        code,
        bytes: None,
        search_backend: None,
        search_ms: None,
        token_id: None,
        token_name: None,
        actor,
        error: if code >= 400 {
            Some(format!("http_{code}"))
        } else {
            None
        },
    });
}

fn build_state_payload(state: &ApiState, auth: Option<&AuthenticatedRemoteDevice>) -> Value {
    let Some(device) = auth else {
        return json!({
            "authenticated": false,
        });
    };

    // Order state captures per ApiState instance (never a global static Mutex)
    // so equal-seq refreshes (expiry, device name, token updates) are monotonic.
    let (revision, seq, remote_snap, host_name, language, exposure, exec_enabled, views, tokens) = {
        let mut rev_guard = state
            .remote_state_revision()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *rev_guard = rev_guard.wrapping_add(1);
        let revision = *rev_guard;
        // Changes during snapshot construction must wake the following poll.
        let seq = state.exec().map_or(0, |exec| exec.event_sequence());
        let remote = state.remote_approval();
        let remote_snap = remote.map(|r| r.snapshot());
        let (host_name, language, exposure, exec_enabled) = match state.controller() {
            Some(ctrl) => (
                ctrl.remote_host_name(),
                ctrl.language_code().to_owned(),
                ctrl.exposure_mode().to_owned(),
                ctrl.exec_enabled(),
            ),
            None => (
                "MuseLink".to_owned(),
                "zh-CN".to_owned(),
                "local".to_owned(),
                state.exec().is_some_and(|e| e.is_enabled()),
            ),
        };
        let views = state.exec().map(|e| e.views()).unwrap_or_else(|| {
            let mut empty = super::exec_runtime::ExecViews::default();
            empty.server_now_ms = chrono::Utc::now().timestamp_millis();
            empty
        });
        let tokens: Vec<Value> = state
            .access()
            .map(|access| {
                access
                    .agent_token_views(exec_enabled)
                    .into_iter()
                    .map(|t| {
                        let display_name = t
                            .muse_name
                            .clone()
                            .filter(|s| !s.is_empty())
                            .or_else(|| (!t.note.is_empty()).then(|| t.note.clone()))
                            .unwrap_or_else(|| t.token_hint.clone());
                        json!({
                            "id": t.id,
                            "display_name": display_name,
                            "note": t.note,
                            "token_hint": t.token_hint,
                            "grant_version": t.grant_version,
                            "enabled": t.enabled,
                            "effective_exec": t.effective_exec,
                            "effective_roots": t.effective_roots,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        (
            revision,
            seq,
            remote_snap,
            host_name,
            language,
            exposure,
            exec_enabled,
            views,
            tokens,
        )
    };

    json!({
        "authenticated": true,
        "device": {
            "id": device.device_id,
            "label": device.label,
        },
        "csrf_token": device.csrf_token,
        "host_name": host_name,
        "language": language,
        "exposure": exposure,
        "exec_enabled": exec_enabled,
        "mode": remote_snap.as_ref().map(|s| s.mode),
        "has_pin": remote_snap.as_ref().is_some_and(|s| s.has_pin),
        "pin_locked_until_ms": remote_snap.as_ref().and_then(|s| s.pin_locked_until_ms),
        "active_clients": remote_snap.as_ref().map_or(0, |s| s.active_clients),
        "seq": seq,
        "run_id": state.exec().map(|exec| &exec.run_id),
        "revision": revision,
        "server_now_ms": views.server_now_ms,
        "pending_approvals": views.pending_approvals,
        "pending_task_approvals": state
            .agent_tasks()
            .map(|t| t.pending_approvals())
            .unwrap_or_default(),
        "awaiting_muse_handoffs": state
            .agent_tasks()
            .map(|t| t.awaiting_muse_handoffs())
            .unwrap_or_default(),
        "recent_muse_results": state
            .agent_tasks()
            .map(|t| t.recent_muse_results())
            .unwrap_or_default(),
        "timed_grants": views.timed_grants,
        "sessions": views.sessions,
        "tokens": tokens,
        "recent_execs": views.recent_execs,
    })
}

async fn read_json_body<T: for<'de> Deserialize<'de>>(body: Body) -> Result<T, Response> {
    let bytes = to_bytes(body, MAX_JSON_BODY).await.map_err(|_| {
        json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({"error": "payload_too_large"}),
        )
    })?;
    serde_json::from_slice(&bytes)
        .map_err(|_| json_response(StatusCode::BAD_REQUEST, json!({"error": "invalid_json"})))
}

async fn serve_index(State(state): State<ApiState>, req: Request) -> Response {
    if let Err(resp) = reject_if_disabled_or_bearer(&state, req.headers()) {
        return resp;
    }
    asset_response("text/html; charset=utf-8", INDEX_HTML, true)
}

async fn serve_css(State(state): State<ApiState>, req: Request) -> Response {
    if let Err(resp) = reject_if_disabled_or_bearer(&state, req.headers()) {
        return resp;
    }
    asset_response("text/css; charset=utf-8", APP_CSS, false)
}

async fn serve_js(State(state): State<ApiState>, req: Request) -> Response {
    if let Err(resp) = reject_if_disabled_or_bearer(&state, req.headers()) {
        return resp;
    }
    asset_response("application/javascript; charset=utf-8", APP_JS, false)
}

async fn serve_icon(State(state): State<ApiState>, req: Request) -> Response {
    if let Err(resp) = reject_if_disabled_or_bearer(&state, req.headers()) {
        return resp;
    }
    security_headers(
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "image/png"),
        false,
    )
    .body(Body::from(APP_ICON_PNG))
    .unwrap()
}

async fn not_found() -> Response {
    json_response(StatusCode::NOT_FOUND, json!({"error": "not found"}))
}

async fn api_state(State(state): State<ApiState>, req: Request) -> Response {
    if let Err(resp) = reject_if_disabled_or_bearer(&state, req.headers()) {
        return resp;
    }
    let remote = state.remote_approval().unwrap();
    let cookie = req
        .headers()
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok());
    let auth = remote.authenticate_cookie(cookie);
    json_response(StatusCode::OK, build_state_payload(&state, auth.as_ref()))
}

fn parse_poll_params(query: Option<&str>) -> (u64, u64) {
    let mut since = 0u64;
    let mut wait_ms = DEFAULT_POLL_WAIT_MS;
    if let Some(q) = query {
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                match k {
                    "since" => {
                        if let Ok(n) = v.parse::<u64>() {
                            since = n;
                        }
                    }
                    "wait_ms" => {
                        if let Ok(n) = v.parse::<u64>() {
                            wait_ms = n.clamp(MIN_POLL_WAIT_MS, MAX_POLL_WAIT_MS);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    (since, wait_ms)
}

// Subscribe before registering presence. Only ignore the single synchronous
// change from our own first connection, never another change in that window.
async fn wait_for_poll_change(
    mut rx: tokio::sync::watch::Receiver<u64>,
    since: u64,
    became_online: bool,
    wait: Duration,
) {
    let baseline = since.wrapping_add(u64::from(became_online));
    if since != 0 && *rx.borrow_and_update() == baseline {
        let _ = tokio::time::timeout(wait, rx.changed()).await;
    }
}

async fn api_poll(State(state): State<ApiState>, req: Request) -> Response {
    let auth = match authenticate_request(&state, req.headers()) {
        Ok(device) => device,
        Err(resp) => return resp,
    };
    let (since, wait_ms) = parse_poll_params(req.uri().query());
    let remote = state.remote_approval().unwrap().clone();
    let subscription = state.exec().map(|exec| exec.subscribe_events());
    let active = remote.register_active_client_with_grace(&auth.device_id);
    if let Some(rx) = subscription {
        wait_for_poll_change(
            rx,
            since,
            active.became_online,
            Duration::from_millis(wait_ms),
        )
        .await;
    }

    if !remote.is_enabled() {
        return json_response(StatusCode::NOT_FOUND, json!({"error": "not found"}));
    }
    if !remote.device_exists(&auth.device_id) {
        return json_response(StatusCode::UNAUTHORIZED, json!({"error": "device_revoked"}));
    }
    json_response(StatusCode::OK, build_state_payload(&state, Some(&auth)))
}

#[derive(Deserialize)]
struct PairRequest {
    code: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    platform: Option<String>,
}

async fn api_pair(State(state): State<ApiState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    if let Err(resp) = reject_if_disabled_or_bearer(&state, &parts.headers) {
        return resp;
    }
    if let Err(resp) = reject_cross_site(&parts.headers) {
        return resp;
    }
    let remote = state.remote_approval().unwrap();
    if !remote.allow_unauth_attempt() {
        record_audit(&state, "POST", "/approval/api/pair", false, None, 429, None);
        return json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"error": "rate_limited"}),
        );
    }
    let payload: PairRequest = match read_json_body(body).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let secure = is_https_request(&parts.headers);
    let audit = state.audit();
    match remote.redeem_pairing_code(
        &payload.code,
        payload.label.as_deref(),
        payload.platform.as_deref(),
        |secret| {
            audit.protect_secret(secret);
        },
    ) {
        Ok((device, session_secret)) => {
            let actor = format!("remote_web:{}:{}", device.device_id, device.label);
            record_audit(
                &state,
                "POST",
                "/approval/api/pair",
                true,
                Some(format!("paired {}", device.label)),
                200,
                Some(actor),
            );
            let mut resp =
                json_response(StatusCode::OK, build_state_payload(&state, Some(&device)));
            if let Ok(val) = HeaderValue::from_str(&build_session_cookie(&session_secret, secure)) {
                resp.headers_mut().append(header::SET_COOKIE, val);
            }
            resp
        }
        Err(PairError::Disabled) => {
            json_response(StatusCode::NOT_FOUND, json!({"error": "not found"}))
        }
        Err(PairError::Locked(retry_after_sec)) => {
            record_audit(
                &state,
                "POST",
                "/approval/api/pair",
                false,
                Some(format!("pairing_locked:{retry_after_sec}s")),
                429,
                None,
            );
            json_response(
                StatusCode::TOO_MANY_REQUESTS,
                json!({
                    "error": "pairing_locked",
                    "retry_after_sec": retry_after_sec,
                }),
            )
        }
        Err(PairError::InvalidCode) => {
            record_audit(
                &state,
                "POST",
                "/approval/api/pair",
                false,
                Some("invalid_code".into()),
                401,
                None,
            );
            json_response(StatusCode::UNAUTHORIZED, json!({"error": "invalid_code"}))
        }
        Err(PairError::DeviceLimit) => {
            json_response(StatusCode::CONFLICT, json!({"error": "device_limit"}))
        }
        Err(PairError::SaveFailed) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "save_failed"}),
        ),
    }
}

#[derive(Deserialize)]
struct RenameDeviceRequest {
    label: String,
}

async fn api_rename_device(State(state): State<ApiState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let mut device = match authenticate_mutation(&state, &parts.headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let payload: RenameDeviceRequest = match read_json_body(body).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let remote = state.remote_approval().unwrap();
    match remote.rename_device_from_client(&device.device_id, &payload.label) {
        Ok(next_label) => {
            device.label = next_label;
            json_response(
                StatusCode::OK,
                json!({"ok": true, "state": build_state_payload(&state, Some(&device))}),
            )
        }
        Err(msg) => json_response(StatusCode::BAD_REQUEST, json!({"error": msg})),
    }
}

async fn api_logout(State(state): State<ApiState>, req: Request) -> Response {
    let (parts, _) = req.into_parts();
    let device = match authenticate_mutation(&state, &parts.headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let remote = state.remote_approval().unwrap();
    // If the session cannot be removed from disk it is still valid. Report
    // that instead of clearing the cookie and claiming the sign-out worked.
    if remote.revoke_device(&device.device_id).is_err() {
        record_audit(
            &state,
            "POST",
            "/approval/api/logout",
            true,
            Some(format!("logout_failed {}", device.label)),
            500,
            Some(format!("remote_web:{}:{}", device.device_id, device.label)),
        );
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "save_failed"}),
        );
    }
    remote.mark_device_offline(&device.device_id);
    record_audit(
        &state,
        "POST",
        "/approval/api/logout",
        true,
        Some(format!("logout {}", device.label)),
        200,
        Some(format!("remote_web:{}:{}", device.device_id, device.label)),
    );
    let secure = is_https_request(&parts.headers);
    let mut resp = json_response(StatusCode::OK, json!({"ok": true}));
    if let Ok(val) = HeaderValue::from_str(&clear_session_cookie(secure)) {
        resp.headers_mut().append(header::SET_COOKIE, val);
    }
    resp
}

#[derive(Deserialize)]
struct DecideRequest {
    decision: String,
    #[serde(default)]
    pin: Option<String>,
}

fn pin_error_response(err: PinVerifyError) -> Response {
    match err {
        PinVerifyError::Missing => {
            json_response(StatusCode::FORBIDDEN, json!({"error": "pin_required"}))
        }
        PinVerifyError::Invalid => {
            json_response(StatusCode::FORBIDDEN, json!({"error": "pin_invalid"}))
        }
        PinVerifyError::Locked => json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"error": "pin_locked"}),
        ),
    }
}

async fn api_decide_approval(
    State(state): State<ApiState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let device = match authenticate_mutation(&state, &parts.headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let payload: DecideRequest = match read_json_body(body).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let decision = match payload.decision.as_str() {
        "deny" => ApprovalDecision::Deny,
        "allow_once" => ApprovalDecision::AllowOnce,
        "allow_session" => ApprovalDecision::AllowSession,
        _ => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "error": "invalid_decision",
                    "allowed": ["deny", "allow_once", "allow_session"],
                }),
            );
        }
    };
    let Some(exec) = state.exec() else {
        return json_response(StatusCode::NOT_FOUND, json!({"error": "exec_unavailable"}));
    };
    let remote = state.remote_approval().unwrap();
    let actor_label = format!("remote_web:{}:{}", device.device_id, device.label);

    if decision != ApprovalDecision::Deny {
        let Some((risk, sandboxed)) = exec.approval_risk(&id) else {
            record_audit(
                &state,
                "POST",
                "/approval/api/approvals/decide",
                true,
                Some(format!("rejected:{id}")),
                404,
                Some(actor_label),
            );
            return json_response(
                StatusCode::NOT_FOUND,
                json!({"error": "approval_not_found"}),
            );
        };
        if (risk == RiskTier::Always || !sandboxed) && remote.has_pin() {
            if let Err(err) = remote.verify_pin_if_configured(payload.pin.as_deref()) {
                record_audit(
                    &state,
                    "POST",
                    "/approval/api/approvals/decide",
                    true,
                    Some(format!("pin_failed:{id}")),
                    if err == PinVerifyError::Locked {
                        429
                    } else {
                        403
                    },
                    Some(actor_label),
                );
                return pin_error_response(err);
            }
        }
    }

    let actor = ApprovalActor::RemoteWeb {
        device_id: device.device_id.clone(),
        label: device.label.clone(),
    };
    let resolved = match exec.resolve_approval_by(&id, decision, actor) {
        Ok(v) => v,
        Err(msg) => {
            return json_response(StatusCode::TOO_MANY_REQUESTS, json!({"error": msg}));
        }
    };
    if !resolved {
        record_audit(
            &state,
            "POST",
            "/approval/api/approvals/decide",
            true,
            Some(format!("rejected:{id}")),
            404,
            Some(actor_label),
        );
        return json_response(
            StatusCode::NOT_FOUND,
            json!({"error": "approval_not_found"}),
        );
    }
    record_audit(
        &state,
        "POST",
        "/approval/api/approvals/decide",
        true,
        Some(format!("{id}:{decision:?}")),
        200,
        Some(actor_label),
    );
    json_response(
        StatusCode::OK,
        json!({"ok": true, "state": build_state_payload(&state, Some(&device))}),
    )
}

async fn api_decide_task_approval(
    State(state): State<ApiState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let device = match authenticate_mutation(&state, &parts.headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let payload: DecideRequest = match read_json_body(body).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let approve = match payload.decision.as_str() {
        "approve" | "allow" | "allow_once" => true,
        "deny" | "reject" => false,
        _ => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "error": "invalid_decision",
                    "allowed": ["approve", "deny"],
                }),
            );
        }
    };
    let Some(tasks) = state.agent_tasks() else {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({"error": "agent_tasks_unavailable"}),
        );
    };
    let remote = state.remote_approval().unwrap();
    let actor_label = format!("remote_web:{}:{}", device.device_id, device.label);
    if approve && remote.has_pin() {
        if let Err(err) = remote.verify_pin_if_configured(payload.pin.as_deref()) {
            record_audit(
                &state,
                "POST",
                "/approval/api/task-approvals/decide",
                true,
                Some(format!("pin_failed:{id}")),
                if err == PinVerifyError::Locked {
                    429
                } else {
                    403
                },
                Some(actor_label),
            );
            return pin_error_response(err);
        }
    }
    match tasks.decide_approval(&id, approve, &actor_label, None) {
        Ok(_) => {
            record_audit(
                &state,
                "POST",
                "/approval/api/task-approvals/decide",
                true,
                Some(format!("{id}:approve={approve}")),
                200,
                Some(actor_label),
            );
            json_response(
                StatusCode::OK,
                json!({"ok": true, "state": build_state_payload(&state, Some(&device))}),
            )
        }
        Err(err) => {
            record_audit(
                &state,
                "POST",
                "/approval/api/task-approvals/decide",
                true,
                Some(format!("rejected:{id}")),
                404,
                Some(actor_label),
            );
            json_response(
                StatusCode::NOT_FOUND,
                json!({
                    "error": err.message(),
                    "state": build_state_payload(&state, Some(&device)),
                }),
            )
        }
    }
}

#[derive(Deserialize)]
struct TimedGrantRequest {
    expected: Option<super::exec_runtime::GrantExpectation>,
    #[serde(default)]
    token_id: Option<String>,
    #[serde(default)]
    token_ids: Vec<String>,
    tier: TimedGrantTier,
    duration_sec: u64,
    #[serde(default)]
    confirmed: bool,
    #[serde(default)]
    pin: Option<String>,
}

async fn api_grant_timed(State(state): State<ApiState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let device = match authenticate_mutation(&state, &parts.headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let payload: TimedGrantRequest = match read_json_body(body).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    if !payload.confirmed {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "confirmation_required"}),
        );
    }
    let mut token_ids: Vec<String> = payload
        .token_ids
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    if token_ids.is_empty()
        && let Some(tid) = payload.token_id.as_deref().map(str::trim)
        && !tid.is_empty()
    {
        token_ids.push(tid.to_owned());
    }
    if token_ids.is_empty() {
        return json_response(StatusCode::BAD_REQUEST, json!({"error": "token_required"}));
    }
    if !payload.tier.valid_duration(payload.duration_sec) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "invalid_duration"}),
        );
    }
    let Some(exec) = state.exec() else {
        return json_response(StatusCode::FORBIDDEN, json!({"error": "exec_disabled"}));
    };
    if !exec.is_enabled() {
        return json_response(StatusCode::FORBIDDEN, json!({"error": "exec_disabled"}));
    }
    let remote = state.remote_approval().unwrap();
    let actor_label = format!("remote_web:{}:{}", device.device_id, device.label);
    if payload.tier.requires_remote_pin(payload.duration_sec) && remote.has_pin() {
        if let Err(err) = remote.verify_pin_if_configured(payload.pin.as_deref()) {
            let tag = if payload.tier == TimedGrantTier::Full {
                "pin_failed:timed_full"
            } else {
                "pin_failed:timed_sandbox_long"
            };
            record_audit(
                &state,
                "POST",
                "/approval/api/timed-grants",
                true,
                Some(tag.into()),
                if err == PinVerifyError::Locked {
                    429
                } else {
                    403
                },
                Some(actor_label),
            );
            return pin_error_response(err);
        }
    }

    let Some(expected) = payload.expected.as_ref() else {
        return json_response(
            StatusCode::CONFLICT,
            json!({"error": super::exec_runtime::ERR_GRANT_CHANGED}),
        );
    };
    let actor = ApprovalActor::RemoteWeb {
        device_id: device.device_id.clone(),
        label: device.label.clone(),
    };
    match exec.grant_timed_auto_approve_batch(
        &token_ids,
        payload.tier,
        payload.duration_sec,
        actor,
        expected,
    ) {
        Ok(views) => {
            let joined_ids: Vec<&str> = views.iter().map(|v| v.token_id.as_str()).collect();
            record_audit(
                &state,
                "POST",
                "/approval/api/timed-grants",
                true,
                Some(format!(
                    "timed_grant:{}:{}:{}s",
                    joined_ids.join(","),
                    payload.tier.as_str(),
                    payload.duration_sec
                )),
                200,
                Some(actor_label),
            );
            json_response(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "grant": views.first(),
                    "grants": views,
                    "state": build_state_payload(&state, Some(&device)),
                }),
            )
        }
        Err(msg) if msg == super::exec_runtime::ERR_GRANT_CHANGED => {
            json_response(StatusCode::CONFLICT, json!({"error": msg}))
        }
        Err(msg) => json_response(StatusCode::BAD_REQUEST, json!({"error": msg})),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeTimedRequest {
    grant_ids: Vec<String>,
    #[serde(default = "default_true")]
    abort_running: bool,
    #[serde(default)]
    clear_sessions: bool,
}

fn default_true() -> bool {
    true
}

async fn api_revoke_timed(State(state): State<ApiState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let device = match authenticate_mutation(&state, &parts.headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let payload: RevokeTimedRequest = match read_json_body(body).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let Some(exec) = state.exec() else {
        return json_response(StatusCode::FORBIDDEN, json!({"error": "exec_disabled"}));
    };
    let actor_label = format!("remote_web:{}:{}", device.device_id, device.label);
    let actor = ApprovalActor::RemoteWeb {
        device_id: device.device_id.clone(),
        label: device.label.clone(),
    };
    let outcome = exec.revoke_timed_grants(
        TimedRevokeTarget::Selected(&payload.grant_ids),
        payload.abort_running,
        payload.clear_sessions,
        actor,
    );
    let skipped = outcome.skipped_grants;
    let target_desc = if payload.grant_ids.is_empty() {
        "none".to_owned()
    } else {
        payload
            .grant_ids
            .iter()
            .map(|id| id.trim())
            .filter(|id| !id.is_empty())
            .take(32)
            .collect::<Vec<_>>()
            .join(",")
    };
    record_audit(
        &state,
        "POST",
        "/approval/api/timed-grants/revoke",
        true,
        Some(format!(
            "revoke_timed:grants={target_desc}:skipped={skipped}:abort={}:clear_sessions={}:revoked={}:aborted={}",
            payload.abort_running,
            payload.clear_sessions,
            outcome.revoked_grants,
            outcome.aborted_jobs,
        )),
        200,
        Some(actor_label),
    );
    json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "outcome": outcome,
            "state": build_state_payload(&state, Some(&device)),
        }),
    )
}

#[derive(Deserialize, Default)]
struct RevokeSessionsRequest {
    #[serde(default)]
    token_id: Option<String>,
    #[serde(default)]
    workspace_path: Option<String>,
}

async fn api_revoke_sessions(State(state): State<ApiState>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let device = match authenticate_mutation(&state, &parts.headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let payload: RevokeSessionsRequest = to_bytes(body, MAX_JSON_BODY)
        .await
        .ok()
        .filter(|b| !b.is_empty())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let audit_detail = if let (Some(tid), Some(ws)) = (
        payload.token_id.as_deref().filter(|s| !s.is_empty()),
        payload.workspace_path.as_deref().filter(|s| !s.is_empty()),
    ) {
        if let Some(exec) = state.exec() {
            exec.revoke_session(tid, ws);
        }
        format!("revoke_session:{tid}")
    } else {
        if let Some(exec) = state.exec() {
            exec.revoke_sessions();
        }
        "revoke_all_sessions".into()
    };
    let actor_label = format!("remote_web:{}:{}", device.device_id, device.label);
    record_audit(
        &state,
        "POST",
        "/approval/api/sessions/revoke",
        true,
        Some(audit_detail),
        200,
        Some(actor_label),
    );
    json_response(
        StatusCode::OK,
        json!({"ok": true, "state": build_state_payload(&state, Some(&device))}),
    )
}

async fn api_disable_token(
    State(state): State<ApiState>,
    AxumPath(token_id): AxumPath<String>,
    req: Request,
) -> Response {
    let (parts, _) = req.into_parts();
    let device = match authenticate_mutation(&state, &parts.headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let actor_label = format!("remote_web:{}:{}", device.device_id, device.label);
    let result = if let Some(ctrl) = state.controller() {
        ctrl.disable_agent_token_emergency(&token_id, &actor_label)
    } else if let Some(access) = state.access() {
        let exec = state.exec().cloned();
        let tid = token_id.clone();
        match access.disable_agent_token_and_reconcile(&token_id, move || {
            if let Some(exec) = exec {
                exec.abort_token(
                    &tid,
                    &crate::profile::msg(
                        "Muse 专用令牌已被远程紧急停用",
                        "The Muse token was emergency-disabled remotely",
                        "Muse 専用トークンがリモートから緊急無効化されました",
                        "Muse 전용 토큰이 원격으로 긴급 비활성화되었습니다",
                    ),
                );
            }
        }) {
            Ok(Some(_)) => Ok(true),
            Ok(None) => Ok(false),
            Err(e) => Err(e),
        }
    } else {
        Err("access_unavailable".into())
    };
    match result {
        Ok(changed) => {
            record_audit(
                &state,
                "POST",
                "/approval/api/tokens/disable",
                true,
                Some(format!("disable_token:{token_id}:changed={changed}")),
                200,
                Some(actor_label),
            );
            json_response(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "changed": changed,
                    "state": build_state_payload(&state, Some(&device)),
                }),
            )
        }
        Err(msg) => json_response(StatusCode::NOT_FOUND, json!({"error": msg})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn poll_catches_changes_on_either_side_of_presence_registration() {
        for online_event in [false, true] {
            let (tx, rx) = tokio::sync::watch::channel(41_u64);
            tx.send_modify(|n| *n += 1);
            if online_event {
                tx.send_modify(|n| *n += 1);
            }
            tokio::time::timeout(
                Duration::from_millis(200),
                wait_for_poll_change(rx, 41, online_event, Duration::from_secs(10)),
            )
            .await
            .unwrap();
        }
        let (tx, rx) = tokio::sync::watch::channel(41_u64);
        tx.send_modify(|n| *n += 1);
        let waiting = wait_for_poll_change(rx, 41, true, Duration::from_secs(10));
        tokio::pin!(waiting);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), &mut waiting)
                .await
                .is_err()
        );
        tx.send_modify(|n| *n += 1);
        tokio::time::timeout(Duration::from_millis(200), waiting)
            .await
            .unwrap();
    }

    #[test]
    fn timed_duration_rejects_non_integer_json() {
        for invalid in [json!(null), json!(""), json!(" "), json!(-1), json!(1.5)] {
            assert!(
                serde_json::from_value::<TimedGrantRequest>(json!({
                    "tier":"sandbox", "duration_sec":invalid
                }))
                .is_err()
            );
        }
    }

    fn headers_with(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, val) in pairs {
            map.insert(
                header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(val).unwrap(),
            );
        }
        map
    }

    #[test]
    fn is_https_request_distinguishes_loopback_from_remote_and_malformed_hosts() {
        for loopback in [
            "127.0.0.1",
            "127.0.0.1:18790",
            "localhost",
            "LOCALHOST:18790",
            "[::1]",
            "[::1]:18790",
        ] {
            assert!(
                !is_https_request(&headers_with(&[("host", loopback)])),
                "expected loopback host {loopback:?} to allow non-Secure cookie"
            );
        }

        for remote_or_malformed in [
            "[::1]evil.com",
            "[::1]:abc",
            "[::1]:",
            "[::1",
            "localhost:abc",
            "127.0.0.1.evil.com",
            "example.ts.net",
            "example.ts.net:443",
        ] {
            assert!(
                is_https_request(&headers_with(&[("host", remote_or_malformed)])),
                "expected host {remote_or_malformed:?} to require Secure cookie"
            );
        }

        assert!(is_https_request(&headers_with(&[
            ("host", "127.0.0.1:18790"),
            ("x-forwarded-proto", "https"),
        ])));
        assert!(is_https_request(&headers_with(&[
            ("host", "[::1]:18790"),
            ("x-forwarded-proto", "https, http"),
        ])));
    }
}
