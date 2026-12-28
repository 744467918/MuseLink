import { useEffect, useMemo, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { CheckCircle2, Download, FileSpreadsheet, FileText, Loader2, RefreshCw, Search, X } from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { formatTokenLabel } from "@/lib/agent-setup";
import { Notice } from "@/components/feedback";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Field, FieldContent, FieldDescription, FieldGroup, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectGroup, SelectItem, SelectLabel, SelectSeparator, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { AppTooltip } from "@/components/ui/tooltip";
import type { AgentTokenView, BridgeModel, LogBatch, LogRecord } from "@/lib/use-bridge";

export const logLimit = 1000;
export type LogKind = "audit" | "runtime";
export type LogScope = "all" | "files" | "exec" | "approvals" | "audit" | "runtime";
export type ExportScope = LogScope;
export type ExportFormat = "jsonl" | "csv";

export const fileEndpoints = new Set([
  "/api/list",
  "/api/read",
  "/api/write",
  "/api/mkdir",
  "/agent/v1/list",
  "/agent/v1/read",
  "/agent/v1/write",
  "/agent/v1/mkdir",
  "/agent/v1/search",
  "/agent/v1/locations/desktop",
]);

export type ParsedLog = {
  record: LogRecord;
  time: string | null;
  timeMs: number;
  summary: string;
  code: string;
  searchText: string;
  object: Record<string, unknown> | null;
};

export type LogTokenOption = {
  value: string;
  label: string;
  archived: boolean;
  unknown: boolean;
};

export function buildLogTokenOptions(
  agentTokens: AgentTokenView[] | undefined,
  auditEntries: ParsedLog[],
  trusted: boolean,
  owners: Record<string, string> = {},
): LogTokenOption[] {
  const byKey = new Map<string, { label: string; archived: boolean }>();
  for (const tok of agentTokens ?? []) {
    byKey.set(`id:${tok.id}`, { label: formatTokenLabel(tok), archived: false });
  }
  for (const [key, name] of Object.entries(owners)) {
    if (!byKey.has(key)) byKey.set(key, { label: name || key.slice(3), archived: true });
  }
  for (const entry of auditEntries) {
    const obj = entry.object;
    if (!obj) continue;
    const tid = typeof obj.token_id === "string" && obj.token_id.trim() ? obj.token_id.trim() : "";
    const tname = typeof obj.token_name === "string" && obj.token_name.trim() ? obj.token_name.trim() : "";
    if (tid) {
      if (!byKey.has(`id:${tid}`)) {
        byKey.set(`id:${tid}`, { label: tname || tid, archived: true });
      }
    } else if (tname && !byKey.has(`name:${tname}`)) {
      byKey.set(`name:${tname}`, { label: tname, archived: true });
    }
  }
  const counts = new Map<string, number>();
  for (const item of byKey.values()) counts.set(item.label, (counts.get(item.label) ?? 0) + 1);
  return Array.from(byKey.entries()).map(([value, item]) => ({
    value,
    label: counts.get(item.label)! > 1 && value.startsWith("id:") ? `${item.label} · ${value.slice(3)}` : item.label,
    archived: item.archived && trusted && value.startsWith("id:"),
    unknown: item.archived && (!trusted || value.startsWith("name:")),
  }));
}

export function LogTokenSelectItems({
  tokenOptions,
  invalidToken,
  currentValue,
}: {
  tokenOptions: LogTokenOption[];
  invalidToken: boolean;
  currentValue: string;
}) {
  const { t } = useLanguage();
  const activeOptions = tokenOptions.filter(opt => !opt.archived && !opt.unknown);
  const unknownOptions = tokenOptions.filter(opt => opt.unknown);
  const archivedOptions = tokenOptions.filter(opt => opt.archived);
  return (
    <>
      <SelectGroup>
        <SelectItem value="all">{t("全部 Muse")}</SelectItem>
        {invalidToken ? (
          <SelectItem disabled value={currentValue}>
            {t("已移除的 Muse")}
          </SelectItem>
        ) : null}
        {activeOptions.map(opt => (
          <SelectItem key={opt.value} value={opt.value}>
            {opt.label}
          </SelectItem>
        ))}
      </SelectGroup>
      {unknownOptions.length > 0 ? (
        <SelectGroup>
          <SelectLabel>{t("未关联 Muse")}</SelectLabel>
          {unknownOptions.map(opt => (
            <SelectItem key={opt.value} value={opt.value}>
              {opt.label}
            </SelectItem>
          ))}
        </SelectGroup>
      ) : null}
      {archivedOptions.length > 0 ? (
        <>
          <SelectSeparator />
          <SelectGroup>
            <SelectLabel>{t("已删除（历史记录）")}</SelectLabel>
            {archivedOptions.map(opt => (
              <SelectItem key={opt.value} value={opt.value}>
                {opt.label}
              </SelectItem>
            ))}
          </SelectGroup>
        </>
      ) : null}
    </>
  );
}

export function isSteadyHealthProbe(entry: ParsedLog): boolean {
  const endpoint = entry.object?.endpoint;
  return (endpoint === "/agent/v1/health" || endpoint === "/api/health") && Number(entry.code) === 200;
}

export function isApprovalEntry(entry: ParsedLog): boolean {
  const endpoint = String(entry.object?.endpoint ?? "");
  if (
    endpoint === "/internal/approval-expired"
    || endpoint === "/internal/timed-grant"
    || endpoint === "/internal/timed-grant-expired"
    || endpoint.startsWith("/approval/")
  ) {
    return true;
  }
  if (endpoint.startsWith("/agent/v1/exec")) {
    const code = Number(entry.code);
    const pathText = String(entry.object?.path ?? "");
    return (
      code === 202
      || (code === 403 && pathText.includes("denied:"))
      || pathText.includes("[approved_once]")
      || pathText.includes("[approved_session]")
      || pathText.includes("[timed_sandbox]")
      || pathText.includes("[timed_full]")
    );
  }
  return false;
}

export function isExecOrApprovalEntry(entry: ParsedLog): boolean {
  const endpoint = String(entry.object?.endpoint ?? "");
  return (
    endpoint.startsWith("/agent/v1/exec")
    || endpoint === "/internal/exec-abort"
    || isApprovalEntry(entry)
  );
}

export function mergeCombinedLogs(audit: ParsedLog[], runtime: ParsedLog[]): ParsedLog[] {
  return [...audit, ...runtime].sort((a, b) => {
    const ta = Number.isFinite(a.timeMs) ? a.timeMs : 0;
    const tb = Number.isFinite(b.timeMs) ? b.timeMs : 0;
    if (ta !== tb) return ta - tb;
    if (a.record.kind !== b.record.kind) return a.record.kind === "audit" ? -1 : 1;
    return a.record.seq - b.record.seq;
  });
}

export function matchesLogScope(entry: ParsedLog, scope: ExportScope): boolean {
  if (scope === "all") return true;
  if (scope === "runtime") return entry.record.kind === "runtime";
  if (entry.record.kind !== "audit") return false;
  if (scope === "files") return fileEndpoints.has(String(entry.object?.endpoint));
  if (scope === "exec") return isExecOrApprovalEntry(entry);
  if (scope === "approvals") return isApprovalEntry(entry);
  return true;
}

export function parseLog(record: LogRecord): ParsedLog {
  const searchText = record.text.toLocaleLowerCase();
  try {
    const object = JSON.parse(record.text) as Record<string, unknown>;
    const time = typeof object.ts === "string" ? object.ts : null;
    const timeMs = time ? Date.parse(time) : NaN;
    const tokenPrefix = typeof object.token_name === "string" && object.token_name.trim()
      ? `[${object.token_name.trim()}]`
      : null;
    const actorSuffix = typeof object.actor === "string" && object.actor.trim()
      && !String(object.endpoint ?? "").startsWith("/agent/v1/")
      ? `(${object.actor.trim()})`
      : null;
    const errorSuffix = typeof object.error === "string" && object.error.trim()
      ? `· ${object.error.trim()}`
      : null;
    const endpointStr = typeof object.endpoint === "string" ? object.endpoint : "";
    const pathPart = typeof object.path === "string" && object.path && !endpointStr.endsWith(`/${object.path}`)
      ? object.path
      : null;
    return {
      record, time, timeMs, searchText, object,
      summary: [tokenPrefix, object.method, object.endpoint, object.root, pathPart, errorSuffix, object.message, actorSuffix].filter(Boolean).join(" "),
      code: String(object.code ?? object.level ?? "—"),
    };
  } catch {
    return { record, time: null, timeMs: NaN, summary: record.text, code: "—", searchText, object: null };
  }
}

export function timeWindowStartMs(windowKey: string, nowMs: number): number | null {
  if (windowKey === "all") return null;
  if (windowKey === "today") {
    const start = new Date(nowMs);
    start.setHours(0, 0, 0, 0);
    return start.getTime();
  }
  const minutes = Number(windowKey);
  if (!Number.isFinite(minutes) || minutes <= 0) return null;
  return nowMs - minutes * 60000;
}

export function matchesTokenFilter(entry: ParsedLog, tokenFilter: string): boolean {
  if (tokenFilter === "all") return true;
  const obj = entry.object;
  if (!obj) return false;
  if (tokenFilter.startsWith("id:")) {
    const targetId = tokenFilter.slice(3);
    return typeof obj.token_id === "string" && obj.token_id === targetId;
  }
  if (tokenFilter.startsWith("name:")) {
    const targetName = tokenFilter.slice(5);
    return !(typeof obj.token_id === "string" && obj.token_id.trim())
      && typeof obj.token_name === "string" && obj.token_name.trim() === targetName;
  }
  return false;
}

export function filterLogRows(
  entries: ParsedLog[],
  scope: ExportScope,
  search: string,
  windowMinutes: string,
  resultFilter: string,
  nowMs: number,
  tokenFilter = "all",
) {
  const startMs = timeWindowStartMs(windowMinutes, nowMs);
  return entries.filter(row => {
    if (!matchesLogScope(row, scope)) return false;
    if (!matchesTokenFilter(row, tokenFilter)) return false;
    if (search && !row.searchText.includes(search)) return false;
    if (startMs !== null && (!row.time || !Number.isFinite(row.timeMs) || row.timeMs < startMs)) return false;
    const failure = Number(row.code) >= 400 || row.code === "error" || row.code === "warning" || row.code === "warn";
    return resultFilter === "all" || (resultFilter === "errors" ? failure : !failure);
  });
}

function csvCell(value: unknown) {
  const raw = value === null || value === undefined ? "" : String(value);
  const text = /^[=+\-@\t\r]/.test(raw) ? `'${raw}` : raw;
  return /[",\r\n]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text;
}

function formatExportContent(rows: ParsedLog[], format: ExportFormat, includeKind: boolean) {
  if (format === "jsonl") {
    return rows.map(entry => {
      if (entry.object) {
        return includeKind
          ? JSON.stringify({ kind: entry.record.kind, ...entry.object })
          : entry.record.text;
      }
      return JSON.stringify(
        includeKind
          ? { kind: entry.record.kind, message: entry.record.text }
          : { message: entry.record.text },
      );
    }).join("\n") + (rows.length ? "\n" : "");
  }
  const header = ["ts", "kind", "category", "token_id", "token_name", "actor", "result", "method", "endpoint", "root", "path", "error", "message", "bytes", "persisted"];
  const lines = [header.join(",")];
  for (const entry of rows) {
    const obj = entry.object;
    lines.push([
      entry.time ?? "",
      entry.record.kind,
      obj?.category ?? "",
      obj?.token_id ?? "",
      obj?.token_name ?? "",
      obj?.actor ?? "",
      entry.code,
      obj?.method ?? "",
      obj?.endpoint ?? "",
      obj?.root ?? "",
      obj?.path ?? "",
      obj?.error ?? "",
      obj ? (obj.message ?? "") : entry.record.text,
      obj?.bytes ?? "",
      entry.record.persisted ? "true" : "false",
    ].map(csvCell).join(","));
  }
  return `\uFEFF${lines.join("\r\n")}\r\n`;
}

function sanitizeFileSlug(label: string) {
  const cleaned = label
    .trim()
    .replace(/[<>:"/\\|?*\x00-\x1f]+/g, "-")
    .replace(/\s+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "")
    .slice(0, 28);
  return cleaned || "muse";
}

function defaultExportFileName(scope: ExportScope, format: ExportFormat, tokenLabel?: string | null) {
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, "0");
  const stamp = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
  const musePart = tokenLabel ? `-${sanitizeFileSlug(tokenLabel)}` : "";
  return `muselink-logs-${scope}${musePart}-${stamp}.${format}`;
}

type HistorySummary = {
  errors: Partial<Record<LogKind, string>>;
  truncated: LogKind[];
  owners: Record<string, string>;
};
type HistoryPreview = { count: number; unsaved: boolean };

type ExportProps = {
  paused?: boolean;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  bridge: BridgeModel;
  initialScope?: ExportScope;
  initialResult?: string;
  initialWindow?: string;
  initialQuery?: string;
  initialTokenFilter?: string;
};

export default function LogExportDialog(props: ExportProps) {
  // Each opening owns its requests, filters, and preview. Closing discards them together.
  return props.open ? <ExportSession {...props} /> : null;
}

function ExportSession({
  paused,
  open,
  onOpenChange,
  bridge,
  initialScope,
  initialResult,
  initialWindow,
  initialQuery,
  initialTokenFilter,
}: ExportProps) {
  const { t, diagnostic } = useLanguage();
  const [records, setRecords] = useState<Record<LogKind, ParsedLog[]>>({ audit: [], runtime: [] });
  const [truncated, setTruncated] = useState<LogKind[]>([]);
  const [request, setRequest] = useState({ history: false, fresh: false });
  const { history } = request;
  const [archive, setArchive] = useState<{ id: string; owners: HistorySummary["owners"] } | null>(null);
  const [preview, setPreview] = useState<(HistoryPreview & { key: string }) | null>(null);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [sizeExceeded, setSizeExceeded] = useState(false);
  const [loading, setLoading] = useState(true);
  const [errors, setErrors] = useState<Partial<Record<LogKind, string>>>({});
  const [exportError, setExportError] = useState<string | null>(null);
  const [openedAtMs, setOpenedAtMs] = useState(() => Date.now());
  const [exportScope, setExportScope] = useState<ExportScope>(initialScope ?? "all");
  const [exportResult, setExportResult] = useState(initialResult ?? "all");
  const [exportWindow, setExportWindow] = useState(initialWindow ?? "all");
  const [exportQuery, setExportQuery] = useState(initialQuery ?? "");
  const [settledQuery, setSettledQuery] = useState(initialQuery ?? "");
  const [exportTokenFilter, setExportTokenFilter] = useState(initialTokenFilter ?? "all");
  const [exportFormat, setExportFormat] = useState<ExportFormat>("jsonl");
  const [redactPrivate, setRedactPrivate] = useState(true);
  const [exporting, setExporting] = useState(false);

  useEffect(() => {
    setSizeExceeded(false);
    setExportError(null);
  }, [exportScope, exportResult, exportWindow, settledQuery, exportTokenFilter, exportFormat, history]);

  useEffect(() => {
    if (!open) return;
    if (exportQuery === settledQuery) return;
    const timer = setTimeout(() => setSettledQuery(exportQuery), 160);
    return () => clearTimeout(timer);
  }, [open, exportQuery, settledQuery]);

  useEffect(() => {
    let disposed = false;
    if (history) {
      const id = crypto.getRandomValues(new Uint32Array(4)).join("-");
      void invoke<HistorySummary>("open_log_history", { id }).then(data => {
        if (disposed) return;
        setArchive({ id, owners: data.owners });
        setErrors(data.errors);
        setTruncated(data.truncated);
      }).catch(error => {
        if (!disposed) setHistoryError(String(error));
      }).finally(() => { if (!disposed) setLoading(false); });
      return () => { disposed = true; void invoke("close_log_history", { id }).catch(() => {}); };
    }
    const read = async (kind: LogKind) => {
      if (!isTauri()) throw new Error("IPC unavailable");
      const batch = request.fresh
        ? await invoke<LogBatch>("read_export_logs", { kind, history })
        : await invoke<LogBatch>("get_logs", { kind, after: null });
      return {
        rows: batch.entries.slice(-logLimit).map(parseLog),
        truncated: batch.truncated || batch.entries.length > logLimit,
        error: batch.error,
      };
    };
    void Promise.allSettled([read("audit"), read("runtime")]).then(([audit, runtime]) => {
      if (disposed) return;
      const results = { audit, runtime };
      const next: Record<LogKind, ParsedLog[]> = { audit: [], runtime: [] };
      const failures: Partial<Record<LogKind, string>> = {};
      const limited: LogKind[] = [];
      for (const kind of ["audit", "runtime"] as const) {
        const result = results[kind];
        if (result.status === "rejected") failures[kind] = String(result.reason);
        else {
          next[kind] = result.value.rows;
          if (result.value.error != null) failures[kind] = result.value.error;
          if (result.value.truncated) limited.push(kind);
        }
      }
      setRecords(next);
      setErrors(failures);
      setTruncated(limited);
      setLoading(false);
    });
    return () => { disposed = true; };
  }, [request, history]);

  const reload = (includeHistory: boolean) => {
    setSizeExceeded(false);
    setArchive(null);
    setPreview(null);
    setHistoryError(null);
    setRecords({ audit: [], runtime: [] });
    setErrors({});
    setTruncated([]);
    setExportError(null);
    setLoading(true);
    setOpenedAtMs(Date.now());
    setRequest({ history: includeHistory, fresh: true });
  };

  const storeTrusted = bridge.snapshot?.token_store_state !== "invalid" && !bridge.snapshot?.setup_error;
  const tokenOptions = useMemo(
    () => buildLogTokenOptions(bridge.snapshot?.agent_tokens, records.audit, storeTrusted, archive?.owners),
    [bridge.snapshot?.agent_tokens, records.audit, storeTrusted, archive],
  );

  const selectedTokenLabel = useMemo(
    () => tokenOptions.find(opt => opt.value === exportTokenFilter)?.label ?? null,
    [tokenOptions, exportTokenFilter],
  );

  const invalidToken = !loading && exportTokenFilter !== "all" && selectedTokenLabel === null;
  const requiredKinds: LogKind[] = exportScope === "all" && exportTokenFilter === "all" ? ["audit", "runtime"]
    : [exportScope === "runtime" ? "runtime" : "audit"];
  const failedKinds = requiredKinds.filter(kind => errors[kind] !== undefined);
  const limitedKinds = requiredKinds.filter(kind => truncated.includes(kind));
  const showTokens = tokenOptions.length > 0 || invalidToken;
  const isQueryPending = exportQuery !== settledQuery;
  const filter = useMemo(() => archive ? {
    id: archive.id,
    scope: exportScope,
    token: exportTokenFilter,
    result: exportResult,
    query: settledQuery.toLowerCase(),
    start: timeWindowStartMs(exportWindow, openedAtMs),
  } : null, [archive, exportScope, exportTokenFilter, exportResult, settledQuery, exportWindow, openedAtMs]);
  const key = JSON.stringify(filter);
  useEffect(() => {
    if (!filter || invalidToken) return;
    let current = true;
    void invoke<HistoryPreview>("preview_log_history", { filter }).then(data => {
      if (current) setPreview({ ...data, key });
    }).catch(error => {
      if (!current) return;
      setArchive(null);
      setHistoryError(String(error));
    });
    return () => { current = false; };
  }, [filter, invalidToken, key]);
  const isMatching = loading || isQueryPending || Boolean(filter && !invalidToken && preview?.key !== key);

  const base = useMemo(() => exportScope === "all" && exportTokenFilter === "all"
    ? mergeCombinedLogs(records.audit, records.runtime)
    : exportScope === "runtime" ? records.runtime : records.audit,
    [records, exportScope, exportTokenFilter]);
  const exportRows = useMemo(() => {
    if (loading || invalidToken) return [];
    return filterLogRows(
      base,
      exportScope,
      settledQuery.toLocaleLowerCase(),
      exportWindow,
      exportResult,
      openedAtMs,
      exportTokenFilter,
    );
  }, [base, loading, invalidToken, exportScope, settledQuery, exportWindow, exportResult, openedAtMs, exportTokenFilter]);

  const match = filter && preview?.key === key && !invalidToken ? preview : null;
  const hasUnsaved = match?.unsaved ?? exportRows.some(row => !row.record.persisted);
  const count = match?.count ?? exportRows.length;
  const incomplete = Boolean(historyError) || failedKinds.length > 0 || hasUnsaved || (history && limitedKinds.length > 0);
  const runtimeWithMuseSelected = exportScope === "runtime" && exportTokenFilter !== "all";
  const canExport = !isMatching && !exporting && !runtimeWithMuseSelected && !invalidToken && count > 0;
  const retryOnly = incomplete && !canExport && !runtimeWithMuseSelected && !invalidToken;

  const previewFileName = useMemo(
    () => defaultExportFileName(exportScope, exportFormat, selectedTokenLabel),
    [exportScope, exportFormat, selectedTokenLabel, openedAtMs],
  );

  const runExport = async () => {
    if (!canExport) return;
    setSizeExceeded(false);
    setExportError(null);
    setExporting(true);
    try {
      const content = filter ? undefined : formatExportContent(exportRows, exportFormat, exportScope === "all");
      // Only recent rows cross IPC. Native history exports check each output chunk.
      if (content && new Blob([content]).size > 32 * 1024 * 1024) {
        setSizeExceeded(true);
        return;
      }
      const defaultName = defaultExportFileName(exportScope, exportFormat, selectedTokenLabel);
      const coverage = JSON.stringify({
        range: history ? "history" : "recent_1000_per_kind",
        scope: exportScope,
        failed: failedKinds,
        truncated: limitedKinds,
        memory_only: hasUnsaved,
      });
      const saved = await invoke<string | null>("export_logs", {
        defaultName,
        format: exportFormat,
        content,
        filter,
        coverage,
        redactPrivate,
      });
      if (saved) {
        toast.success(
          selectedTokenLabel
            ? t("已导出 {0} 的 {1} 条日志", selectedTokenLabel, count)
            : t("已导出 {0} 条日志", count),
        );
        onOpenChange(false);
      }
    } catch (e) {
      if (String(e) === "EXPORT_TOO_LARGE") setSizeExceeded(true);
      else setExportError(diagnostic(String(e)));
    } finally {
      setExporting(false);
    }
  };

  const readTitle = hasUnsaved && !failedKinds.length && !historyError
    ? t("部分日志仅保存在内存中")
    : count ? t("部分日志不可用") : t("日志读取不完整");
  const kindLabel = (kind: LogKind) => kind === "audit" ? t("访问日志") : t("运行日志");
  const readDetails = historyError
    ? diagnostic(historyError)
    : failedKinds
      .map(kind => [kindLabel(kind), diagnostic(errors[kind] ?? "")].filter(Boolean).join(" · "))
      .join("；");

  return (
    <Dialog open={open} onOpenChange={next => { if (!exporting) onOpenChange(next); }}>
      <DialogContent className="flex max-h-[90dvh] max-w-xl flex-col gap-4 overflow-hidden rounded-2xl border-border bg-card p-6" showCloseButton={!exporting}>
        <DialogHeader className="gap-1.5">
          <DialogTitle className="text-[17px] leading-6 font-bold text-foreground">{t("导出日志")}</DialogTitle>
          <DialogDescription className="text-caption leading-[21px] text-muted-foreground">
            {t("导出时会自动附带基础环境快照，并始终隐藏令牌。")}
          </DialogDescription>
        </DialogHeader>

        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto pr-1">
          <FieldGroup className="grid grid-cols-1 gap-3.5 sm:grid-cols-2">
            <Field className={showTokens ? undefined : "sm:col-span-2"}>
              <FieldLabel htmlFor="export-scope">{t("日志范围")}</FieldLabel>
              <Select value={exportScope} onValueChange={value => setExportScope(value as ExportScope)}>
                <SelectTrigger id="export-scope" className="w-full"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectGroup>
                    <SelectItem value="all">{t("全部类型")}</SelectItem>
                    <SelectItem value="files">{t("文件操作")}</SelectItem>
                    <SelectItem value="exec">{t("命令执行")}</SelectItem>
                    <SelectItem value="approvals">{t("审批记录")}</SelectItem>
                    <SelectItem value="audit">{t("访问日志")}</SelectItem>
                    <SelectItem value="runtime">{t("运行日志")}</SelectItem>
                  </SelectGroup>
                </SelectContent>
              </Select>
            </Field>

            {showTokens ? (
              <Field>
                <FieldLabel htmlFor="export-token">{t("Muse 来源")}</FieldLabel>
                <Select value={exportTokenFilter} onValueChange={setExportTokenFilter}>
                  <SelectTrigger id="export-token" className="w-full"><SelectValue /></SelectTrigger>
                  <SelectContent>
                    <LogTokenSelectItems
                      tokenOptions={tokenOptions}
                      invalidToken={invalidToken}
                      currentValue={exportTokenFilter}
                    />
                  </SelectContent>
                </Select>
              </Field>
            ) : null}

            <Field>
              <FieldLabel htmlFor="export-window">{t("时间范围")}</FieldLabel>
              <Select value={exportWindow} onValueChange={setExportWindow}>
                <SelectTrigger id="export-window" className="w-full"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectGroup>
                    <SelectItem value="all">{t("全部时间")}</SelectItem>
                    <SelectItem value="5">{t("最近 5 分钟")}</SelectItem>
                    <SelectItem value="15">{t("最近 15 分钟")}</SelectItem>
                    <SelectItem value="60">{t("最近 1 小时")}</SelectItem>
                    <SelectItem value="360">{t("最近 6 小时")}</SelectItem>
                    <SelectItem value="today">{t("今天")}</SelectItem>
                    <SelectItem value="1440">{t("最近 24 小时")}</SelectItem>
                    <SelectItem value="10080">{t("最近 7 天")}</SelectItem>
                  </SelectGroup>
                </SelectContent>
              </Select>
            </Field>

            <Field>
              <FieldLabel htmlFor="export-result">{t("结果")}</FieldLabel>
              <Select value={exportResult} onValueChange={setExportResult}>
                <SelectTrigger id="export-result" className="w-full"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectGroup>
                    <SelectItem value="all">{t("所有结果")}</SelectItem>
                    <SelectItem value="errors">{t("错误与警告")}</SelectItem>
                    <SelectItem value="success">{t("正常记录")}</SelectItem>
                  </SelectGroup>
                </SelectContent>
              </Select>
            </Field>

            <Field className="sm:col-span-2">
              <FieldLabel htmlFor="export-query">{t("关键词（可选）")}</FieldLabel>
              <div className="relative">
                <Search aria-hidden="true" className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
                <Input
                  id="export-query"
                  autoComplete="off"
                  spellCheck={false}
                  className="pl-9 pr-8"
                  value={exportQuery}
                  onChange={e => setExportQuery(e.target.value)}
                  placeholder={t("查找记录…")}
                />
                {exportQuery ? (
                  <button
                    type="button"
                    aria-label={t("清空")}
                    onClick={() => setExportQuery("")}
                    className="absolute right-2.5 top-1/2 -translate-y-1/2 cursor-pointer rounded p-0.5 text-muted-foreground hover:text-foreground"
                  >
                    <X className="size-3.5" />
                  </button>
                ) : null}
              </div>
            </Field>

            <Field className="sm:col-span-2">
              <FieldLabel id="export-format-label">{t("导出格式")}</FieldLabel>
              <div className="grid grid-cols-2 gap-2" role="group" aria-labelledby="export-format-label">
                <button
                  type="button"
                  aria-pressed={exportFormat === "jsonl"}
                  onClick={() => setExportFormat("jsonl")}
                  className={`flex cursor-pointer items-start gap-2.5 rounded-xl border p-3 text-left transition-colors ${
                    exportFormat === "jsonl"
                      ? "border-ring/80 bg-accent/70 text-foreground"
                      : "border-border bg-transparent text-muted-foreground hover:bg-accent/40 hover:text-foreground"
                  }`}
                >
                  <FileText className="mt-0.5 size-4 shrink-0" />
                  <div className="min-w-0">
                    <div className="text-sm font-medium text-foreground">JSONL</div>
                    <p className="text-xs leading-4 text-muted-foreground">
                      {t("保留原始字段，适合排查与反馈")}
                    </p>
                  </div>
                </button>
                <button
                  type="button"
                  aria-pressed={exportFormat === "csv"}
                  onClick={() => setExportFormat("csv")}
                  className={`flex cursor-pointer items-start gap-2.5 rounded-xl border p-3 text-left transition-colors ${
                    exportFormat === "csv"
                      ? "border-ring/80 bg-accent/70 text-foreground"
                      : "border-border bg-transparent text-muted-foreground hover:bg-accent/40 hover:text-foreground"
                  }`}
                >
                  <FileSpreadsheet className="mt-0.5 size-4 shrink-0" />
                  <div className="min-w-0">
                    <div className="text-sm font-medium text-foreground">CSV</div>
                    <p className="text-xs leading-4 text-muted-foreground">
                      {t("表格格式，适合 Excel 直接查看")}
                    </p>
                  </div>
                </button>
              </div>
            </Field>

            <div className="flex flex-col gap-3 rounded-xl border border-border/80 px-3.5 py-3 sm:col-span-2">
              <Field orientation="horizontal">
                <FieldContent>
                  <FieldLabel htmlFor="export-history">{t("包含更早的历史日志")}</FieldLabel>
                  <FieldDescription>
                    {history
                      ? loading ? t("正在读取历史归档…")
                        : !archive ? t("无法读取历史归档，请重试。")
                        : truncated.length || Object.keys(errors).length ? t("部分历史记录缺失或已截断。")
                        : t("已加载本机保留的历史归档。")
                      : t("默认仅导出最近 1,000 条；如需排查更早记录，开启后将读取历史归档。")}
                    {paused ? (
                      <span className="mt-1 block">{t("沿用当前筛选读取最新日志，包括暂停后新增的记录。")}</span>
                    ) : null}
                  </FieldDescription>
                </FieldContent>
                <Switch id="export-history" checked={history} disabled={exporting} onCheckedChange={reload} />
              </Field>
              <Field orientation="horizontal">
                <FieldContent>
                  <FieldLabel htmlFor="export-redact-private">{t("脱敏本机路径与域名")}</FieldLabel>
                  <FieldDescription>{t("推荐用于公开反馈，自动隐藏本机绝对路径、公网域名与隧道标识。")}</FieldDescription>
                </FieldContent>
                <Switch
                  id="export-redact-private"
                  checked={redactPrivate}
                  disabled={exporting}
                  onCheckedChange={setRedactPrivate}
                />
              </Field>
            </div>
          </FieldGroup>

          {invalidToken ? (
            <Notice title={t("当前筛选的 Muse 已移除")} tone="warning">
              <p>{t("该 Muse 令牌已删除且暂无相关日志，可切换为「全部 Muse」。")}</p>
              <div className="flex flex-wrap gap-2 pt-1">
                <Button type="button" size="sm" variant="outline" disabled={exporting} onClick={() => setExportTokenFilter("all")}>
                  {t("切换为全部 Muse")}
                </Button>
              </div>
            </Notice>
          ) : runtimeWithMuseSelected ? (
            <Notice title={t("运行日志不区分 Muse")} tone="warning">
              {t("运行日志属于系统级事件，不归属单个 Muse；如需导出指定 Muse 的记录，请切换为「全部类型」或其他访问/命令分类。")}
            </Notice>
          ) : sizeExceeded ? (
            <Notice title={t("导出文件过大")} tone="warning">
              {t("单次最多导出 32 MiB。请缩短时间范围或增加筛选条件。")}
            </Notice>
          ) : exportError ? (
            <Notice title={t("日志未能保存")} error>
              <p>{t("请检查剩余空间和文件夹权限，或换个位置保存。")}</p>
              <p className="break-all text-caption">{exportError}</p>
              <Button type="button" size="sm" variant="outline" disabled={!canExport} onClick={() => void runExport()}>
                {t("重新保存")}
              </Button>
            </Notice>
          ) : !isMatching && incomplete ? (
            <Notice title={readTitle} tone="warning">
              <div className="flex w-full flex-col gap-1.5 text-caption">
                <p>
                  {count
                    ? t("可导出符合筛选条件的 {0} 条记录。", count)
                    : t("目前没有可导出的记录。请重试或调整筛选条件。")}
                </p>
                <div className="flex flex-wrap gap-x-4 gap-y-1">
                  {requiredKinds.map(kind => (
                    <span key={kind}>
                      {kindLabel(kind)}：
                      {historyError || (failedKinds.includes(kind) && (history ? count === 0 : !records[kind].length))
                        ? t("未能读取")
                        : failedKinds.includes(kind) || (history && limitedKinds.includes(kind))
                          ? t("部分可用")
                          : t("已读取")}
                    </span>
                  ))}
                </div>
                {readDetails ? <p className="break-all text-muted-foreground">{readDetails}</p> : null}
              </div>
              <div className="flex flex-wrap gap-2">
                <Button type="button" size="sm" variant="outline" disabled={exporting} onClick={() => reload(history)}>
                  <RefreshCw data-icon="inline-start" className="size-3.5" />
                  {t("重试")}
                </Button>
                {canExport ? (
                  <Button type="button" size="sm" variant="warning" disabled={exporting} onClick={() => void runExport()}>
                    <Download data-icon="inline-start" className="size-3.5" />
                    {t("导出可用日志")}
                  </Button>
                ) : null}
              </div>
            </Notice>
          ) : null}
        </div>

        <div className="flex shrink-0 min-h-[58px] flex-col justify-center gap-1.5 rounded-xl border border-border/70 bg-muted/30 px-3.5 py-2.5" role="status">
          <div className="flex flex-wrap items-center justify-between gap-2 text-caption">
            <span className="inline-flex items-center gap-1.5 leading-4 font-medium text-foreground">
              {isMatching ? (
                <>
                  <Loader2 className="size-3.5 shrink-0 translate-y-[1px] animate-spin text-muted-foreground" />
                  <span>{t("正在匹配日志…")}</span>
                </>
              ) : count > 0 ? (
                <>
                  <CheckCircle2 className="size-3.5 shrink-0 translate-y-[1px] text-status-success" />
                  <span>{t("匹配完成 · 共 {0} 条日志", count)}</span>
                </>
              ) : (
                <span className="text-muted-foreground">{t("匹配完成 · 暂无符合条件的日志")}</span>
              )}
            </span>
            {selectedTokenLabel ? (
              <Badge variant="outline">{selectedTokenLabel}</Badge>
            ) : null}
          </div>
          <AppTooltip content={canExport ? previewFileName : undefined} className="max-w-sm break-all">
            <span className="truncate font-mono text-[11px] text-muted-foreground">
              {canExport ? previewFileName : "\u00A0"}
            </span>
          </AppTooltip>
        </div>

        <DialogFooter className="shrink-0 gap-2 pt-1">
          <Button type="button" variant="secondary" disabled={exporting} onClick={() => onOpenChange(false)}>
            {t("取消")}
          </Button>
          {retryOnly ? (
            <Button type="button" disabled={exporting || isMatching} onClick={() => reload(history)}>
              <RefreshCw data-icon="inline-start" />
              {t("重试")}
            </Button>
          ) : (
            <Button
              type="button"
              disabled={!canExport || incomplete}
              onClick={() => void runExport()}
            >
              {exporting || isMatching ? (
                <Loader2 data-icon="inline-start" className="animate-spin" />
              ) : (
                <Download data-icon="inline-start" />
              )}
              {exporting
                ? t("正在导出…")
                : isMatching
                  ? t("正在匹配…")
                  : t("导出 ({0})", count)}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
