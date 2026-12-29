//! MuseLink 桌面壳：所有生命周期操作委托给同一服务监督层。
pub mod capabilities;
mod clipboard;
pub mod core;
mod legacy;
mod log_history;
mod notifications;
pub mod profile;
pub mod service;
mod tray;
mod tunnel;
mod updater;
use profile::{Language, ProviderSettings, RuntimeProfile};
use serde_json::{Value, json};
use service::ServiceController;
use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;
use tauri::{Emitter, Manager};
use tauri_plugin_autostart::ManagerExt as AutostartExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;
type Services = Arc<ServiceController>;

const APPROVAL_NOTIFICATION_ID: i32 = 2002;
const SWITCH_NOTIFICATION_ID: i32 = 2003;
const AGENT_TASK_NOTIFICATION_ID: i32 = notifications::AGENT_TASK_NOTIFICATION_ID;

#[cfg(target_os = "macos")]
fn send_macos_prompt_notification(
    app: &tauri::AppHandle,
    id: i32,
    language: Language,
    is_switch: bool,
) {
    let body = if is_switch {
        language.text(
            "Muse 请求切换连接方式，点击打开 MuseLink 确认。",
            "Muse requested a connection switch. Click to review in MuseLink.",
            "Muse が接続方式の切り替えを要求しました。クリックして MuseLink で確認してください。",
            "Muse가 연결 방식 전환을 요청했습니다. 클릭하여 MuseLink에서 확인하세요.",
        )
    } else {
        language.text(
            "有新的命令等待审批，点击打开 MuseLink 确认。",
            "A command is waiting for your approval. Click to review in MuseLink.",
            "承認待ちのコマンドがあります。クリックして MuseLink で確認してください。",
            "승인 대기 중인 명령이 있습니다. 클릭하여 MuseLink에서 확인하세요.",
        )
    };
    notifications::send(
        app,
        notifications::NotificationPayload {
            id,
            title: language.product_name().to_owned(),
            body: body.to_owned(),
            avatar: notifications::NotificationAvatar::Muse,
            long_duration: true,
            action: notifications::NotificationAction::FocusMain,
        },
    );
}

#[tauri::command]
async fn get_snapshot(
    app: tauri::AppHandle,
    state: tauri::State<'_, Services>,
    refresh_dependencies: Option<bool>,
) -> Result<Value, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if refresh_dependencies == Some(true) {
            state.invalidate_tool_status();
        }
        let mut result = serde_json::to_value(state.snapshot()).unwrap();
        result["autostart"] = if state.profile.is_development() {
            Value::Null
        } else {
            app.autolaunch()
                .is_enabled()
                .map(Value::Bool)
                .unwrap_or(Value::Null)
        };
        let install_kind = updater::install_kind(&state.profile);
        result["platform"] = json!(std::env::consts::OS);
        result["update_configured"] = json!(updater::is_configured());
        result["in_app_update_supported"] = json!(install_kind.can_install_in_app());
        result["auto_update_check_enabled"] =
            json!(!state.profile.is_development() || updater::debug_auto_check_enabled());
        result["install_kind"] = json!(install_kind.as_str());
        result
    })
    .await
    .map_err(|_| {
        profile::msg(
            "无法读取 MuseLink 状态。",
            "Could not read MuseLink status.",
            "MuseLink の状態を読み取れませんでした。",
            "MuseLink 상태를 읽을 수 없습니다.",
        )
    })
}
#[tauri::command]
fn get_status(state: tauri::State<'_, Services>) -> tunnel::TunnelStatus {
    state.status()
}
#[tauri::command]
fn get_stats(state: tauri::State<'_, Services>) -> Value {
    state.api.stats_snapshot()
}
#[tauri::command]
fn get_config(state: tauri::State<'_, Services>) -> core::config::BridgeConfig {
    state.api.file_view()
}
#[tauri::command]
fn get_logs(
    kind: String,
    after: Option<u64>,
    state: tauri::State<'_, Services>,
) -> Result<core::audit::LogBatch, String> {
    match kind.as_str() {
        "audit" => Ok(state.api.audit().recent(after, 1000)),
        "runtime" => Ok(state.logs.recent(after, 1000)),
        _ => Err(profile::msg(
            "未知日志类型",
            "Unknown log type",
            "不明なログ種別です",
            "알 수 없는 로그 유형입니다",
        )),
    }
}
#[tauri::command]
async fn open_log_history(
    id: String,
    state: tauri::State<'_, Services>,
) -> Result<log_history::Summary, String> {
    let controller = state.inner().clone();
    let cancel = controller.history.begin(id);
    tauri::async_runtime::spawn_blocking(move || {
        controller
            .history
            .load(cancel, [controller.api.audit(), &controller.logs])
    })
    .await
    .map_err(|_| {
        profile::msg(
            "读取历史归档任务未完成",
            "Loading log archives did not complete",
            "履歴アーカイブの読み込みが完了しませんでした",
            "로그 아카이브 불러오기가 완료되지 않았습니다",
        )
    })?
}
#[tauri::command]
fn close_log_history(id: String, state: tauri::State<'_, Services>) {
    state.history.close(Some(&id));
}
#[tauri::command]
async fn preview_log_history(
    filter: log_history::Filter,
    state: tauri::State<'_, Services>,
) -> Result<log_history::Preview, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || controller.history.preview(&filter))
        .await
        .map_err(|_| {
            profile::msg(
                "预览历史日志任务未完成",
                "Previewing archived logs did not complete",
                "履歴ログのプレビューが完了しませんでした",
                "아카이브 로그 미리보기가 완료되지 않았습니다",
            )
        })?
}
#[tauri::command]
async fn read_export_logs(
    kind: String,
    history: bool,
    state: tauri::State<'_, Services>,
) -> Result<core::audit::LogBatch, String> {
    if history {
        return Err(profile::msg(
            "请通过历史归档快照读取更早日志",
            "Load older logs through the archive history snapshot",
            "以前のログは履歴アーカイブスナップショットから読み込んでください",
            "이전 로그는 기록 아카이브 스냅샷을 통해 불러오세요",
        ));
    }
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || match kind.as_str() {
        "audit" => Ok(controller.api.audit().export_snapshot(history)),
        "runtime" => Ok(controller.logs.export_snapshot(history)),
        _ => Err(profile::msg(
            "未知日志类型",
            "Unknown log type",
            "不明なログ種別です",
            "알 수 없는 로그 유형입니다",
        )),
    })
    .await
    .map_err(|_| {
        profile::msg(
            "无法读取日志。",
            "Could not read logs.",
            "ログを読み込めませんでした。",
            "로그를 읽지 못했습니다.",
        )
    })?
}
#[tauri::command]
async fn toggle_connection(
    enable: bool,
    state: tauri::State<'_, Services>,
) -> Result<tunnel::TunnelStatus, String> {
    state.toggle(enable).await
}
#[tauri::command]
async fn save_config(
    config: core::config::BridgeConfig,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    state.configure(config).await
}
#[tauri::command]
async fn save_file_access(
    policy: core::access::AccessPolicy,
    edit: service::FileAccessEdit,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    state.save_file_access_edit(policy, Some(edit)).await
}

#[tauri::command]
async fn list_local_disks(state: tauri::State<'_, Services>) -> Result<Vec<String>, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || controller.local_disk_aliases())
        .await
        .map_err(|_| {
            profile::msg(
                "无法读取本机磁盘列表",
                "Could not read the local disk list",
                "ローカルディスク一覧を読み取れませんでした",
                "로컬 디스크 목록을 읽지 못했습니다",
            )
        })
}
#[tauri::command]
async fn clear_search_index(state: tauri::State<'_, Services>) -> Result<(), String> {
    state.clear_search_index().await
}
#[tauri::command]
async fn rebuild_search_index(state: tauri::State<'_, Services>) -> Result<(), String> {
    state.rebuild_search_index().await
}
#[tauri::command]
async fn create_agent_token(
    draft: core::agent_tokens::AgentTokenDraft,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tokens::IssuedAgentToken, String> {
    state.create_agent_token(draft).await
}
#[tauri::command]
async fn update_agent_token(
    id: String,
    update: core::agent_tokens::AgentTokenUpdate,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tokens::AgentTokenView, String> {
    state.update_agent_token(&id, update).await
}
#[tauri::command]
async fn rotate_agent_token(
    id: String,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tokens::IssuedAgentToken, String> {
    state.rotate_agent_token(&id).await
}
#[tauri::command]
async fn revoke_agent_token(id: String, state: tauri::State<'_, Services>) -> Result<(), String> {
    state.revoke_agent_token(&id).await
}
#[tauri::command]
async fn revoke_all_agent_tokens(state: tauri::State<'_, Services>) -> Result<(), String> {
    state.revoke_all_agent_tokens().await
}
#[tauri::command]
async fn recheck_sandbox(state: tauri::State<'_, Services>) -> Result<bool, String> {
    Ok(state.recheck_sandbox().await)
}
#[tauri::command]
async fn set_exec_enabled(enabled: bool, state: tauri::State<'_, Services>) -> Result<(), String> {
    state.set_exec_enabled(enabled).await
}
#[tauri::command]
async fn set_health_poll_interval(
    interval_sec: Option<u64>,
    state: tauri::State<'_, Services>,
) -> Result<u64, String> {
    let ctrl = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || ctrl.set_health_poll_interval(interval_sec))
        .await
        .map_err(|_| {
            profile::msg(
                "无法更新检查间隔",
                "Could not update the check interval",
                "チェック間隔を更新できませんでした",
                "점검 간격을 변경할 수 없습니다",
            )
        })?
}

#[tauri::command]
async fn set_custom_mcp_worker_exposed(
    slug: String,
    exposed: bool,
    state: tauri::State<'_, Services>,
) -> Result<Vec<String>, String> {
    let ctrl = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || ctrl.set_custom_mcp_worker_exposed(slug, exposed))
        .await
        .map_err(|_| {
            profile::msg(
                "无法更新客户端公开设置",
                "Could not update client sharing",
                "クライアントの公開設定を更新できませんでした",
                "클라이언트 공개 설정을 변경할 수 없습니다",
            )
        })?
}

#[tauri::command]
async fn run_tailscale_mesh_audit(
    state: tauri::State<'_, Services>,
) -> Result<crate::tunnel::MeshAuditReport, String> {
    Ok(state.run_tailscale_mesh_audit().await)
}

#[tauri::command]
async fn save_enqueue_hooks_config(
    config: core::enqueue_hooks::EnqueueHooksConfig,
    state: tauri::State<'_, Services>,
) -> Result<core::enqueue_hooks::EnqueueHooksSnapshot, String> {
    state.inner().save_enqueue_hooks_config(config).await
}

#[tauri::command]
async fn test_enqueue_hook(
    rule_id: String,
    state: tauri::State<'_, Services>,
) -> Result<core::enqueue_hooks::EnqueueHookRunView, String> {
    state.inner().test_enqueue_hook(rule_id).await
}

#[tauri::command]
async fn set_agent_tasks_enabled(
    enabled: bool,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    state.set_agent_tasks_enabled(enabled).await
}
#[tauri::command]
async fn set_agent_task_workspace_mode(
    mode: core::agent_tasks::WorkspaceMode,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    state.set_agent_task_workspace_mode(mode).await
}
#[tauri::command]
async fn set_agent_task_inbox_mode(
    mode: core::agent_tokens::AgentTaskInboxMode,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    state.set_agent_task_inbox_mode(mode).await
}
#[tauri::command]
async fn get_local_mcp_config(
    state: tauri::State<'_, Services>,
) -> Result<service::LocalMcpConfigView, String> {
    Ok(state.get_local_mcp_config().await)
}
#[tauri::command]
async fn rotate_local_mcp_token(
    state: tauri::State<'_, Services>,
) -> Result<service::LocalMcpConfigView, String> {
    state.rotate_local_mcp_token().await
}
#[tauri::command]
async fn remove_mcp_client(
    client_id: String,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    state.remove_mcp_client(&client_id);
    Ok(())
}
#[tauri::command]
async fn clear_mcp_clients(state: tauri::State<'_, Services>) -> Result<(), String> {
    state.clear_mcp_clients();
    Ok(())
}
#[tauri::command]
async fn list_agent_tasks(
    space_id: Option<String>,
    include_archived: Option<bool>,
    include_disk_usage: Option<bool>,
    state: tauri::State<'_, Services>,
) -> Result<Vec<core::cli_model::DesktopTask>, String> {
    let controller = state.inner().clone();
    let include_archived = include_archived.unwrap_or(false);
    let include_disk_usage = include_disk_usage.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        controller
            .list_agent_tasks_with_options(
                space_id.as_deref(),
                include_archived,
                include_disk_usage,
            )
            .into_iter()
            .map(|t| controller.desktop_task(t))
            .collect()
    })
    .await
    .map_err(|_| "failed to list agent tasks".to_owned())
}
#[tauri::command]
async fn get_agent_task(
    task_id: String,
    state: tauri::State<'_, Services>,
) -> Result<Option<core::cli_model::DesktopTask>, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller
            .get_agent_task(&task_id)
            .map(|t| controller.desktop_task(t))
    })
    .await
    .map_err(|_| "failed to load agent task".to_owned())
}
#[tauri::command]
async fn decide_agent_task_approval(
    task_id: String,
    approve: bool,
    reason: Option<String>,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::AgentTaskStatusView, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.decide_agent_task_approval(&task_id, approve, reason.as_deref())
    })
    .await
    .map_err(|_| "failed to decide agent task approval".to_owned())?
}
#[tauri::command]
async fn reply_agent_task(
    task_id: String,
    req: core::agent_tasks::AgentTaskReplyRequest,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::AgentTaskStatusView, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || controller.reply_agent_task(&task_id, req))
        .await
        .map_err(|_| "failed to reply agent task".to_owned())?
}
#[tauri::command]
async fn post_agent_task_message(
    task_id: String,
    message: String,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::TaskDetailView, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.post_agent_task_message(&task_id, &message)
    })
    .await
    .map_err(|_| "failed to post task message".to_owned())?
}
#[tauri::command]
async fn requeue_agent_task(
    task_id: String,
    reason: Option<String>,
    progress_summary: Option<String>,
    expected_change_seq: Option<u64>,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::TaskDetailView, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.requeue_agent_task(
            &task_id,
            reason.as_deref(),
            progress_summary.as_deref(),
            expected_change_seq,
        )
    })
    .await
    .map_err(|_| "failed to requeue task".to_owned())?
}
#[tauri::command]
async fn unblock_agent_task(
    task_id: String,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::TaskDetailView, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || controller.unblock_agent_task(&task_id))
        .await
        .map_err(|_| "failed to unblock task".to_owned())?
}
#[tauri::command]
async fn cancel_agent_task(
    task_id: String,
    reason: Option<String>,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::AgentTaskStatusView, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.cancel_agent_task(&task_id, reason.as_deref())
    })
    .await
    .map_err(|_| "failed to cancel agent task".to_owned())?
}
#[tauri::command]
async fn set_agent_task_allowed_auto_tools(
    tools: Vec<core::cli_runner::LocalCliTool>,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.set_agent_task_allowed_auto_tools(tools)
    })
    .await
    .map_err(|_| "failed to save automatic CLI tools".to_owned())?
}

#[tauri::command]
async fn override_agent_task_worker(
    task_id: String,
    new_tool: Option<core::cli_runner::TargetWorker>,
    expected_change_seq: u64,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::TaskDetailView, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.override_agent_task_worker(&task_id, new_tool, expected_change_seq)
    })
    .await
    .map_err(|_| "failed to override task worker".to_owned())?
}

#[tauri::command]
async fn set_agent_task_cli_settings(
    auto_run_enabled: bool,
    auto_run_tool: Option<core::cli_runner::LocalCliTool>,
    permission_mode: core::cli_runner::CliPermissionMode,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    state
        .set_agent_task_cli_settings(auto_run_enabled, auto_run_tool, permission_mode)
        .await
}
#[tauri::command]
async fn set_agent_task_cli_path(
    tool: core::cli_runner::LocalCliTool,
    path: Option<String>,
    state: tauri::State<'_, Services>,
) -> Result<Vec<core::cli_runner::DetectedCliTool>, String> {
    state.set_agent_task_cli_path(tool, path).await
}
#[tauri::command]
async fn refresh_local_cli_tools(
    state: tauri::State<'_, Services>,
) -> Result<Vec<core::cli_runner::DetectedCliTool>, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || controller.refresh_local_cli_tools())
        .await
        .map_err(|_| "failed to detect local CLI tools".to_owned())
}
#[tauri::command]
async fn set_cli_models(
    changes: Option<std::collections::BTreeMap<core::cli_runner::LocalCliTool, String>>,
    effort_changes: Option<std::collections::BTreeMap<core::cli_runner::LocalCliTool, String>>,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    let controller = state.inner().clone();
    let model_changes = changes.unwrap_or_default();
    let efforts = effort_changes.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || controller.set_cli_models(model_changes, efforts))
        .await
        .map_err(|_| "failed to save CLI model settings".to_owned())?
}
#[tauri::command]
async fn agy_models(
    refresh: Option<bool>,
    state: tauri::State<'_, Services>,
) -> Result<Vec<core::cli_model::AgyModelEntry>, String> {
    Ok(state.agy_models(refresh.unwrap_or(false)).await)
}
#[tauri::command]
async fn cli_model_config(
    state: tauri::State<'_, Services>,
) -> Result<core::cli_model::ModelChoices, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || controller.cli_model_config())
        .await
        .map_err(|_| "failed to read CLI configuration".to_owned())
}
#[tauri::command]
async fn run_agent_task_with_cli(
    model: Option<String>,
    effort: Option<String>,
    task_id: String,
    tool: Option<core::cli_runner::LocalCliTool>,
    expected_change_seq: Option<u64>,
    state: tauri::State<'_, Services>,
) -> Result<core::cli_runner::CliRunView, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.run_agent_task_with_cli(
            model.as_deref(),
            effort.as_deref(),
            &task_id,
            tool,
            expected_change_seq,
        )
    })
    .await
    .map_err(|_| "failed to run task with local CLI".to_owned())?
}
#[tauri::command]
async fn stop_agent_task_cli_run(
    task_id: String,
    state: tauri::State<'_, Services>,
) -> Result<bool, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || controller.stop_agent_task_cli_run(&task_id))
        .await
        .map_err(|_| "failed to stop local CLI run".to_owned())
}
#[tauri::command]
async fn create_task_space(
    name: String,
    description: Option<String>,
    governance: Option<core::agent_tasks::SpaceGovernanceInput>,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::TaskSpace, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.create_task_space(&name, description.as_deref(), governance)
    })
    .await
    .map_err(|_| "failed to create task space".to_owned())?
}
#[tauri::command]
async fn set_task_space_policy(
    space_id: String,
    policy: Option<core::agent_tasks::SpacePolicy>,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::TaskSpace, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.set_task_space_policy(&space_id, policy)
    })
    .await
    .map_err(|_| "failed to set task space policy".to_owned())?
}

#[tauri::command]
async fn batch_accept_agent_tasks(
    items: Vec<core::agent_tasks::BatchAcceptItem>,
    note: Option<String>,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::BatchAcceptOutcome, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.batch_accept_agent_tasks(&items, note.as_deref())
    })
    .await
    .map_err(|_| "failed to accept tasks".to_owned())?
}

#[tauri::command]
async fn rename_task_space(
    space_id: String,
    name: String,
    archived: Option<bool>,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::TaskSpace, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.rename_task_space(&space_id, &name, archived)
    })
    .await
    .map_err(|_| "failed to rename task space".to_owned())?
}
#[tauri::command]
async fn update_task_space(
    space_id: String,
    name: Option<String>,
    description: Option<String>,
    governance: Option<core::agent_tasks::SpaceGovernanceInput>,
    policy: Option<core::agent_tasks::SpacePolicy>,
    update_policy: Option<bool>,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::TaskSpace, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.update_task_space(
            &space_id,
            name.as_deref(),
            description.as_deref(),
            governance,
            policy,
            update_policy.unwrap_or(false),
        )
    })
    .await
    .map_err(|_| "failed to update task space".to_owned())?
}
#[tauri::command]
async fn get_agent_task_diff(
    task_id: String,
    state: tauri::State<'_, Services>,
) -> Result<Vec<core::agent_tasks::TaskFileDiff>, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || controller.get_agent_task_diff(&task_id))
        .await
        .map_err(|_| "failed to read task diff".to_owned())?
}
#[tauri::command]
async fn read_task_handoff_preview(
    task_id: String,
    rel_path: String,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::HandoffFilePreview, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.read_task_handoff_preview(&task_id, &rel_path)
    })
    .await
    .map_err(|_| "failed to read handoff preview".to_owned())?
}
#[tauri::command]
async fn move_task_to_space(
    task_id: String,
    space_id: String,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || controller.move_task_to_space(&task_id, &space_id))
        .await
        .map_err(|_| "failed to move task".to_owned())?
}
#[tauri::command]
async fn merge_task_worktree(
    task_id: String,
    state: tauri::State<'_, Services>,
) -> Result<String, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || controller.merge_task_worktree(&task_id))
        .await
        .map_err(|_| "failed to merge worktree".to_owned())?
}
#[tauri::command]
async fn discard_task_worktree(
    task_id: String,
    force_unmerged: Option<bool>,
    expected_change_seq: Option<u64>,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.discard_task_worktree(
            &task_id,
            force_unmerged.unwrap_or(false),
            expected_change_seq,
        )
    })
    .await
    .map_err(|_| "failed to discard worktree".to_owned())?
}
#[tauri::command]
async fn set_agent_task_archived(
    task_id: String,
    archived: bool,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::TaskDetailView, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.set_agent_task_archived(&task_id, archived)
    })
    .await
    .map_err(|_| "failed to update task archive state".to_owned())?
}
#[tauri::command]
async fn delete_agent_task_to_trash(
    task_id: String,
    include_worktree: bool,
    force_unmerged_worktree: bool,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::TaskDeleteOutcome, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.delete_agent_task_to_trash(&task_id, include_worktree, force_unmerged_worktree)
    })
    .await
    .map_err(|_| "failed to move task to system recycle bin".to_owned())?
}
#[tauri::command]
async fn purge_archived_agent_tasks(
    space_id: Option<String>,
    include_unmerged_worktrees: bool,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::PurgeArchivedOutcome, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.purge_archived_agent_tasks(space_id.as_deref(), include_unmerged_worktrees)
    })
    .await
    .map_err(|_| "failed to purge archived tasks".to_owned())
}
#[tauri::command]
async fn delete_task_space(
    space_id: String,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || controller.delete_task_space(&space_id))
        .await
        .map_err(|_| "failed to delete task space".to_owned())?
}
#[tauri::command]
async fn set_task_space_archived(
    space_id: String,
    archived: bool,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::TaskSpace, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.set_task_space_archived(&space_id, archived)
    })
    .await
    .map_err(|_| "failed to update task space archive state".to_owned())?
}
#[tauri::command]
async fn delete_archived_space_to_trash(
    space_id: String,
    include_unmerged_worktrees: bool,
    state: tauri::State<'_, Services>,
) -> Result<core::agent_tasks::PurgeArchivedOutcome, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.delete_archived_space_to_trash(&space_id, include_unmerged_worktrees)
    })
    .await
    .map_err(|_| "failed to move archived space to trash".to_owned())?
}
#[tauri::command]
async fn open_task_handoff_folder(
    app: tauri::AppHandle,
    task_id: String,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    let controller = state.inner().clone();
    let dir =
        tauri::async_runtime::spawn_blocking(move || controller.handoff_dir_for_task(&task_id))
            .await
            .map_err(|_| "failed to resolve handoff folder".to_owned())??;
    app.opener()
        .open_path(dir.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|e| format!("failed to open handoff folder: {e}"))
}
#[tauri::command]
async fn set_legacy_api_enabled(
    enabled: bool,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    state.set_legacy_api_enabled(enabled).await
}
#[tauri::command]
fn resolve_exec_approval(
    id: String,
    decision: core::exec_runtime::ApprovalDecision,
    state: tauri::State<'_, Services>,
) -> Result<bool, String> {
    state.resolve_exec_approval(&id, decision)
}
#[tauri::command]
async fn resolve_connection_switch(
    id: String,
    approve: bool,
    state: tauri::State<'_, Services>,
) -> Result<bool, String> {
    state.inner().resolve_connection_switch(&id, approve)
}
#[tauri::command]
fn revoke_exec_sessions(state: tauri::State<'_, Services>) {
    state.revoke_exec_sessions();
}
#[tauri::command]
async fn set_remote_approval_config(
    enabled: bool,
    mode: core::remote_approval::RemoteApprovalMode,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    state.set_remote_approval_config(enabled, mode).await
}
#[tauri::command]
fn create_remote_pairing_code(
    label: String,
    state: tauri::State<'_, Services>,
) -> Result<core::remote_approval::IssuedPairingCode, String> {
    state.create_remote_pairing_code(&label)
}
#[tauri::command]
fn cancel_remote_pairing_code(state: tauri::State<'_, Services>) {
    state.cancel_remote_pairing_code();
}
#[tauri::command]
fn update_remote_approval_device_note(
    device_id: String,
    note: String,
    icon: Option<String>,
    state: tauri::State<'_, Services>,
) -> Result<bool, String> {
    state.update_remote_approval_device_note(&device_id, &note, icon.as_deref())
}
#[tauri::command]
fn revoke_remote_approval_device(
    device_id: String,
    state: tauri::State<'_, Services>,
) -> Result<bool, String> {
    state.revoke_remote_approval_device(&device_id)
}
#[tauri::command]
fn revoke_all_remote_approval_devices(state: tauri::State<'_, Services>) -> Result<usize, String> {
    state.revoke_all_remote_approval_devices()
}
#[tauri::command]
fn set_remote_approval_pin(pin: String, state: tauri::State<'_, Services>) -> Result<(), String> {
    state.set_remote_approval_pin(&pin)
}
#[tauri::command]
fn clear_remote_approval_pin(state: tauri::State<'_, Services>) -> Result<(), String> {
    state.clear_remote_approval_pin()
}
#[tauri::command]
async fn upsert_scheduled_grant(
    input: core::scheduled_grants::ScheduledGrantDraft,
    state: tauri::State<'_, Services>,
) -> Result<core::scheduled_grants::ScheduledGrantView, String> {
    state.upsert_scheduled_grant(input).await
}
#[tauri::command]
async fn set_scheduled_grant_status(
    rule_id: String,
    enabled: bool,
    state: tauri::State<'_, Services>,
) -> Result<core::scheduled_grants::ScheduledGrantView, String> {
    state.set_scheduled_grant_status(rule_id, enabled).await
}
#[tauri::command]
async fn skip_next_scheduled_grant(
    rule_id: String,
    expected_start_at_ms: Option<i64>,
    state: tauri::State<'_, Services>,
) -> Result<core::scheduled_grants::ScheduledGrantView, String> {
    state
        .skip_next_scheduled_grant(rule_id, expected_start_at_ms)
        .await
}
#[tauri::command]
async fn delete_scheduled_grant(
    rule_id: String,
    state: tauri::State<'_, Services>,
) -> Result<bool, String> {
    state.delete_scheduled_grant(rule_id).await
}
#[tauri::command]
async fn reset_tampered_scheduled_grants(
    state: tauri::State<'_, Services>,
) -> Result<core::scheduled_grants::ScheduledGrantsSnapshot, String> {
    state.reset_tampered_scheduled_grants().await
}
#[tauri::command]
async fn grant_timed_auto_approve(
    expected: core::exec_runtime::GrantExpectation,
    token_id: String,
    tier: core::exec_runtime::TimedGrantTier,
    duration_sec: u64,
    state: tauri::State<'_, Services>,
) -> Result<core::exec_runtime::TimedGrantView, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let views = controller.grant_timed_checked(&[token_id], tier, duration_sec, &expected)?;
        views
            .into_iter()
            .next()
            .ok_or_else(service::grant_changed_msg)
    })
    .await
    .map_err(|_| service::grant_changed_msg())?
}
#[tauri::command]
async fn grant_timed_auto_approve_batch(
    expected: core::exec_runtime::GrantExpectation,
    token_ids: Vec<String>,
    tier: core::exec_runtime::TimedGrantTier,
    duration_sec: u64,
    state: tauri::State<'_, Services>,
) -> Result<Vec<core::exec_runtime::TimedGrantView>, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        controller.grant_timed_checked(&token_ids, tier, duration_sec, &expected)
    })
    .await
    .map_err(|_| service::grant_changed_msg())?
}
#[tauri::command]
async fn revoke_timed_auto_approve(
    grant_id: String,
    abort_running: bool,
    state: tauri::State<'_, Services>,
) -> Result<bool, String> {
    Ok(state.revoke_timed_auto_approve(&grant_id, abort_running))
}
#[tauri::command]
async fn revoke_timed_auto_approve_batch(
    grant_ids: Vec<String>,
    abort_running: bool,
    clear_sessions: bool,
    state: tauri::State<'_, Services>,
) -> Result<core::exec_runtime::RevokeTimedOutcome, String> {
    Ok(state.revoke_timed_auto_approve_batch(
        core::exec_runtime::TimedRevokeTarget::Selected(&grant_ids),
        abort_running,
        clear_sessions,
    ))
}
#[tauri::command]
async fn revoke_all_timed_auto_approve(
    abort_running: bool,
    state: tauri::State<'_, Services>,
) -> Result<usize, String> {
    Ok(state.revoke_all_timed_auto_approve(abort_running))
}
#[tauri::command]
async fn abort_exec_job(job_id: String, state: tauri::State<'_, Services>) -> Result<bool, String> {
    Ok(state.abort_exec_job(&job_id))
}
#[tauri::command]
async fn abort_running_exec_jobs(
    token_id: String,
    state: tauri::State<'_, Services>,
) -> Result<usize, String> {
    Ok(state.abort_running_exec_jobs(&token_id))
}
#[tauri::command]
fn open_legacy_token(
    app: tauri::AppHandle,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    app.opener()
        .reveal_item_in_dir(state.legacy_token_path()?)
        .map_err(|_| {
            profile::msg(
                "无法找到旧版文件令牌",
                "Could not find the legacy file token",
                "旧版ファイルトークンが見つかりませんでした",
                "구버전 파일 토큰을 찾을 수 없습니다",
            )
        })
}
#[tauri::command]
fn copy_secret_text(window: tauri::WebviewWindow, secret: String) -> Result<(), String> {
    let trimmed = secret.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_control) {
        return Err(profile::msg(
            "无效的密钥内容",
            "Invalid secret content",
            "無効なシークレット内容です",
            "올바르지 않은 시크릿 내용입니다",
        ));
    }
    copy_secret_to_window(&window, trimmed)
}
#[tauri::command]
fn copy_pending_agent_token(
    id: String,
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    let secret = state
        .pending_agent_token_secret(&id)
        .ok_or(profile::msg("该令牌明文已清除（Muse 已首次连入或软件已重启）；如需重新获取，请轮换此令牌", "The token plaintext was cleared (Muse connected for the first time or the app restarted); rotate this token to get it again", "このトークンの平文は消去済みです（Muse が初回接続したかアプリが再起動されました）。再取得するにはトークンをローテーションしてください", "이 토큰의 평문은 이미 지워졌습니다(Muse가 처음 연결했거나 앱이 재시작됨). 다시 확인하려면 이 토큰을 교체하세요"))?;
    copy_secret_to_window(&window, &secret)
}
fn copy_secret_to_window(window: &tauri::WebviewWindow, secret: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        let owner = window.hwnd().map_err(|_| {
            profile::msg(
                "无法读取连接器窗口",
                "Could not read the connector window",
                "コネクタウィンドウを取得できませんでした",
                "커넥터 창을 읽지 못했습니다",
            )
        })?;
        clipboard::copy_secret(owner.0, secret)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        clipboard::copy_secret(secret)
    }
}
#[tauri::command]
async fn list_authorized_roots(
    state: tauri::State<'_, Services>,
) -> Result<Vec<core::access_runtime::AuthorizedFolderNode>, String> {
    let svc = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || svc.list_authorized_roots())
        .await
        .map_err(|_| {
            profile::msg(
                "读取已授权目录列表未完成",
                "Reading the authorized folder list did not complete",
                "許可済みフォルダー一覧の読み取りが完了しませんでした",
                "허용된 폴더 목록 읽기가 완료되지 않았습니다",
            )
        })
}
#[tauri::command]
async fn list_authorized_subfolders(
    alias: String,
    relative: Option<String>,
    state: tauri::State<'_, Services>,
) -> Result<Vec<core::access_runtime::AuthorizedFolderNode>, String> {
    let svc = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        svc.list_authorized_subfolders(&alias, relative.as_deref())
    })
    .await
    .map_err(|_| {
        profile::msg(
            "读取子目录列表未完成",
            "Reading the subfolder list did not complete",
            "サブフォルダー一覧の読み取りが完了しませんでした",
            "하위 폴더 목록 읽기가 완료되지 않았습니다",
        )
    })?
}
#[tauri::command]
fn open_authorized_folder(
    path: String,
    app: tauri::AppHandle,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    let target = state.validate_openable_folder(&path)?;
    // Strip Windows verbatim prefix before handing path to OS shell / Explorer.
    let display = {
        let raw = target.to_string_lossy();
        #[cfg(windows)]
        {
            if let Some(stripped) = raw.strip_prefix(r"\\?\UNC\") {
                format!(r"\\{stripped}")
            } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
                stripped.to_owned()
            } else {
                raw.into_owned()
            }
        }
        #[cfg(not(windows))]
        {
            raw.into_owned()
        }
    };
    app.opener().open_path(display, None::<&str>).map_err(|_| {
        profile::msg(
            "无法在文件管理器中打开该目录",
            "Could not open this folder in the file manager",
            "ファイルマネージャーでこのフォルダーを開けませんでした",
            "파일 탐색기에서 이 폴더를 열지 못했습니다",
        )
    })
}
#[tauri::command]
async fn search_local_files(
    request: core::search::SearchRequest,
    state: tauri::State<'_, Services>,
) -> Result<core::search::SearchResponse, String> {
    state.search_local_files(request).await
}
#[tauri::command]
fn cancel_local_file_search(state: tauri::State<'_, Services>) {
    state.cancel_local_file_search();
}
#[tauri::command]
async fn save_provider(
    provider: ProviderSettings,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    state.set_provider(provider, false).await
}
#[tauri::command]
async fn rotate_file_token(state: tauri::State<'_, Services>) -> Result<(), String> {
    state.rotate_file_token().await
}
#[tauri::command]
async fn save_preferences(
    close_to_tray: Option<bool>,
    start_minimized: Option<bool>,
    update_notifications_enabled: Option<bool>,
    task_notifications_enabled: Option<bool>,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    state
        .save_window_preferences(
            close_to_tray,
            start_minimized,
            update_notifications_enabled,
            task_notifications_enabled,
        )
        .await
}
#[tauri::command]
fn take_pending_task_focus() -> Option<notifications::PendingTaskFocus> {
    notifications::take_pending_task_focus()
}
#[tauri::command]
async fn save_search_backend(
    settings: profile::SearchBackendSettings,
    state: tauri::State<'_, Services>,
) -> Result<profile::SearchBackendSettings, String> {
    state.save_search_backend(settings).await
}
#[tauri::command]
async fn test_external_search(
    external: profile::ExternalSearchConfig,
    query: Option<String>,
    state: tauri::State<'_, Services>,
) -> Result<core::external_search::ExternalSearchTestResult, String> {
    state.test_external_search(external, query).await
}
#[tauri::command]
async fn pick_executable(
    kind: Option<String>,
    app: tauri::AppHandle,
    state: tauri::State<'_, Services>,
) -> Result<Option<String>, String> {
    let language = state.desktop_state().language;
    tauri::async_runtime::spawn_blocking(move || {
        let title = match kind.as_deref() {
            Some("cli_codex") => language.text(
                "选择 Codex 命令行可执行文件",
                "Choose Codex CLI executable",
                "Codex CLI 実行ファイルを選択",
                "Codex CLI 실행 파일 선택",
            ),
            Some("cli_claude") => language.text(
                "选择 Claude Code 命令行可执行文件",
                "Choose Claude Code CLI executable",
                "Claude Code CLI 実行ファイルを選択",
                "Claude Code CLI 실행 파일 선택",
            ),
            Some("cli_antigravity") => language.text(
                "选择 Antigravity（agy）命令行可执行文件",
                "Choose Antigravity (agy) CLI executable",
                "Antigravity（agy）CLI 実行ファイルを選択",
                "Antigravity(agy) CLI 실행 파일 선택",
            ),
            Some("enqueue_hook") => language.text(
                "选择入队通知本地程序",
                "Choose local program for queue notifications",
                "キュー通知用のローカルプログラムを選択",
                "대기열 알림용 로컬 프로그램 선택",
            ),
            _ => language.text(
                "选择外部搜索可执行文件",
                "Choose external search executable",
                "外部検索の実行ファイルを選択",
                "외부 검색 실행 파일 선택",
            ),
        };
        #[allow(unused_mut)]
        let mut dialog = app.dialog().file().set_title(title);
        #[cfg(windows)]
        if kind.as_deref().is_some_and(|k| k.starts_with("cli_")) {
            dialog = dialog
                .add_filter(
                    language.text(
                        "可执行文件 (*.exe; *.cmd; *.bat)",
                        "Executables (*.exe; *.cmd; *.bat)",
                        "実行ファイル (*.exe; *.cmd; *.bat)",
                        "실행 파일 (*.exe; *.cmd; *.bat)",
                    ),
                    &["exe", "cmd", "bat"],
                )
                .add_filter(
                    language.text("所有文件", "All files", "すべてのファイル", "모든 파일"),
                    &["*"],
                );
        }
        dialog
            .blocking_pick_file()
            .map(|p| {
                p.into_path()
                    .map(|path| path.to_string_lossy().into_owned())
                    .map_err(|_| {
                        profile::msg(
                            "无法转换选择的文件路径",
                            "Could not convert the selected file path",
                            "選択したファイルパスを変換できませんでした",
                            "선택한 파일 경로를 변환할 수 없습니다",
                        )
                    })
            })
            .transpose()
    })
    .await
    .map_err(|_| {
        profile::msg(
            "文件选择窗口未完成",
            "The file picker did not complete",
            "ファイル選択ダイアログが完了しませんでした",
            "파일 선택 창이 완료되지 않았습니다",
        )
    })?
}
#[tauri::command]
async fn save_device_name(
    name: String,
    update_muse: bool,
    state: tauri::State<'_, Services>,
) -> Result<Option<profile::DeviceNameUpdate>, String> {
    state.save_device_name(name, update_muse).await
}
#[tauri::command]
fn confirm_device_name(id: String, state: tauri::State<'_, Services>) -> Result<(), String> {
    if state.confirm_device_name(&id)? {
        Ok(())
    } else {
        Err(profile::msg(
            "这次改名已被更新，请查看当前设备名称。",
            "This rename was superseded; check the current device name.",
            "この名称変更は新しい変更で上書きされました。現在のデバイス名を確認してください。",
            "이 이름 변경은 더 최신 변경으로 대체되었습니다. 현재 기기 이름을 확인하세요.",
        ))
    }
}
#[tauri::command]
async fn set_language(
    language: Language,
    app: tauri::AppHandle,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    state.save_language(language).await?;
    tray::refresh(&app);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_title(&state.profile.window_title(state.desktop_state().language));
    }
    Ok(())
}
#[tauri::command]
fn set_autostart(
    enable: bool,
    app: tauri::AppHandle,
    state: tauri::State<'_, Services>,
) -> Result<bool, String> {
    state.profile.require_production()?;
    if enable {
        app.autolaunch().enable()
    } else {
        app.autolaunch().disable()
    }
    .map_err(|_| {
        profile::msg(
            "登录自启设置失败",
            "Setting launch-at-login failed",
            "ログイン時自動起動の設定に失敗しました",
            "로그인 시 자동 실행 설정에 실패했습니다",
        )
    })?;
    let actual = app.autolaunch().is_enabled().map_err(|_| {
        profile::msg(
            "无法核实自启状态",
            "Could not verify the autostart state",
            "自動起動の状態を確認できませんでした",
            "자동 실행 상태를 확인하지 못했습니다",
        )
    })?;
    if actual != enable {
        return Err(profile::msg(
            "系统自启状态与请求不一致",
            "The system autostart state does not match the request",
            "システムの自動起動状態が要求内容と一致しません",
            "시스템 자동 실행 상태가 요청과 일치하지 않습니다",
        ));
    }
    Ok(actual)
}
#[tauri::command]
async fn list_network_mounts(
    state: tauri::State<'_, Services>,
) -> Result<Vec<(String, String)>, ()> {
    #[cfg(target_os = "macos")]
    if !state.profile.is_development() {
        return tauri::async_runtime::spawn_blocking(core::access_runtime::network_mounts)
            .await
            .map_err(|_| ())?
            .ok_or(());
    }
    let _ = state;
    Err(())
}

#[tauri::command]
async fn open_network_finder() -> Result<(), ()> {
    #[cfg(target_os = "macos")]
    {
        return tauri::async_runtime::spawn_blocking(|| {
            std::process::Command::new("/usr/bin/open")
                .args(["-b", "com.apple.finder"])
                .status()
                .map_err(|_| ())?
                .success()
                .then_some(())
                .ok_or(())
        })
        .await
        .map_err(|_| ())?;
    }
    #[cfg(not(target_os = "macos"))]
    Err(())
}

#[tauri::command]
async fn pick_directory(
    network_mount: Option<String>,
    existing: Option<Vec<std::path::PathBuf>>,
    app: tauri::AppHandle,
    state: tauri::State<'_, Services>,
) -> Result<Option<String>, String> {
    let profile = state.profile.clone();
    let language = state.desktop_state().language;
    tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = app.dialog().file().set_title(language.text(
            "选择允许 Muse 访问的目录",
            "Choose a folder Muse can access",
            "Muse がアクセスできるフォルダーを選択",
            "Muse가 접근할 수 있는 폴더 선택",
        ));
        #[cfg(target_os = "macos")]
        if let Some(root) = network_mount {
            if !profile.is_development()
                && core::access_runtime::network_mounts()
                    .is_some_and(|mounts| mounts.iter().any(|(path, _)| path == &root))
            {
                dialog = dialog.set_directory(root);
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = network_mount;
        if profile.onboarding_qa {
            dialog = dialog.set_directory(profile.home.join("files"));
        }
        dialog
            .blocking_pick_folder()
            .map(|p| {
                let selected = p.into_path().map_err(|_| {
                    profile::msg(
                        "无法转换选择的目录",
                        "Could not convert the selected folder",
                        "選択したフォルダーのパスを変換できませんでした",
                        "선택한 폴더 경로를 변환하지 못했습니다",
                    )
                })?;
                let selected = core::access::normalize_network_root(&selected);
                // Preserve existing spelling when re-selecting the same directory object;
                // leave inaccessible/reparse selections intact so policy validation reports the exact reason.
                let path = if core::access::is_network_path(&selected) {
                    let needle = selected.to_string_lossy().to_lowercase();
                    existing
                        .unwrap_or_default()
                        .into_iter()
                        .find(|path| {
                            core::access::is_network_path(path)
                                && path.to_string_lossy().to_lowercase() == needle
                        })
                        .unwrap_or(selected)
                } else {
                    match core::handle::directory_id(&selected) {
                        Ok(id) => existing
                            .unwrap_or_default()
                            .into_iter()
                            .find(|path| {
                                !core::access::is_network_path(path)
                                    && core::handle::directory_id(path)
                                        .is_ok_and(|other| other == id)
                            })
                            .unwrap_or(selected),
                        Err(_) => selected,
                    }
                };
                Ok(path.to_string_lossy().into_owned())
            })
            .transpose()
    })
    .await
    .map_err(|_| {
        profile::msg(
            "目录选择器未能完成",
            "The folder picker did not complete",
            "フォルダー選択が完了しませんでした",
            "폴더 선택이 완료되지 않았습니다",
        )
    })?
}
#[tauri::command]
async fn resolve_network_folder(
    path: String,
    existing: Option<Vec<std::path::PathBuf>>,
    state: tauri::State<'_, Services>,
) -> Result<String, String> {
    let profile = state.profile.clone();
    let language = state.desktop_state().language;
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = (path, existing, profile);
            return Err(language
                .text(
                    "网络共享文件夹目前支持 Windows 与 macOS",
                    "Network shared folders are currently supported on Windows and macOS",
                    "ネットワーク共有フォルダーは現在 Windows と macOS に対応しています",
                    "네트워크 공유 폴더는 현재 Windows와 macOS에서 지원됩니다",
                )
                .to_owned());
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            if profile.is_development() {
                return Err(language
                    .text(
                        "开发模式只允许开放独立开发数据目录内的测试文件夹",
                        "Development mode may only share test folders inside the separate development data directory",
                        "開発モードでは、個別の開発データディレクトリ内のテストフォルダーのみ共有できます",
                        "개발 모드에서는 별도의 개발 데이터 디렉터리 안에 있는 테스트 폴더만 공유할 수 있습니다",
                    )
                    .to_owned());
            }
            let trimmed = path.trim().trim_matches('"').trim();
            if trimmed.is_empty() {
                return Err(if cfg!(target_os = "macos") {
                    language
                        .text(
                            "请输入已挂载的网络共享路径（例如 /Volumes/Share/folder）",
                            "Enter a mounted network share path (for example /Volumes/Share/folder)",
                            "マウント済みのネットワーク共有パスを入力してください（例: /Volumes/Share/folder）",
                            "마운트된 네트워크 공유 경로를 입력하세요(예: /Volumes/Share/folder)",
                        )
                        .to_owned()
                } else {
                    language
                        .text(
                            "请输入网络共享路径（例如 \\\\server\\share\\folder）",
                            "Enter a network share path (for example \\\\server\\share\\folder)",
                            "ネットワーク共有パスを入力してください（例: \\\\server\\share\\folder）",
                            "네트워크 공유 경로를 입력하세요(예: \\\\server\\share\\folder)",
                        )
                        .to_owned()
                });
            }
            let candidate = std::path::PathBuf::from(trimmed);
            let normalized = core::access::normalize_network_root(&candidate);
            if !core::access::is_network_path(&normalized) {
                return Err(if cfg!(target_os = "macos") {
                    language
                        .text(
                            "请输入已挂载的网络共享目录路径（例如 SMB / NFS / WebDAV 挂载在 /Volumes/... 下的目录）",
                            "Enter a mounted network share folder path (for example an SMB, NFS, or WebDAV volume under /Volumes/...)",
                            "マウント済みのネットワーク共有フォルダーパスを入力してください（例: /Volumes/... 配下の SMB / NFS / WebDAV ボリューム）",
                            "마운트된 네트워크 공유 폴더 경로를 입력하세요(예: /Volumes/... 아래의 SMB / NFS / WebDAV 볼륨)",
                        )
                        .to_owned()
                } else {
                    language
                        .text(
                            "请输入有效的 UNC 网络路径（如 \\\\server\\share\\folder）或已映射的网络盘符路径",
                            "Enter a valid UNC network path (such as \\\\server\\share\\folder) or a mapped network drive path",
                            "有効な UNC ネットワークパス（例: \\\\server\\share\\folder）または割り当て済みネットワークドライブのパスを入力してください",
                            "유효한 UNC 네트워크 경로(예: \\\\server\\share\\folder) 또는 연결된 네트워크 드라이브 경로를 입력하세요",
                        )
                        .to_owned()
                });
            }
            if !normalized.is_dir() {
                return Err(language
                    .text(
                        "无法访问网络文件夹，请确认共享在线且当前账户有权访问",
                        "Could not access the network folder; check that the share is online and accessible to this account",
                        "ネットワークフォルダーにアクセスできませんでした。共有がオンラインで現在のアカウントからアクセス可能か確認してください",
                        "네트워크 폴더에 접근할 수 없습니다. 공유가 온라인 상태이고 현재 계정에 접근 권한이 있는지 확인하세요",
                    )
                    .to_owned());
            }
            core::access::reject_network_root_reparse(&normalized).map_err(|_| {
                language
                    .text(
                        "该网络目录包含受限链接，无法授权",
                        "This network folder contains a restricted link and cannot be authorized",
                        "このネットワークフォルダーには制限付きリンクが含まれているため認可できません",
                        "이 네트워크 폴더에는 제한된 링크가 포함되어 있어 권한을 부여할 수 없습니다",
                    )
                    .to_owned()
            })?;
            core::handle::open_directory(&normalized).map_err(|_| {
                language
                    .text(
                        "无法访问网络文件夹，请确认共享在线且当前账户有权访问",
                        "Could not access the network folder; check that the share is online and accessible to this account",
                        "ネットワークフォルダーにアクセスできませんでした。共有がオンラインで現在のアカウントからアクセス可能か確認してください",
                        "네트워크 폴더에 접근할 수 없습니다. 공유가 온라인 상태이고 현재 계정에 접근 권한이 있는지 확인하세요",
                    )
                    .to_owned()
            })?;
            let needle = normalized.to_string_lossy().to_lowercase();
            let resolved = existing
                .unwrap_or_default()
                .into_iter()
                .find(|item| {
                    core::access::is_network_path(item)
                        && item.to_string_lossy().to_lowercase() == needle
                })
                .unwrap_or(normalized);
            Ok(resolved.to_string_lossy().into_owned())
        }
    })
    .await
    .map_err(|_| {
        profile::msg(
            "网络路径校验未能完成",
            "Network folder validation did not complete",
            "ネットワークパスの検証が完了しませんでした",
            "네트워크 경로 확인이 완료되지 않았습니다",
        )
    })?
}
#[tauri::command]
fn open_local_folder(
    app: tauri::AppHandle,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    app.opener()
        .open_path(state.profile.home.to_string_lossy(), None::<&str>)
        .map_err(|_| {
            profile::msg(
                "无法打开本机配置文件夹",
                "Could not open the local configuration folder",
                "ローカル設定フォルダーを開けませんでした",
                "로컬 구성 폴더를 열지 못했습니다",
            )
        })
}
#[tauri::command]
fn open_index_folder(
    app: tauri::AppHandle,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    let path = state.index_folder_path();
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|_| {
            profile::msg(
                "无法打开索引目录",
                "Could not open the index directory",
                "インデックスディレクトリを開けませんでした",
                "인덱스 디렉터리를 열지 못했습니다",
            )
        })
}
#[tauri::command]
async fn can_prune_audit(state: tauri::State<'_, Services>) -> Result<bool, String> {
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || controller.can_prune_audit())
        .await
        .map_err(|_| {
            profile::msg(
                "核实令牌列表任务未完成",
                "Verifying the token store did not complete",
                "トークン一覧の確認が完了しませんでした",
                "토큰 목록 확인이 완료되지 않았습니다",
            )
        })
}
#[tauri::command]
async fn clear_logs(
    scope: Option<service::ClearLogsScope>,
    app: tauri::AppHandle,
    state: tauri::State<'_, Services>,
) -> Result<service::ClearLogsOutcome, String> {
    let generations = || (state.api.audit().cleared_seq(), state.logs.cleared_seq());
    let before = generations();
    let outcome = state
        .clear_logs(scope.unwrap_or(service::ClearLogsScope::All))
        .await;
    if before != generations() {
        state.history.close(None);
        let _ = app.emit("bridge-log-gap", "cleared");
    }
    outcome
}
#[tauri::command]
fn open_logs_folder(
    kind: Option<String>,
    app: tauri::AppHandle,
    state: tauri::State<'_, Services>,
) -> Result<(), String> {
    let preferred = if kind.as_deref() == Some("runtime") {
        state.profile.home.join("server.log")
    } else {
        state.profile.home.join("audit.log")
    };
    if preferred.is_file() {
        app.opener().reveal_item_in_dir(&preferred).map_err(|_| {
            profile::msg(
                "无法定位日志文件",
                "Could not locate the log file",
                "ログファイルを特定できませんでした",
                "로그 파일을 찾지 못했습니다",
            )
        })
    } else {
        app.opener()
            .open_path(state.profile.home.to_string_lossy(), None::<&str>)
            .map_err(|_| {
                profile::msg(
                    "无法打开日志目录",
                    "Could not open the log directory",
                    "ログディレクトリを開けませんでした",
                    "로그 디렉터리를 열지 못했습니다",
                )
            })
    }
}
#[tauri::command]
async fn export_logs(
    default_name: String,
    format: String,
    content: Option<String>,
    filter: Option<log_history::Filter>,
    coverage: Option<String>,
    redact_private: Option<bool>,
    app: tauri::AppHandle,
    state: tauri::State<'_, Services>,
) -> Result<Option<String>, String> {
    if filter.is_some() == content.is_some() {
        return Err(profile::msg(
            "导出参数无效，请重新打开导出窗口",
            "Invalid export parameters. Reopen the export dialog and try again.",
            "エクスポート引数が無効です。出力画面を開き直してください。",
            "내보내기 매개변수가 올바르지 않습니다. 내보내기 창을 다시 열어 주세요.",
        ));
    }
    let content = content.unwrap_or_default();
    const MAX_EXPORT_BYTES: usize = log_history::MAX_BYTES;
    if content.len() > MAX_EXPORT_BYTES {
        return Err("EXPORT_TOO_LARGE".to_owned());
    }
    let (ext, filter_name) = match format.as_str() {
        "jsonl" => ("jsonl", "JSON Lines (*.jsonl)"),
        "csv" => ("csv", "CSV (*.csv)"),
        _ => {
            return Err(profile::msg(
                "不支持的导出格式",
                "Unsupported export format",
                "未対応のエクスポート形式です",
                "지원되지 않는 내보내기 형식입니다",
            ));
        }
    };
    let clean_name: String = default_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(96)
        .collect();
    let file_name = if clean_name.is_empty() {
        format!("muselink-logs.{ext}")
    } else if clean_name
        .to_ascii_lowercase()
        .ends_with(&format!(".{ext}"))
    {
        clean_name
    } else {
        format!("{clean_name}.{ext}")
    };
    let language = state.desktop_state().language;
    let redact_private = redact_private.unwrap_or(true);
    let controller = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::Write;
        let history = filter
            .as_ref()
            .map(|f| controller.history.get(&f.id))
            .transpose()?;
        let picked = app
            .dialog()
            .file()
            .set_title(language.text(
                "导出日志",
                "Export logs",
                "ログをエクスポート",
                "로그 내보내기",
            ))
            .set_file_name(&file_name)
            .add_filter(filter_name, &[ext])
            .blocking_save_file();
        let Some(target) = picked else {
            return Ok(None);
        };
        let mut path = target.into_path().map_err(|_| {
            profile::msg(
                "无法解析导出文件路径",
                "Could not parse the export file path",
                "エクスポート先のファイルパスを解析できませんでした",
                "내보내기 파일 경로를 구문 분석하지 못했습니다",
            )
        })?;
        if path.extension().is_none() {
            path.set_extension(ext);
        }
        let snapshot = controller.snapshot();
        let install_kind = updater::install_kind(&controller.profile).as_str();
        let redact =
            |raw: &str| controller.logs.redact_text(&controller.api.audit().redact_text(raw));
        let body = if history.is_some() && ext == "csv" {
            log_history::CSV_HEADER.into()
        } else {
            redact(&content)
        };
        let coverage = coverage.as_deref().map(redact);
        let header = export_payload(
            &snapshot,
            install_kind,
            ext,
            &body,
            redact_private,
            coverage.as_deref(),
        );
        let literals = collect_export_private_literals(&snapshot);
        core::handle::write_user_export_file(&path, |file| {
            file.write_all(header.as_bytes())?;
            if let (Some(rows), Some(filter)) = (&history, &filter) {
                rows.write(filter, ext, &mut *file, |chunk| {
                    let clean = redact(chunk);
                    if redact_private {
                        core::audit::redact_export_private(&clean, &literals)
                    } else {
                        clean
                    }
                })?;
            }
            if file.metadata()?.len() > MAX_EXPORT_BYTES as u64 {
                return Err(std::io::ErrorKind::FileTooLarge.into());
            }
            Ok(())
        })
        .map_err(|err| match err.kind() {
            std::io::ErrorKind::FileTooLarge => "EXPORT_TOO_LARGE".to_owned(),
            std::io::ErrorKind::Interrupted => log_history::expired(),
            _ => profile::msg(
                "写入导出文件失败，请检查目标目录权限",
                "Writing the export file failed; check the target folder permissions",
                "エクスポートファイルの書き込みに失敗しました。出力先フォルダーの権限を確認してください",
                "내보내기 파일 쓰기에 실패했습니다. 대상 폴더 권한을 확인하세요",
            ),
        })?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|_| {
        profile::msg(
            "导出日志任务未完成",
            "The log export task did not complete",
            "ログのエクスポートが完了しませんでした",
            "로그 내보내기 작업이 완료되지 않았습니다",
        )
    })?
}

fn collect_export_private_literals(snapshot: &service::Snapshot) -> Vec<String> {
    let mut literals = Vec::new();
    if let Some(url) = &snapshot.status.url {
        literals.push(url.clone());
    }
    if !snapshot.desktop.provider.hostname.trim().is_empty() {
        literals.push(snapshot.desktop.provider.hostname.clone());
    }
    if !snapshot.desktop.provider.tunnel_id.trim().is_empty() {
        literals.push(snapshot.desktop.provider.tunnel_id.clone());
    }
    if let Some(saved) = &snapshot.desktop.saved_cloudflare {
        if !saved.hostname.trim().is_empty() {
            literals.push(saved.hostname.clone());
        }
        if !saved.tunnel_id.trim().is_empty() {
            literals.push(saved.tunnel_id.clone());
        }
    }
    if !snapshot.home.trim().is_empty() {
        literals.push(snapshot.home.clone());
    }
    if let Some(policy) = &snapshot.file_access {
        for path in policy.roots.values().chain(policy.network_roots.values()) {
            literals.push(path.to_string_lossy().into_owned());
        }
    }
    literals
}

fn csv_escape_cell(value: &str) -> String {
    // Defuse spreadsheet formula injection (`=`, `+`, `-`, `@`, tab, CR) on untrusted
    // Muse-controlled fields in BOM-prefixed Excel CSV exports.
    let safe: std::borrow::Cow<'_, str> = if value
        .as_bytes()
        .first()
        .is_some_and(|b| matches!(b, b'=' | b'+' | b'-' | b'@' | b'\t' | b'\r'))
    {
        std::borrow::Cow::Owned(format!("'{value}"))
    } else {
        std::borrow::Cow::Borrowed(value)
    };
    if safe.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe.into_owned()
    }
}

#[cfg(test)]
fn prepare_export_payload(
    snapshot: &service::Snapshot,
    install_kind: &str,
    format: &str,
    token_redacted_content: &str,
    redact_private: bool,
) -> String {
    export_payload(
        snapshot,
        install_kind,
        format,
        token_redacted_content,
        redact_private,
        None,
    )
}

fn export_payload(
    snapshot: &service::Snapshot,
    install_kind: &str,
    format: &str,
    token_redacted_content: &str,
    redact_private: bool,
    coverage: Option<&str>,
) -> String {
    let body = if redact_private {
        let literals = collect_export_private_literals(snapshot);
        core::audit::redact_export_private(token_redacted_content, &literals)
    } else {
        token_redacted_content.to_owned()
    };
    let configured_https_port =
        if snapshot.desktop.provider.kind == profile::ProviderKind::CloudflareNamed {
            None
        } else {
            Some(snapshot.desktop.provider.effective_https_port())
        };
    let exposure = match snapshot.desktop.provider.kind {
        profile::ProviderKind::TailscaleServe => "tailnet",
        profile::ProviderKind::Tailscale | profile::ProviderKind::CloudflareNamed => "public",
    };
    let index_state = serde_json::to_value(&snapshot.index_status)
        .ok()
        .and_then(|v| v.get("state").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| "unknown".into());
    let exported_at = core::audit::now_iso();
    let env_snapshot = json!({
        "kind": "environment",
        "coverage": coverage.and_then(|s| serde_json::from_str::<Value>(s).ok()),
        "ts": exported_at,
        "version": snapshot.version,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "install_kind": install_kind,
        "profile": snapshot.profile,
        "provider": snapshot.desktop.provider.kind,
        "exposure": exposure,
        "configured_https_port": configured_https_port,
        "effective_https_port": snapshot.status.effective_https_port,
        "relocated_from": snapshot.status.relocated_from,
        "api_port": snapshot.status.api_port,
        "health": snapshot.status.health,
        "api_up": snapshot.status.api_up,
        "funnel_up": snapshot.status.funnel_up,
        "dependencies": snapshot.dependencies,
        "index_state": index_state,
        "ntfs_search_service": snapshot.ntfs_search_service,
        "exec_enabled": snapshot.exec_enabled,
        "remote_approval_enabled": snapshot.remote_approval.enabled,
        "redacted_private": redact_private,
    });
    if format == "jsonl" {
        let header_line = serde_json::to_string(&env_snapshot).unwrap_or_default();
        if body.is_empty() {
            format!("{header_line}\n")
        } else {
            format!("{header_line}\n{body}")
        }
    } else {
        let port_label = snapshot
            .status
            .effective_https_port
            .or(configured_https_port)
            .map(|p| p.to_string())
            .unwrap_or_else(|| "none".into());
        let tailscale_ready = snapshot
            .dependencies
            .get("tailscale")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let cloudflared_ready = snapshot
            .dependencies
            .get("cloudflared")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let summary = format!(
            "version={} os={}/{} install={} provider={:?} exposure={} https_port={} api_port={} health={:?} tailscale={} cloudflared={} index={} redacted={}",
            snapshot.version,
            std::env::consts::OS,
            std::env::consts::ARCH,
            install_kind,
            snapshot.desktop.provider.kind,
            exposure,
            port_label,
            snapshot.status.api_port,
            snapshot.status.health,
            tailscale_ready,
            cloudflared_ready,
            index_state,
            redact_private,
        );
        let summary = format!("{summary} coverage={}", coverage.unwrap_or("recent"));
        // Align with the 15 CSV columns produced by log-export-dialog.tsx:
        // ts,kind,category,token_id,token_name,actor,result,method,endpoint,root,path,error,message,bytes,persisted
        let env_row = format!(
            "{},environment,service,,,,info,,,,,,{},,true",
            csv_escape_cell(&exported_at),
            csv_escape_cell(&summary),
        );
        let (bom, rest) = match body.strip_prefix('\u{feff}') {
            Some(stripped) => ("\u{feff}", stripped),
            None => ("", body.as_str()),
        };
        if let Some((first_line, tail)) = rest.split_once("\r\n") {
            format!("{bom}{first_line}\r\n{env_row}\r\n{tail}")
        } else if let Some((first_line, tail)) = rest.split_once('\n') {
            format!("{bom}{first_line}\n{env_row}\n{tail}")
        } else {
            format!("{bom}{env_row}\r\n{rest}")
        }
    }
}
#[tauri::command]
async fn check_legacy(state: tauri::State<'_, Services>) -> Result<legacy::LegacyState, String> {
    let profile = state.profile.clone();
    tauri::async_runtime::spawn_blocking(move || legacy::check_legacy(&profile))
        .await
        .map_err(|_| {
            profile::msg(
                "旧系统检测未完成",
                "The legacy system check did not complete",
                "旧システムの確認が完了しませんでした",
                "이전 시스템 확인이 완료되지 않았습니다",
            )
        })?
}
async fn prior_funnel() -> Option<Value> {
    let exe = tunnel::discover_executable("tailscale.exe")?;
    serde_json::from_str(
        &tunnel::run_cli(&exe, &["funnel", "status", "--json"])
            .await
            .ok()?,
    )
    .ok()
}
#[tauri::command]
async fn takeover_legacy(state: tauri::State<'_, Services>) -> Result<(), String> {
    state.profile.require_production()?;
    state.toggle(false).await?;
    let previous_legacy = state.desktop_state().legacy_api_enabled;
    if !previous_legacy {
        state.set_legacy_api_enabled(true).await?;
    }
    let profile = state.profile.clone();
    let old = prior_funnel().await;
    if let Err(error) =
        tauri::async_runtime::spawn_blocking(move || legacy::takeover(&profile, old))
            .await
            .map_err(|_| {
                profile::msg(
                    "旧系统接管任务中断",
                    "The legacy takeover task was interrupted",
                    "旧システムの引き継ぎタスクが中断されました",
                    "이전 시스템 인계 작업이 중단되었습니다",
                )
            })
            .and_then(|res| res)
    {
        if !previous_legacy {
            let _ = state.set_legacy_api_enabled(false).await;
        }
        return Err(error);
    }
    for _ in 0..20 {
        if tokio::net::TcpStream::connect(("127.0.0.1", state.api.config_snapshot().port))
            .await
            .is_err()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    if let Err(error) = state.toggle(true).await {
        let _ = state.toggle(false).await;
        if !previous_legacy {
            let _ = state.set_legacy_api_enabled(false).await;
        }
        let profile = state.profile.clone();
        let restored =
            tauri::async_runtime::spawn_blocking(move || legacy::restore(&profile)).await;
        if let Ok(Ok(record)) = restored {
            if legacy::restore_funnel(&record).await.is_ok() {
                let _ = legacy::mark_restored(&state.profile);
            }
        }
        return Err(profile::msgf(
            "内置服务接管失败：{}；已尝试按快照恢复，请核对旧系统状态",
            "The built-in service takeover failed: {}; restoring from the snapshot was attempted - check the legacy system state",
            "内蔵サービスの引き継ぎに失敗しました: {}。スナップショットからの復元を試みましたので、旧システムの状態を確認してください",
            "내장 서비스 인계에 실패했습니다: {}. 스냅샷에서 복원을 시도했으니 이전 시스템 상태를 확인하세요",
            &[&error],
        ));
    }
    legacy::mark_active(&state.profile)?;
    state.logs.runtime_entry(
        "info",
        &profile::msg(
            "旧系统已接管，等待 Muse 实际读写验收",
            "The legacy system was taken over; waiting for Muse read/write acceptance",
            "旧システムを引き継ぎました。Muse からの実際の読み書き確認を待機しています",
            "이전 시스템을 인계했습니다. Muse의 실제 읽기/쓰기 확인을 기다리고 있습니다",
        ),
    );
    Ok(())
}
#[tauri::command]
async fn restore_legacy(state: tauri::State<'_, Services>) -> Result<(), String> {
    state.profile.require_production()?;
    state.toggle(false).await?;
    let profile = state.profile.clone();
    let record = tauri::async_runtime::spawn_blocking(move || legacy::restore(&profile))
        .await
        .map_err(|_| {
            profile::msg(
                "旧系统恢复任务中断",
                "The legacy restore task was interrupted",
                "旧システムの復元タスクが中断されました",
                "이전 시스템 복원 작업이 중단되었습니다",
            )
        })??;
    legacy::restore_funnel(&record).await?;
    legacy::mark_restored(&state.profile)?;
    state.logs.runtime_entry(
        "info",
        &profile::msg("旧系统已按原 Enabled/Running 状态恢复，桌面服务保持暂停", "The legacy system was restored to its original Enabled/Running state; the desktop service stays paused", "旧システムを元の Enabled/Running 状態へ復元しました。デスクトップサービスは一時停止のままです", "이전 시스템을 원래의 Enabled/Running 상태로 복원했습니다. 데스크톱 서비스는 일시 중지 상태로 유지됩니다"),
    );
    Ok(())
}
#[tauri::command]
async fn check_tailscale_preflight(
    force: Option<bool>,
    state: tauri::State<'_, Services>,
) -> Result<Option<tunnel::TailscalePreflight>, String> {
    Ok(state.tailscale_preflight(force == Some(true)).await)
}
#[tauri::command]
fn open_tool_setup(tool: String, app: tauri::AppHandle) -> Result<(), String> {
    let url = match tool.as_str() {
        "tailscale" => {
            if cfg!(target_os = "macos") {
                "https://tailscale.com/download/mac"
            } else if cfg!(target_os = "linux") {
                "https://tailscale.com/download/linux"
            } else {
                "https://tailscale.com/download/windows"
            }
        }
        "tailscale_login" => {
            if cfg!(target_os = "macos") {
                "https://tailscale.com/docs/install/mac"
            } else if cfg!(target_os = "linux") {
                "https://tailscale.com/docs/install/linux"
            } else {
                "https://tailscale.com/docs/install/windows"
            }
        }
        "tailscale_funnel" => "https://tailscale.com/docs/features/tailscale-funnel#enable-funnel",
        "tailscale_serve" => "https://tailscale.com/docs/features/tailscale-serve",
        "tailscale_dns" => "https://login.tailscale.com/admin/dns",
        "tailscale_acls" => "https://login.tailscale.com/admin/acls",
        "cloudflared" => {
            "https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/"
        }
        "domains" => "https://dash.cloudflare.com/",
        "everything" => {
            if cfg!(windows) {
                "https://www.voidtools.com/support/everything/installing_everything/"
            } else if cfg!(target_os = "macos") {
                return Err(
                    profile::msg(
                    "Everything 仅支持 Windows；macOS 使用系统自带的 Spotlight 搜索，无需安装",
                    "Everything is Windows-only; macOS uses the built-in Spotlight search and needs no installation",
                    "Everything は Windows 専用です。macOS は標準の Spotlight 検索を使用するためインストール不要です",
                    "Everything은 Windows 전용입니다. macOS는 기본 내장 Spotlight 검색을 사용하므로 설치할 필요가 없습니다",
                )
                        .into(),
                );
            } else {
                return Err(profile::msg(
                    "Everything 仅支持 Windows",
                    "Everything is Windows-only",
                    "Everything は Windows 専用です",
                    "Everything은 Windows 전용입니다",
                ));
            }
        }
        "macos_full_disk_access" if cfg!(target_os = "macos") => {
            #[cfg(target_os = "macos")]
            if objc2::available!(macos = 10.14) {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"
            } else {
                "x-apple.systempreferences:com.apple.preference.security?Privacy"
            }
            #[cfg(not(target_os = "macos"))]
            unreachable!()
        }
        "os_sharing_settings" => {
            if cfg!(windows) {
                "ms-settings:network-advancedsettings"
            } else if cfg!(target_os = "macos") {
                "x-apple.systempreferences:com.apple.Sharing-Settings.extension"
            } else {
                return Err(profile::msg(
                    "当前系统暂不支持直接打开共享设置，请使用下方排查命令检查",
                    "Opening sharing settings directly is not supported on this OS; use the commands below to inspect",
                    "この OS では共有設定を直接開けません。下のコマンドで確認してください",
                    "이 OS에서는 공유 설정을 직접 열 수 없습니다. 아래 명령으로 확인하세요",
                ));
            }
        }
        "os_remote_desktop_settings" => {
            if cfg!(windows) {
                "ms-settings:remotedesktop"
            } else if cfg!(target_os = "macos") {
                "x-apple.systempreferences:com.apple.Sharing-Settings.extension"
            } else {
                return Err(profile::msg(
                    "当前系统暂不支持直接打开远程桌面设置，请使用下方排查命令检查",
                    "Opening remote desktop settings directly is not supported on this OS; use the commands below to inspect",
                    "この OS ではリモートデスクトップ設定を直接開けません。下のコマンドで確認してください",
                    "이 OS에서는 원격 데스크톱 설정을 직접 열 수 없습니다. 아래 명령으로 확인하세요",
                ));
            }
        }
        _ => {
            return Err(profile::msg(
                "未知帮助入口",
                "Unknown help entry",
                "不明なヘルプ項目です",
                "알 수 없는 도움말 항목입니다",
            ));
        }
    };
    app.opener().open_url(url, None::<&str>).map_err(|_| {
        profile::msg(
            "无法打开帮助页面",
            "Could not open the help page",
            "ヘルプページを開けませんでした",
            "도움말 페이지를 열지 못했습니다",
        )
    })
}
#[tauri::command]
fn open_tailscale_auth_url(url: String, app: tauri::AppHandle) -> Result<(), String> {
    let trimmed = url.trim();
    if !tunnel::is_valid_tailscale_auth_url(trimmed) {
        return Err(profile::msg(
            "不支持打开该授权链接",
            "Opening this authorization link is not supported",
            "この認可リンクを開くことはできません",
            "이 승인 링크는 열 수 없습니다",
        ));
    }
    app.opener().open_url(trimmed, None::<&str>).map_err(|_| {
        profile::msg(
            "无法打开 Tailscale 授权页面",
            "Could not open the Tailscale authorization page",
            "Tailscale の認可ページを開けませんでした",
            "Tailscale 승인 페이지를 열지 못했습니다",
        )
    })
}
#[tauri::command]
async fn cloudflare_action(
    action: String,
    name: Option<String>,
    hostname: Option<String>,
    state: tauri::State<'_, Services>,
) -> Result<Value, String> {
    state.profile.require_production()?;
    let exe = tunnel::discover_executable("cloudflared.exe").ok_or(profile::msg(
        "请先安装 cloudflared",
        "Install cloudflared first",
        "先に cloudflared をインストールしてください",
        "먼저 cloudflared를 설치하세요",
    ))?;
    match action.as_str() {
        "login" => {
            let mut cmd = tunnel::command(&exe);
            cmd.args(["tunnel", "login"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let result = tokio::time::timeout(Duration::from_secs(180), cmd.status())
                .await
                .map_err(|_| {
                    profile::msg(
                        "授权等待超时，请在浏览器完成后重试",
                        "Waiting for authorization timed out; finish in the browser and try again",
                        "認可の待機がタイムアウトしました。ブラウザーで完了してから再試行してください",
                        "인증 대기 시간이 초과되었습니다. 브라우저에서 완료한 뒤 다시 시도하세요",
                    )
                })?
                .map_err(|_| {
                    profile::msg(
                        "无法启动浏览器授权",
                        "Could not start the browser authorization",
                        "ブラウザー認可を開始できませんでした",
                        "브라우저 인증을 시작하지 못했습니다",
                    )
                })?;
            if !result.success() {
                return Err(profile::msg(
                    "Cloudflare 登录未完成，请检查浏览器授权和域名账户",
                    "The Cloudflare sign-in did not complete; check the browser authorization and the domain account",
                    "Cloudflare へのサインインが完了しませんでした。ブラウザー認可とドメインアカウントを確認してください",
                    "Cloudflare 로그인이 완료되지 않았습니다. 브라우저 인증과 도메인 계정을 확인하세요",
                ));
            }
            Ok(
                json!({"message": profile::msg("授权已完成，请刷新隧道列表", "Authorization is complete; refresh the tunnel list", "認可が完了しました。トンネル一覧を更新してください", "인증이 완료되었습니다. 터널 목록을 새로 고치세요")}),
            )
        }
        "list" => {
            let raw = tunnel::run_cli(&exe, &["tunnel", "list", "--output", "json"]).await?;
            let tunnels: Vec<Value> = serde_json::from_str(&raw).map_err(|_| {
                profile::msg(
                    "隧道列表解析失败",
                    "Failed to parse the tunnel list",
                    "トンネル一覧の解析に失敗しました",
                    "터널 목록을 구문 분석하지 못했습니다",
                )
            })?;
            Ok(
                json!({"tunnels":tunnels.iter().map(|v|json!({"id":v["id"],"name":v["name"]})).collect::<Vec<_>>() }),
            )
        }
        "create" => {
            let name = name.ok_or(profile::msg(
                "请输入新隧道名称",
                "Enter a name for the new tunnel",
                "新しいトンネル名を入力してください",
                "새 터널 이름을 입력하세요",
            ))?;
            if name.is_empty()
                || name.len() > 64
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return Err(profile::msg(
                    "隧道名称仅使用英文字母、数字、短横线和下划线",
                    "Tunnel names may only use letters, digits, hyphens, and underscores",
                    "トンネル名には英数字・ハイフン・アンダースコアのみ使用できます",
                    "터널 이름은 영문자, 숫자, 하이픈, 밑줄만 사용할 수 있습니다",
                ));
            }
            tunnel::run_cli(&exe, &["tunnel", "create", &name]).await?;
            Ok(
                json!({"message": profile::msg("隧道已创建，请刷新列表选择；凭证仅由 cloudflared 保存于本机", "The tunnel was created; refresh the list to select it. Credentials are kept on this device by cloudflared only", "トンネルを作成しました。一覧を更新して選択してください。認証情報は cloudflared によりローカルのみに保存されます", "터널을 생성했습니다. 목록을 새로 고쳐 선택하세요. 자격 증명은 cloudflared가 로컬에만 저장합니다")}),
            )
        }
        "route" => {
            let settings = ProviderSettings {
                kind: profile::ProviderKind::CloudflareNamed,
                tunnel_id: name.ok_or(profile::msg(
                    "请选择隧道",
                    "Select a tunnel",
                    "トンネルを選択してください",
                    "터널을 선택하세요",
                ))?,
                hostname: hostname.ok_or(profile::msg(
                    "请输入主机名",
                    "Enter a hostname",
                    "ホスト名を入力してください",
                    "호스트 이름을 입력하세요",
                ))?,
                ..ProviderSettings::default()
            };
            tunnel::validate_provider(&settings)?;
            tunnel::run_cli(
                &exe,
                &[
                    "tunnel",
                    "route",
                    "dns",
                    &settings.tunnel_id,
                    &settings.hostname,
                ],
            )
            .await?;
            Ok(
                json!({"message": profile::msg("主机名绑定完成，可以保存并测试连接", "The hostname was bound; you can save and test the connection", "ホスト名の紐付けが完了しました。保存して接続をテストできます", "호스트 이름 연결이 완료되었습니다. 저장한 뒤 연결을 테스트할 수 있습니다")}),
            )
        }
        _ => Err(profile::msg(
            "未知连接向导操作",
            "Unknown connection wizard action",
            "不明な接続ウィザード操作です",
            "알 수 없는 연결 마법사 작업입니다",
        )),
    }
}
fn stage_connect_error_message(agent_mode: bool, tailnet_only: bool, is_windows: bool) -> String {
    let base = if agent_mode {
        if tailnet_only {
            profile::msg(
                "本机自检未能确认 Tailnet 入口（常见于本机代理/VPN 分流或回环限制，不代表对端不可达），请直接由 Muse 实测",
                "Local self-check could not confirm the tailnet entry (often due to local proxy/VPN routing or loopback limits, not peer unreachability); verify directly from Muse",
                "ローカル自己チェックで Tailnet エントリを確認できませんでした（ローカルのプロキシ／VPN ルーティングやループバック制限によることが多く、外部から到達不能とは限りません）。Muse から直接接続して確認してください",
                "로컬 자가 진단으로 Tailnet 진입점을 확인하지 못했습니다(로컬 프록시/VPN 라우팅이나 루프백 제한 때문인 경우가 많으며 원격 접속 불가를 의미하지 않습니다). Muse에서 직접 연결해 확인하세요",
            )
        } else {
            profile::msg(
                "本机自检未能确认公网入口（常见于本机代理/VPN 或路由器不支持回流，不代表对端不可达），请直接由 Muse 实测",
                "Local self-check could not confirm the public entry (often due to local proxy/VPN or lack of NAT hairpinning, not peer unreachability); verify directly from Muse",
                "ローカル自己チェックで公開エントリを確認できませんでした（ローカルのプロキシ／VPN やルーターのヘアピン非対応によることが多く、外部から到達不能とは限りません）。Muse から直接接続して確認してください",
                "로컬 자가 진단으로 공용 진입점을 확인하지 못했습니다(로컬 프록시/VPN 또는 라우터 NAT 헤어핀 미지원 때문인 경우가 많으며 원격 접속 불가를 의미하지 않습니다). Muse에서 직접 연결해 확인하세요",
            )
        }
    } else if tailnet_only {
        profile::msg(
            "Tailnet 请求失败，请检查 Tailscale 登录、DNS 和证书",
            "The tailnet request failed; check the Tailscale sign-in, DNS, and certificate",
            "Tailnet へのリクエストに失敗しました。Tailscale のサインイン、DNS、証明書を確認してください",
            "Tailnet 요청에 실패했습니다. Tailscale 로그인, DNS, 인증서를 확인하세요",
        )
    } else {
        profile::msg(
            "公网请求失败，请检查网络、DNS 和证书",
            "The public request failed; check the network, DNS, and certificate",
            "パブリックへのリクエストに失敗しました。ネットワーク、DNS、証明書を確認してください",
            "공용 요청에 실패했습니다. 네트워크, DNS, 인증서를 확인하세요",
        )
    };

    let loopback_hint = if is_windows {
        profile::msg(
            "若 Muse 端也无法访问，先运行 ping 127.0.0.1 检查本机回环；若回环不通，可用管理员权限关闭再重新开启 Windows 防火墙以重建 WFP 过滤表。",
            "If Muse cannot reach it either, run ping 127.0.0.1 first to check loopback; if loopback fails, toggle Windows Firewall off and back on as administrator to rebuild the WFP filter table.",
            "Muse 側からも到達できない場合は、まず ping 127.0.0.1 でローカルループバックを確認し、疎通しない場合は管理者権限で Windows ファイアウォールをオフ→オンにして WFP フィルターテーブルを再構築してください。",
            "Muse 쪽에서도 연결되지 않으면 먼저 ping 127.0.0.1로 로컬 루프백을 확인하고, 루프백 자체가 응답하지 않으면 관리자 권한으로 Windows 방화벽을 껐다가 다시 켜서 WFP 필터 테이블을 재구성하세요.",
        )
    } else {
        profile::msg(
            "若 Muse 端也无法访问，请先运行 ping 127.0.0.1 检查本机回环。",
            "If Muse cannot reach it either, run ping 127.0.0.1 first to check local loopback.",
            "Muse 側からも到達できない場合は、まず ping 127.0.0.1 でローカルループバックを確認してください。",
            "Muse 쪽에서도 연결되지 않으면 먼저 ping 127.0.0.1로 로컬 루프백을 확인하세요.",
        )
    };

    let trimmed_base = base.trim_end_matches(['。', '.']);
    let sep = match profile::current_language() {
        profile::Language::Chinese | profile::Language::Japanese => "。",
        profile::Language::English | profile::Language::Korean => ". ",
    };
    format!("{trimmed_base}{sep}{loopback_hint}")
}

#[tauri::command]
async fn test_public_connection(
    agent: Option<bool>,
    state: tauri::State<'_, Services>,
) -> Result<Value, String> {
    state.profile.require_production()?;
    let status = state.status();
    if !status.api_up || !status.funnel_up {
        return Err(profile::msg(
            "请先开启并配置连接",
            "Turn on and configure the connection first",
            "先に接続を有効にして設定してください",
            "먼저 연결을 켜고 구성하세요",
        ));
    }
    let tailnet_only = state.desktop_state().provider.kind == profile::ProviderKind::TailscaleServe;
    let pick2 = |tailnet_zh: &'static str,
                 tailnet_en: &'static str,
                 tailnet_ja: &'static str,
                 tailnet_ko: &'static str,
                 public_zh: &'static str,
                 public_en: &'static str,
                 public_ja: &'static str,
                 public_ko: &'static str|
     -> String {
        if tailnet_only {
            profile::msg(tailnet_zh, tailnet_en, tailnet_ja, tailnet_ko)
        } else {
            profile::msg(public_zh, public_en, public_ja, public_ko)
        }
    };
    let url = status.url.as_ref().ok_or_else(|| {
        pick2(
            "尚未取得 Tailnet 地址",
            "No tailnet address yet",
            "Tailnet アドレスがまだ取得できていません",
            "아직 Tailnet 주소를 가져오지 못했습니다",
            "尚未取得公网地址",
            "No public address yet",
            "パブリックアドレスがまだ取得できていません",
            "아직 공용 주소를 가져오지 못했습니다",
        )
    })?;
    let parsed = reqwest::Url::parse(&url).map_err(|_| {
        pick2(
            "Tailnet 地址无效",
            "The tailnet address is invalid",
            "Tailnet アドレスが無効です",
            "Tailnet 주소가 올바르지 않습니다",
            "公网地址无效",
            "The public address is invalid",
            "パブリックアドレスが無効です",
            "공용 주소가 올바르지 않습니다",
        )
    })?;
    if parsed.scheme() != "https"
        || parsed.username() != ""
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(profile::msg(
            "连接测试只允许经过 TLS 的已配置入口",
            "Connection tests may only use the configured TLS entry",
            "接続テストは TLS を経由する設定済みエントリのみ使用できます",
            "연결 테스트는 TLS를 거치는 구성된 진입점만 사용할 수 있습니다",
        ));
    }
    let is_ts_net = parsed
        .host_str()
        .is_some_and(|h| h.to_ascii_lowercase().ends_with(".ts.net"));
    let client = public_http_client(is_ts_net)?;
    let agent_context = if agent.unwrap_or(false) {
        Some(state.agent_probe_context().await?)
    } else {
        if !state.legacy_api_ready() {
            return Err(profile::msg(
                "请先生成 Muse 专用令牌，或在「设置 → 兼容性」开启旧版 /api 接口",
                "Generate a Muse token first, or enable the legacy /api interface in Settings \u{2192} Compatibility",
                "先に Muse 専用トークンを生成するか、「設定 → 互換性」で旧版 /api インターフェースを有効にしてください",
                "먼저 Muse 전용 토큰을 생성하거나 「설정 → 호환성」에서 구버전 /api 인터페이스를 활성화하세요",
            ));
        }
        None
    };
    let (route, credential) = match &agent_context {
        Some((probe_secret, _, _, _)) => ("/agent/v1/health", probe_secret.clone()),
        None => ("/api/health?compact=1", state.api.token()),
    };
    let endpoint = parsed.join(route).map_err(|_| {
        pick2(
            "Tailnet 地址无效",
            "The tailnet address is invalid",
            "Tailnet アドレスが無効です",
            "Tailnet 주소가 올바르지 않습니다",
            "公网地址无效",
            "The public address is invalid",
            "パブリックアドレスが無効です",
            "공용 주소가 올바르지 않습니다",
        )
    })?;
    let result: Result<(), (String, String, bool)> = async {
        let mut response = client
            .get(endpoint)
            .bearer_auth(&credential)
            .send()
            .await
            .map_err(|err| {
                let msg = stage_connect_error_message(
                    agent_context.is_some(),
                    tailnet_only,
                    cfg!(windows),
                );
                (
                    msg,
                    format!(
                        "stage=connect {}",
                        summarize_public_probe_reqwest_error(&err)
                    ),
                    true,
                )
            })?;
        if response.status() != reqwest::StatusCode::OK {
            let msg = pick2(
                "Tailnet 入口没有返回成功健康响应",
                "The tailnet entry did not return a successful health response",
                "Tailnet エントリから正常なヘルス応答が返されませんでした",
                "Tailnet 진입점에서 정상적인 상태 응답을 받지 못했습니다",
                "公网入口没有返回成功健康响应",
                "The public entry did not return a successful health response",
                "パブリックエントリから正常なヘルス応答が返されませんでした",
                "공용 진입점에서 정상적인 상태 응답을 받지 못했습니다",
            );
            return Err((
                msg,
                format!("stage=status http={}", response.status().as_u16()),
                false,
            ));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|err| {
            let msg = pick2(
                "Tailnet 响应读取失败",
                "Reading the tailnet response failed",
                "Tailnet 応答の読み取りに失敗しました",
                "Tailnet 응답을 읽지 못했습니다",
                "公网响应读取失败",
                "Reading the public response failed",
                "パブリック応答の読み取りに失敗しました",
                "공용 응답을 읽지 못했습니다",
            );
            (
                msg,
                format!(
                    "stage=read received={}B {}",
                    bytes.len(),
                    summarize_public_probe_reqwest_error(&err)
                ),
                true,
            )
        })? {
            if bytes.len() + chunk.len() > 65536 {
                let msg = pick2(
                    "Tailnet 响应超出健康接口限制",
                    "The tailnet response exceeds the health endpoint limit",
                    "Tailnet 応答がヘルスエンドポイントの制限を超えました",
                    "Tailnet 응답이 상태 엔드포인트 제한을 초과했습니다",
                    "公网响应超出健康接口限制",
                    "The public response exceeds the health endpoint limit",
                    "パブリック応答がヘルスエンドポイントの制限を超えました",
                    "공용 응답이 상태 엔드포인트 제한을 초과했습니다",
                );
                return Err((msg, "stage=read payload_too_large>65536B".into(), false));
            }
            bytes.extend_from_slice(&chunk);
        }
        let body: Value = serde_json::from_slice(&bytes).map_err(|_| {
            let msg = pick2(
                "Tailnet 响应不是文件服务 JSON",
                "The tailnet response is not file-service JSON",
                "Tailnet 応答はファイルサービスの JSON ではありません",
                "Tailnet 응답은 파일 서비스 JSON이 아닙니다",
                "公网响应不是文件服务 JSON",
                "The public response is not file-service JSON",
                "パブリック応答はファイルサービスの JSON ではありません",
                "공용 응답은 파일 서비스 JSON이 아닙니다",
            );
            (
                msg,
                format!("stage=json invalid_json bytes={}", bytes.len()),
                false,
            )
        })?;
        let matches_protocol = if agent_context.is_some() {
            core::api::matches_agent_health(&body)
        } else {
            body["ok"] == true && body["version"] == "0.3"
        };
        if !matches_protocol {
            let msg = pick2(
                "Tailnet 响应与文件协议不匹配",
                "The tailnet response does not match the file protocol",
                "Tailnet 応答がファイルプロトコルと一致しません",
                "Tailnet 응답이 파일 프로토콜과 일치하지 않습니다",
                "公网响应与文件协议不匹配",
                "The public response does not match the file protocol",
                "パブリック応答がファイルプロトコルと一致しません",
                "공용 응답이 파일 프로토콜과 일치하지 않습니다",
            );
            return Err((
                msg,
                format!("stage=protocol unexpected_payload bytes={}", bytes.len()),
                false,
            ));
        }
        Ok(())
    }
    .await;
    if let Some((_probe_secret, probe_guard, token_version, policy)) = agent_context {
        drop(probe_guard);
        let inconclusive = result.as_ref().err().is_some_and(|(_, _, inc)| *inc);
        state
            .mark_agent_public_result(
                &status,
                token_version.as_deref(),
                &policy,
                result.is_ok(),
                inconclusive,
                result.as_ref().err().map(|(_, detail, _)| detail.as_str()),
            )
            .await?;
        return match result {
            Ok(()) => Ok(json!({
                "verified": true,
                "inconclusive": false,
                "message": pick2("Muse 专用令牌的 Tailnet 验证通过", "The Muse token passed tailnet verification", "Muse 専用トークンの Tailnet 検証に合格しました", "Muse 전용 토큰이 Tailnet 검증을 통과했습니다", "Muse 专用令牌的公网验证通过", "The Muse token passed public verification", "Muse 専用トークンのパブリック検証に合格しました", "Muse 전용 토큰이 공용 검증을 통과했습니다")
            })),
            Err((msg, _, true)) => Ok(json!({
                "verified": false,
                "inconclusive": true,
                "message": msg
            })),
            Err((msg, _, false)) => Err(msg),
        };
    }
    match result {
        Ok(()) => {
            state.mark_public_result(
                &status,
                true,
                &pick2("Tailnet 健康接口已验证；仍需 Muse 来源端读写验收", "The tailnet health endpoint is verified; Muse-side read/write acceptance is still required", "Tailnet ヘルスエンドポイントは検証済みです。Muse 側の読み書き受け入れがまだ必要です", "Tailnet 상태 엔드포인트는 확인되었습니다. Muse 측 읽기/쓰기 승인이 아직 필요합니다", "公网健康接口已验证；仍需 Muse 来源端读写验收", "The public health endpoint is verified; Muse-side read/write acceptance is still required", "パブリックヘルスエンドポイントは検証済みです。Muse 側の読み書き受け入れがまだ必要です", "공용 상태 엔드포인트는 확인되었습니다. Muse 측 읽기/쓰기 승인이 아직 필요합니다"),
            )?;
            state.logs.runtime_event(
                core::audit::RuntimeLogCategory::Health,
                "info",
                &profile::msg(
                    "入口健康检查已通过（旧版 /api）",
                    "Entry health check passed (legacy /api)",
                    "エントリのヘルスチェックに合格しました（旧版 /api）",
                    "진입점 상태 검사를 통과했습니다(구버전 /api)",
                ),
            );
            Ok(json!({
                "verified": true,
                "inconclusive": false,
                "message": pick2("Tailnet 健康接口验证通过，尚未代替 Muse 读写验收", "The tailnet health endpoint passed verification; this does not replace Muse read/write acceptance", "Tailnet ヘルスエンドポイントの検証に合格しましたが、Muse の読み書き受け入れに代わるものではありません", "Tailnet 상태 엔드포인트 검증을 통과했지만, Muse 읽기/쓰기 승인을 대체하지는 않습니다", "公网健康接口验证通过，尚未代替 Muse 读写验收", "The public health endpoint passed verification; this does not replace Muse read/write acceptance", "パブリックヘルスエンドポイントの検証に合格しましたが、Muse の読み書き受け入れに代わるものではありません", "공용 상태 엔드포인트 검증을 통과했지만, Muse 읽기/쓰기 승인을 대체하지는 않습니다")
            }))
        }
        Err((msg, detail, _)) => {
            state.logs.runtime_event(
                core::audit::RuntimeLogCategory::Health,
                "warning",
                &profile::msgf(
                    "入口健康检查未通过（旧版 /api，{}）",
                    "Entry health check failed (legacy /api, {})",
                    "エントリのヘルスチェックに失敗しました（旧版 /api、{}）",
                    "진입점 상태 검사에 실패했습니다(구버전 /api, {})",
                    &[&detail],
                ),
            );
            state.mark_public_result(&status, false, &msg)?;
            Err(msg)
        }
    }
}
fn summarize_public_probe_reqwest_error(err: &reqwest::Error) -> String {
    let kind = if err.is_timeout() {
        "timeout"
    } else if err.is_connect() {
        "connect"
    } else if err.is_body() {
        "body"
    } else if err.is_decode() {
        "decode"
    } else if err.is_redirect() {
        "redirect"
    } else if err.is_request() {
        "request"
    } else {
        "transport"
    };
    let mut parts = vec![format!("kind={kind}")];
    if let Some(code) = err.status() {
        parts.push(format!("http={}", code.as_u16()));
    }
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(err);
    while let Some(current) = source {
        if let Some(io_err) = current.downcast_ref::<std::io::Error>() {
            match io_err.raw_os_error() {
                Some(code) => parts.push(format!("io={:?}(os={code})", io_err.kind())),
                None => parts.push(format!("io={:?}", io_err.kind())),
            }
            break;
        }
        source = current.source();
    }
    parts.join(" ")
}
fn public_http_client(no_proxy: bool) -> Result<reqwest::Client, String> {
    // reqwest's rustls-no-provider requires an explicit process provider even
    // when ring was already enabled transitively by the updater dependency.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15));
    if no_proxy {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|_| {
        profile::msg(
            "无法初始化 TLS 客户端",
            "Could not initialize the TLS client",
            "TLS クライアントを初期化できませんでした",
            "TLS 클라이언트를 초기화하지 못했습니다",
        )
    })
}
#[cfg(test)]
mod updater_tests {
    use super::*;
    #[test]
    fn public_tls_client_constructs_without_first_checking_updates() {
        assert!(public_http_client(false).is_ok());
        assert!(public_http_client(true).is_ok());
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }

    #[test]
    fn export_payload_prepends_environment_snapshot_and_honors_private_redaction() {
        let home = std::env::temp_dir().join(format!("muse-export-{}", core::token::generate()));
        std::fs::create_dir_all(&home).unwrap();
        let profile = RuntimeProfile {
            kind: profile::ProfileKind::Development,
            home: home.clone(),
            onboarding_qa: false,
        };
        let controller = ServiceController::open(profile);
        let mut snapshot = controller.snapshot();
        snapshot.desktop.provider.hostname = "secret.example.com".into();
        snapshot.desktop.provider.tunnel_id = "cf-tunnel-secret-999".into();

        let sample_jsonl = format!(
            "{{\"ts\":\"2026-12-06T12:00:00Z\",\"level\":\"error\",\"category\":\"health\",\"message\":\"probe 127.0.0.1:18790 failed for https://my-pc.tail99.ts.net and secret.example.com at {}\"}}\n",
            home.to_string_lossy().replace('\\', r"\\")
        );
        let out_redacted =
            prepare_export_payload(&snapshot, "installed", "jsonl", &sample_jsonl, true);
        let lines: Vec<&str> = out_redacted.lines().collect();
        assert_eq!(lines.len(), 2);
        let header: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(header["kind"], "environment");
        assert_eq!(header["install_kind"], "installed");
        assert_eq!(header["redacted_private"], true);
        let row: Value = serde_json::from_str(lines[1]).unwrap();
        let msg = row["message"].as_str().unwrap();
        assert!(msg.contains("127.0.0.1:18790"));
        assert!(!msg.contains("secret.example.com"));
        assert!(!msg.contains("my-pc.tail99.ts.net"));
        assert!(!msg.contains("muse-export-"));

        let out_raw = prepare_export_payload(&snapshot, "installed", "jsonl", &sample_jsonl, false);
        assert!(out_raw.contains("secret.example.com"));

        let sample_csv = "\u{feff}ts,kind,category,token_id,token_name,actor,result,method,endpoint,root,path,error,message,bytes,persisted\r\n2026-12-06T12:00:00Z,runtime,health,,,,error,,,,,,failed secret.example.com,,true\r\n";
        let csv_out = prepare_export_payload(&snapshot, "portable", "csv", sample_csv, true);
        assert!(csv_out.starts_with('\u{feff}'));
        let csv_lines: Vec<&str> = csv_out.trim_start_matches('\u{feff}').lines().collect();
        assert_eq!(csv_lines.len(), 3);
        assert!(csv_lines[1].contains(",environment,service,"));
        let columns: Vec<_> = csv_lines[1].split(',').collect();
        assert_eq!(columns.len(), csv_lines[0].split(',').count());
        assert_eq!(columns[6], "info");
        assert!(columns[12].contains("install=portable"));
        assert!(!csv_lines[2].contains("secret.example.com"));

        // Formula injection prefixes in CSV cells must be neutralized.
        assert_eq!(
            csv_escape_cell("=HYPERLINK(\"https://evil\")"),
            "\"'=HYPERLINK(\"\"https://evil\"\")\""
        );
        assert_eq!(csv_escape_cell("+1+1"), "'+1+1");
        assert_eq!(csv_escape_cell("-cmd"), "'-cmd");
        assert_eq!(csv_escape_cell("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(csv_escape_cell("—"), "—");

        drop(controller);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn exit_code_for_request_preserves_non_zero_codes_and_defaults_none_to_zero() {
        assert_eq!(exit_code_for_request(None), 0);
        assert_eq!(exit_code_for_request(Some(0)), 0);
        assert_eq!(exit_code_for_request(Some(1)), 1);
        assert_eq!(exit_code_for_request(Some(42)), 42);
    }

    #[test]
    fn linux_display_preflight_rejects_missing_display_env_without_probing_gtk() {
        let mut probed = false;
        let outcome = evaluate_linux_display_preflight(None, Some("   "), None, || {
            probed = true;
            Some(true)
        });
        assert_eq!(outcome, DisplayPreflight::MissingDisplayEnv);
        assert!(!probed);
    }

    #[test]
    fn linux_display_preflight_fails_when_gtk_init_check_returns_false() {
        let outcome = evaluate_linux_display_preflight(Some(":0"), None, None, || Some(false));
        assert_eq!(outcome, DisplayPreflight::GtkInitFailed);
    }

    #[test]
    fn linux_display_preflight_skips_silently_when_gtk_symbol_unavailable() {
        let outcome = evaluate_linux_display_preflight(Some(":0"), None, None, || None);
        assert_eq!(outcome, DisplayPreflight::Ready);
    }

    #[test]
    fn linux_display_preflight_accepts_ready_wayland_or_explicit_gdk_backend() {
        assert_eq!(
            evaluate_linux_display_preflight(None, Some("wayland-0"), None, || Some(true)),
            DisplayPreflight::Ready
        );
        assert_eq!(
            evaluate_linux_display_preflight(None, None, Some("broadway"), || Some(true)),
            DisplayPreflight::Ready
        );
    }

    #[test]
    fn main_window_visibility_tracks_transitions_and_returns_previous_state() {
        let visibility = MainWindowVisibility::new(false);
        assert!(!visibility.is_visible());
        assert!(!visibility.set_visible(true));
        assert!(visibility.is_visible());
        assert!(visibility.set_visible(true));
        assert!(visibility.set_visible(false));
        assert!(!visibility.is_visible());
    }

    #[test]
    fn stage_connect_error_message_guides_loopback_and_windows_wfp() {
        for lang in [
            profile::Language::Chinese,
            profile::Language::English,
            profile::Language::Japanese,
            profile::Language::Korean,
        ] {
            profile::set_current_language(lang);
            let win_msg = stage_connect_error_message(true, true, true);
            assert!(
                win_msg.contains("ping 127.0.0.1"),
                "lang={lang:?} msg={win_msg}"
            );
            assert!(win_msg.contains("WFP"), "lang={lang:?} msg={win_msg}");
            assert!(
                !win_msg.contains("。。") && !win_msg.contains(".."),
                "lang={lang:?} msg={win_msg}"
            );

            let unix_msg = stage_connect_error_message(false, false, false);
            assert!(
                unix_msg.contains("ping 127.0.0.1"),
                "lang={lang:?} msg={unix_msg}"
            );
            assert!(!unix_msg.contains("WFP"), "lang={lang:?} msg={unix_msg}");
            assert!(
                !unix_msg.contains("。。") && !unix_msg.contains(".."),
                "lang={lang:?} msg={unix_msg}"
            );
        }
    }
}

const STARTUP_FAILURE_EXIT_CODE: i32 = 1;

pub(crate) struct MainWindowVisibility(std::sync::atomic::AtomicBool);

impl MainWindowVisibility {
    fn new(visible: bool) -> Self {
        Self(std::sync::atomic::AtomicBool::new(visible))
    }

    fn is_visible(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    fn set_visible(&self, visible: bool) -> bool {
        self.0.swap(visible, Ordering::AcqRel)
    }
}

pub(crate) fn set_main_window_visible(app: &tauri::AppHandle, visible: bool) -> bool {
    app.try_state::<MainWindowVisibility>()
        .is_some_and(|state| state.set_visible(visible))
}

fn is_main_window_visible(app: &tauri::AppHandle) -> bool {
    app.try_state::<MainWindowVisibility>()
        .is_some_and(|state| state.is_visible())
}

fn exit_code_for_request(code: Option<i32>) -> i32 {
    code.unwrap_or(0)
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisplayPreflight {
    Ready,
    MissingDisplayEnv,
    GtkInitFailed,
}

#[cfg(any(target_os = "linux", test))]
fn evaluate_linux_display_preflight(
    display: Option<&str>,
    wayland_display: Option<&str>,
    gdk_backend: Option<&str>,
    probe_gtk: impl FnOnce() -> Option<bool>,
) -> DisplayPreflight {
    let has_display = display.is_some_and(|v| !v.trim().is_empty());
    let has_wayland = wayland_display.is_some_and(|v| !v.trim().is_empty());
    let has_gdk_backend = gdk_backend.is_some_and(|v| !v.trim().is_empty());
    if !has_display && !has_wayland && !has_gdk_backend {
        return DisplayPreflight::MissingDisplayEnv;
    }
    match probe_gtk() {
        // Only abort startup when gtk_init_check was resolved and explicitly
        // returned false; if dlopen/dlsym fails, skip the preflight silently
        // so normal desktop launches are never blocked by the probe itself.
        Some(false) => DisplayPreflight::GtkInitFailed,
        Some(true) | None => DisplayPreflight::Ready,
    }
}

#[cfg(target_os = "linux")]
fn probe_gtk_init_check() -> Option<bool> {
    type GtkInitCheckFn =
        unsafe extern "C" fn(*mut libc::c_int, *mut *mut *mut libc::c_char) -> libc::c_int;

    // Prefer RTLD_DEFAULT so both system (.deb) and AppImage-bundled
    // libgtk-3.so.0 resolve via the active dynamic loader without guessing paths.
    let mut symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"gtk_init_check".as_ptr()) };
    let mut dlopen_handle: *mut libc::c_void = std::ptr::null_mut();
    if symbol.is_null() {
        dlopen_handle = unsafe {
            libc::dlopen(
                c"libgtk-3.so.0".as_ptr(),
                libc::RTLD_LAZY | libc::RTLD_LOCAL,
            )
        };
        if dlopen_handle.is_null() {
            return None;
        }
        symbol = unsafe { libc::dlsym(dlopen_handle, c"gtk_init_check".as_ptr()) };
        if symbol.is_null() {
            unsafe {
                libc::dlclose(dlopen_handle);
            }
            return None;
        }
    }
    // Intentionally keep dlopen_handle open once gtk_init_check is invoked;
    // unloading libgtk-3 before tao initializes GTK would invalidate GTK globals.
    let _ = dlopen_handle;
    let gtk_init_check: GtkInitCheckFn = unsafe { std::mem::transmute(symbol) };
    let ok = unsafe { gtk_init_check(std::ptr::null_mut(), std::ptr::null_mut()) };
    Some(ok != 0)
}

#[cfg(target_os = "linux")]
fn linux_display_preflight_error() -> Option<String> {
    let display = std::env::var("DISPLAY").ok();
    let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
    let gdk_backend = std::env::var("GDK_BACKEND").ok();
    match evaluate_linux_display_preflight(
        display.as_deref(),
        wayland_display.as_deref(),
        gdk_backend.as_deref(),
        probe_gtk_init_check,
    ) {
        DisplayPreflight::Ready => None,
        DisplayPreflight::MissingDisplayEnv => Some(profile::msg(
            "未检测到可用的图形显示环境（DISPLAY 与 WAYLAND_DISPLAY 均未设置），无法启动桌面界面；请在图形会话就绪后再启动 MuseLink。",
            "No graphical display session detected (neither DISPLAY nor WAYLAND_DISPLAY is set); cannot initialize the desktop UI. Start MuseLink after a graphical session is ready.",
            "利用可能なグラフィカル表示環境が検出されませんでした（DISPLAY と WAYLAND_DISPLAY が未設定です）。デスクトップ UI を初期化できないため、グラフィカルセッションの準備完了後に MuseLink を起動してください。",
            "사용 가능한 그래픽 디스플레이 환경을 감지하지 못했습니다(DISPLAY와 WAYLAND_DISPLAY가 모두 설정되지 않음). 데스크톱 UI를 초기화할 수 없으므로 그래픽 세션이 준비된 후 MuseLink를 시작하세요.",
        )),
        DisplayPreflight::GtkInitFailed => Some(profile::msg(
            "GTK 图形环境初始化失败（无法连接到当前 X11/Wayland 显示服务，请检查 DISPLAY、WAYLAND_DISPLAY 与 XAUTHORITY 配置并在图形会话就绪后启动）。",
            "Failed to initialize GTK (could not connect to the X11/Wayland display server; check DISPLAY, WAYLAND_DISPLAY, and XAUTHORITY, and start after the graphical session is ready).",
            "GTK の初期化に失敗しました（現在の X11／Wayland ディスプレイサーバーに接続できません。DISPLAY・WAYLAND_DISPLAY・XAUTHORITY を確認し、グラフィカルセッションの準備完了後に起動してください）。",
            "GTK 초기화에 실패했습니다(현재 X11/Wayland 디스플레이 서버에 연결할 수 없습니다. DISPLAY, WAYLAND_DISPLAY, XAUTHORITY 설정을 확인하고 그래픽 세션이 준비된 후 시작하세요).",
        )),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    profile::set_current_language(Language::detect_system());
    let profile = match RuntimeProfile::discover() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("MuseLink: {e}");
            std::process::exit(STARTUP_FAILURE_EXIT_CODE);
        }
    };
    let mut context = tauri::generate_context!();
    if profile.is_development() {
        let suffix = if profile.onboarding_qa {
            ".onboarding-qa"
        } else {
            ".development"
        };
        context.config_mut().identifier.push_str(suffix);
        if profile.onboarding_qa && std::env::var_os("MUSE_CONNECTOR_DEV_HOME").is_some() {
            context
                .config_mut()
                .identifier
                .push_str(&format!(".isolated-{}", std::process::id()));
        }
    }
    let controller = ServiceController::open(profile);
    #[cfg(target_os = "linux")]
    if let Some(error) = linux_display_preflight_error() {
        controller
            .logs
            .runtime_event(core::audit::RuntimeLogCategory::Service, "error", &error);
        eprintln!("MuseLink: {error}");
        drop(controller);
        std::process::exit(STARTUP_FAILURE_EXIT_CODE);
    }
    let desktop = controller.desktop_state();
    let fresh_setup = controller.snapshot().fresh_setup;
    let launched_by_autostart = std::env::args().any(|arg| arg == "--autostart");
    if let Some(window) = context
        .config_mut()
        .app
        .windows
        .iter_mut()
        .find(|w| w.label == "main")
    {
        window.title = controller.profile.window_title(desktop.language);
        if launched_by_autostart && !fresh_setup && !controller.profile.onboarding_qa {
            window.create = false;
        }
    }
    let startup = controller.clone();
    let application = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            tray::show_main(app)
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                let _ = window.set_always_on_top(false);
                #[cfg(target_os = "macos")]
                let _ = window.set_visible_on_all_workspaces(false);
                if let Some(state) = window.try_state::<Services>() {
                    state.history.close(None);
                }
                let close_to_tray = window
                    .try_state::<Services>()
                    .is_none_or(|state| state.desktop_state().close_to_tray);
                if close_to_tray {
                    if window.hide().is_ok() {
                        if window.label() == "main" {
                            set_main_window_visible(window.app_handle(), false);
                        }
                        let _ = window.emit("desktop-visibility", false);
                    }
                    api.prevent_close();
                } else {
                    if window.label() == "main" {
                        set_main_window_visible(window.app_handle(), false);
                    }
                    api.prevent_close();
                    window.app_handle().exit(0);
                }
            }
            tauri::WindowEvent::Destroyed if window.label() == "main" => {
                set_main_window_visible(window.app_handle(), false);
            }
            tauri::WindowEvent::Focused(true) if window.label() == "main" => {
                if !set_main_window_visible(window.app_handle(), true) {
                    let _ = window.emit("desktop-visibility", true);
                    if let Some(state) = window.try_state::<Services>() {
                        let _ = window.emit("bridge-snapshot", state.snapshot());
                    }
                }
            }
            _ => {}
        })
        .setup(move |app| {
            notifications::init(&startup.profile);
            let handle = app.handle().clone();
            startup.schedules().attach_alert(Box::new(move |alert| {
                notifications::send_schedule_alert(&handle, alert);
            }));
            app.manage(startup.clone());
            app.manage(updater::UpdaterRuntime::default());
            let last_notified_task_id: Arc<std::sync::Mutex<Option<String>>> =
                Arc::new(std::sync::Mutex::new(None));
            let initially_visible = app
                .get_webview_window("main")
                .and_then(|window| window.is_visible().ok())
                .unwrap_or(false);
            app.manage(MainWindowVisibility::new(initially_visible));
            let _ = app.notification().on_action({
                let handle = app.handle().clone();
                let last_task_id = last_notified_task_id.clone();
                move |performed| {
                    let notif_id = performed.notification().map(|n| n.id());
                    if matches!(
                        notif_id,
                        Some(
                            APPROVAL_NOTIFICATION_ID
                                | SWITCH_NOTIFICATION_ID
                                | notifications::SCHEDULE_NOTIFICATION_ID
                        )
                    ) {
                        notifications::dispatch_action(
                            &handle,
                            &notifications::NotificationAction::FocusMain,
                        );
                        return;
                    }
                    if notif_id == Some(AGENT_TASK_NOTIFICATION_ID) {
                        let target_task = last_task_id.lock().ok().and_then(|g| g.clone());
                        notifications::dispatch_action(
                            &handle,
                            &notifications::NotificationAction::OpenTasks {
                                task_id: target_task,
                            },
                        );
                        return;
                    }
                    if notif_id == Some(updater::UPDATE_NOTIFICATION_ID) {
                        notifications::dispatch_action(
                            &handle,
                            &notifications::NotificationAction::OpenUpdatePrompt,
                        );
                        return;
                    }
                    if performed.action_id() == "tap" {
                        let has_prompt = handle.try_state::<Services>().is_some_and(|svc| {
                            svc.pending_approval_count() > 0 || svc.has_pending_connection_switch()
                        });
                        let has_task_prompt = handle.try_state::<Services>().is_some_and(|svc| {
                            !svc.agent_tasks().pending_approvals().is_empty()
                                || svc.agent_tasks().attention_counts().1 > 0
                        });
                        if has_prompt {
                            notifications::dispatch_action(
                                &handle,
                                &notifications::NotificationAction::FocusMain,
                            );
                        } else if has_task_prompt {
                            let target_task = last_task_id.lock().ok().and_then(|g| g.clone());
                            notifications::dispatch_action(
                                &handle,
                                &notifications::NotificationAction::OpenTasks {
                                    task_id: target_task,
                                },
                            );
                        } else {
                            notifications::dispatch_action(
                                &handle,
                                &notifications::NotificationAction::OpenUpdatePrompt,
                            );
                        }
                    }
                }
            });
            tray::build_tray(app.handle())?;
            tray::spawn_status_watcher(app.handle().clone(), startup.subscribe());
            updater::spawn_background_checker(app.handle().clone(), startup.clone());
            let mut status = startup.subscribe();
            let handle = app.handle().clone();
            let events = startup.clone();
            tauri::async_runtime::spawn(async move {
                while status.changed().await.is_ok() {
                    if is_main_window_visible(&handle)
                        && let Some(window) = handle.get_webview_window("main")
                    {
                        let _ = window.emit("bridge-snapshot", events.snapshot());
                    }
                }
            });
            for mut receiver in [startup.api.audit().subscribe(), startup.logs.subscribe()] {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        match receiver.recv().await {
                            Ok(record) => {
                                if is_main_window_visible(&handle)
                                    && let Some(window) = handle.get_webview_window("main")
                                {
                                    let _ = window.emit("bridge-log", record);
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                if is_main_window_visible(&handle)
                                    && let Some(window) = handle.get_webview_window("main")
                                {
                                    let _ = window.emit("bridge-log-gap", ());
                                }
                            }
                            Err(_) => break,
                        }
                    }
                });
            }
            {
                use crate::core::exec_runtime::ApprovalEvent;
                use crate::core::tunnel_switch::SwitchPromptEvent;
                let handle = app.handle().clone();
                let events = startup.clone();
                let auto_shown = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let approval_topmost = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let has_local_prompt = |svc: &ServiceController| -> bool {
                    svc.has_pending_connection_switch()
                        || (svc.should_popup_local_desktop() && svc.pending_approval_count() > 0)
                };
                {
                    let handle = handle.clone();
                    let events = events.clone();
                    let auto_shown = auto_shown.clone();
                    let approval_topmost = approval_topmost.clone();
                    startup.attach_approval_notifier(Arc::new(move |event| {
                        let main_handle = handle.clone();
                        let events = events.clone();
                        let auto_shown = auto_shown.clone();
                        let approval_topmost = approval_topmost.clone();
                        let _ = handle.run_on_main_thread(move || {
                            let visible = main_handle
                                .get_webview_window("main")
                                .and_then(|w| w.is_visible().ok())
                                .unwrap_or(false);
                            #[cfg(target_os = "macos")]
                            let was_focused = main_handle
                                .get_webview_window("main")
                                .and_then(|w| w.is_focused().ok())
                                .unwrap_or(false);
                            match event {
                                ApprovalEvent::Requested | ApprovalEvent::RemoteFallback => {
                                    if events.claim_local_prompt(event) {
                                        if !visible {
                                            auto_shown.store(true, Ordering::Release);
                                        }
                                        if let Ok(window) = tray::open_main(&main_handle) {
                                            // Windows 后台窗口调用 SetForegroundWindow 会被系统拦截，临时置顶才能立即弹出到当前视口上方；
                                            // macOS 同步临时允许跨 Space 显示，确保用户切到其他桌面空间时审批窗仍能立刻浮现。
                                            #[cfg(target_os = "macos")]
                                            let _ = window.set_visible_on_all_workspaces(true);
                                            let _ = window.set_always_on_top(true);
                                            approval_topmost.store(true, Ordering::Release);
                                            let _ = window.request_user_attention(Some(
                                                tauri::UserAttentionType::Critical,
                                            ));
                                            let _ = window.set_focus();
                                        }
                                        // macOS 全屏应用 Space 会隔离其他应用的普通 NSWindow，未聚焦时补发系统通知横幅
                                        // 确保用户即便在全屏应用中也能收到右上角提醒，点击横幅即可直达审批弹窗。
                                        #[cfg(target_os = "macos")]
                                        if !was_focused {
                                            send_macos_prompt_notification(
                                                &main_handle,
                                                APPROVAL_NOTIFICATION_ID,
                                                events.desktop_state().language,
                                                false,
                                            );
                                        }
                                    } else if let Some(window) =
                                        main_handle.get_webview_window("main")
                                        && visible
                                    {
                                        let _ = window.emit("bridge-snapshot", events.snapshot());
                                    }
                                    tray::refresh(&main_handle);
                                }
                                ApprovalEvent::Drained => {
                                    if let Some(window) = main_handle.get_webview_window("main") {
                                        if visible {
                                            let _ =
                                                window.emit("bridge-snapshot", events.snapshot());
                                        }
                                        if !has_local_prompt(&events) {
                                            if approval_topmost.swap(false, Ordering::AcqRel) {
                                                let _ = window.set_always_on_top(false);
                                                #[cfg(target_os = "macos")]
                                                let _ = window.set_visible_on_all_workspaces(false);
                                                let _ = window.request_user_attention(None);
                                            }
                                            if auto_shown.swap(false, Ordering::AcqRel)
                                                && window.hide().is_ok()
                                            {
                                                set_main_window_visible(&main_handle, false);
                                                let _ = window.emit("desktop-visibility", false);
                                                #[cfg(target_os = "macos")]
                                                let _ = main_handle.hide();
                                            }
                                        }
                                    }
                                    tray::refresh(&main_handle);
                                }
                                ApprovalEvent::Updated => {
                                    if let Some(window) = main_handle.get_webview_window("main")
                                        && visible
                                    {
                                        let _ = window.emit("bridge-snapshot", events.snapshot());
                                    }
                                    tray::refresh(&main_handle);
                                }
                            }
                        });
                    }));
                }
                {
                    let handle = handle.clone();
                    let events = events.clone();
                    let auto_shown = auto_shown.clone();
                    let approval_topmost = approval_topmost.clone();
                    startup.attach_switch_notifier(Arc::new(move |event| {
                        let main_handle = handle.clone();
                        let events = events.clone();
                        let auto_shown = auto_shown.clone();
                        let approval_topmost = approval_topmost.clone();
                        let _ = handle.run_on_main_thread(move || {
                            let visible = main_handle
                                .get_webview_window("main")
                                .and_then(|w| w.is_visible().ok())
                                .unwrap_or(false);
                            #[cfg(target_os = "macos")]
                            let was_focused = main_handle
                                .get_webview_window("main")
                                .and_then(|w| w.is_focused().ok())
                                .unwrap_or(false);
                            match event {
                                SwitchPromptEvent::Requested => {
                                    if !events.has_pending_connection_switch() {
                                        tray::refresh(&main_handle);
                                        return;
                                    }
                                    if !visible {
                                        auto_shown.store(true, Ordering::Release);
                                    }
                                    if let Ok(window) = tray::open_main(&main_handle) {
                                        #[cfg(target_os = "macos")]
                                        let _ = window.set_visible_on_all_workspaces(true);
                                        let _ = window.set_always_on_top(true);
                                        approval_topmost.store(true, Ordering::Release);
                                        let _ = window.request_user_attention(Some(
                                            tauri::UserAttentionType::Critical,
                                        ));
                                        let _ = window.set_focus();
                                    }
                                    #[cfg(target_os = "macos")]
                                    if !was_focused {
                                        send_macos_prompt_notification(
                                            &main_handle,
                                            SWITCH_NOTIFICATION_ID,
                                            events.desktop_state().language,
                                            true,
                                        );
                                    }
                                    tray::refresh(&main_handle);
                                }
                                SwitchPromptEvent::Drained => {
                                    if let Some(window) = main_handle.get_webview_window("main") {
                                        if visible {
                                            let _ =
                                                window.emit("bridge-snapshot", events.snapshot());
                                        }
                                        if !has_local_prompt(&events) {
                                            if approval_topmost.swap(false, Ordering::AcqRel) {
                                                let _ = window.set_always_on_top(false);
                                                #[cfg(target_os = "macos")]
                                                let _ = window.set_visible_on_all_workspaces(false);
                                                let _ = window.request_user_attention(None);
                                            }
                                            if auto_shown.swap(false, Ordering::AcqRel)
                                                && window.hide().is_ok()
                                            {
                                                set_main_window_visible(&main_handle, false);
                                                let _ = window.emit("desktop-visibility", false);
                                                #[cfg(target_os = "macos")]
                                                let _ = main_handle.hide();
                                            }
                                        }
                                    }
                                    tray::refresh(&main_handle);
                                }
                                SwitchPromptEvent::Updated => {
                                    if let Some(window) = main_handle.get_webview_window("main")
                                        && visible
                                    {
                                        let _ = window.emit("bridge-snapshot", events.snapshot());
                                    }
                                    tray::refresh(&main_handle);
                                }
                            }
                        });
                    }));
                }
            }
            // Silent login launches have no window yet; install both notifiers
            // before the supervisor can accept its first request.
            {
                let task_handle = app.handle().clone();
                let task_ctrl = startup.clone();
                let transition_task_id = last_notified_task_id.clone();
                let mut rx = startup.agent_tasks().subscribe();
                let mut tracker = notifications::TaskNotificationTracker::default();
                tracker.seed(&startup.list_agent_tasks_for_notifications());
                tauri::async_runtime::spawn(async move {
                    while rx.changed().await.is_ok() {
                        if let Some(window) = task_handle.get_webview_window("main") {
                            let snap = task_ctrl.snapshot();
                            let _ = window.emit("bridge-snapshot", snap);
                            let _ = window.emit("agent-tasks-changed", *rx.borrow());
                        }
                        tray::refresh(&task_handle);
                        let desktop = task_ctrl.desktop_state();
                        let tasks = task_ctrl.list_agent_tasks_for_notifications();
                        let pending = tracker.collect_transitions(desktop.language, &tasks);
                        if desktop.task_notifications_enabled
                            && !notifications::is_main_window_focused(&task_handle)
                        {
                            for payload in pending {
                                if let notifications::NotificationAction::OpenTasks {
                                    task_id: Some(ref id),
                                } = payload.action
                                    && let Ok(mut guard) = transition_task_id.lock()
                                {
                                    *guard = Some(id.clone());
                                }
                                notifications::send(&task_handle, payload);
                            }
                        }
                    }
                });
                let notify_handle = app.handle().clone();
                let notify_ctrl = startup.clone();
                let notify_task_id = last_notified_task_id.clone();
                startup
                    .agent_tasks()
                    .set_approval_notifier(Arc::new(move |approval| {
                        if let Ok(mut guard) = notify_task_id.lock() {
                            *guard = Some(approval.task_id.clone());
                        }
                        let desktop = notify_ctrl.desktop_state();
                        if !desktop.task_notifications_enabled
                            || notifications::is_main_window_focused(&notify_handle)
                        {
                            return;
                        }
                        let payload =
                            notifications::build_approval_notification(desktop.language, approval);
                        notifications::send(&notify_handle, payload);
                    }));
            }
            startup.spawn_supervisor();
            startup.prewarm_file_search();
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            get_status,
            get_stats,
            get_config,
            get_logs,
            open_log_history,
            preview_log_history,
            close_log_history,
            read_export_logs,
            toggle_connection,
            save_config,
            save_file_access,
            list_local_disks,
            clear_search_index,
            rebuild_search_index,
            create_agent_token,
            update_agent_token,
            rotate_agent_token,
            revoke_agent_token,
            revoke_all_agent_tokens,
            recheck_sandbox,
            set_exec_enabled,
            set_health_poll_interval,
            set_custom_mcp_worker_exposed,
            run_tailscale_mesh_audit,
            save_enqueue_hooks_config,
            test_enqueue_hook,
            set_agent_tasks_enabled,
            set_agent_task_workspace_mode,
            set_agent_task_inbox_mode,
            get_local_mcp_config,
            rotate_local_mcp_token,
            remove_mcp_client,
            clear_mcp_clients,
            list_agent_tasks,
            get_agent_task,
            take_pending_task_focus,
            decide_agent_task_approval,
            reply_agent_task,
            post_agent_task_message,
            requeue_agent_task,
            unblock_agent_task,
            cancel_agent_task,
            set_agent_task_allowed_auto_tools,
            override_agent_task_worker,
            set_agent_task_cli_settings,
            set_agent_task_cli_path,
            refresh_local_cli_tools,
            set_cli_models,
            cli_model_config,
            agy_models,
            run_agent_task_with_cli,
            stop_agent_task_cli_run,
            create_task_space,
            set_task_space_policy,
            batch_accept_agent_tasks,
            rename_task_space,
            update_task_space,
            get_agent_task_diff,
            read_task_handoff_preview,
            move_task_to_space,
            merge_task_worktree,
            discard_task_worktree,
            set_agent_task_archived,
            delete_agent_task_to_trash,
            purge_archived_agent_tasks,
            delete_task_space,
            set_task_space_archived,
            delete_archived_space_to_trash,
            open_task_handoff_folder,
            set_legacy_api_enabled,
            resolve_exec_approval,
            resolve_connection_switch,
            revoke_exec_sessions,
            set_remote_approval_config,
            create_remote_pairing_code,
            cancel_remote_pairing_code,
            update_remote_approval_device_note,
            revoke_remote_approval_device,
            revoke_all_remote_approval_devices,
            set_remote_approval_pin,
            clear_remote_approval_pin,
            upsert_scheduled_grant,
            set_scheduled_grant_status,
            skip_next_scheduled_grant,
            delete_scheduled_grant,
            reset_tampered_scheduled_grants,
            grant_timed_auto_approve,
            grant_timed_auto_approve_batch,
            revoke_timed_auto_approve,
            revoke_timed_auto_approve_batch,
            revoke_all_timed_auto_approve,
            abort_exec_job,
            abort_running_exec_jobs,
            open_legacy_token,
            copy_secret_text,
            copy_pending_agent_token,
            list_authorized_roots,
            list_authorized_subfolders,
            open_authorized_folder,
            search_local_files,
            cancel_local_file_search,
            save_provider,
            rotate_file_token,
            save_preferences,
            save_search_backend,
            test_external_search,
            pick_executable,
            save_device_name,
            confirm_device_name,
            set_language,
            set_autostart,
            pick_directory,
            list_network_mounts,
            open_network_finder,
            resolve_network_folder,
            open_local_folder,
            open_index_folder,
            open_logs_folder,
            can_prune_audit,
            clear_logs,
            export_logs,
            check_legacy,
            takeover_legacy,
            restore_legacy,
            check_tailscale_preflight,
            open_tool_setup,
            open_tailscale_auth_url,
            cloudflare_action,
            test_public_connection,
            updater::get_update_state,
            updater::check_updates,
            updater::install_update,
            updater::get_bundled_changelog,
            updater::fetch_remote_changelog
        ])
        .build(context)
        .unwrap_or_else(|err| {
            let message = profile::msgf(
                "桌面应用初始化失败：{}",
                "Desktop app initialization failed: {}",
                "デスクトップアプリの初期化に失敗しました：{}",
                "데스크톱 앱 초기화에 실패했습니다: {}",
                &[&err],
            );
            controller.logs.runtime_event(
                core::audit::RuntimeLogCategory::Service,
                "error",
                &message,
            );
            eprintln!("MuseLink: {message}");
            std::process::exit(STARTUP_FAILURE_EXIT_CODE);
        });
    application.run(move |app, event| {
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen {
            has_visible_windows,
            ..
        } = event
            && (!has_visible_windows
                || controller.pending_approval_count() > 0
                || controller.has_pending_connection_switch())
        {
            notifications::dispatch_action(app, &notifications::NotificationAction::FocusMain);
        }
        if let tauri::RunEvent::ExitRequested { code, api, .. } = event {
            if !controller.exiting.swap(true, Ordering::SeqCst) {
                api.prevent_exit();
                let exit_code = exit_code_for_request(code);
                let service = controller.clone();
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(20), service.shutdown()).await;
                    handle.exit(exit_code);
                });
            }
        }
    });
}
