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

pub type ModelChoices = (BTreeMap<Tool, ConfigModel>, BTreeMap<Tool, Vec<String>>);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigModel {
    pub name: String,
    pub source: String,
    pub alias: bool,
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
    pub configured: Option<ConfigModel>,
    pub reported: Vec<String>,
    pub claimed: bool,
    pub worker_id: Option<String>,
    pub handoff: u32,
}

#[derive(Serialize)]
pub struct DesktopTask {
    #[serde(flatten)]
    pub task: super::agent_tasks::TaskDetailView,
    pub cli_executions: Vec<Execution>,
    pub cli_interrupted: bool,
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
}

// None = use saved preference. An explicit empty string bypasses it for this run.
pub(crate) fn select(saved: Option<&String>, once: Option<&str>) -> Result<Selection, String> {
    let (raw, source) = match once {
        Some(v) => (v, "once"),
        None => (saved.map(String::as_str).unwrap_or_default(), "default"),
    };
    if raw.trim().is_empty() {
        return Ok(Selection {
            model: None,
            source: "cli",
        });
    }
    let model = clean(raw).ok_or_else(|| {
        crate::profile::msg(
            "请输入有效的模型 ID 或名称（最多 128 个字符）",
            "Enter a valid model ID or name (up to 128 characters)",
            "有効なモデル ID または名前を入力してください（128 文字以内）",
            "유효한 모델 ID 또는 이름을 입력하세요(최대 128자)",
        )
    })?;
    Ok(Selection {
        model: Some(model),
        source,
    })
}

// Values can pass through a Windows batch launcher. Reject shell syntax, flags,
// paths containing secrets and control characters before building the command.
pub(super) fn clean(raw: &str) -> Option<String> {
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

fn config(v: &str, source: &str) -> Option<ConfigModel> {
    let name = clean(v)?;
    let alias = matches!(
        name.split('[').next()?,
        "default" | "opus" | "sonnet" | "haiku" | "opusplan" | "best" | "fable"
    );
    Some(ConfigModel {
        name,
        source: source.into(),
        alias,
    })
}

fn read_config(base: &Path, rel: &str) -> Option<String> {
    let path = base.join(rel);
    if !path.is_absolute() || super::access::is_network_path(&path) {
        return None;
    }
    let roots = BTreeMap::from([("config".into(), base.to_path_buf())]);
    let target = super::path_guard::resolve(&roots, "config", rel).ok()?;
    let file = super::handle::read(&target).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return None;
    }
    let mut text = String::new();
    file.take(1024 * 1024 + 1).read_to_string(&mut text).ok()?;
    (text.len() <= 1024 * 1024).then(|| text.trim_start_matches('\u{feff}').to_owned())
}

fn json(base: &Path, rel: &str) -> Option<Value> {
    serde_json::from_str(&strip_jsonc(&read_config(base, rel)?)).ok()
}

fn codex(home: &Path, cwd: Option<&Path>) -> Option<ConfigModel> {
    let user = read_config(home, "config.toml")?
        .parse::<toml::Table>()
        .ok()?;
    // Only use project overrides under an explicitly trusted root. A CLI header
    // remains a separate observation even if the local trust decision differs.
    if let Some(cwd) = cwd
        && let Some(projects) = user.get("projects").and_then(toml::Value::as_table)
    {
        for root in cwd.ancestors() {
            let key = root.to_string_lossy();
            if let Some(p) = projects.get(key.as_ref()) {
                if p.get("trust_level").and_then(toml::Value::as_str) == Some("trusted") {
                    for dir in cwd.ancestors().take_while(|d| d.starts_with(root)) {
                        if let Some(text) = read_config(dir, ".codex/config.toml") {
                            let table = text.parse::<toml::Table>().ok()?;
                            if let Some(m) = table.get("model") {
                                return config(m.as_str()?, "project");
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
    config(user.get("model")?.as_str()?, "user")
}

pub(crate) fn configured(
    tool: Tool,
    cwd: Option<&Path>,
    extra: &[(String, String)],
) -> Option<ConfigModel> {
    let home = user_home_dir()?;
    match tool {
        Tool::Claude => {
            let env = |key: &str| {
                extra
                    .iter()
                    .rev()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .map(|(_, v)| v.clone())
                    .or_else(|| std::env::var(key).ok())
                    .filter(|s| !s.trim().is_empty())
            };
            if let Some(v) = env("ANTHROPIC_MODEL") {
                return config(
                    &v,
                    if extra
                        .iter()
                        .any(|(k, _)| k.eq_ignore_ascii_case("ANTHROPIC_MODEL"))
                    {
                        "plugin"
                    } else {
                        "env"
                    },
                );
            }
            let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".claude"));
            let mut layers = Vec::new();
            if let Some(cwd) = cwd {
                layers.push((cwd, ".claude/settings.local.json", "project_local"));
                layers.push((cwd, ".claude/settings.json", "project"));
            }
            layers.push((&dir, "settings.json", "user"));
            let mut model = None;
            let mut fallback = None;
            for (dir, file, source) in layers {
                if let Some(obj) = json(dir, file) {
                    if let Some(v) = obj.pointer("/env/ANTHROPIC_MODEL").and_then(Value::as_str) {
                        return config(v, source);
                    }
                    model = model
                        .or_else(|| obj.get("model")?.as_str().and_then(|v| config(v, source)));
                    fallback = fallback.or_else(|| {
                        obj.pointer("/env/ANTHROPIC_DEFAULT_MODEL")?
                            .as_str()
                            .and_then(|v| config(v, source))
                    });
                }
            }
            model
                .or_else(|| config(&env("ANTHROPIC_DEFAULT_MODEL")?, "env_default"))
                .or(fallback)
        }
        Tool::Codex => codex(
            &std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex")),
            cwd,
        ),
        Tool::Antigravity => agy_config(&home),
    }
}

fn agy_config(home: &Path) -> Option<ConfigModel> {
    if let Some(settings) = json(home, ".gemini/antigravity-cli/settings.json")
        && let Some(name) = settings.get("model").and_then(Value::as_str)
        && !name.trim().is_empty()
    {
        return config(name, "user");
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
    )
}

pub(crate) fn preview(tools: &[super::cli_runner::DetectedCliTool]) -> BTreeMap<Tool, ConfigModel> {
    tools
        .iter()
        .filter(|item| item.available)
        .filter_map(|item| {
            let extra = super::cli_adapters::resolve_claude_plugin_env(
                item.editor_settings_path.as_deref(),
            )
            .into_iter()
            .map(|v| (v.name, v.value))
            .collect::<Vec<_>>();
            configured(item.tool, None, &extra).map(|m| (item.tool, m))
        })
        .collect()
}

impl Execution {
    pub(crate) fn new(
        tool: Tool,
        selection: Selection,
        cwd: &Path,
        extra: &[(String, String)],
    ) -> Self {
        Self {
            run_id: super::token::generate().chars().take(20).collect(),
            tool,
            started_at: super::audit::now_iso(),
            finished_at: None,
            outcome: "running".into(),
            requested: selection.model,
            source: selection.source.into(),
            configured: configured(tool, Some(cwd), extra),
            reported: vec![],
            claimed: false,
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
    pub models: Vec<String>,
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
                self.done = true
            } else if self.header
                && let Some(name) = line.strip_prefix("model: ")
            {
                self.candidate = clean(name)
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
    Some((
        models,
        obj.get("result")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into(),
    ))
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
        assert!(config("opusplan", "user").unwrap().alias);
        assert!(config(" ", "user").is_none());
    }

    #[test]
    fn codex_summary_not_prose_and_claude_multi_model() {
        let mut out = CodexOutput::default();
        for chunk in b"model: wrong\nOpenAI Codex v0.179.0\r\n--------\nworkdir: demo\n\x1b[1mmodel:\x1b[0m real\nprovider: demo\n--------\nuser\nmodel: wrong\nmodel rerouted: real -> next\n".chunks(3){out.feed(chunk)}
        assert_eq!(out.models, ["real", "next"]);
        let (models,body)=claude_result(br#"{"type":"result","modelUsage":{"model-a":{},"model-b":{},"sk-fake":{}},"result":"model: nope"}"#).unwrap();
        assert_eq!(models, ["model-a", "model-b"]);
        assert_eq!(body, "model: nope");
        assert!(claude_result(b"no model").is_none());
    }

    #[test]
    fn agy_label_empty_and_gateway_and_claude_plugin() {
        let base = std::env::temp_dir().join(super::super::token::generate());
        let settings = base.join(".gemini/antigravity-cli/settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        for (content, expected) in [
            (
                r#"{"model":"Gemini Test (High)"}"#,
                Some("Gemini Test (High)"),
            ),
            (r#"{"model":""}"#, None),
            ("broken", None),
        ] {
            std::fs::write(&settings, content).unwrap();
            assert_eq!(
                agy_config(&base).as_ref().map(|m| m.name.as_str()),
                expected
            );
        }
        std::fs::create_dir_all(base.join(".gemini/config")).unwrap();
        std::fs::write(base.join(".gemini/config/config.json"),r#"{"gateway":{"url":"https://example.invalid"},"models":{"defaultModelId":"gateway-default"}}"#).unwrap();
        assert_eq!(agy_config(&base).unwrap().name, "gateway-default");
        let plugin = configured(
            Tool::Claude,
            None,
            &[("ANTHROPIC_MODEL".into(), "custom-id".into())],
        )
        .unwrap();
        assert_eq!(plugin.source, "plugin");
        assert_eq!(plugin.name, "custom-id");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn codex_requires_trust_and_reads_nearest_model() {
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
                    "model='user'\n[projects.'{}']\ntrust_level='{trust}'",
                    root.display()
                ),
            )
            .unwrap();
            assert_eq!(codex(&base, Some(&sub)).unwrap().name, expected);
        }
        std::fs::remove_dir_all(base).unwrap();
    }
}
