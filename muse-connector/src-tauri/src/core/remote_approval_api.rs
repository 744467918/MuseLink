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

use super::agent_tasks::{AgentTaskReplyRequest, TaskError, model::AgentTaskReplyAction};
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
        .route(
            "/api/task-reviews/{id}/decide",
            post(api_decide_task_review),
        )
        .route(
            "/api/scheduled-grants/{id}/skip-next",
            post(api_schedule_skip),
        )
        .route("/api/scheduled-grants/{id}/pause", post(api_schedule_pause))
        .route(
            "/api/scheduled-grants/{id}/resume",
            post(api_schedule_resume),
        )
        .route(
            "/api/scheduled-grants/emergency-stop",
            post(api_schedule_stop),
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
    let (
        revision,
        seq,
        remote_snap,
        host_name,
        language,
        exposure,
        exposure_channel,
        exec_enabled,
        views,
        scheduled,
        tokens,
    ) = {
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
        let (host_name, language, exposure, exposure_channel, exec_enabled) =
            match state.controller() {
                Some(ctrl) => {
                    let (exposure, exposure_channel) = ctrl.exposure_info();
                    (
                        ctrl.remote_host_name(),
                        ctrl.language_code().to_owned(),
                        exposure.to_owned(),
                        exposure_channel.to_owned(),
                        ctrl.exec_enabled(),
                    )
                }
                None => (
                    "MuseLink".to_owned(),
                    "zh-CN".to_owned(),
                    "local".to_owned(),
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
            exposure_channel,
            exec_enabled,
            views,
            state
                .exec()
                .and_then(|e| e.scheduled_grants())
                .map(|rt| rt.snapshot())
                .unwrap_or_default(),
            tokens,
        )
    };

    let (pending_task_approvals, awaiting_muse_handoffs, recent_muse_results) = state
        .agent_tasks()
        .map(|t| t.remote_approval_views())
        .unwrap_or_default();
    let pending_task_reviews = state
        .agent_tasks()
        .map(|t| t.remote_review_views())
        .unwrap_or_default();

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
        "exposure_channel": exposure_channel,
        "exec_enabled": exec_enabled,
        "mode": remote_snap.as_ref().map(|s| s.mode),
        "has_pin": remote_snap.as_ref().is_some_and(|s| s.has_pin),
        "pin_locked_until_ms": remote_snap.as_ref().and_then(|s| s.pin_locked_until_ms),
        "active_clients": remote_snap.as_ref().map_or(0, |s| s.active_clients),
        "seq": seq,
        "run_id": state.exec().map(|exec| &exec.run_id),
        "revision": revision,
        "server_now_ms": views.server_now_ms,
        "host_utc_offset_min": chrono::Local::now().offset().local_minus_utc() / 60,
        "pending_approvals": views.pending_approvals,
        "pending_task_approvals": pending_task_approvals,
        "pending_task_reviews": pending_task_reviews,
        "awaiting_muse_handoffs": awaiting_muse_handoffs,
        "recent_muse_results": recent_muse_results,
        "timed_grants": views.timed_grants,
        "scheduled_grants": scheduled.rules,
        "scheduled_grants_tampered": scheduled.tampered_alert,
        "upcoming_alerts": scheduled.upcoming_alerts,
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

fn task_approval_error(err: &TaskError) -> (StatusCode, &'static str) {
    match err {
        TaskError::NotFound => (StatusCode::NOT_FOUND, "task_not_found"),
        TaskError::Disabled => (StatusCode::NOT_FOUND, "agent_tasks_unavailable"),
        TaskError::Conflict(msg) => (
            StatusCode::CONFLICT,
            if msg.contains("not awaiting approval") {
                "task_not_awaiting_approval"
            } else if msg.contains("being deleted") {
                "task_being_deleted"
            } else if msg.contains("expired") {
                "task_approval_expired"
            } else if msg.contains("disabled") {
                "agent_tasks_unavailable"
            } else if msg.contains("review version changed") {
                "review_version_changed"
            } else if msg.contains("archived") {
                "task_or_space_archived"
            } else {
                "task_approval_conflict"
            },
        ),
        TaskError::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
        TaskError::Forbidden(_) => (StatusCode::FORBIDDEN, "forbidden"),
        TaskError::Busy(_) => (StatusCode::SERVICE_UNAVAILABLE, "task_busy"),
        TaskError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
    }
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
            let (status, code) = task_approval_error(&err);
            record_audit(
                &state,
                "POST",
                "/approval/api/task-approvals/decide",
                true,
                Some(format!("rejected:{id}")),
                status.as_u16(),
                Some(actor_label),
            );
            json_response(
                status,
                json!({
                    "error": code,
                    "state": build_state_payload(&state, Some(&device)),
                }),
            )
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskReviewDecideRequest {
    action: String,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    pin: Option<String>,
    #[serde(default)]
    expected_review_seq: Option<u64>,
}

async fn api_decide_task_review(
    State(state): State<ApiState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let device = match authenticate_mutation(&state, &parts.headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let payload: TaskReviewDecideRequest = match read_json_body(body).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let action = match payload.action.as_str() {
        "approve_plan" => AgentTaskReplyAction::ApprovePlan,
        "reject_plan" => AgentTaskReplyAction::RejectPlan,
        "accept" => AgentTaskReplyAction::Accept,
        "request_revision" => AgentTaskReplyAction::RequestRevision,
        _ => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "error": "invalid_action",
                    "allowed": ["approve_plan", "reject_plan", "accept", "request_revision"],
                }),
            );
        }
    };
    let Some(expected_review_seq) = payload.expected_review_seq else {
        return json_response(
            StatusCode::CONFLICT,
            json!({
                "error": "review_version_required",
                "state": build_state_payload(&state, Some(&device)),
            }),
        );
    };
    let Some(tasks) = state.agent_tasks() else {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({"error": "agent_tasks_unavailable"}),
        );
    };
    let remote = state.remote_approval().unwrap();
    let actor_label = format!("remote_web:{}:{}", device.device_id, device.label);
    // All four review decisions (including reject_plan/request_revision which can trigger managed auto-continue)
    // require PIN verification whenever a remote approval PIN is configured.
    if remote.has_pin()
        && let Err(err) = remote.verify_pin_if_configured(payload.pin.as_deref())
    {
        record_audit(
            &state,
            "POST",
            "/approval/api/task-reviews/decide",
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
    let reply_req = AgentTaskReplyRequest {
        action,
        message: payload
            .message
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        expected_review_seq: Some(expected_review_seq),
        ..Default::default()
    };
    match tasks.reply_task(None, &actor_label, &id, reply_req) {
        Ok(_) => {
            record_audit(
                &state,
                "POST",
                "/approval/api/task-reviews/decide",
                true,
                Some(format!("{id}:action={}", payload.action)),
                200,
                Some(actor_label),
            );
            json_response(
                StatusCode::OK,
                json!({"ok": true, "state": build_state_payload(&state, Some(&device))}),
            )
        }
        Err(err) => {
            let (status, code) = task_approval_error(&err);
            record_audit(
                &state,
                "POST",
                "/approval/api/task-reviews/decide",
                true,
                Some(format!("rejected:{id}")),
                status.as_u16(),
                Some(actor_label),
            );
            json_response(
                status,
                json!({
                    "error": code,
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

// Only loss-of-authority operations are representable on this surface.
enum ScheduleStop {
    Skip(String),
    Pause(String),
    All,
}
async fn api_schedule_skip(
    State(state): State<ApiState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    schedule_stop(state, req, ScheduleStop::Skip(id)).await
}
async fn api_schedule_pause(
    State(state): State<ApiState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    schedule_stop(state, req, ScheduleStop::Pause(id)).await
}
async fn api_schedule_resume(
    State(state): State<ApiState>,
    AxumPath(id): AxumPath<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let device = match authenticate_mutation(&state, &parts.headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    #[derive(Default, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ResumePayload {
        #[serde(default)]
        pin: Option<String>,
    }
    let Ok(bytes) = to_bytes(body, MAX_JSON_BODY).await else {
        return json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({"error": "payload_too_large"}),
        );
    };
    let payload = if bytes.is_empty() {
        ResumePayload::default()
    } else if let Ok(p) = serde_json::from_slice::<ResumePayload>(&bytes) {
        p
    } else {
        return json_response(StatusCode::BAD_REQUEST, json!({"error": "invalid_json"}));
    };
    let Some(exec) = state.exec() else {
        return json_response(StatusCode::FORBIDDEN, json!({"error": "exec_disabled"}));
    };
    if !exec.is_enabled() {
        return json_response(StatusCode::FORBIDDEN, json!({"error": "exec_disabled"}));
    }
    let Some(rt) = exec.scheduled_grants() else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": "schedule_unavailable"}),
        );
    };
    let remote = state.remote_approval().unwrap();
    let actor_label = format!("remote_web:{}:{}", device.device_id, device.label);
    let mandatory_pin = rt.rule_tier(&id) == Some(TimedGrantTier::Full);
    let pin_verification = if mandatory_pin && !remote.has_pin() {
        Err(PinVerifyError::Missing)
    } else {
        remote.verify_pin_if_configured(payload.pin.as_deref())
    };
    if let Err(err) = pin_verification {
        record_audit(
            &state,
            "POST",
            "/approval/api/scheduled-grants",
            true,
            Some("pin_failed:schedule_resume".into()),
            if err == PinVerifyError::Locked {
                429
            } else {
                403
            },
            Some(actor_label),
        );
        return pin_error_response(err);
    }
    let (status, response) = match rt.resume_user_paused(id).await {
        Ok(v) => (StatusCode::OK, json!({"ok": true, "rule": v})),
        Err(reason) => (StatusCode::CONFLICT, json!({"error": reason})),
    };
    record_audit(
        &state,
        "POST",
        "/approval/api/scheduled-grants",
        true,
        Some(parts.uri.path().to_owned()),
        status.as_u16(),
        Some(actor_label),
    );
    json_response(status, response)
}
async fn api_schedule_stop(State(state): State<ApiState>, req: Request) -> Response {
    schedule_stop(state, req, ScheduleStop::All).await
}
async fn schedule_stop(state: ApiState, req: Request, action: ScheduleStop) -> Response {
    let (parts, body) = req.into_parts();
    let device = match authenticate_mutation(&state, &parts.headers) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let Some(rt) = state.exec().and_then(|e| e.scheduled_grants()) else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"schedule_unavailable"}),
        );
    };
    let result = match action {
        ScheduleStop::Skip(id) => {
            #[derive(Default, Deserialize)]
            struct SkipPayload {
                #[serde(default)]
                expected_start_at_ms: Option<i64>,
            }
            let Ok(bytes) = to_bytes(body, MAX_JSON_BODY).await else {
                return json_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({"error":"payload_too_large"}),
                );
            };
            let payload = if bytes.is_empty() {
                SkipPayload::default()
            } else if let Ok(p) = serde_json::from_slice::<SkipPayload>(&bytes) {
                p
            } else {
                return json_response(StatusCode::BAD_REQUEST, json!({"error":"invalid_json"}));
            };
            rt.skip_next(id, payload.expected_start_at_ms)
                .await
                .map(|v| json!({"ok":true,"rule":v}))
        }
        ScheduleStop::Pause(id) => rt
            .pause_remote(id)
            .await
            .map(|v| json!({"ok":true,"rule":v})),
        ScheduleStop::All => {
            #[derive(Default, Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Emergency {
                #[serde(default)]
                abort_running: bool,
            }
            let Ok(bytes) = to_bytes(body, MAX_JSON_BODY).await else {
                return json_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({"error":"payload_too_large"}),
                );
            };
            let payload = if bytes.is_empty() {
                Emergency::default()
            } else if let Ok(p) = serde_json::from_slice(&bytes) {
                p
            } else {
                return json_response(StatusCode::BAD_REQUEST, json!({"error":"invalid_json"}));
            };
            rt.emergency_stop(payload.abort_running)
                .await
                .map(|_| json!({"ok":true}))
        }
    };
    let (status, response) = match result {
        Ok(v) => (StatusCode::OK, v),
        Err(reason) => (StatusCode::CONFLICT, json!({"error":reason})),
    };
    record_audit(
        &state,
        "POST",
        "/approval/api/scheduled-grants",
        true,
        Some(parts.uri.path().to_owned()),
        status.as_u16(),
        Some(format!("remote_web:{}:{}", device.device_id, device.label)),
    );
    json_response(status, response)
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
    let mandatory = payload.tier.requires_configured_pin(payload.duration_sec);
    let grant_result = {
        let _pin_gate = mandatory.then(|| exec.remote_pin_gate.lock().unwrap());
        if payload.tier.requires_remote_pin(payload.duration_sec) {
            let verification = if mandatory && !remote.has_pin() {
                Err(PinVerifyError::Missing)
            } else {
                remote.verify_pin_if_configured(payload.pin.as_deref())
            };
            if let Err(err) = verification {
                drop(_pin_gate);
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
        exec.grant_timed_auto_approve_batch(
            &token_ids,
            payload.tier,
            payload.duration_sec,
            actor,
            expected,
        )
    };
    match grant_result {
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
        Err(msg) => {
            let (status, body) = timed_grant_error_response(msg);
            json_response(status, body)
        }
    }
}

fn timed_grant_error_response(msg: String) -> (StatusCode, Value) {
    if msg == super::exec_runtime::ERR_GRANT_CHANGED {
        (StatusCode::CONFLICT, json!({"error": msg}))
    } else if super::exec_runtime::is_full_other_token_active_error(&msg) {
        (
            StatusCode::CONFLICT,
            json!({"error": "full_grant_conflict"}),
        )
    } else if super::exec_runtime::is_full_single_token_error(&msg) {
        (
            StatusCode::BAD_REQUEST,
            json!({"error": "full_single_token_only"}),
        )
    } else {
        (StatusCode::BAD_REQUEST, json!({"error": msg}))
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

    #[test]
    fn v075_task_approval_errors_use_stable_status_and_code() {
        for (err, status, code) in [
            (TaskError::NotFound, 404, "task_not_found"),
            (TaskError::Disabled, 404, "agent_tasks_unavailable"),
            (
                TaskError::Conflict("task is not awaiting approval".into()),
                409,
                "task_not_awaiting_approval",
            ),
            (
                TaskError::Conflict("task is already being deleted".into()),
                409,
                "task_being_deleted",
            ),
            (
                TaskError::Conflict("approval expired".into()),
                409,
                "task_approval_expired",
            ),
            (
                TaskError::Conflict("other conflict".into()),
                409,
                "task_approval_conflict",
            ),
            (TaskError::Invalid("invalid".into()), 400, "invalid_request"),
        ] {
            assert_eq!(
                task_approval_error(&err),
                (StatusCode::from_u16(status).unwrap(), code)
            );
        }
    }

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

    #[test]
    fn task_approval_error_never_leaks_internal_paths_or_raw_messages() {
        let internal = TaskError::Internal(r"failed to write C:\Users\secret\tasks.json".into());
        let (status, code) = task_approval_error(&internal);
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(code, "internal_error");
        assert!(!code.contains("secret"));

        for (err, expected_status, expected_code) in [
            (
                TaskError::Conflict("agent tasks are disabled".into()),
                StatusCode::CONFLICT,
                "agent_tasks_unavailable",
            ),
            (
                TaskError::Conflict("task or space is archived".into()),
                StatusCode::CONFLICT,
                "task_or_space_archived",
            ),
            (
                TaskError::Conflict("task approval expired".into()),
                StatusCode::CONFLICT,
                "task_approval_expired",
            ),
            (
                TaskError::Conflict("some unexpected internal conflict".into()),
                StatusCode::CONFLICT,
                "task_approval_conflict",
            ),
            (
                TaskError::Invalid("bad C:\\path".into()),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                TaskError::Forbidden("denied detail".into()),
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
        ] {
            let (s, c) = task_approval_error(&err);
            assert_eq!(s, expected_status);
            assert_eq!(c, expected_code);
        }
    }

    #[tokio::test]
    async fn c01_timed_grants_distinguish_multi_token_400_from_active_conflict_409() {
        use crate::core::access::{AccessPolicy, GrantScope, ScopeMode};
        use crate::core::access_runtime::AccessRuntime;
        use crate::core::agent_tokens::{AgentTokenDraft, AgentTokenScopes};
        use crate::core::api::{ApiOptions, BridgePaths};
        use crate::core::config::BridgeConfig;
        use crate::core::exec_runtime::ExecRuntime;
        use crate::core::remote_approval::{RemoteApprovalMode, RemoteApprovalRuntime};
        use crate::core::token;
        use crate::profile::{ProfileKind, RuntimeProfile};
        use std::collections::BTreeMap;
        use tower::ServiceExt;

        let base = std::env::temp_dir().join(format!("ml-c01-{}", token::generate()));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let (access, err) = AccessRuntime::open(&RuntimeProfile {
            kind: ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        });
        assert!(err.is_none());
        access
            .save_and_reconcile(
                AccessPolicy {
                    mode: ScopeMode::Folders,
                    roots: BTreeMap::from([("work".into(), work)]),
                    read: GrantScope::Folders,
                    write: GrantScope::Folders,
                    search: GrantScope::Folders,
                    ..Default::default()
                },
                true,
                || {},
            )
            .unwrap();
        let tok_a = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "A".into(),
                    scopes: AgentTokenScopes {
                        read: true,
                        write: true,
                        search: true,
                        exec: true,
                        agent_tasks: false,
                    },
                    ..Default::default()
                },
                true,
                |_| {},
            )
            .unwrap()
            .token
            .id;
        let tok_b = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "B".into(),
                    scopes: AgentTokenScopes {
                        read: true,
                        write: true,
                        search: true,
                        exec: true,
                        agent_tasks: false,
                    },
                    ..Default::default()
                },
                true,
                |_| {},
            )
            .unwrap()
            .token
            .id;
        let exec = ExecRuntime::new(&home, true, access.clone());
        let (remote, remote_err) =
            RemoteApprovalRuntime::open(&home, true, RemoteApprovalMode::RemotePreferred);
        assert!(remote_err.is_none());
        let pair = remote.create_pairing_code("Test Phone").unwrap();
        let (device, cookie_secret) = remote
            .redeem_pairing_code(&pair.code, Some("Test Phone"), Some("Test"), |_| {})
            .unwrap();
        let (state, _rx) = ApiState::new(
            BridgeConfig::default(),
            "legacy_tok".into(),
            BridgePaths {
                config: home.join("config.json"),
                token: home.join("token.txt"),
                audit: home.join("audit.log"),
            },
            ApiOptions::default(),
        );
        state.attach_access(access.clone());
        state.attach_exec(exec.clone());
        state.attach_remote_approval(remote);
        let app = router(state);
        let post_timed = |payload: Value| {
            let app = app.clone();
            let cookie = format!("{APPROVAL_COOKIE_NAME}={cookie_secret}");
            let csrf = device.csrf_token.clone();
            async move {
                app.oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/timed-grants")
                        .header(header::HOST, "127.0.0.1:18790")
                        .header(header::COOKIE, cookie)
                        .header(APPROVAL_CSRF_HEADER, csrf)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                        .unwrap(),
                )
                .await
                .unwrap()
            }
        };
        let views = access.agent_token_views(true);
        let gv_a = views
            .iter()
            .find(|v| v.id == tok_a)
            .unwrap()
            .grant_version
            .clone();
        let gv_b = views
            .iter()
            .find(|v| v.id == tok_b)
            .unwrap()
            .grant_version
            .clone();

        // 1. Multi-token Full request when NO Full grant exists -> 400 full_single_token_only.
        let r_multi = post_timed(json!({
            "token_ids": [tok_a.as_str(), tok_b.as_str()],
            "tier": "full",
            "duration_sec": 3600,
            "confirmed": true,
            "expected": {
                "run_id": exec.run_id,
                "targets": {
                    tok_a.clone(): { "grant_version": gv_a, "grant_id": null },
                    tok_b.clone(): { "grant_version": gv_b, "grant_id": null }
                }
            }
        }))
        .await;
        assert_eq!(r_multi.status(), StatusCode::BAD_REQUEST);
        let b_multi: Value =
            serde_json::from_slice(&to_bytes(r_multi.into_body(), MAX_JSON_BODY).await.unwrap())
                .unwrap();
        assert_eq!(b_multi["error"], "full_single_token_only");

        // 2. Grant Full on token A -> 200 OK.
        let r_a = post_timed(json!({
            "token_ids": [tok_a.as_str()],
            "tier": "full",
            "duration_sec": 3600,
            "confirmed": true,
            "expected": {
                "run_id": exec.run_id,
                "targets": {
                    tok_a.clone(): { "grant_version": gv_a, "grant_id": null }
                }
            }
        }))
        .await;
        assert_eq!(r_a.status(), StatusCode::OK);

        // 3. Single-token Full on token B while A holds Full -> 409 full_grant_conflict.
        let r_b = post_timed(json!({
            "token_ids": [tok_b.as_str()],
            "tier": "full",
            "duration_sec": 3600,
            "confirmed": true,
            "expected": {
                "run_id": exec.run_id,
                "targets": {
                    tok_b.clone(): { "grant_version": gv_b, "grant_id": null }
                }
            }
        }))
        .await;
        assert_eq!(r_b.status(), StatusCode::CONFLICT);
        let b_b: Value =
            serde_json::from_slice(&to_bytes(r_b.into_body(), MAX_JSON_BODY).await.unwrap())
                .unwrap();
        assert_eq!(b_b["error"], "full_grant_conflict");

        drop(exec);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn c01_timed_grant_error_mapping_is_independent_of_active_language() {
        let (single_msgs, conflict_msgs) =
            super::super::exec_runtime::full_grant_error_variants_for_test();
        for msg in single_msgs {
            let (status, body) = timed_grant_error_response(msg.to_owned());
            assert_eq!(status, StatusCode::BAD_REQUEST, "{msg}");
            assert_eq!(body["error"], "full_single_token_only", "{msg}");
        }
        for msg in conflict_msgs {
            let (status, body) = timed_grant_error_response(msg.to_owned());
            assert_eq!(status, StatusCode::CONFLICT, "{msg}");
            assert_eq!(body["error"], "full_grant_conflict", "{msg}");
        }
    }

    #[tokio::test]
    async fn phase3_remote_task_reviews_plan_and_accept_honor_c04_and_pin() {
        use super::super::access::{AccessPolicy, GrantScope, ScopeMode};
        use super::super::access_runtime::AccessRuntime;
        use super::super::agent_tasks::{
            AgentTaskRuntime, AgentTaskSubmitRequest, PlanSubmitInput, ResultSubmitInput,
        };
        use super::super::agent_tokens::{AgentTaskInboxMode, AgentTokenDraft, AgentTokenScopes};
        use super::super::api::{ApiOptions, BridgePaths};
        use super::super::config::BridgeConfig;
        use super::super::remote_approval::{RemoteApprovalMode, RemoteApprovalRuntime};
        use crate::profile::{ProfileKind, RuntimeProfile};
        use tower::ServiceExt;

        let base = std::env::temp_dir().join(format!(
            "muselink-p3-review-{}",
            super::super::token::generate()
        ));
        std::fs::create_dir_all(base.join("work")).unwrap();
        let profile = RuntimeProfile {
            kind: ProfileKind::Development,
            home: base.clone(),
            onboarding_qa: false,
        };
        let (access, err) = AccessRuntime::open(&profile);
        assert!(err.is_none());
        access
            .save_and_reconcile(
                AccessPolicy {
                    mode: ScopeMode::Folders,
                    roots: [("work".into(), base.join("work"))].into(),
                    read: GrantScope::Folders,
                    write: GrantScope::Folders,
                    search: GrantScope::Folders,
                    ..Default::default()
                },
                true,
                || {},
            )
            .unwrap();
        let issued = access
            .create_agent_token(
                AgentTokenDraft {
                    note: "c04-locked".into(),
                    scopes: AgentTokenScopes {
                        search: true,
                        read: true,
                        write: true,
                        exec: false,
                        agent_tasks: true,
                    },
                    agent_task_inbox_mode: AgentTaskInboxMode::NotifyDirect,
                    require_task_approval: true,
                    ..Default::default()
                },
                true,
                |_| {},
            )
            .unwrap();
        let principal = access.principal_by_id(&issued.token.id).unwrap();
        let tasks = AgentTaskRuntime::new(
            &base,
            true,
            super::super::agent_tasks::WorkspaceMode::Inplace,
            AgentTaskInboxMode::NotifyDirect,
            access.clone(),
        );
        let submitted = tasks
            .submit_task(
                &principal,
                AgentTaskSubmitRequest {
                    title: "Remote review target".into(),
                    goal: "Verify plan approval and acceptance on /approval".into(),
                    root: "work".into(),
                    cwd: String::new(),
                    scope_paths: vec![],
                    context_refs: vec![],
                    acceptance_criteria: vec!["ok".into()],
                    out_of_scope: vec!["none".into()],
                    instructions: None,
                    require_plan_review: true,
                    workspace_mode: None,
                    space: None,
                    parent_task_id: None,
                    depends_on: vec![],
                    timeout_sec: None,
                    max_revisions: None,
                    target_worker: None,
                    idempotency_key: "p3-remote-review-key".into(),
                },
                "127.0.0.1",
            )
            .unwrap();
        let task_id = submitted.1.task_id;
        // Token has require_task_approval=true so initial intake enters AwaitingApproval first.
        tasks
            .decide_approval(&task_id, true, "desktop", None)
            .unwrap();
        tasks
            .claim_task(
                &task_id,
                super::super::agent_tasks::WorkerIdentity {
                    worker_kind: "codex".into(),
                    worker_id: "w1".into(),
                    worker_name: None,
                    worker_session_id: None,
                    external_ref: None,
                    identity_verified: false,
                    identity_source: "self_reported".into(),
                },
                None,
            )
            .unwrap();
        tasks
            .submit_plan(
                &task_id,
                "w1",
                PlanSubmitInput {
                    summary: "Plan to edit file".into(),
                    files_to_touch: vec!["src/a.rs".into()],
                    risks: vec!["low".into()],
                },
            )
            .unwrap();

        let (remote, rem_err) =
            RemoteApprovalRuntime::open(&base, true, RemoteApprovalMode::RemotePreferred);
        assert!(rem_err.is_none());
        remote.set_pin("135790").unwrap();
        let pair = remote.create_pairing_code("phone").unwrap();
        let (device, cookie) = remote
            .redeem_pairing_code(&pair.code, Some("phone"), Some("test"), |_| {})
            .unwrap();
        let (state, _rx) = ApiState::new(
            BridgeConfig::default(),
            "legacy".into(),
            BridgePaths {
                config: base.join("config.json"),
                token: base.join("token"),
                audit: base.join("remote.log"),
            },
            ApiOptions::default(),
        );
        state.attach_access(access);
        state.attach_agent_tasks(tasks.clone());
        state.attach_remote_approval(remote);
        let app = router(state);

        let call = |method: &str, path: &str, body: Value| {
            let req = Request::builder()
                .method(method)
                .uri(path)
                .header(header::HOST, "localhost")
                .header(header::ORIGIN, "https://localhost")
                .header(header::COOKIE, format!("{APPROVAL_COOKIE_NAME}={cookie}"))
                .header(APPROVAL_CSRF_HEADER, &device.csrf_token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            app.clone().oneshot(req)
        };

        // 1. /api/state exposes the pending plan review cleanly (with review_seq).
        let r_state = call("GET", "/api/state", json!({})).await.unwrap();
        assert_eq!(r_state.status(), StatusCode::OK);
        let st_body: Value =
            serde_json::from_slice(&to_bytes(r_state.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(st_body["pending_task_reviews"][0]["task_id"], task_id);
        assert_eq!(st_body["pending_task_reviews"][0]["kind"], "plan");
        let plan_seq = st_body["pending_task_reviews"][0]["review_seq"]
            .as_u64()
            .unwrap();
        assert!(plan_seq > 0);

        // 2. Missing expected_review_seq returns 409 (P0-03).
        let r_no_seq = call(
            "POST",
            &format!("/api/task-reviews/{task_id}/decide"),
            json!({ "action": "approve_plan", "pin": "135790" }),
        )
        .await
        .unwrap();
        assert_eq!(r_no_seq.status(), StatusCode::CONFLICT);

        // 3. approve_plan and reject_plan without PIN are both rejected (403) when PIN is configured (P1-03).
        for action in ["approve_plan", "reject_plan"] {
            let r_no_pin = call(
                "POST",
                &format!("/api/task-reviews/{task_id}/decide"),
                json!({ "action": action, "message": "feedback", "expected_review_seq": plan_seq }),
            )
            .await
            .unwrap();
            assert_eq!(r_no_pin.status(), StatusCode::FORBIDDEN);
        }

        // 4. Reject plan with PIN, worker submits plan v2 -> stale plan_seq is rejected (409) (P0-03).
        let r_reject = call(
            "POST",
            &format!("/api/task-reviews/{task_id}/decide"),
            json!({
                "action": "reject_plan",
                "message": "revise plan",
                "pin": "135790",
                "expected_review_seq": plan_seq
            }),
        )
        .await
        .unwrap();
        assert_eq!(r_reject.status(), StatusCode::OK);
        tasks
            .submit_plan(
                &task_id,
                "w1",
                PlanSubmitInput {
                    summary: "Revised plan v2".into(),
                    files_to_touch: vec![
                        "src/b.rs".into(),
                        r"C:\Users\Alice\secret.txt".into(),
                        "/etc/passwd".into(),
                        "file:/Users/demo/private.txt".into(),
                    ],
                    risks: vec![],
                },
            )
            .unwrap();
        let r_stale = call(
            "POST",
            &format!("/api/task-reviews/{task_id}/decide"),
            json!({
                "action": "approve_plan",
                "pin": "135790",
                "expected_review_seq": plan_seq
            }),
        )
        .await
        .unwrap();
        assert_eq!(r_stale.status(), StatusCode::CONFLICT);
        let stale_body: Value =
            serde_json::from_slice(&to_bytes(r_stale.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(stale_body["error"], "review_version_changed");

        // Verify absolute paths and single-slash file URIs in files_to_touch are redacted in remote state (P1-14).
        let r_state2 = call("GET", "/api/state", json!({})).await.unwrap();
        let st2: Value =
            serde_json::from_slice(&to_bytes(r_state2.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        let plan_seq_v2 = st2["pending_task_reviews"][0]["review_seq"]
            .as_u64()
            .unwrap();
        assert!(plan_seq_v2 > plan_seq);
        let items_json = st2["pending_task_reviews"][0]["items"].to_string();
        assert!(items_json.contains("src/b.rs"));
        assert!(!items_json.contains("Alice"));
        assert!(!items_json.contains("/etc/passwd"));
        assert!(!items_json.contains("private.txt"));

        // 5. Disabling agent tasks rejects stale remote review decisions (P1-02).
        tasks.set_enabled(false);
        let r_disabled = call(
            "POST",
            &format!("/api/task-reviews/{task_id}/decide"),
            json!({
                "action": "approve_plan",
                "pin": "135790",
                "expected_review_seq": plan_seq_v2
            }),
        )
        .await
        .unwrap();
        assert_eq!(r_disabled.status(), StatusCode::NOT_FOUND);
        tasks.set_enabled(true);

        // 6. approve_plan with fresh seq & PIN succeeds even though token has require_task_approval=true (C-04).
        let r_plan = call(
            "POST",
            &format!("/api/task-reviews/{task_id}/decide"),
            json!({
                "action": "approve_plan",
                "pin": "135790",
                "expected_review_seq": plan_seq_v2
            }),
        )
        .await
        .unwrap();
        assert_eq!(r_plan.status(), StatusCode::OK);

        // 7. Submit result -> appears as kind="result" and accepts remotely with fresh review_seq & PIN.
        tasks
            .submit_result(
                &task_id,
                "w1",
                ResultSubmitInput {
                    summary: "Completed cleanly".into(),
                    verification_runs: vec![],
                    checklist: vec![],
                    failed_attempts: vec![],
                    unverified: vec![],
                    side_effects: vec![],
                    self_reported_usage: None,
                    external_ref: None,
                },
            )
            .unwrap();
        let r_state3 = call("GET", "/api/state", json!({})).await.unwrap();
        let st3: Value =
            serde_json::from_slice(&to_bytes(r_state3.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        let result_seq = st3["pending_task_reviews"][0]["review_seq"]
            .as_u64()
            .unwrap();
        assert!(result_seq > plan_seq_v2);
        let r_accept = call(
            "POST",
            &format!("/api/task-reviews/{task_id}/decide"),
            json!({
                "action": "accept",
                "pin": "135790",
                "message": "LGTM",
                "expected_review_seq": result_seq
            }),
        )
        .await
        .unwrap();
        assert_eq!(r_accept.status(), StatusCode::OK);
        let acc_body: Value =
            serde_json::from_slice(&to_bytes(r_accept.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(
            acc_body["pending_task_reviews"].as_array().map(Vec::len),
            None
        );
        assert_eq!(
            acc_body["state"]["pending_task_reviews"]
                .as_array()
                .map(Vec::len),
            Some(0)
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
