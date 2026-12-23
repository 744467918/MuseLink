import { useEffect, useId, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { Check, ChevronDown, RefreshCw } from "lucide-react";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { AgentBrandLogo } from "./brand-logos";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Select, SelectTrigger, SelectValue, SelectContent, SelectItem } from "@/components/ui/select";
import { cliToolMeta } from "@/lib/cli-tools";
import { useLanguage, type Translate } from "@/lib/i18n";
import type { BridgeModel, CliConfigModel, CliExecution, DetectedCliTool, LocalCliTool, TaskDetailView } from "@/lib/use-bridge";

type Config = Partial<Record<LocalCliTool, CliConfigModel>>;
type Names = Partial<Record<LocalCliTool, string[]>>;

function useModels(refresh = 0) {
  const [models, setModels] = useState<{configured: Config; recent: Names}>({configured: {}, recent: {}});
  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    void invoke<[Config, Names]>("cli_model_config").then(([configured, recent]) => {
      if (active) setModels({configured, recent});
    }).catch(() => {});
    return () => { active = false; };
  }, [refresh]);
  return models;
}

type SavedModels = Partial<Record<LocalCliTool, string>>;
export interface LaunchChoice {
  tool: LocalCliTool;
  // Omitted = saved default, empty = explicitly follow the CLI for one run.
  model?: string;
}

function ModelPicker({ tool, value, saved, models, onValue, disabled }: {
  tool: LocalCliTool;
  value?: string;
  saved?: string;
  models: ReturnType<typeof useModels>;
  onValue: (value?: string) => void;
  disabled?: boolean;
}) {
  const { t } = useLanguage();
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState("");
  const [available, setAvailable] = useState<string[]>([]);
  const [loading, setLoading] = useState(false);
  const [failed, setFailed] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  const config = models.configured[tool]?.name;
  const recent = models.recent[tool] ?? [];
  const query = search.trim();
  const customAllowed = query.length <= 128 && /^[a-z0-9][a-z0-9 ._:/()\[\]+-]*$/i.test(query) &&
    !query.includes("://") && !query.includes("..") &&
    !/^(sk-|bearer |ghp_|github_pat_|aiza|akia|eyj|xoxb-|token )/i.test(query);
  const selected = value ?? (saved ? undefined : "");
  const defaultText = saved ? t("使用 MuseLink 默认") + " · " + saved : t("跟随 CLI 默认");
  const current = selected === undefined ? defaultText : selected || t("跟随 CLI 默认");
  const label = cliToolMeta(tool).label + " · " + t("执行模型");

  async function refresh() {
    setLoading(true);
    setFailed(false);
    try {
      const list = await invoke<string[]>("agy_models");
      setAvailable(list);
      setFailed(!list.length);
    } catch {
      setFailed(true);
    } finally {
      setLoading(false);
    }
  }

  const options: { id: string | undefined; text: string; group?: string }[] = [];
  if (!query) {
    if (saved) options.push({ id: undefined, text: defaultText });
    options.push({ id: "", text: t("跟随 CLI 默认") });
  }
  const seen = new Set<string>();
  function add(group: string, names: string[]) {
    let first = true;
    for (const id of names) {
      if (seen.has(id) || !id.toLowerCase().includes(query.toLowerCase())) continue;
      seen.add(id);
      options.push({ id, text: id, group: first ? group : undefined });
      first = false;
    }
  }
  add(t("最近使用"), recent);
  if (config) add(t("本机配置"), [config]);
  add(t("可用模型"), available);
  if (value) add(t("指定模型"), [value]);
  if (customAllowed && !seen.has(query)) {
    options.push({ id: query, text: t("使用「{0}」", query), group: t("自定义模型 ID 或名称") });
  }
  function choose(id?: string) {
    onValue(id);
    setOpen(false);
  }
  return (
    <Popover open={open} onOpenChange={next => { setSearch(""); setOpen(next); }}>
      <PopoverTrigger asChild>
        <Button type="button" variant="outline" disabled={disabled}
          className="h-9 w-full min-w-0 justify-between px-3 font-normal"
          title={current} aria-label={label + " · " + current}>
          <span className="truncate">{current}</span>
          <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
        </Button>
      </PopoverTrigger>
      {/* Keep the search field still as filtering changes the number of matches. */}
      <PopoverContent align="end" collisionPadding={12} aria-label={label}
        className="flex h-64 max-h-[var(--radix-popover-content-available-height)] w-[var(--radix-popover-trigger-width)] flex-col gap-1.5 p-2"
        onOpenAutoFocus={e => { e.preventDefault(); field.current?.focus(); }}
        onKeyDown={e => {
          if (e.nativeEvent.isComposing || !["ArrowDown", "ArrowUp"].includes(e.key)) return;
          const items = Array.from(e.currentTarget.querySelectorAll<HTMLElement>("[data-model-item]"));
          if (!items.length) return;
          e.preventDefault();
          const index = items.indexOf(e.target as HTMLElement);
          const next = index + (e.key === "ArrowDown" ? 1 : -1);
          if (index < 0 && e.key === "ArrowUp") items[items.length - 1].focus();
          else (items[next] ?? field.current)?.focus();
        }}>
        <Input ref={field} className="h-9 shrink-0 text-sm" autoComplete="off" spellCheck={false} aria-invalid={!options.length}
          aria-label={t("搜索或输入模型 ID")} placeholder={t("搜索或输入模型 ID")}
          value={search} onChange={e => setSearch(e.currentTarget.value)}
          onKeyDown={e => {
            if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
            e.preventDefault();
            if (!query || !options.length) return;
            // Prefer an existing match over accidentally applying a search fragment.
            choose(seen.has(query) ? query : options[0].id);
          }} />
        <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain">
          {options.map(({ id, text, group }) => (
            <div key={id === undefined ? "default" : "id:" + id}>
              {group && <div className="px-2 pb-1 pt-2 text-xs text-muted-foreground">{group}</div>}
              <Button type="button" variant="ghost" data-model-item="" aria-pressed={id === selected}
                className="h-auto min-h-8 w-full justify-start whitespace-normal rounded-md px-2 py-1.5 text-left text-sm font-normal"
                onClick={() => choose(id)}>
                <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{text}</span>
                {id === selected && <Check className="size-3.5 shrink-0" />}
              </Button>
            </div>
          ))}
          {!options.length && (
            <p role="status" className="p-2 text-xs text-status-error">
              {query.length > 128 ? t("模型 ID 最多 128 个字符") : t("请输入有效的模型 ID")}
            </p>
          )}
        </div>
        {tool === "antigravity" && (
          <div className="shrink-0 border-t pt-1">
            <Button type="button" size="sm" variant="ghost" disabled={loading} onClick={() => void refresh()}>
              <RefreshCw className={loading ? "size-3.5 animate-spin" : "size-3.5"} />
              {loading ? t("正在获取模型…") : t("从 agy 获取模型")}
            </Button>
            {failed && <p role="alert" className="px-2 text-xs text-status-warning">{t("未能获取可用模型，请手动输入。")}</p>}
          </div>
        )}
      </PopoverContent>
    </Popover>
  );
}

export function ModelDefaults({ bridge, tools, primary, refresh }: {
  bridge: BridgeModel; tools: DetectedCliTool[]; primary?: LocalCliTool | null; refresh?: number;
}) {
  const { t } = useLanguage();
  const [open, setOpen] = useState(false);
  const id = useId();
  const tool = tools.find(item => item.tool === primary) ?? tools[0];
  if (!tool) return null;
  const current = bridge.snapshot?.desktop.agent_task_cli_models?.[tool.tool] || t("跟随 CLI 默认");
  return (
    <section className="min-w-0">
      <div className="flex items-center justify-between gap-3">
        <div className="flex min-w-0 flex-col gap-0.5">
          <span className="text-[13px] font-medium">{t("默认模型")}</span>
          <span className="truncate text-xs text-muted-foreground" title={current}>{tool.label} · {current}</span>
        </div>
        <Button variant="outline" size="sm" className="shrink-0" aria-expanded={open}
          aria-controls={open ? id : undefined} disabled={Boolean(bridge.busy)} onClick={() => setOpen(!open)}>
          {t("管理模型")}
          <ChevronDown className={open ? "size-3.5 rotate-180" : "size-3.5"} />
        </Button>
      </div>
      {open && <div id={id}><DefaultEditor bridge={bridge} tools={tools} refresh={refresh} close={() => setOpen(false)} /></div>}
    </section>
  );
}

function DefaultEditor({ bridge, tools, refresh, close }: {
  bridge: BridgeModel; tools: DetectedCliTool[]; refresh?: number; close: () => void;
}) {
  const { t, diagnostic } = useLanguage();
  const models = useModels(refresh);
  const saved = bridge.snapshot?.desktop.agent_task_cli_models ?? {};
  const [draft, setDraft] = useState<SavedModels>({});
  const [error, setError] = useState("");
  const busy = Boolean(bridge.busy);
  const changes: SavedModels = {};
  for (const { tool } of tools) {
    const name = draft[tool];
    if (name !== undefined && name !== (saved[tool] ?? "")) changes[tool] = name;
  }
  async function save() {
    const result = await bridge.run(t("正在保存默认模型"), "set_cli_models", { changes }, t("默认模型已保存"), false);
    if (result.ok) close();
    else setError(diagnostic(result.error));
  }
  return (
    <div className="mt-3 flex flex-col gap-3 rounded-lg border bg-muted/20 p-3">
      <p className="text-xs leading-relaxed text-muted-foreground">{t("仅影响 MuseLink 之后启动的任务，不修改工具本身的设置。")}</p>
      {tools.map(({ tool, label }) => (
        <div key={tool} className="grid min-w-0 items-center gap-2 sm:grid-cols-[9rem_minmax(0,1fr)]">
          <span className="flex items-center gap-2 text-xs font-medium">
            <AgentBrandLogo brand={cliToolMeta(tool).brand} className="size-4" />{label}
          </span>
          <ModelPicker tool={tool} models={models} value={draft[tool] ?? saved[tool] ?? ""} disabled={busy}
            onValue={name => { setDraft({ ...draft, [tool]: name ?? "" }); setError(""); }} />
        </div>
      ))}
      {error && <p role="alert" className="text-xs text-status-error">{error}</p>}
      <div className="flex flex-wrap justify-end gap-2">
        <Button size="sm" variant="ghost" disabled={busy} onClick={close}>{t("取消")}</Button>
        <Button size="sm" disabled={busy || !Object.keys(changes).length} onClick={() => void save()}>{t("保存更改")}</Button>
      </div>
    </div>
  );
}

export function RunModelDialog({ saved, tools, initial, onClose, onApply }: {
  saved: SavedModels; tools: DetectedCliTool[]; initial: LaunchChoice;
  onClose: () => void; onApply: (choice: LaunchChoice) => void;
}) {
  const { t } = useLanguage();
  const models = useModels();
  const [choice, setChoice] = useState(initial);
  const { tool, model } = choice;
  const id = useId();
  return (
    <Dialog open onOpenChange={open => { if (!open) onClose(); }}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("选择工具和模型")}</DialogTitle>
          <DialogDescription>{t("模型选择只影响下一次手动执行。")}</DialogDescription>
        </DialogHeader>
        <div className="flex min-w-0 flex-col gap-2 text-xs">
          <label htmlFor={id}>{t("执行工具")}</label>
          <Select value={tool} onValueChange={v => setChoice({ tool: v as LocalCliTool })}>
            <SelectTrigger id={id} className="w-full"><SelectValue /></SelectTrigger>
            <SelectContent>{tools.map(item => <SelectItem key={item.tool} value={item.tool}>{item.label}</SelectItem>)}</SelectContent>
          </Select>
          <span className="mt-1">{t("执行模型")}</span>
          <ModelPicker key={tool} tool={tool} value={model} saved={saved[tool]} models={models}
            onValue={next => setChoice({ tool, model: next })} />
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>{t("取消")}</Button>
          <Button disabled={!tools.some(item => item.tool === tool)} onClick={() => onApply(choice)}>{t("应用选择")}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function configSource(t: Translate, source: string) {
  switch (source) {
    case "project_local": return t("项目本地配置");
    case "project": return t("项目配置");
    case "gateway": return "Enterprise Gateway";
    case "plugin": return t("插件设置");
    case "env": case "env_default": return t("环境变量");
    default: return t("用户配置");
  }
}

function currentRun(task: TaskDetailView) {
  return task.worker ? task.cli_executions?.slice().reverse().find(run =>
    run.claimed && run.worker_id === task.worker?.worker_id && run.handoff === (task.handoff_count ?? 0)
  ) : undefined;
}

// A config snapshot cannot establish the model used by a worker.
export function modelSummary(task: TaskDetailView, t: Translate) {
  const run = currentRun(task);
  if (!run) return null;
  const reported = run.reported.join(" / ");
  const multiple = run.reported.length > 1;
  const switched = multiple && run.tool === "codex";
  const label = multiple ? t("多模型") : reported || (run.requested ? t("已指定 {0}", run.requested) : "");
  if (!label) return null;
  const title = reported ? t("CLI 自报") + " · " + reported : label;
  return { label, title, switched, tool: cliToolMeta(run.tool).label };
}

export function ModelLabel({ task }: { task: TaskDetailView }) {
  const { t } = useLanguage();
  const info = modelSummary(task, t);
  if (!info) return null;
  return (
    <span title={`${info.tool} · ${info.title}`} className="min-w-0 truncate leading-tight">
      <span className="sr-only">{info.tool} · </span>
      {info.label}
    </span>
  );
}

// Claude normalizes the context marker in modelUsage. Preserve the model ID's case.
function sameModel(tool: LocalCliTool, a: string, b: string) {
  if (tool !== "claude") return a === b;
  const normalize = (id: string) => id.replace(/\[1M\]$/, "[1m]");
  return normalize(a) === normalize(b);
}

function discrepancy(run: CliExecution, t: Translate) {
  const expected = run.requested || run.configured?.name;
  if (run.tool === "codex" && run.reported.length > 1) return t("模型已切换");
  if (!expected || run.reported.length !== 1 || run.tool === "antigravity" || sameModel(run.tool, expected, run.reported[0])) return null;
  if (run.tool === "claude" && /^(default|opus|sonnet|haiku|best|opusplan|fable)(\[.*\])?$/i.test(expected)) return null;
  return run.requested ? t("CLI 自报与指定模型不同") : t("CLI 自报与配置不同");
}

export function ModelHistory({ task }: { task: TaskDetailView }) {
  const { t, language } = useLanguage();
  const runs = task.cli_executions ?? [];
  if (!runs.length) return null;
  const [only] = runs;
  if (runs.length === 1 && !only.requested && !only.configured && !only.reported.length &&
    only.outcome !== "failed" && only.outcome !== "stopped") return null;
  return (
    <section className="flex min-w-0 flex-col gap-2 text-xs">
      <h4 className="font-medium text-foreground">{runs.length > 1 ? t("执行历史") : t("模型记录")}</h4>
      <div className="max-h-64 divide-y overflow-y-auto">
        {[...runs].reverse().map(run => {
          const warning = discrepancy(run, t);
          const reported = run.reported.join(run.tool === "codex" ? " → " : " / ");
          const start = new Date(run.started_at).toLocaleString(language);
          const end = run.finished_at && new Date(run.finished_at).toLocaleTimeString(language);
          return (
            <div key={run.run_id} className="flex min-w-0 flex-col gap-1 py-2 leading-relaxed [overflow-wrap:anywhere] first:pt-0">
              <div className="flex flex-wrap items-baseline gap-x-2">
                <strong className="font-medium text-foreground">{cliToolMeta(run.tool).label}</strong>
                <span className="tabular-nums">{start}{end && " – " + end}</span>
                {run.outcome === "failed" && <span>{t("执行进程异常")}</span>}
                {run.outcome === "stopped" && <span>{t("执行进程已停止")}</span>}
              </div>
              {!run.claimed && <div>{t("未确认由此工具接手")}</div>}
              {reported && <div>{t("CLI 自报")} · {reported}</div>}
              {run.requested && !sameModel(run.tool, run.requested, reported) && (
                <div>{run.source === "once" ? t("本次指定") : t("默认模型")} · {run.requested}</div>
              )}
              {run.configured && !sameModel(run.tool, run.configured.name, run.requested || reported) && (
                <div>{t("配置模型")} · {run.configured.name} · {configSource(t, run.configured.source)}</div>
              )}
              {warning && <span className="text-status-warning">{warning}</span>}
            </div>
          );
        })}
      </div>
    </section>
  );
}
