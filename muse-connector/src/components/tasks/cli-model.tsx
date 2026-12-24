import { useEffect, useId, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { AlertTriangle, Check, ChevronDown, RefreshCw, Search } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { AppTooltip } from "@/components/ui/tooltip";
import { AgentBrandLogo } from "./brand-logos";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { cliToolMeta, targetWorkerMeta } from "@/lib/cli-tools";
import { useLanguage, type Translate } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type {
  AgyModelEntry,
  BridgeModel,
  CliExecution,
  CliModelChoices,
  DetectedCliTool,
  LocalCliTool,
  TargetWorker,
  TaskDetailView,
} from "@/lib/use-bridge";

const EMPTY_CHOICES: CliModelChoices = {
  configured: {},
  recent: {},
  available: {},
  model_labels: {},
  effort_options: {},
};

const FALLBACK_EFFORTS: Record<LocalCliTool, string[]> = {
  codex: ["low", "medium", "high", "xhigh", "max"],
  claude: ["low", "medium", "high", "xhigh", "max"],
  antigravity: ["none", "low", "medium", "high", "xhigh", "max"],
};

const AGY_BUILTIN_TIER_RE = /-(none|low|medium|high|xhigh|max)$/i;

function normalizeChoices(raw: unknown): CliModelChoices {
  if (Array.isArray(raw)) {
    const [configured = {}, recent = {}, available = {}] = raw as [
      CliModelChoices["configured"]?,
      CliModelChoices["recent"]?,
      CliModelChoices["available"]?,
    ];
    return { configured, recent, available, model_labels: {}, effort_options: {} };
  }
  if (raw && typeof raw === "object") {
    const obj = raw as Partial<CliModelChoices>;
    return {
      configured: obj.configured ?? {},
      recent: obj.recent ?? {},
      available: obj.available ?? {},
      model_labels: obj.model_labels ?? {},
      effort_options: obj.effort_options ?? {},
    };
  }
  return EMPTY_CHOICES;
}

function normalizeAgyEntries(raw: unknown): AgyModelEntry[] {
  if (!Array.isArray(raw)) return [];
  const out: AgyModelEntry[] = [];
  for (const item of raw) {
    if (typeof item === "string" && item.trim()) {
      out.push({ id: item.trim(), label: item.trim() });
    } else if (item && typeof item === "object") {
      const id = String((item as Partial<AgyModelEntry>).id ?? "").trim();
      const label = String((item as Partial<AgyModelEntry>).label ?? id).trim() || id;
      if (id) out.push({ id, label });
    }
  }
  return out;
}

function useModels(refresh = 0) {
  const [models, setModels] = useState<CliModelChoices>(EMPTY_CHOICES);
  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    void invoke<CliModelChoices>("cli_model_config")
      .then((res) => {
        if (active) setModels(normalizeChoices(res));
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [refresh]);
  return models;
}

type SavedMap = Partial<Record<LocalCliTool, string>>;
export interface LaunchChoice {
  tool: LocalCliTool;
  // Omitted = saved default, empty = explicitly follow the CLI for one run.
  model?: string;
  effort?: string;
}

export function formatEffortLabel(t: Translate, effort: string): string {
  switch (effort.trim().toLowerCase()) {
    case "none":
      return t("无");
    case "minimal":
      return t("极低");
    case "low":
      return t("低");
    case "medium":
      return t("中");
    case "high":
      return t("高");
    case "xhigh":
      return t("极高");
    case "max":
      return t("最高");
    case "ultra":
      return "Ultra";
    case "persistent":
      return "Persistent";
    default:
      return effort;
  }
}

function effortOptionsFor(
  models: CliModelChoices,
  tool: LocalCliTool,
  modelId?: string,
): string[] {
  const map = models.effort_options?.[tool];
  const lookupKey = modelId?.trim() || models.configured[tool]?.name;
  if (lookupKey && map?.[lookupKey]?.length) {
    return map[lookupKey];
  }
  if (map?.["__default__"]?.length) {
    return map["__default__"];
  }
  return FALLBACK_EFFORTS[tool];
}

function hasAgyBuiltinTier(tool: LocalCliTool, modelId?: string): boolean {
  return tool === "antigravity" && Boolean(modelId && AGY_BUILTIN_TIER_RE.test(modelId.trim()));
}

function isEffortSupported(
  models: CliModelChoices,
  tool: LocalCliTool,
  modelId?: string,
  effort?: string,
): boolean {
  if (!effort) return true;
  if (hasAgyBuiltinTier(tool, modelId)) return false;
  return effortOptionsFor(models, tool, modelId).includes(effort);
}

function isCustomModelAllowed(query: string): boolean {
  return (
    query.length > 0 &&
    query.length <= 128 &&
    /^[a-z0-9][a-z0-9 ._:/()\[\]+-]*$/i.test(query) &&
    !query.includes("://") &&
    !query.includes("..") &&
    !/^(sk-|bearer |ghp_|github_pat_|aiza|akia|eyj|xoxb-|token )/i.test(query)
  );
}

function ModelListPanel({
  tool,
  tools,
  assignedTool,
  onSelectTool,
  value,
  saved,
  effort,
  savedEffort,
  onSelectEffort,
  models,
  onChoose,
  searchRef,
}: {
  tool: LocalCliTool;
  tools?: DetectedCliTool[];
  assignedTool?: TargetWorker | null;
  onSelectTool?: (next: LocalCliTool) => void;
  value?: string;
  saved?: string;
  effort?: string;
  savedEffort?: string;
  onSelectEffort?: (nextEffort?: string) => void;
  models: CliModelChoices;
  onChoose: (id?: string) => void;
  searchRef: React.RefObject<HTMLInputElement | null>;
}) {
  const { t } = useLanguage();
  const [search, setSearch] = useState("");
  const [highlightedIndex, setHighlightedIndex] = useState(0);
  const [highlightActive, setHighlightActive] = useState(false);
  const [loadedAgy, setLoadedAgy] = useState<AgyModelEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [failed, setFailed] = useState(false);
  const effortRailRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const agyReqIdRef = useRef(0);

  useEffect(() => {
    agyReqIdRef.current += 1;
    setLoading(false);
    setSearch("");
    setHighlightedIndex(0);
    setHighlightActive(false);
    setFailed(false);
  }, [tool]);

  const config = models.configured[tool]?.name;
  const recent = models.recent[tool] ?? [];
  const cachedAvailable = models.available[tool] ?? [];
  const labelMap: Record<string, string> = { ...(models.model_labels?.[tool] ?? {}) };
  if (tool === "antigravity" && loadedAgy.length > 0) {
    for (const entry of loadedAgy) {
      if (entry.label && entry.label !== entry.id) {
        labelMap[entry.id] = entry.label;
      }
    }
  }
  const available =
    tool === "antigravity" && loadedAgy.length > 0
      ? loadedAgy.map((e) => e.id)
      : cachedAvailable;

  const query = search.trim();
  const customAllowed = isCustomModelAllowed(query);
  const selected = value ?? (saved ? undefined : "");
  const effectiveModelId = value !== undefined ? value || undefined : saved;
  const defaultText = saved
    ? `${t("使用 MuseLink 默认")} · ${saved}`
    : t("跟随 CLI 默认");

  const effortChoices = effortOptionsFor(models, tool, effectiveModelId);
  const agyTierBuiltIn = hasAgyBuiltinTier(tool, effectiveModelId);
  const activeEffortValue = effort ?? (savedEffort ? undefined : "");

  useEffect(() => {
    const activeEl = effortRailRef.current?.querySelector<HTMLElement>('[aria-pressed="true"]');
    activeEl?.scrollIntoView({ inline: "nearest", block: "nearest" });
  }, [tool, activeEffortValue, effectiveModelId]);

  useEffect(() => {
    const el = effortRailRef.current;
    if (!el) return;
    const handleWheel = (e: WheelEvent) => {
      if (el.scrollWidth > el.clientWidth && Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
        const prev = el.scrollLeft;
        el.scrollLeft += e.deltaY;
        if (el.scrollLeft !== prev) {
          e.preventDefault();
        }
      }
    };
    el.addEventListener("wheel", handleWheel, { passive: false });
    return () => el.removeEventListener("wheel", handleWheel);
  }, [tool, agyTierBuiltIn, Boolean(onSelectEffort)]);

  async function refreshAgy(force = false) {
    const reqId = ++agyReqIdRef.current;
    setLoading(true);
    setFailed(false);
    try {
      const raw = await invoke<unknown>("agy_models", { refresh: force });
      if (agyReqIdRef.current !== reqId) return;
      const entries = normalizeAgyEntries(raw);
      setLoadedAgy(entries);
      setFailed(!entries.length);
    } catch {
      if (agyReqIdRef.current !== reqId) return;
      setFailed(true);
    } finally {
      if (agyReqIdRef.current === reqId) setLoading(false);
    }
  }

  type ModelOption = {
    id: string | undefined;
    text: string;
    sub?: string;
    group?: string;
    groupName?: string;
    isCustom?: boolean;
  };
  const matchedOptions: ModelOption[] = [];
  if (!query) {
    if (saved) matchedOptions.push({ id: undefined, text: defaultText });
    matchedOptions.push({ id: "", text: t("跟随 CLI 默认") });
  }
  const seen = new Set<string>();
  const qLower = query.toLowerCase();
  function add(group: string, names: string[]) {
    for (const id of names) {
      const pretty = labelMap[id];
      const matches =
        id.toLowerCase().includes(qLower) ||
        Boolean(pretty && pretty.toLowerCase().includes(qLower));
      if (seen.has(id) || !matches) continue;
      seen.add(id);
      matchedOptions.push({
        id,
        text: tool === "antigravity" && pretty ? pretty : id,
        sub: tool === "antigravity" && pretty ? id : undefined,
        groupName: group,
      });
    }
  }
  add(t("最近使用"), recent);
  if (config) add(t("本机配置"), [config]);
  add(t("可用模型"), available);
  if (value) add(t("指定模型"), [value]);
  if (query) {
    const exactIdx = matchedOptions.findIndex((opt) => opt.id === query);
    const ciExactIdx =
      exactIdx >= 0
        ? exactIdx
        : matchedOptions.findIndex((opt) => opt.id?.toLowerCase() === qLower);
    if (ciExactIdx > 0) {
      const [exactItem] = matchedOptions.splice(ciExactIdx, 1);
      matchedOptions.unshift(exactItem);
    }
  }
  const hasExactMatch = seen.has(query);
  const customOption: ModelOption | null =
    customAllowed && !hasExactMatch
      ? {
          id: query,
          text: t("使用「{0}」", query),
          groupName: t("自定义模型 ID 或名称"),
          isCustom: true,
        }
      : null;
  // Promote exact custom IDs containing structural delimiters (e.g. `gemini-4-neon`
  // when `gemini-4-neon-high` also exists) so Enter picks the typed ID instead of a suffixed match.
  const promoteCustom = Boolean(customOption && /[-./:]/.test(query));
  const rawOptions = customOption
    ? promoteCustom
      ? [customOption, ...matchedOptions]
      : [...matchedOptions, customOption]
    : matchedOptions;
  let lastGroup: string | undefined;
  const options = rawOptions.map((opt) => {
    const showGroup = opt.groupName && opt.groupName !== lastGroup ? opt.groupName : undefined;
    lastGroup = opt.groupName;
    return { ...opt, group: showGroup };
  });

  const safeHighlight =
    options.length > 0 ? Math.min(Math.max(highlightedIndex, 0), options.length - 1) : -1;
  const showHighlight = safeHighlight >= 0 && (Boolean(query) || highlightActive);

  useEffect(() => {
    setHighlightedIndex(0);
    setHighlightActive(false);
  }, [query]);

  useEffect(() => {
    if (safeHighlight < 0) return;
    const item = listRef.current?.querySelectorAll<HTMLElement>("[data-model-item]")[safeHighlight];
    item?.scrollIntoView({ block: "nearest" });
  }, [safeHighlight, options.length]);

  const overrideAssigned = Boolean(assignedTool && tool !== assignedTool);
  const showToolSwitcher = Boolean(
    tools && onSelectTool && (tools.length > 1 || (tools.length === 1 && tools[0].tool !== tool)),
  );
  const docked = Boolean(showToolSwitcher || onSelectEffort || overrideAssigned);

  return (
    <div
      className={cn("flex min-h-0 flex-1 flex-col", docked ? "" : "gap-1.5")}
      onKeyDown={(e) => {
        if (e.nativeEvent.isComposing || !["ArrowDown", "ArrowUp"].includes(e.key)) return;
        if (!options.length) return;
        e.preventDefault();
        const targetEl = e.target as HTMLElement | null;
        if (targetEl?.matches?.("[data-model-item]")) {
          const items = Array.from(
            listRef.current?.querySelectorAll<HTMLElement>("[data-model-item]") ?? [],
          );
          if (!items.length) return;
          const focusedIdx = items.indexOf(targetEl);
          const cur = focusedIdx >= 0 ? focusedIdx : safeHighlight;
          const nextIdx =
            e.key === "ArrowDown"
              ? (cur + 1) % items.length
              : (cur - 1 + items.length) % items.length;
          setHighlightActive(true);
          setHighlightedIndex(nextIdx);
          items[nextIdx]?.focus();
          return;
        }
        setHighlightActive(true);
        setHighlightedIndex((prev) => {
          const cur = Math.min(Math.max(prev, 0), options.length - 1);
          if (!query && !highlightActive) {
            return e.key === "ArrowDown" ? 0 : options.length - 1;
          }
          return e.key === "ArrowDown"
            ? (cur + 1) % options.length
            : (cur - 1 + options.length) % options.length;
        });
      }}
    >
      {showToolSwitcher && tools && onSelectTool ? (
        <div className="shrink-0 border-b border-border/60 bg-muted/20 p-2">
          <div
            role="group"
            aria-label={t("执行工具")}
            className="flex items-center gap-0.5 rounded-lg border border-border/60 bg-segmented-bg p-0.5"
          >
            {tools.map((item) => {
              const active = item.tool === tool;
              return (
                <button
                  key={item.tool}
                  type="button"
                  aria-pressed={active}
                  onClick={() => onSelectTool(item.tool)}
                  className={cn(
                    "inline-flex h-7 min-w-0 flex-1 cursor-pointer items-center justify-center gap-1.5 rounded-md px-2 text-xs transition-colors focus-visible:outline focus-visible:outline-ring",
                    active
                      ? "bg-accent font-medium text-foreground shadow-xs"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  <AgentBrandLogo brand={cliToolMeta(item.tool).brand} className="size-3.5 shrink-0" />
                  <span className="truncate leading-none">{item.label}</span>
                </button>
              );
            })}
          </div>
          {overrideAssigned && assignedTool ? (
            <p
              role="status"
              className="mt-1.5 flex items-center gap-1.5 rounded-md bg-banner-sandbox-bg/40 px-2 py-1 text-[11px] leading-snug text-status-warning"
            >
              <AlertTriangle className="size-3 shrink-0" />
              <span>
                {t(
                  "此次执行将改派给 {0}，覆盖原定的 {1}",
                  cliToolMeta(tool).label,
                  targetWorkerMeta(assignedTool).label,
                )}
              </span>
            </p>
          ) : null}
        </div>
      ) : overrideAssigned && assignedTool ? (
        <div className="shrink-0 border-b border-border/60 bg-muted/20 p-2">
          <p
            role="status"
            className="flex items-center gap-1.5 rounded-md bg-banner-sandbox-bg/40 px-2 py-1 text-[11px] leading-snug text-status-warning"
          >
            <AlertTriangle className="size-3 shrink-0" />
            <span>
              {t(
                "此次执行将改派给 {0}，覆盖原定的 {1}",
                cliToolMeta(tool).label,
                targetWorkerMeta(assignedTool).label,
              )}
            </span>
          </p>
        </div>
      ) : null}

      <div
        className={cn(
          "flex min-h-0 flex-1 flex-col gap-1.5",
          docked ? "px-2.5 pb-1.5 pt-2" : "",
        )}
      >
        <div className="relative shrink-0">
          <Search
            aria-hidden="true"
            className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground"
          />
          <Input
            ref={searchRef}
            className="h-8 bg-muted/30 pl-8 text-xs leading-none"
            autoComplete="off"
            spellCheck={false}
            aria-invalid={!options.length}
            aria-label={t("搜索或输入模型 ID")}
            placeholder={t("搜索或输入模型 ID")}
            value={search}
            onChange={(e) => setSearch(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
              e.preventDefault();
              if (!options.length || (!query && !highlightActive)) return;
              const target = options[safeHighlight];
              if (target) onChoose(target.id);
            }}
          />
        </div>

        <div ref={listRef} className="min-h-0 flex-1 overflow-y-auto overscroll-contain">
          {options.map(({ id, text, sub, group, isCustom }, index) => {
            const isSelected = id === selected;
            const isHighlighted = showHighlight && index === safeHighlight;
            const isMonoId = Boolean(id && !sub && !isCustom);
            return (
              <div key={id === undefined ? "default" : `id:${id}`}>
                {group ? (
                  <div className="px-2 pb-1 pt-2.5 text-[10.5px] font-medium text-muted-foreground/75">
                    {group}
                  </div>
                ) : null}
                <button
                  type="button"
                  data-model-item=""
                  data-highlighted={isHighlighted ? "true" : undefined}
                  aria-pressed={isSelected}
                  onFocus={() => {
                    setHighlightedIndex(index);
                    setHighlightActive(true);
                  }}
                  onMouseEnter={() => {
                    const focused = document.activeElement as HTMLElement | null;
                    if (focused?.matches?.("[data-model-item]")) return;
                    setHighlightedIndex(index);
                    setHighlightActive(true);
                  }}
                  onClick={() => onChoose(id)}
                  className={cn(
                    "flex min-h-8 w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-left text-xs transition-colors hover:bg-accent/70 focus-visible:bg-accent focus-visible:outline focus-visible:outline-ring",
                    isSelected
                      ? "bg-accent/80 font-medium text-foreground"
                      : isHighlighted
                        ? "bg-accent/65 text-foreground"
                        : "text-foreground/90",
                  )}
                >
                  <span className="flex min-w-0 flex-1 flex-col">
                    <span className={cn("[overflow-wrap:anywhere]", isMonoId && "font-mono")}>
                      {text}
                    </span>
                    {sub ? (
                      <span className="truncate font-mono text-[10px] text-muted-foreground">
                        {sub}
                      </span>
                    ) : null}
                  </span>
                  {isSelected ? <Check className="size-3.5 shrink-0 text-foreground" /> : null}
                </button>
              </div>
            );
          })}
          {!options.length ? (
            <p role="status" className="p-2 text-xs text-status-error">
              {query.length > 128 ? t("模型 ID 最多 128 个字符") : t("请输入有效的模型 ID")}
            </p>
          ) : null}
        </div>

        {tool === "antigravity" ? (
          <div className="shrink-0 border-t border-border/60 pt-1">
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="h-7 px-2 text-xs text-muted-foreground hover:text-foreground"
              disabled={loading}
              onClick={() => void refreshAgy(available.length > 0)}
            >
              <RefreshCw className={loading ? "size-3 animate-spin" : "size-3"} />
              {loading ? t("正在获取模型…") : t("从 agy 获取模型")}
            </Button>
            {failed ? (
              <p role="alert" className="px-2 text-xs text-status-warning">
                {t("未能获取可用模型，请手动输入。")}
              </p>
            ) : null}
          </div>
        ) : null}
      </div>

      {onSelectEffort ? (
        <div className="flex shrink-0 flex-col gap-1.5 border-t border-border/60 bg-muted/20 px-2.5 py-2">
          <div className="flex items-center justify-between gap-2">
            <span className="text-[11px] font-medium text-muted-foreground">{t("思考档位")}</span>
            {agyTierBuiltIn ? (
              <span className="rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                {t("模型自带档位")}
              </span>
            ) : null}
          </div>
          {!agyTierBuiltIn ? (
            <div
              ref={effortRailRef}
              role="group"
              aria-label={t("思考档位")}
              className="flex flex-nowrap items-center gap-0.5 overflow-x-auto rounded-md border border-border/60 bg-segmented-bg p-0.5 [scrollbar-width:thin]"
            >
              {savedEffort ? (
                <button
                  type="button"
                  aria-pressed={activeEffortValue === undefined}
                  onClick={() => onSelectEffort(undefined)}
                  className={cn(
                    "inline-flex h-6 min-w-fit flex-1 cursor-pointer items-center justify-center whitespace-nowrap rounded px-2 text-[11px] transition-colors focus-visible:outline focus-visible:outline-ring",
                    activeEffortValue === undefined
                      ? "bg-accent font-medium text-foreground shadow-xs"
                      : "text-muted-foreground hover:bg-muted/50 hover:text-foreground",
                  )}
                >
                  {t("默认")} ({formatEffortLabel(t, savedEffort)})
                </button>
              ) : null}
              <button
                type="button"
                aria-pressed={activeEffortValue === ""}
                onClick={() => onSelectEffort("")}
                className={cn(
                  "inline-flex h-6 min-w-fit flex-1 cursor-pointer items-center justify-center whitespace-nowrap rounded px-2 text-[11px] transition-colors focus-visible:outline focus-visible:outline-ring",
                  activeEffortValue === ""
                    ? "bg-accent font-medium text-foreground shadow-xs"
                    : "text-muted-foreground hover:bg-muted/50 hover:text-foreground",
                )}
              >
                {t("CLI 默认")}
              </button>
              {effortChoices.map((lv) => {
                const isActive = activeEffortValue === lv;
                return (
                  <button
                    key={lv}
                    type="button"
                    aria-pressed={isActive}
                    onClick={() => onSelectEffort(lv)}
                    className={cn(
                      "inline-flex h-6 min-w-fit flex-1 cursor-pointer items-center justify-center whitespace-nowrap rounded px-2 text-[11px] transition-colors focus-visible:outline focus-visible:outline-ring",
                      isActive
                        ? "bg-accent font-medium text-foreground shadow-xs"
                        : "text-muted-foreground hover:bg-muted/50 hover:text-foreground",
                    )}
                  >
                    {formatEffortLabel(t, lv)}
                  </button>
                );
              })}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function ModelPicker({
  tool,
  value,
  saved,
  models,
  onValue,
  disabled,
}: {
  tool: LocalCliTool;
  value?: string;
  saved?: string;
  models: CliModelChoices;
  onValue: (value?: string) => void;
  disabled?: boolean;
}) {
  const { t } = useLanguage();
  const [open, setOpen] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  const selected = value ?? (saved ? undefined : "");
  const defaultText = saved
    ? `${t("使用 MuseLink 默认")} · ${saved}`
    : t("跟随 CLI 默认");
  const current = selected === undefined ? defaultText : selected || t("跟随 CLI 默认");
  const label = `${cliToolMeta(tool).label} · ${t("执行模型")}`;

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <AppTooltip content={current}>
        <PopoverTrigger asChild>
          <Button
            type="button"
            variant="outline"
            disabled={disabled}
            className="h-8 w-full min-w-0 justify-between px-2.5 text-xs font-normal"
            aria-label={`${label} · ${current}`}
          >
            <span className="truncate">{current}</span>
            <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
          </Button>
        </PopoverTrigger>
      </AppTooltip>
      {/* Keep the search field still as filtering changes the number of matches. */}
      <PopoverContent
        align="end"
        collisionPadding={12}
        aria-label={label}
        className="flex h-64 max-h-[var(--radix-popover-content-available-height)] w-[var(--radix-popover-trigger-width)] flex-col gap-1.5 p-2"
        onOpenAutoFocus={(e) => {
          e.preventDefault();
          field.current?.focus();
        }}
      >
        <ModelListPanel
          tool={tool}
          value={value}
          saved={saved}
          models={models}
          searchRef={field}
          onChoose={(id) => {
            onValue(id);
            setOpen(false);
          }}
        />
      </PopoverContent>
    </Popover>
  );
}

export function LaunchModelPopover({
  choice,
  assignedTool,
  saved,
  savedEfforts = {},
  tools,
  disabled,
  buttonClassName,
  onApply,
}: {
  choice: LaunchChoice;
  assignedTool?: TargetWorker | null;
  saved: SavedMap;
  savedEfforts?: SavedMap;
  tools: DetectedCliTool[];
  disabled?: boolean;
  buttonClassName?: string;
  onApply: (next: LaunchChoice) => void;
}) {
  const { t } = useLanguage();
  const [open, setOpen] = useState(false);
  const [refreshTick, setRefreshTick] = useState(0);
  const [draftTool, setDraftTool] = useState<LocalCliTool>(choice.tool);
  const [draftEffort, setDraftEffort] = useState<string | undefined>(choice.effort);
  const field = useRef<HTMLInputElement>(null);
  const models = useModels(refreshTick);

  useEffect(() => {
    setDraftTool(choice.tool);
    setDraftEffort(choice.effort);
  }, [choice.tool, choice.effort, assignedTool]);

  const toolMeta = cliToolMeta(choice.tool);
  const effectiveModel = choice.model !== undefined ? choice.model || undefined : saved[choice.tool];
  const currentName = effectiveModel || t("跟随 CLI 默认");
  const rawEffectiveEffort =
    choice.effort !== undefined ? choice.effort || undefined : savedEfforts[choice.tool];
  const hideEffort = hasAgyBuiltinTier(choice.tool, effectiveModel);
  const effectiveEffort =
    !hideEffort && isEffortSupported(models, choice.tool, effectiveModel, rawEffectiveEffort)
      ? rawEffectiveEffort
      : undefined;
  const effectiveEffortLabel = effectiveEffort ? formatEffortLabel(t, effectiveEffort) : null;
  const selectionText = [toolMeta.label, currentName, effectiveEffortLabel]
    .filter(Boolean)
    .join(" · ");
  const draftModel = draftTool === choice.tool ? choice.model : undefined;

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        if (next) {
          setDraftTool(choice.tool);
          setDraftEffort(choice.effort);
          setRefreshTick((n) => n + 1);
        }
        setOpen(next);
      }}
    >
      <AppTooltip content={selectionText}>
        <PopoverTrigger asChild>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={disabled}
            aria-label={`${t("选择工具和模型")} · ${selectionText}`}
            className={cn(
              buttonClassName,
              "h-8 min-w-0 max-w-64 shrink gap-1.5 rounded-md px-2 text-xs font-normal text-foreground/90 hover:bg-accent/60 hover:text-foreground data-[state=open]:bg-accent/70",
            )}
          >
            <AgentBrandLogo brand={toolMeta.brand} className="size-3.5 shrink-0" />
            <span className="inline-flex min-w-0 items-center gap-1.5 leading-none">
              <span className="truncate text-foreground">
                <span className="sr-only">{toolMeta.label} · </span>
                {currentName}
              </span>
              {effectiveEffortLabel ? (
                <span className="shrink-0 text-muted-foreground">
                  {effectiveEffortLabel}
                </span>
              ) : null}
            </span>
            <ChevronDown className="size-3 shrink-0 text-muted-foreground/75" />
          </Button>
        </PopoverTrigger>
      </AppTooltip>
      <PopoverContent
        side="top"
        align="end"
        sideOffset={8}
        collisionPadding={12}
        aria-label={t("选择工具和模型")}
        className="flex h-[388px] max-h-[var(--radix-popover-content-available-height)] w-[388px] max-w-[calc(100vw-2rem)] flex-col overflow-hidden border-border/90 bg-popover p-0 shadow-xl"
        onOpenAutoFocus={(e) => {
          e.preventDefault();
          field.current?.focus();
        }}
      >
        <ModelListPanel
          tool={draftTool}
          tools={tools}
          assignedTool={assignedTool}
          onSelectTool={(nextTool) => {
            setDraftTool(nextTool);
            setDraftEffort(nextTool === choice.tool ? choice.effort : undefined);
            window.requestAnimationFrame(() => field.current?.focus());
          }}
          value={draftModel}
          saved={saved[draftTool]}
          effort={draftEffort}
          savedEffort={savedEfforts[draftTool]}
          onSelectEffort={(nextEffort) => {
            setDraftEffort(nextEffort);
            onApply({
              tool: draftTool,
              model: draftModel,
              effort: nextEffort,
            });
          }}
          models={models}
          searchRef={field}
          onChoose={(id) => {
            const nextModel = id !== undefined ? id || undefined : saved[draftTool];
            const candidateEffort =
              draftEffort !== undefined ? draftEffort || undefined : savedEfforts[draftTool];
            let nextEffort = draftEffort;
            if (hasAgyBuiltinTier(draftTool, nextModel)) {
              nextEffort = "";
            } else if (
              candidateEffort &&
              !isEffortSupported(models, draftTool, nextModel, candidateEffort)
            ) {
              nextEffort =
                savedEfforts[draftTool] &&
                !isEffortSupported(models, draftTool, nextModel, savedEfforts[draftTool])
                  ? ""
                  : undefined;
            }
            setDraftEffort(nextEffort);
            onApply({ tool: draftTool, model: id, effort: nextEffort });
            setOpen(false);
          }}
        />
      </PopoverContent>
    </Popover>
  );
}

export function ModelDefaults({
  bridge,
  tools,
  primary,
  refresh,
}: {
  bridge: BridgeModel;
  tools: DetectedCliTool[];
  primary?: LocalCliTool | null;
  refresh?: number;
}) {
  const { t } = useLanguage();
  const [open, setOpen] = useState(false);
  const id = useId();
  const tool = tools.find((item) => item.tool === primary) ?? tools[0];
  if (!tool) return null;
  const savedModel = bridge.snapshot?.desktop.agent_task_cli_models?.[tool.tool] || "";
  const savedEffort = bridge.snapshot?.desktop.agent_task_cli_efforts?.[tool.tool] || "";
  const summaryParts = [
    tool.label,
    savedModel || t("跟随 CLI 默认"),
    savedEffort && !hasAgyBuiltinTier(tool.tool, savedModel)
      ? formatEffortLabel(t, savedEffort)
      : null,
  ].filter(Boolean);
  const summaryText = summaryParts.join(" · ");
  return (
    <section className="min-w-0">
      <div className="flex items-center justify-between gap-3">
        <div className="flex min-w-0 flex-col gap-0.5">
          <span className="text-[13px] font-medium">{t("默认模型")}</span>
          <AppTooltip content={summaryText}>
            <span className="w-fit max-w-full truncate text-xs text-muted-foreground">
              {summaryText}
            </span>
          </AppTooltip>
        </div>
        <Button
          variant="outline"
          size="sm"
          className="shrink-0"
          aria-expanded={open}
          aria-controls={open ? id : undefined}
          disabled={Boolean(bridge.busy)}
          onClick={() => setOpen(!open)}
        >
          {t("管理模型")}
          <ChevronDown className={open ? "size-3.5 rotate-180" : "size-3.5"} />
        </Button>
      </div>
      {open ? (
        <div id={id}>
          <DefaultEditor
            bridge={bridge}
            tools={tools}
            refresh={refresh}
            close={() => setOpen(false)}
          />
        </div>
      ) : null}
    </section>
  );
}

function EffortPicker({
  label,
  value,
  choices,
  builtIn,
  disabled,
  onValue,
}: {
  label: string;
  value: string;
  choices: string[];
  builtIn: boolean;
  disabled?: boolean;
  onValue: (next: string) => void;
}) {
  const { t } = useLanguage();
  const [open, setOpen] = useState(false);
  const currentText = builtIn
    ? t("模型自带档位")
    : value
      ? formatEffortLabel(t, value)
      : t("CLI 默认档位");
  const ariaLabel = `${label} · ${t("思考档位")}`;

  return (
    <Popover open={builtIn ? false : open} onOpenChange={(next) => !builtIn && setOpen(next)}>
      <AppTooltip content={currentText}>
        <span className="block w-full min-w-0">
          <PopoverTrigger asChild>
            <Button
              type="button"
              variant="outline"
              role="combobox"
              aria-haspopup="listbox"
              aria-expanded={builtIn ? false : open}
              aria-label={ariaLabel}
              disabled={disabled || builtIn}
              className="h-8 w-full min-w-0 justify-between px-2.5 text-xs font-normal"
            >
              <span className="truncate">{currentText}</span>
              <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
            </Button>
          </PopoverTrigger>
        </span>
      </AppTooltip>
      <PopoverContent
        align="end"
        sideOffset={6}
        collisionPadding={12}
        className="w-[max(var(--radix-popover-trigger-width),10.5rem)] p-1"
      >
        <div role="listbox" aria-label={ariaLabel} className="flex flex-col gap-0.5">
          <button
            type="button"
            role="option"
            aria-selected={!value}
            onClick={() => {
              onValue("");
              setOpen(false);
            }}
            className={cn(
              "flex min-h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1 text-left text-xs transition-colors hover:bg-accent focus-visible:bg-accent focus-visible:outline focus-visible:outline-ring",
              !value ? "bg-muted/70 font-medium text-foreground" : "text-foreground/90",
            )}
          >
            <span className="truncate">{t("CLI 默认档位")}</span>
            {!value ? <Check className="size-3.5 shrink-0" /> : null}
          </button>
          {choices.map((lv) => {
            const isSelected = value === lv;
            return (
              <button
                key={lv}
                type="button"
                role="option"
                aria-selected={isSelected}
                onClick={() => {
                  onValue(lv);
                  setOpen(false);
                }}
                className={cn(
                  "flex min-h-7 w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1 text-left text-xs transition-colors hover:bg-accent focus-visible:bg-accent focus-visible:outline focus-visible:outline-ring",
                  isSelected ? "bg-muted/70 font-medium text-foreground" : "text-foreground/90",
                )}
              >
                <span className="truncate">{formatEffortLabel(t, lv)}</span>
                {isSelected ? <Check className="size-3.5 shrink-0" /> : null}
              </button>
            );
          })}
        </div>
      </PopoverContent>
    </Popover>
  );
}

function DefaultEditor({
  bridge,
  tools,
  refresh,
  close,
}: {
  bridge: BridgeModel;
  tools: DetectedCliTool[];
  refresh?: number;
  close: () => void;
}) {
  const { t, diagnostic } = useLanguage();
  const models = useModels(refresh);
  const saved = bridge.snapshot?.desktop.agent_task_cli_models ?? {};
  const savedEfforts = bridge.snapshot?.desktop.agent_task_cli_efforts ?? {};
  const [draft, setDraft] = useState<SavedMap>({});
  const [effortDraft, setEffortDraft] = useState<SavedMap>({});
  const [error, setError] = useState("");
  const busy = Boolean(bridge.busy);
  const changes: SavedMap = {};
  const effortChanges: SavedMap = {};
  for (const { tool } of tools) {
    const name = draft[tool];
    if (name !== undefined && name !== (saved[tool] ?? "")) changes[tool] = name;
    const eff = effortDraft[tool];
    if (eff !== undefined && eff !== (savedEfforts[tool] ?? "")) effortChanges[tool] = eff;
  }
  const hasChanges = Object.keys(changes).length > 0 || Object.keys(effortChanges).length > 0;
  async function save() {
    const payload =
      Object.keys(effortChanges).length > 0 ? { changes, effortChanges } : { changes };
    const result = await bridge.run(
      t("正在保存默认模型"),
      "set_cli_models",
      payload,
      t("默认模型已保存"),
      false,
    );
    if (result.ok) close();
    else setError(diagnostic(result.error));
  }
  return (
    <div className="mt-3 flex flex-col gap-3 rounded-lg border bg-muted/20 p-3">
      <p className="text-xs leading-relaxed text-muted-foreground">
        {t("仅影响 MuseLink 之后启动的任务，不修改工具本身的设置。")}
      </p>
      {tools.map(({ tool, label }) => {
        const currentModel = draft[tool] ?? saved[tool] ?? "";
        const currentEffort = effortDraft[tool] ?? savedEfforts[tool] ?? "";
        const effortChoices = effortOptionsFor(models, tool, currentModel || undefined);
        const agyTierBuiltIn = hasAgyBuiltinTier(tool, currentModel || undefined);
        return (
          <div
            key={tool}
            className="grid min-w-0 items-center gap-2 sm:grid-cols-[8rem_minmax(0,1fr)_11rem]"
          >
            <span className="flex items-center gap-2 text-xs font-medium">
              <AgentBrandLogo brand={cliToolMeta(tool).brand} className="size-4" />
              {label}
            </span>
            <ModelPicker
              tool={tool}
              models={models}
              value={currentModel}
              disabled={busy}
              onValue={(name) => {
                const nextModel = name ?? "";
                setDraft((prev) => ({ ...prev, [tool]: nextModel }));
                const activeEffort = effortDraft[tool] ?? savedEfforts[tool] ?? "";
                if (
                  hasAgyBuiltinTier(tool, nextModel) ||
                  (activeEffort &&
                    !isEffortSupported(models, tool, nextModel || undefined, activeEffort))
                ) {
                  setEffortDraft((prev) => ({ ...prev, [tool]: "" }));
                }
                setError("");
              }}
            />
            <EffortPicker
              label={label}
              value={agyTierBuiltIn ? "" : currentEffort}
              choices={effortChoices}
              builtIn={agyTierBuiltIn}
              disabled={busy}
              onValue={(next) => {
                setEffortDraft((prev) => ({
                  ...prev,
                  [tool]: next,
                }));
                setError("");
              }}
            />
          </div>
        );
      })}
      {error ? (
        <p role="alert" className="text-xs text-status-error">
          {error}
        </p>
      ) : null}
      <div className="flex flex-wrap justify-end gap-2">
        <Button size="sm" variant="ghost" disabled={busy} onClick={close}>
          {t("取消")}
        </Button>
        <Button size="sm" disabled={busy || !hasChanges} onClick={() => void save()}>
          {t("保存更改")}
        </Button>
      </div>
    </div>
  );
}

function configSource(t: Translate, source: string) {
  switch (source) {
    case "project_local":
      return t("项目本地配置");
    case "project":
      return t("项目配置");
    case "profile":
      return t("Profile 配置");
    case "gateway":
      return "Enterprise Gateway";
    case "plugin":
      return t("插件设置");
    case "env":
    case "env_default":
      return t("环境变量");
    default:
      return t("用户配置");
  }
}

function currentRun(task: TaskDetailView) {
  return task.worker
    ? task.cli_executions
        ?.slice()
        .reverse()
        .find(
          (run) =>
            run.claimed &&
            run.worker_id === task.worker?.worker_id &&
            run.handoff === (task.handoff_count ?? 0),
        )
    : undefined;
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
  if (
    !expected ||
    run.reported.length !== 1 ||
    run.tool === "antigravity" ||
    sameModel(run.tool, expected, run.reported[0])
  ) {
    return null;
  }
  if (
    run.tool === "claude" &&
    /^(default|opus|sonnet|haiku|best|opusplan|fable)(\[.*\])?$/i.test(expected)
  ) {
    return null;
  }
  return run.requested ? t("CLI 自报与指定模型不同") : t("CLI 自报与配置不同");
}

export interface TaskModelSummary {
  kind: "reported" | "requested" | "configured" | "unknown";
  /** Text displayed in task detail model bar (always explicit, including "未知"). */
  label: string;
  /** Compact text displayed in sidebar/canvas rows (empty for "unknown" to keep legacy lists tidy). */
  compactLabel: string;
  /** Effective reasoning effort level when recorded. */
  effort: string | null;
  sourceBadge: string | null;
  title: string;
  switched: boolean;
  isAlias: boolean;
  warning: string | null;
  tool: string;
}

export function hasTaskExecutionContext(task: TaskDetailView): boolean {
  if (task.direction === "agent_to_muse") return false;
  return Boolean(
    task.worker ||
      task.latest_result ||
      task.mcp_reported_model ||
      (task.cli_executions && task.cli_executions.length > 0),
  );
}

export function modelSummary(task: TaskDetailView, t: Translate): TaskModelSummary | null {
  const run = currentRun(task);
  const workerTool = run
    ? cliToolMeta(run.tool).label
    : task.worker?.worker_name ?? task.worker?.worker_kind ?? t("本机 Agent");

  if (run) {
    const reported = run.reported.join(" / ");
    const multiple = run.reported.length > 1;
    const switched = multiple && run.tool === "codex";
    const warning = discrepancy(run, t);
    const effort = run.reported_effort || run.requested_effort || run.configured?.effort || null;
    const effortSuffix = effort ? ` · ${formatEffortLabel(t, effort)}` : "";
    if (reported) {
      const label = multiple ? t("多模型") : reported;
      return {
        kind: "reported",
        label,
        compactLabel: label,
        effort,
        sourceBadge: t("自报"),
        title: `${t("CLI 自报")} · ${reported}${effortSuffix}${warning ? ` · ${warning}` : ""}`,
        switched,
        isAlias: false,
        warning,
        tool: workerTool,
      };
    }
    if (run.requested) {
      const label = t("已指定 {0}", run.requested);
      return {
        kind: "requested",
        label: run.requested,
        compactLabel: label,
        effort,
        sourceBadge: t("已指定"),
        title: `${label}${effortSuffix}`,
        switched: false,
        isAlias: false,
        warning,
        tool: workerTool,
      };
    }
    if (run.configured) {
      const sourceText = configSource(t, run.configured.source);
      const aliasNote = run.configured.alias ? ` · ${t("别名")}` : "";
      return {
        kind: "configured",
        label: run.configured.name,
        compactLabel: run.configured.name,
        effort,
        sourceBadge: t("配置"),
        title: `${t("配置模型")} · ${run.configured.name}${effortSuffix} · ${sourceText}${aliasNote}`,
        switched: false,
        isAlias: Boolean(run.configured.alias),
        warning,
        tool: workerTool,
      };
    }
    return {
      kind: "unknown",
      label: t("未知"),
      compactLabel: "",
      effort,
      sourceBadge: null,
      title: `${t("执行模型")} · ${t("未知")}`,
      switched: false,
      isAlias: false,
      warning: null,
      tool: workerTool,
    };
  }

  if (task.mcp_reported_model) {
    return {
      kind: "reported",
      label: task.mcp_reported_model,
      compactLabel: task.mcp_reported_model,
      effort: null,
      sourceBadge: t("自报"),
      title: `${t("CLI 自报")} · ${task.mcp_reported_model}`,
      switched: false,
      isAlias: false,
      warning: null,
      tool: workerTool,
    };
  }

  if (task.direction !== "agent_to_muse" && (task.worker || task.latest_result)) {
    return {
      kind: "unknown",
      label: t("未知"),
      compactLabel: "",
      effort: null,
      sourceBadge: null,
      title: `${t("执行模型")} · ${t("未知")}`,
      switched: false,
      isAlias: false,
      warning: null,
      tool: workerTool,
    };
  }

  return null;
}

export function ModelLabel({ task }: { task: TaskDetailView }) {
  const { t } = useLanguage();
  const info = modelSummary(task, t);
  if (!info || !info.compactLabel) return null;
  return (
    <span
      data-model-label={`${info.tool} · ${info.title}`}
      className="inline-flex min-w-0 items-center gap-1 leading-tight"
    >
      <span className="sr-only">{info.tool} · </span>
      <span className="min-w-0 truncate">{info.compactLabel}</span>
      {info.warning ? (
        <AlertTriangle className="size-3 shrink-0 text-status-warning" aria-label={info.warning} />
      ) : null}
    </span>
  );
}

/**
 * Compact, inline model trigger placed on the first metadata line next to `Muse → Tool`.
 * Clicking opens an in-place Popover with full configured/requested/reported/effort details
 * and run history, without jumping down to Activity & workspace.
 */
export function TaskModelBar({
  task,
  compact = false,
}: {
  task: TaskDetailView;
  compact?: boolean;
}) {
  const { t } = useLanguage();
  const model = modelSummary(task, t);
  const runsCount = task.cli_executions?.length ?? 0;
  if (!model && runsCount === 0) return null;

  const displayName = model
    ? model.effort
      ? `${model.label} · ${formatEffortLabel(t, model.effort)}`
      : model.label
    : t("执行历史");

  return (
    <Popover>
      <AppTooltip content={model?.title ?? t("模型记录")} side="bottom" align="start">
        <PopoverTrigger asChild>
          <button
            type="button"
            aria-label={runsCount > 1 ? t("执行历史") : t("模型记录")}
            className={cn(
              "group/model inline-flex max-w-full min-w-0 cursor-pointer items-center gap-1.5 rounded-md px-1.5 py-0.5 text-left transition-colors hover:bg-muted/70 focus-visible:outline focus-visible:outline-ring",
              compact ? "text-[11px]" : "text-xs",
            )}
          >
            <span className="min-w-0 truncate font-mono text-foreground/90">{displayName}</span>
            {model?.isAlias ? (
              <Badge variant="outline" className="shrink-0 px-1.5 py-0 text-[10px] leading-4 font-normal">
                {t("别名")}
              </Badge>
            ) : null}
            {model?.warning ? (
              <Badge variant="warning" className="shrink-0 gap-1 px-1.5 py-0 text-[10px] leading-4">
                <AlertTriangle className="size-2.5 shrink-0" />
                <span>{model.warning}</span>
              </Badge>
            ) : null}
            {runsCount > 1 ? (
              <span className="shrink-0 text-[10px] text-muted-foreground tabular-nums">
                {runsCount}
              </span>
            ) : null}
            <ChevronDown className="size-3 shrink-0 text-muted-foreground/75 transition-colors group-hover/model:text-foreground" />
          </button>
        </PopoverTrigger>
      </AppTooltip>
      <PopoverContent
        align="start"
        side="bottom"
        sideOffset={6}
        collisionPadding={12}
        className="w-80 max-w-[calc(100vw-2rem)] border-border/90 bg-popover p-3.5 shadow-xl"
      >
        <ModelHistory task={task} />
      </PopoverContent>
    </Popover>
  );
}

function formatRunWindow(language: string, startedAt: string, finishedAt?: string | null) {
  const start = new Date(startedAt);
  if (Number.isNaN(start.getTime())) return startedAt;
  const startText = start.toLocaleString(language, {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
  if (!finishedAt) return startText;
  const end = new Date(finishedAt);
  if (Number.isNaN(end.getTime())) return startText;
  const endText = end.toLocaleTimeString(language, {
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
  return `${startText}–${endText}`;
}

function ModelMetaRow({
  label,
  value,
  effort,
  meta,
  alias,
  t,
}: {
  label: string;
  value: string;
  effort?: string | null;
  meta?: string | null;
  alias?: boolean;
  t: Translate;
}) {
  return (
    <div className="flex min-w-0 items-start justify-between gap-3 py-1.5 first:pt-0 last:pb-0">
      <span className="shrink-0 pt-0.5 text-[11px] text-muted-foreground">{label}</span>
      <div className="flex min-w-0 flex-1 flex-col items-end gap-0.5 text-right">
        <div className="flex max-w-full flex-wrap items-center justify-end gap-1.5">
          <span className="min-w-0 font-mono text-xs font-medium text-foreground [overflow-wrap:anywhere]">
            {value}
          </span>
          {effort ? (
            <Badge
              variant="secondary"
              className="h-[18px] shrink-0 rounded px-1.5 py-0 text-[10px] font-normal text-foreground/90"
            >
              {formatEffortLabel(t, effort)}
            </Badge>
          ) : null}
          {alias ? (
            <Badge
              variant="outline"
              className="h-[18px] shrink-0 px-1.5 py-0 text-[10px] font-normal"
            >
              {t("别名")}
            </Badge>
          ) : null}
        </div>
        {meta ? <span className="text-[11px] text-muted-foreground/80">{meta}</span> : null}
      </div>
    </div>
  );
}

export function ModelHistory({ task }: { task: TaskDetailView }) {
  const { t, language } = useLanguage();
  const runs = task.cli_executions ?? [];
  const mcpReported = task.mcp_reported_model;
  const hasContext = hasTaskExecutionContext(task);

  if (!runs.length && !mcpReported && !hasContext) return null;

  return (
    <section className="flex min-w-0 flex-col gap-2.5 text-xs text-muted-foreground">
      <div className="flex items-center justify-between gap-2">
        <h4 className="text-xs font-semibold text-foreground">
          {runs.length > 1 ? t("执行历史") : t("模型记录")}
        </h4>
        {runs.length > 1 ? (
          <span className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground tabular-nums">
            {runs.length}
          </span>
        ) : null}
      </div>

      {runs.length > 0 ? (
        <div className="flex max-h-72 flex-col gap-2 overflow-y-auto">
          {[...runs].reverse().map((run) => {
            const warning = discrepancy(run, t);
            const reported = run.reported.join(run.tool === "codex" ? " → " : " / ");
            const hasAnyModel = Boolean(reported || run.requested || run.configured);
            const toolMeta = cliToolMeta(run.tool);
            return (
              <div
                key={run.run_id}
                className="flex min-w-0 flex-col gap-2 rounded-lg border border-border/70 bg-muted/25 p-2.5"
              >
                <div className="flex min-w-0 items-center justify-between gap-2">
                  <span className="inline-flex min-w-0 items-center gap-1.5">
                    <AgentBrandLogo brand={toolMeta.brand} className="size-3.5 shrink-0" />
                    <strong className="truncate text-xs font-medium text-foreground">
                      {toolMeta.label}
                    </strong>
                  </span>
                  <span className="shrink-0 font-mono text-[11px] text-muted-foreground tabular-nums">
                    {formatRunWindow(language, run.started_at, run.finished_at)}
                  </span>
                </div>

                {(run.outcome === "failed" || run.outcome === "stopped" || !run.claimed) ? (
                  <div className="flex flex-wrap items-center gap-1.5">
                    {run.outcome === "failed" ? (
                      <Badge variant="danger" className="h-[18px] px-1.5 py-0 text-[10px]">
                        {t("执行进程异常")}
                      </Badge>
                    ) : null}
                    {run.outcome === "stopped" ? (
                      <Badge variant="outline" className="h-[18px] px-1.5 py-0 text-[10px]">
                        {t("执行进程已停止")}
                      </Badge>
                    ) : null}
                    {!run.claimed ? (
                      <Badge variant="secondary" className="h-[18px] px-1.5 py-0 text-[10px] font-normal">
                        {t("未确认由此工具接手")}
                      </Badge>
                    ) : null}
                  </div>
                ) : null}

                <div className="divide-y divide-border/50 border-t border-border/50 pt-1.5">
                  {reported ? (
                    <ModelMetaRow
                      label={t("CLI 自报")}
                      value={reported}
                      effort={run.reported_effort}
                      t={t}
                    />
                  ) : null}
                  {run.requested && !sameModel(run.tool, run.requested, reported) ? (
                    <ModelMetaRow
                      label={run.source === "once" ? t("本次指定") : t("默认模型")}
                      value={run.requested}
                      effort={run.requested_effort}
                      t={t}
                    />
                  ) : run.requested_effort && run.requested_effort !== run.reported_effort ? (
                    <ModelMetaRow
                      label={t("思考档位")}
                      value={formatEffortLabel(t, run.requested_effort)}
                      t={t}
                    />
                  ) : null}
                  {run.configured ? (
                    <ModelMetaRow
                      label={t("配置模型")}
                      value={run.configured.name}
                      effort={run.configured.effort}
                      meta={configSource(t, run.configured.source)}
                      alias={Boolean(run.configured.alias)}
                      t={t}
                    />
                  ) : null}
                  {!hasAnyModel ? (
                    <ModelMetaRow label={t("执行模型")} value={t("未知")} t={t} />
                  ) : null}
                </div>

                {warning ? (
                  <div className="flex items-center gap-1.5 rounded-md border border-status-warning/35 bg-banner-sandbox-bg/35 px-2 py-1 text-[11px] text-warning-foreground">
                    <AlertTriangle className="size-3 shrink-0 text-status-warning" />
                    <span>{warning}</span>
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      ) : mcpReported ? (
        <div className="rounded-lg border border-border/70 bg-muted/25 px-2.5 py-2">
          <ModelMetaRow label={t("CLI 自报")} value={mcpReported} t={t} />
        </div>
      ) : (
        <div className="rounded-lg border border-border/70 bg-muted/25 px-2.5 py-2">
          <ModelMetaRow label={t("执行模型")} value={t("未知")} t={t} />
        </div>
      )}

      <p className="text-[11px] leading-relaxed text-muted-foreground/75">
        {t("模型信息来自本机配置或 CLI 自报，未做远端验证，仅保存在本机账本。")}
      </p>
    </section>
  );
}
