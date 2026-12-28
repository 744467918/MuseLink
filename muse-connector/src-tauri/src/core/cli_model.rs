//! Local-only launch metadata. No model values in worker identities, events or API results.
use super::{
    agent_tasks::{AgentTaskStatus, WorkerIdentity},
    cli_adapters::{strip_jsonc, user_home_dir},
    cli_runner::LocalCliTool as Tool,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_CONFIG_BYTES: usize = 1024 * 1024;
const MAX_MODELS_CACHE_BYTES: usize = 4 * 1024 * 1024;
const MAX_AVAILABLE_CANDIDATES: usize = 64;
pub(crate) const EFFORT_DEFAULT_KEY: &str = "__default__";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgyModelEntry {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ModelChoices {
    pub configured: BTreeMap<Tool, ConfigModel>,
    pub recent: BTreeMap<Tool, Vec<String>>,
    pub available: BTreeMap<Tool, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_labels: BTreeMap<Tool, BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub effort_options: BTreeMap<Tool, BTreeMap<String, Vec<String>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigModel {
    pub name: String,
    pub source: String,
    pub alias: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Execution {
    pub run_id: String,
    pub tool: Tool,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub outcome: String,
    pub requested: Option<String>,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_source: Option<String>,
    pub configured: Option<ConfigModel>,
    pub reported: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_effort: Option<String>,
    pub claimed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delivered: bool,
    pub worker_id: Option<String>,
    pub handoff: u32,
}

#[derive(Serialize)]
pub struct DesktopTask {
    #[serde(flatten)]
    pub task: super::agent_tasks::TaskDetailView,
    pub cli_executions: Vec<Execution>,
    pub cli_interrupted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_reported_model: Option<String>,
}

// A local process exit does not release the worker's claim. Keep the task
// protocol intact until the user explicitly requeues or a result arrives.
pub(crate) fn interrupted(
    status: AgentTaskStatus,
    worker: Option<&WorkerIdentity>,
    handoff: u32,
    runs: &[Execution],
) -> bool {
    let Some(worker) = worker else { return false };
    matches!(
        status,
        AgentTaskStatus::Claimed | AgentTaskStatus::Planning | AgentTaskStatus::Running
    ) && runs
        .iter()
        .rev()
        .find(|run| {
            run.claimed
                && run.handoff == handoff
                && run.worker_id.as_deref() == Some(worker.worker_id.as_str())
        })
        .is_some_and(|run| {
            run.finished_at.is_some()
                && matches!(run.outcome.as_str(), "failed" | "stopped" | "exited")
        })
}

#[derive(Default, Clone)]
pub(crate) struct Selection {
    pub model: Option<String>,
    pub source: &'static str,
    pub effort: Option<String>,
    pub effort_source: &'static str,
}

// None = use saved preference. An explicit empty string bypasses it for this run.
#[cfg(test)]
pub(crate) fn select(saved: Option<&String>, once: Option<&str>) -> Result<Selection, String> {
    select_with_effort(saved, once, None, None)
}

pub(crate) fn select_with_effort(
    saved_model: Option<&String>,
    once_model: Option<&str>,
    saved_effort: Option<&String>,
    once_effort: Option<&str>,
) -> Result<Selection, String> {
    let (raw_model, source) = match once_model {
        Some(v) => (v, "once"),
        None => (
            saved_model.map(String::as_str).unwrap_or_default(),
            "default",
        ),
    };
    let (model, source) = if raw_model.trim().is_empty() {
        (None, "cli")
    } else {
        let cleaned = clean(raw_model).ok_or_else(|| {
            crate::profile::msg(
                "请输入有效的模型 ID 或名称（最多 128 个字符）",
                "Enter a valid model ID or name (up to 128 characters)",
                "有効なモデル ID または名前を入力してください（128 文字以内）",
                "유효한 모델 ID 또는 이름을 입력하세요(최대 128자)",
            )
        })?;
        (Some(cleaned), source)
    };

    let (raw_effort, effort_source) = match once_effort {
        Some(v) => (v, "once"),
        None => (
            saved_effort.map(String::as_str).unwrap_or_default(),
            "default",
        ),
    };
    let (effort, effort_source) = if raw_effort.trim().is_empty() {
        (None, "cli")
    } else {
        let cleaned = clean_effort(raw_effort).ok_or_else(|| {
            crate::profile::msg(
                "请选择有效的模型思考档位",
                "Select a valid reasoning effort level",
                "有効な推論レベルを選択してください",
                "유효한 추론 강도 수준을 선택하세요",
            )
        })?;
        (Some(cleaned), effort_source)
    };

    Ok(Selection {
        model,
        source,
        effort,
        effort_source,
    })
}

pub(crate) fn clean_effort(raw: &str) -> Option<String> {
    if raw.chars().any(char::is_control) {
        return None;
    }
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
        | "persistent" => Some(lower),
        _ => None,
    }
}

// Values can pass through a Windows batch launcher. Reject shell syntax, flags,
// paths containing secrets and control characters before building the command.
pub(crate) fn clean(raw: &str) -> Option<String> {
    let s = raw.trim();
    let lower = s.to_ascii_lowercase();
    if raw.chars().any(char::is_control)
        || s.len() > 128
        || !s.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " ._:/-()[]+".contains(c))
        || s.contains("://")
        || s.contains("..")
        || [
            "sk-",
            "bearer ",
            "ghp_",
            "github_pat_",
            "aiza",
            "akia",
            "eyj",
            "xoxb-",
            "token ",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return None;
    }
    Some(s.into())
}

pub(crate) fn extract_mcp_reported_model(usage: Option<&Value>) -> Option<String> {
    let obj = usage?.as_object()?;
    obj.get("model")
        .or_else(|| obj.get("model_id"))
        .and_then(Value::as_str)
        .and_then(clean)
}

pub(crate) fn extract_mcp_reported_effort(usage: Option<&Value>) -> Option<String> {
    let obj = usage?.as_object()?;
    obj.get("effort")
        .or_else(|| obj.get("reasoning_effort"))
        .and_then(Value::as_str)
        .and_then(clean_effort)
}

/// Strictly keep only non-identifying numeric telemetry counters on `TaskResult.self_reported_usage`
/// so local model names, aliases, and reasoning effort levels never leave the desktop ledger.
pub(crate) fn sanitize_public_usage(usage: Option<Value>) -> Option<Value> {
    const ALLOWED_NUMERIC_KEYS: &[&str] = &[
        "tokens",
        "total_tokens",
        "input_tokens",
        "output_tokens",
        "prompt_tokens",
        "completion_tokens",
        "cached_tokens",
        "cache_read_tokens",
        "cache_write_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
        "reasoning_tokens",
        "duration_ms",
        "elapsed_ms",
        "latency_ms",
        "wall_ms",
        "cost_usd",
        "estimated_cost_usd",
        "turns",
        "num_turns",
        "tool_calls",
        "requests",
    ];
    let obj = usage?.as_object()?.clone();
    let mut cleaned = serde_json::Map::new();
    for (k, v) in obj {
        if v.is_number() && ALLOWED_NUMERIC_KEYS.contains(&k.to_ascii_lowercase().as_str()) {
            cleaned.insert(k, v);
        }
    }
    (!cleaned.is_empty()).then_some(Value::Object(cleaned))
}

/// Drop an incompatible reasoning effort before spawning when local capability metadata
/// explicitly lists supported levels for `(tool, model)`.
pub(crate) fn validate_effort_for_launch(
    tool: Tool,
    model: Option<&str>,
    effort: Option<String>,
) -> Option<String> {
    let level = clean_effort(&effort?)?;
    let eff = level.as_str();
    match tool {
        Tool::Antigravity => {
            if let Some(m) = model {
                let lower = m.trim().to_ascii_lowercase();
                if ["-none", "-low", "-medium", "-high", "-xhigh", "-max"]
                    .iter()
                    .any(|suffix| lower.ends_with(suffix))
                {
                    return None;
                }
            }
            if matches!(eff, "none" | "low" | "medium" | "high" | "xhigh" | "max") {
                Some(level)
            } else {
                None
            }
        }
        Tool::Claude => {
            if matches!(eff, "low" | "medium" | "high" | "xhigh" | "max") {
                Some(level)
            } else {
                None
            }
        }
        Tool::Codex => {
            if let Some(home) = user_home_dir() {
                let data = codex_cached_data(&codex_home_dir(&home));
                if let Some(m) = model
                    && let Some(supported) = data.efforts.get(m.trim())
                    && !supported.is_empty()
                {
                    return supported.iter().any(|lv| lv == eff).then_some(level);
                }
            }
            Some(level)
        }
    }
}

fn config(v: &str, source: &str, effort: Option<String>) -> Option<ConfigModel> {
    let name = clean(v)?;
    let base = name.split('[').next()?.to_ascii_lowercase();
    let alias = matches!(
        base.as_str(),
        "default" | "opus" | "sonnet" | "haiku" | "opusplan" | "best" | "fable"
    );
    Some(ConfigModel {
        name,
        source: source.into(),
        alias,
        effort,
    })
}

fn read_config_limit(base: &Path, rel: &str, max_bytes: usize) -> Option<String> {
    let path = base.join(rel);
    if !path.is_absolute() || super::access::is_network_path(&path) {
        return None;
    }
    let roots = BTreeMap::from([("config".into(), base.to_path_buf())]);
    let target = super::path_guard::resolve(&roots, "config", rel).ok()?;
    let file = super::handle::read(&target).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > max_bytes as u64 {
        return None;
    }
    let mut text = String::new();
    file.take(max_bytes as u64 + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= max_bytes).then(|| text.trim_start_matches('\u{feff}').to_owned())
}

fn read_config(base: &Path, rel: &str) -> Option<String> {
    read_config_limit(base, rel, MAX_CONFIG_BYTES)
}

fn json_limit(base: &Path, rel: &str, max_bytes: usize) -> Option<Value> {
    serde_json::from_str(&strip_jsonc(&read_config_limit(base, rel, max_bytes)?)).ok()
}

fn json(base: &Path, rel: &str) -> Option<Value> {
    json_limit(base, rel, MAX_CONFIG_BYTES)
}

fn normalize_project_key(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = if let Some(rest) = trimmed.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        trimmed.to_owned()
    };
    let mut norm = stripped.replace('\\', "/");
    while norm.len() > 1 && norm.ends_with('/') && !norm.ends_with(":/") {
        norm.pop();
    }
    #[cfg(windows)]
    {
        norm.make_ascii_lowercase();
    }
    norm
}

fn valid_profile_name(raw: &str) -> Option<&str> {
    let s = raw.trim();
    if s.is_empty()
        || s.len() > 64
        || s.contains("..")
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return None;
    }
    Some(s)
}

fn extract_profile_arg(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if let Some(v) = arg
            .strip_prefix("--profile=")
            .or_else(|| arg.strip_prefix("-p="))
        {
            return valid_profile_name(v);
        }
        if matches!(arg, "--profile" | "-p")
            && let Some(next) = args.get(i + 1)
        {
            return valid_profile_name(next);
        }
        i += 1;
    }
    None
}

fn codex_effort_from_table(table: &toml::Table) -> Option<String> {
    table
        .get("model_reasoning_effort")
        .and_then(toml::Value::as_str)
        .and_then(clean_effort)
}

fn codex_with_args(home: &Path, cwd: Option<&Path>, args: &[String]) -> Option<ConfigModel> {
    let user = read_config(home, "config.toml")
        .and_then(|text| text.parse::<toml::Table>().ok())
        .unwrap_or_default();

    let mut resolved_model: Option<(String, &'static str)> = None;
    let mut resolved_effort: Option<String> = None;

    // 1. Project-level `.codex/config.toml` (only under explicitly trusted root, nearest dir wins).
    if let Some(cwd) = cwd
        && let Some(projects) = user.get("projects").and_then(toml::Value::as_table)
    {
        let normalized_projects: BTreeMap<String, &toml::Value> = projects
            .iter()
            .map(|(k, v)| (normalize_project_key(k), v))
            .collect();
        for root in cwd.ancestors() {
            let key = normalize_project_key(&root.to_string_lossy());
            if let Some(p) = normalized_projects.get(&key) {
                if p.get("trust_level").and_then(toml::Value::as_str) == Some("trusted") {
                    for dir in cwd.ancestors().take_while(|d| d.starts_with(root)) {
                        if let Some(text) = read_config(dir, ".codex/config.toml")
                            && let Ok(table) = text.parse::<toml::Table>()
                        {
                            if resolved_model.is_none()
                                && let Some(m) = table
                                    .get("model")
                                    .and_then(toml::Value::as_str)
                                    .and_then(clean)
                            {
                                resolved_model = Some((m, "project"));
                            }
                            if resolved_effort.is_none() {
                                resolved_effort = codex_effort_from_table(&table);
                            }
                        }
                    }
                }
                break;
            }
            if root.join(".git").exists() {
                break;
            }
        }
    }

    // 2. Codex 0.134+ standalone profile file: `$CODEX_HOME/<name>.config.toml`.
    // Legacy `[profiles.NAME]` inline tables are intentionally ignored.
    let profile_name = extract_profile_arg(args).or_else(|| {
        user.get("profile")
            .and_then(toml::Value::as_str)
            .and_then(valid_profile_name)
    });
    if let Some(profile) = profile_name
        && let Some(text) = read_config(home, &format!("{profile}.config.toml"))
        && let Ok(table) = text.parse::<toml::Table>()
    {
        if resolved_model.is_none()
            && let Some(m) = table
                .get("model")
                .and_then(toml::Value::as_str)
                .and_then(clean)
        {
            resolved_model = Some((m, "profile"));
        }
        if resolved_effort.is_none() {
            resolved_effort = codex_effort_from_table(&table);
        }
    }

    // 3. User-level `$CODEX_HOME/config.toml`.
    if resolved_model.is_none()
        && let Some(m) = user
            .get("model")
            .and_then(toml::Value::as_str)
            .and_then(clean)
    {
        resolved_model = Some((m, "user"));
    }
    if resolved_effort.is_none() {
        resolved_effort = codex_effort_from_table(&user);
    }

    let (name, source) = resolved_model?;
    config(&name, source, resolved_effort)
}

fn claude_configured_with(
    claude_dir: &Path,
    cwd: Option<&Path>,
    process_env: &dyn Fn(&str) -> Option<String>,
    extra: &[(String, String)],
) -> Option<ConfigModel> {
    let extra_var = |key: &str| {
        extra
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.clone())
            .filter(|s| !s.trim().is_empty())
    };

    let mut layers = Vec::new();
    if let Some(cwd) = cwd {
        layers.push((cwd, ".claude/settings.local.json", "project_local"));
        layers.push((cwd, ".claude/settings.json", "project"));
    }
    layers.push((claude_dir, "settings.json", "user"));

    let mut resolved_effort = process_env("CLAUDE_CODE_EFFORT_LEVEL")
        .and_then(|v| clean_effort(&v))
        .or_else(|| extra_var("CLAUDE_CODE_EFFORT_LEVEL").and_then(|v| clean_effort(&v)));

    let mut layer_docs: Vec<(&'static str, Value)> = Vec::new();
    for (dir, file, source) in layers {
        if let Some(obj) = json(dir, file) {
            if resolved_effort.is_none() {
                resolved_effort = obj
                    .pointer("/env/CLAUDE_CODE_EFFORT_LEVEL")
                    .and_then(Value::as_str)
                    .and_then(clean_effort)
                    .or_else(|| {
                        obj.get("effortLevel")
                            .and_then(Value::as_str)
                            .and_then(clean_effort)
                    });
            }
            layer_docs.push((source, obj));
        }
    }

    // Explicit process environment variable always takes precedence over editor plugin fallback
    // and all settings files.
    if let Some(v) = process_env("ANTHROPIC_MODEL").filter(|s| !s.trim().is_empty())
        && let Some(m) = config(&v, "env", resolved_effort.clone())
    {
        return Some(m);
    }
    if let Some(v) = extra_var("ANTHROPIC_MODEL")
        && let Some(m) = config(&v, "plugin", resolved_effort.clone())
    {
        return Some(m);
    }

    let mut model = None;
    let mut fallback = None;
    for (source, obj) in &layer_docs {
        if let Some(v) = obj.pointer("/env/ANTHROPIC_MODEL").and_then(Value::as_str)
            && let Some(m) = config(v, source, resolved_effort.clone())
        {
            return Some(m);
        }
        model = model.or_else(|| {
            obj.get("model")
                .and_then(Value::as_str)
                .and_then(|v| config(v, source, resolved_effort.clone()))
        });
        fallback = fallback.or_else(|| {
            obj.pointer("/env/ANTHROPIC_DEFAULT_MODEL")
                .and_then(Value::as_str)
                .and_then(|v| config(v, source, resolved_effort.clone()))
        });
    }
    model
        .or_else(|| {
            process_env("ANTHROPIC_DEFAULT_MODEL")
                .filter(|s| !s.trim().is_empty())
                .and_then(|v| config(&v, "env_default", resolved_effort.clone()))
        })
        .or_else(|| {
            extra_var("ANTHROPIC_DEFAULT_MODEL")
                .and_then(|v| config(&v, "plugin", resolved_effort.clone()))
        })
        .or(fallback)
}

pub(crate) fn configured(
    tool: Tool,
    cwd: Option<&Path>,
    extra: &[(String, String)],
) -> Option<ConfigModel> {
    configured_with_args(tool, cwd, extra, &[])
}

pub(crate) fn configured_with_args(
    tool: Tool,
    cwd: Option<&Path>,
    extra: &[(String, String)],
    args: &[String],
) -> Option<ConfigModel> {
    let home = user_home_dir()?;
    match tool {
        Tool::Claude => {
            let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".claude"));
            claude_configured_with(&dir, cwd, &|k| std::env::var(k).ok(), extra)
        }
        Tool::Codex => codex_with_args(&codex_home_dir(&home), cwd, args),
        Tool::Antigravity => agy_config(&home),
    }
}

fn codex_home_dir(home: &Path) -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"))
}

fn agy_config(home: &Path) -> Option<ConfigModel> {
    let settings = json(home, ".gemini/antigravity-cli/settings.json");
    let effort = settings
        .as_ref()
        .and_then(|s| s.get("effort"))
        .and_then(Value::as_str)
        .and_then(clean_effort);
    if let Some(ref s) = settings
        && let Some(name) = s.get("model").and_then(Value::as_str)
        && !name.trim().is_empty()
        && let Some(m) = config(name, "user", effort.clone())
    {
        return Some(m);
    }
    // Report this only as the user gateway file's configured default. Admin
    // policy or environment overrides can still select another route.
    let gateway = json(home, ".gemini/config/config.json")?;
    gateway
        .pointer("/gateway/url")?
        .as_str()
        .filter(|s| !s.is_empty())?;
    config(
        gateway.pointer("/models/defaultModelId")?.as_str()?,
        "gateway",
        effort,
    )
}

fn push_unique_model(list: &mut Vec<String>, raw: &str) {
    if list.len() >= MAX_AVAILABLE_CANDIDATES {
        return;
    }
    if let Some(name) = clean(raw)
        && !list.iter().any(|existing| existing == &name)
    {
        list.push(name);
    }
}

struct CodexCacheData {
    models: Vec<String>,
    labels: BTreeMap<String, String>,
    efforts: BTreeMap<String, Vec<String>>,
}

fn codex_cached_data(codex_home: &Path) -> CodexCacheData {
    let mut models = Vec::new();
    let mut labels = BTreeMap::new();
    let mut efforts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let fallback_efforts = vec![
        "low".to_owned(),
        "medium".to_owned(),
        "high".to_owned(),
        "xhigh".to_owned(),
        "max".to_owned(),
    ];
    let Some(cache) = json_limit(codex_home, "models_cache.json", MAX_MODELS_CACHE_BYTES) else {
        efforts.insert(EFFORT_DEFAULT_KEY.to_owned(), fallback_efforts);
        return CodexCacheData {
            models,
            labels,
            efforts,
        };
    };
    let Some(entries) = cache.get("models").and_then(Value::as_array) else {
        efforts.insert(EFFORT_DEFAULT_KEY.to_owned(), fallback_efforts);
        return CodexCacheData {
            models,
            labels,
            efforts,
        };
    };
    let mut default_levels: Option<Vec<String>> = None;
    for item in entries {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if obj.get("visibility").and_then(Value::as_str) == Some("hide") {
            continue;
        }
        let Some(slug) = obj.get("slug").and_then(Value::as_str).and_then(clean) else {
            continue;
        };
        push_unique_model(&mut models, &slug);
        if let Some(display) = obj
            .get("display_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|d| !d.is_empty() && !d.eq_ignore_ascii_case(&slug))
        {
            labels.insert(slug.clone(), display.to_owned());
        }
        if let Some(levels_arr) = obj
            .get("supported_reasoning_levels")
            .and_then(Value::as_array)
        {
            let mut levels = Vec::new();
            for lv in levels_arr {
                let raw_lv = lv
                    .as_str()
                    .or_else(|| lv.get("effort").and_then(Value::as_str));
                if let Some(clean_lv) = raw_lv.and_then(clean_effort)
                    && !levels.contains(&clean_lv)
                {
                    levels.push(clean_lv);
                }
            }
            if !levels.is_empty() {
                if default_levels.is_none() {
                    default_levels = Some(levels.clone());
                }
                efforts.insert(slug, levels);
            }
        }
    }
    efforts.insert(
        EFFORT_DEFAULT_KEY.to_owned(),
        default_levels.unwrap_or(fallback_efforts),
    );
    CodexCacheData {
        models,
        labels,
        efforts,
    }
}

fn claude_candidate_models(
    claude_dir: &Path,
    process_env: &dyn Fn(&str) -> Option<String>,
    extra: &[(String, String)],
) -> Vec<String> {
    let mut out = Vec::new();
    let env_keys = [
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    ];
    for key in env_keys {
        if let Some(v) = process_env(key) {
            push_unique_model(&mut out, &v);
        }
        for (k, v) in extra {
            if k.eq_ignore_ascii_case(key) {
                push_unique_model(&mut out, v);
            }
        }
    }
    if let Some(obj) = json(claude_dir, "settings.json") {
        if let Some(v) = obj.get("model").and_then(Value::as_str) {
            push_unique_model(&mut out, v);
        }
        if let Some(env_obj) = obj.get("env").and_then(Value::as_object) {
            for key in env_keys {
                if let Some(v) = env_obj.get(key).and_then(Value::as_str) {
                    push_unique_model(&mut out, v);
                }
            }
        }
    }
    for alias in ["sonnet", "opus", "haiku", "opusplan"] {
        push_unique_model(&mut out, alias);
    }
    out
}

pub(crate) struct PreviewData {
    pub(crate) configured: BTreeMap<Tool, ConfigModel>,
    pub(crate) available: BTreeMap<Tool, Vec<String>>,
    pub(crate) model_labels: BTreeMap<Tool, BTreeMap<String, String>>,
    pub(crate) effort_options: BTreeMap<Tool, BTreeMap<String, Vec<String>>>,
}

pub(crate) fn preview(
    tools: &[super::cli_runner::DetectedCliTool],
    cached_agy: Option<Vec<AgyModelEntry>>,
) -> PreviewData {
    let mut configured_map = BTreeMap::new();
    let mut available_map = BTreeMap::new();
    let mut labels_map: BTreeMap<Tool, BTreeMap<String, String>> = BTreeMap::new();
    let mut effort_map: BTreeMap<Tool, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    let home = user_home_dir();
    for item in tools.iter().filter(|item| item.available) {
        let extra: Vec<(String, String)> = if item.tool == Tool::Claude {
            super::cli_adapters::resolve_claude_plugin_env(item.editor_settings_path.as_deref())
                .into_iter()
                .filter(|v| {
                    std::env::var(&v.name)
                        .ok()
                        .is_none_or(|existing| existing.trim().is_empty())
                })
                .map(|v| (v.name, v.value))
                .collect()
        } else {
            Vec::new()
        };
        if let Some(m) = configured(item.tool, None, &extra) {
            configured_map.insert(item.tool, m);
        }
        match item.tool {
            Tool::Codex => {
                let data = home
                    .as_deref()
                    .map(|h| codex_cached_data(&codex_home_dir(h)))
                    .unwrap_or_else(|| CodexCacheData {
                        models: Vec::new(),
                        labels: BTreeMap::new(),
                        efforts: BTreeMap::from([(
                            EFFORT_DEFAULT_KEY.to_owned(),
                            vec![
                                "low".into(),
                                "medium".into(),
                                "high".into(),
                                "xhigh".into(),
                                "max".into(),
                            ],
                        )]),
                    });
                if !data.models.is_empty() {
                    available_map.insert(Tool::Codex, data.models);
                }
                if !data.labels.is_empty() {
                    labels_map.insert(Tool::Codex, data.labels);
                }
                effort_map.insert(Tool::Codex, data.efforts);
            }
            Tool::Claude => {
                let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
                    .map(PathBuf::from)
                    .or_else(|| home.as_deref().map(|h| h.join(".claude")));
                let candidates = claude_dir
                    .as_deref()
                    .map(|dir| claude_candidate_models(dir, &|k| std::env::var(k).ok(), &extra))
                    .unwrap_or_default();
                if !candidates.is_empty() {
                    available_map.insert(Tool::Claude, candidates);
                }
                effort_map.insert(
                    Tool::Claude,
                    BTreeMap::from([(
                        EFFORT_DEFAULT_KEY.to_owned(),
                        vec![
                            "low".into(),
                            "medium".into(),
                            "high".into(),
                            "xhigh".into(),
                            "max".into(),
                        ],
                    )]),
                );
            }
            Tool::Antigravity => {
                if let Some(entries) = cached_agy.as_ref()
                    && !entries.is_empty()
                {
                    let mut ids = Vec::with_capacity(entries.len());
                    let mut agy_labels = BTreeMap::new();
                    for entry in entries {
                        ids.push(entry.id.clone());
                        if !entry.label.is_empty() && entry.label != entry.id {
                            agy_labels.insert(entry.id.clone(), entry.label.clone());
                        }
                    }
                    available_map.insert(Tool::Antigravity, ids);
                    if !agy_labels.is_empty() {
                        labels_map.insert(Tool::Antigravity, agy_labels);
                    }
                }
                effort_map.insert(
                    Tool::Antigravity,
                    BTreeMap::from([(
                        EFFORT_DEFAULT_KEY.to_owned(),
                        vec![
                            "none".into(),
                            "low".into(),
                            "medium".into(),
                            "high".into(),
                            "xhigh".into(),
                            "max".into(),
                        ],
                    )]),
                );
            }
        }
    }
    PreviewData {
        configured: configured_map,
        available: available_map,
        model_labels: labels_map,
        effort_options: effort_map,
    }
}

impl Execution {
    pub(crate) fn new(
        tool: Tool,
        selection: Selection,
        cwd: &Path,
        extra: &[(String, String)],
        args: &[String],
    ) -> Self {
        Self {
            run_id: super::token::generate().chars().take(20).collect(),
            tool,
            started_at: super::audit::now_iso(),
            finished_at: None,
            outcome: "running".into(),
            requested: selection.model,
            source: selection.source.into(),
            requested_effort: selection.effort,
            effort_source: Some(selection.effort_source.into()),
            configured: configured_with_args(tool, Some(cwd), extra, args),
            reported: vec![],
            reported_effort: None,
            claimed: false,
            delivered: false,
            worker_id: None,
            handoff: 0,
        }
    }
}

// Read only the framed Codex startup summary, never a "model:" line from prose.
#[derive(Default)]
pub(crate) struct CodexOutput {
    pending: Vec<u8>,
    header: bool,
    done: bool,
    candidate: Option<String>,
    candidate_effort: Option<String>,
    pub models: Vec<String>,
    pub effort: Option<String>,
}

impl CodexOutput {
    pub fn feed(&mut self, chunk: &[u8]) {
        for byte in chunk {
            if *byte != b'\n' {
                if self.pending.len() < 4097 {
                    self.pending.push(*byte)
                }
                continue;
            }
            let line =
                super::cli_runner::strip_ansi_escapes(&String::from_utf8_lossy(&self.pending));
            self.pending.clear();
            let line = line.trim();
            if self.done {
                if let Some((from, to)) = line
                    .strip_prefix("model rerouted: ")
                    .and_then(|s| s.split_once(" -> "))
                    && self.models.last().is_some_and(|m| m == from)
                    && self.models.len() < 16
                    && let Some(name) = clean(to)
                {
                    self.models.push(name)
                }
            } else if line.starts_with("OpenAI Codex v") {
                self.header = true
            } else if self.header && line == "--------" && self.candidate.is_some() {
                self.models.extend(self.candidate.take());
                if let Some(eff) = self.candidate_effort.take() {
                    self.effort = Some(eff);
                }
                self.done = true
            } else if self.header
                && let Some(name) = line.strip_prefix("model: ")
            {
                self.candidate = clean(name)
            } else if self.header
                && let Some(eff) = line.strip_prefix("reasoning effort: ")
            {
                self.candidate_effort = clean_effort(eff)
            } else if line == "user" {
                self.done = true
            }
        }
    }
}

pub(crate) fn claude_result(bytes: &[u8]) -> Option<(Vec<String>, String)> {
    let obj: Value = serde_json::from_slice(bytes).ok()?;
    if obj.get("type")?.as_str()? != "result" {
        return None;
    }
    let models = obj
        .get("modelUsage")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|m| m.keys())
        .filter_map(|k| clean(k))
        .take(16)
        .collect();
    let result = obj
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let body = if !result.is_empty() {
        result
    } else if let Some(errors) = obj.get("errors").and_then(Value::as_array) {
        errors
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    } else if let Some(err) = obj.get("error").and_then(Value::as_str) {
        err.to_owned()
    } else {
        String::new()
    };
    Some((models, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_precedence_and_batch_safety() {
        let saved = "vendor/model-v2".to_owned();
        assert_eq!(
            select(Some(&saved), None).unwrap().model.as_ref(),
            Some(&saved)
        );
        assert_eq!(
            select(Some(&saved), Some("  Opus 4 (High)  "))
                .unwrap()
                .model
                .as_deref(),
            Some("Opus 4 (High)")
        );
        assert!(select(Some(&saved), Some("")).unwrap().model.is_none());
        let saved_eff = "high".to_owned();
        let eff_sel =
            select_with_effort(Some(&saved), None, Some(&saved_eff), Some("xhigh")).unwrap();
        assert_eq!(eff_sel.effort.as_deref(), Some("xhigh"));
        assert_eq!(eff_sel.effort_source, "once");
        let eff_cli = select_with_effort(Some(&saved), None, Some(&saved_eff), Some("")).unwrap();
        assert!(eff_cli.effort.is_none());
        assert_eq!(eff_cli.effort_source, "cli");
        assert!(select_with_effort(None, None, None, Some("invalid_tier")).is_err());

        for raw in [
            "--help",
            "a&b",
            "hi%PATH%",
            "a|b",
            "a\nb",
            "a\"b",
            "a!b",
            "sk-fake",
            "https://demo/path",
            "a;echo",
        ] {
            assert!(select(None, Some(raw)).is_err(), "{raw}");
        }
        assert!(config("opusplan", "user", None).unwrap().alias);
        assert!(config("Sonnet[1m]", "user", None).unwrap().alias);
        assert!(config("DEFAULT", "user", None).unwrap().alias);
        assert!(config(" ", "user", None).is_none());
    }

    #[test]
    fn codex_summary_not_prose_and_claude_multi_model() {
        let mut out = CodexOutput::default();
        for chunk in b"model: wrong\nOpenAI Codex v0.179.0\r\n--------\nworkdir: demo\n\x1b[1mmodel:\x1b[0m real\nreasoning effort: xhigh\nprovider: demo\n--------\nuser\nmodel: wrong\nreasoning effort: low\nmodel rerouted: real -> next\n".chunks(3){out.feed(chunk)}
        assert_eq!(out.models, ["real", "next"]);
        assert_eq!(out.effort.as_deref(), Some("xhigh"));
        let (models, body) = claude_result(
            br#"{"type":"result","modelUsage":{"model-a":{},"model-b":{},"sk-fake":{}},"result":"model: nope"}"#,
        )
        .unwrap();
        assert_eq!(models, ["model-a", "model-b"]);
        assert_eq!(body, "model: nope");
        let (_, err_body) = claude_result(
            br#"{"type":"result","is_error":true,"result":"","errors":["invalid api key"]}"#,
        )
        .unwrap();
        assert_eq!(err_body, "invalid api key");
        assert!(claude_result(b"no model").is_none());
    }

    #[test]
    fn agy_label_empty_and_gateway_and_claude_plugin_precedence() {
        let base = std::env::temp_dir().join(super::super::token::generate());
        let settings = base.join(".gemini/antigravity-cli/settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        for (content, expected) in [
            (
                r#"{"model":"Gemini Test (High)","effort":"high"}"#,
                Some("Gemini Test (High)"),
            ),
            (r#"{"model":""}"#, None),
            ("broken", None),
        ] {
            std::fs::write(&settings, content).unwrap();
            let cfg = agy_config(&base);
            assert_eq!(cfg.as_ref().map(|m| m.name.as_str()), expected);
            if expected.is_some() {
                assert_eq!(cfg.unwrap().effort.as_deref(), Some("high"));
            }
        }
        std::fs::create_dir_all(base.join(".gemini/config")).unwrap();
        std::fs::write(
            base.join(".gemini/config/config.json"),
            r#"{"gateway":{"url":"https://example.invalid"},"models":{"defaultModelId":"gateway-default"}}"#,
        )
        .unwrap();
        assert_eq!(agy_config(&base).unwrap().name, "gateway-default");

        let claude_dir = base.join(".claude-home");
        let work_dir = base.join("repo");
        std::fs::create_dir_all(&claude_dir).unwrap();
        std::fs::create_dir_all(work_dir.join(".claude")).unwrap();
        std::fs::write(
            claude_dir.join("settings.json"),
            r#"{"model":"sonnet","effortLevel":"high","env":{"ANTHROPIC_MODEL":"deepseek-flash[1m]"}}"#,
        )
        .unwrap();
        std::fs::write(
            work_dir.join(".claude/settings.local.json"),
            r#"{"env":{"ANTHROPIC_MODEL":""}}"#,
        )
        .unwrap();

        let user_env = claude_configured_with(&claude_dir, Some(&work_dir), &|_| None, &[])
            .expect("falls back to user env.ANTHROPIC_MODEL");
        assert_eq!(user_env.name, "deepseek-flash[1m]");
        assert_eq!(user_env.source, "user");
        assert_eq!(user_env.effort.as_deref(), Some("high"));

        let from_env = claude_configured_with(
            &claude_dir,
            Some(&work_dir),
            &|k| (k == "ANTHROPIC_MODEL").then(|| "env-winner".to_owned()),
            &[("ANTHROPIC_MODEL".into(), "plugin-loser".into())],
        )
        .unwrap();
        assert_eq!(from_env.name, "env-winner");
        assert_eq!(from_env.source, "env");

        let from_plugin = claude_configured_with(
            &claude_dir,
            Some(&work_dir),
            &|_| None,
            &[("ANTHROPIC_MODEL".into(), "custom-id".into())],
        )
        .unwrap();
        assert_eq!(from_plugin.source, "plugin");
        assert_eq!(from_plugin.name, "custom-id");

        let candidates = claude_candidate_models(
            &claude_dir,
            &|_| None,
            &[("ANTHROPIC_DEFAULT_OPUS_MODEL".into(), "deepseek-pro".into())],
        );
        assert!(candidates.contains(&"deepseek-flash[1m]".to_owned()));
        assert!(candidates.contains(&"deepseek-pro".to_owned()));
        assert!(candidates.contains(&"sonnet".to_owned()));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn codex_requires_trust_supports_0134_profiles_and_resilient_fallback() {
        let base = std::env::temp_dir().join(super::super::token::generate());
        let root = base.join("project");
        let sub = root.join("child");
        for d in [&root, &sub] {
            std::fs::create_dir_all(d.join(".codex")).unwrap();
        }
        std::fs::write(root.join(".codex/config.toml"), "model='root'").unwrap();
        std::fs::write(sub.join(".codex/config.toml"), "model='leaf'").unwrap();
        for (trust, expected) in [("untrusted", "user"), ("trusted", "leaf")] {
            std::fs::write(
                base.join("config.toml"),
                format!(
                    "model='user'\nmodel_reasoning_effort='high'\n[projects.'{}']\ntrust_level='{trust}'",
                    root.display()
                ),
            )
            .unwrap();
            let cfg = codex_with_args(&base, Some(&sub), &[]).unwrap();
            assert_eq!(cfg.name, expected);
            assert_eq!(cfg.effort.as_deref(), Some("high"));
        }

        std::fs::write(sub.join(".codex/config.toml"), "not = [valid toml").unwrap();
        assert_eq!(
            codex_with_args(&base, Some(&sub), &[]).unwrap().name,
            "root"
        );

        std::fs::write(
            base.join("config.toml"),
            "model='user'\nprofile='work'\n[profiles.work]\nmodel='legacy-ignored'\n",
        )
        .unwrap();
        std::fs::write(
            base.join("work.config.toml"),
            "model='profile-v2'\nmodel_reasoning_effort='xhigh'",
        )
        .unwrap();
        let prof = codex_with_args(&base, None, &[]).unwrap();
        assert_eq!(prof.name, "profile-v2");
        assert_eq!(prof.source, "profile");
        assert_eq!(prof.effort.as_deref(), Some("xhigh"));

        std::fs::write(base.join("fast.config.toml"), "model='fast-v2'").unwrap();
        let arg_prof = codex_with_args(&base, None, &["--profile".into(), "fast".into()]).unwrap();
        assert_eq!(arg_prof.name, "fast-v2");
        assert_eq!(arg_prof.source, "profile");

        std::fs::write(
            base.join("models_cache.json"),
            r#"{"models":[{"slug":"gpt-6.3-astra","display_name":"GPT-6.3-Astra","visibility":"list","supported_reasoning_levels":[{"effort":"low"},{"effort":"xhigh"},{"effort":"persistent"}]},{"slug":"gpt-secret","visibility":"hide"},{"slug":"gpt-6.2-sol"}]}"#,
        )
        .unwrap();
        let data = codex_cached_data(&base);
        assert_eq!(
            data.models,
            vec!["gpt-6.3-astra".to_owned(), "gpt-6.2-sol".to_owned()]
        );
        assert_eq!(
            data.efforts.get("gpt-6.3-astra"),
            Some(&vec![
                "low".to_owned(),
                "xhigh".to_owned(),
                "persistent".to_owned()
            ])
        );

        #[cfg(windows)]
        {
            let verbatim = PathBuf::from(format!(r"\\?\{}", sub.display()));
            std::fs::write(
                base.join("config.toml"),
                format!(
                    "model='user'\n[projects.'{}']\ntrust_level='trusted'",
                    root.display().to_string().to_ascii_lowercase()
                ),
            )
            .unwrap();
            assert_eq!(
                codex_with_args(&base, Some(&verbatim), &[]).unwrap().name,
                "root"
            );
        }

        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn sanitize_public_usage_keeps_numeric_counters_and_drops_model_or_effort() {
        let raw = serde_json::json!({
            "model": "claude-opus-secret",
            "model_id": "deepseek-secret",
            "effort": "xhigh",
            "reasoning_effort": "max",
            "tokens": 1234,
            "input_tokens": 800,
            "output_tokens": 434,
            "duration_ms": 9500,
            "cost_usd": 0.12,
            "nested": { "model": "hidden" },
            "custom_note": "should-be-dropped",
            "tokens_str": "not-a-number"
        });
        let cleaned = sanitize_public_usage(Some(raw)).expect("numeric fields preserved");
        let obj = cleaned.as_object().unwrap();
        assert_eq!(obj.get("tokens").and_then(Value::as_u64), Some(1234));
        assert_eq!(obj.get("input_tokens").and_then(Value::as_u64), Some(800));
        assert_eq!(obj.get("output_tokens").and_then(Value::as_u64), Some(434));
        assert_eq!(obj.get("duration_ms").and_then(Value::as_u64), Some(9500));
        assert_eq!(obj.get("cost_usd").and_then(Value::as_f64), Some(0.12));
        assert_eq!(obj.len(), 5);

        let model_only = serde_json::json!({ "model": "gpt-6.3-astra", "effort": "high" });
        assert!(sanitize_public_usage(Some(model_only)).is_none());
    }

    #[test]
    fn clean_effort_rejects_control_chars_and_validate_effort_filters_incompatible() {
        assert_eq!(clean_effort("high"), Some("high".to_owned()));
        assert_eq!(clean_effort(" xhigh "), Some("xhigh".to_owned()));
        assert_eq!(clean_effort("high\n"), None);
        assert_eq!(clean_effort("high\r\n"), None);
        assert_eq!(clean_effort("low\t"), None);

        // Claude supports low..max including xhigh, rejects none/persistent
        assert_eq!(
            validate_effort_for_launch(Tool::Claude, Some("sonnet"), Some("xhigh".into())),
            Some("xhigh".into())
        );
        assert_eq!(
            validate_effort_for_launch(Tool::Claude, Some("sonnet"), Some("persistent".into())),
            None
        );

        // Antigravity drops effort when model ID already encodes a tier suffix
        assert_eq!(
            validate_effort_for_launch(
                Tool::Antigravity,
                Some("gemini-4-neon-xhigh"),
                Some("low".into())
            ),
            None
        );
        assert_eq!(
            validate_effort_for_launch(
                Tool::Antigravity,
                Some("gemini-4-neon"),
                Some("xhigh".into())
            ),
            Some("xhigh".into())
        );
        assert_eq!(
            validate_effort_for_launch(
                Tool::Antigravity,
                Some("gemini-4-neon"),
                Some("persistent".into())
            ),
            None
        );

        // Codex validator itself sanitizes unknown/control-char efforts even when called directly
        assert_eq!(
            validate_effort_for_launch(Tool::Codex, None, Some("other".into())),
            None
        );
        assert_eq!(
            validate_effort_for_launch(Tool::Codex, None, Some("high\n".into())),
            None
        );
    }
}
