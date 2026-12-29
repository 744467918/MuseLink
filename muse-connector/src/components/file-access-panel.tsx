import { NetworkFolderDialog, NetworkStatus, useNetworkMounts } from "@/components/network-folders";
import { toast } from "sonner";
import { useLanguage, type Translate } from "@/lib/i18n";
import { useId, useRef, useState } from "react";
import { Check, ChevronDown, FolderOpen, Network, RefreshCw, Trash2 } from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import { DropdownMenu } from "radix-ui";
import { Notice, type Confirmation } from "@/components/feedback";
import { Button } from "@/components/ui/button";
import { CardTitle } from "@/components/ui/card";
import { FieldError } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { AppTooltip } from "@/components/ui/tooltip";
import { setupRootTarget } from "@/lib/setup-progress";
import { accessOperations, accessPolicyKey, editFileAccessPolicy, folderGrantEnabled, hasFileGrant } from "@/lib/agent-setup";
import type { BridgeModel, FileAccessMode, FileAccessPolicy, Snapshot } from "@/lib/use-bridge";

const modes = [
  { key: "folders", label: "管理指定文件夹（推荐）" },
  { key: "full", label: "管理本机磁盘（整机授权）" },
] as const;

function completeScope(saved: FileAccessPolicy) {
  const scope = saved.mode === "full" ? "all_local" : "folders";
  return accessOperations.every(operation => saved[operation] === scope && (scope === "all_local"
    || Object.keys(saved.roots).every(alias => folderGrantEnabled(saved, operation, alias))));
}

function isReservedDiskAlias(alias: string) {
  return alias === "root" || alias === "test-disk" || /^drive-[a-z]$/i.test(alias);
}

function folderAlias(path: string, roots: Record<string, string>, avoidDiskAliases = false) {
  const parts = path.replace(/[\\/]+$/, "").split(/[\\/]/);
  const leaf = (parts[parts.length - 1] ?? "").trim();
  const encoder = new TextEncoder();
  const base = /[\\/:\p{Cc}]/u.test(leaf) || encoder.encode(leaf).length > 58 ? "folder" : leaf || "folder";
  const taken = (candidate: string) => Object.prototype.hasOwnProperty.call(roots, candidate)
    || (avoidDiskAliases && isReservedDiskAlias(candidate));
  let alias = base;
  for (let suffix = 2; taken(alias); suffix++) alias = `${base}-${suffix}`;
  return alias;
}

function diskLabel(t: Translate, alias: string) {
  if (alias === "test-disk") return t("测试磁盘");
  if (alias === "root") return t("系统根目录（/）");
  if (alias.startsWith("drive-")) return alias.slice("drive-".length).toUpperCase() + ":";
  return alias;
}

function sameDiskSelection(left: string[] | null, right: string[] | null) {
  if (left === right) return true;
  if (!left || !right || left.length !== right.length) return false;
  const a = [...left].sort();
  const b = [...right].sort();
  return a.every((value, index) => value === b[index]);
}

function DiskPicker({ selected, onChange, onClose, disabled }: {
  selected: string[] | null;
  onChange: (value: string[] | null) => void;
  onClose?: () => void;
  disabled: boolean;
}) {
  const { t } = useLanguage();
  const [available, setAvailable] = useState<string[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState(false);
  const request = useRef(0);
  const options = [...new Set([...available, ...(selected ?? [])])].sort();
  const itemClass = "relative flex cursor-default items-center rounded-sm py-1.5 pl-8 pr-2 text-sm outline-none focus:bg-accent focus:text-accent-foreground";
  const indicator = <DropdownMenu.ItemIndicator className="absolute left-2 flex size-4 items-center justify-center"><Check className="size-4" /></DropdownMenu.ItemIndicator>;
  const open = async (opened: boolean) => {
    if (!opened) {
      onClose?.();
      return;
    }
    const current = ++request.current;
    setLoading(true);
    setError(false);
    try {
      const aliases = await invoke<string[]>("list_local_disks");
      if (current === request.current) setAvailable(aliases);
    } catch {
      if (current === request.current) { setAvailable([]); setError(true); }
    } finally {
      if (current === request.current) setLoading(false);
    }
  };
  const toggle = (alias: string, checked: boolean) => {
    const current = selected ?? available;
    onChange(checked ? [...current, alias].sort() : current.filter(value => value !== alias));
  };
  return <DropdownMenu.Root onOpenChange={open}>
    <DropdownMenu.Trigger asChild>
      <Button type="button" variant="outline" size="sm" className="h-auto min-h-9 w-fit max-w-full justify-between" disabled={disabled} aria-label={t("选择磁盘")}>
        <span className="whitespace-normal text-left">{selected === null ? t("所有磁盘") : selected.length ? selected.map(alias => diskLabel(t, alias)).join(", ") : t("选择磁盘")}</span>
        <ChevronDown data-icon="inline-end" />
      </Button>
    </DropdownMenu.Trigger>
    <DropdownMenu.Portal>
      <DropdownMenu.Content align="start" sideOffset={4} className="z-50 max-h-64 min-w-40 overflow-y-auto rounded-md border bg-popover p-1 text-popover-foreground shadow-md">
        <DropdownMenu.CheckboxItem className={itemClass} checked={selected === null} onSelect={event => event.preventDefault()} onCheckedChange={checked => onChange(checked ? null : [])}>
          {indicator}{t("所有磁盘")}
        </DropdownMenu.CheckboxItem>
        {options.map(alias => <DropdownMenu.CheckboxItem key={alias} className={itemClass}
          checked={selected === null ? available.includes(alias) : selected.includes(alias)} disabled={loading}
          onSelect={event => event.preventDefault()} onCheckedChange={checked => toggle(alias, checked)}>
          {indicator}{diskLabel(t, alias)}{!available.includes(alias) && !loading ? t("（当前不可用）") : ""}
        </DropdownMenu.CheckboxItem>)}
        {loading || error || !options.length ? <p role="status" className="px-2 py-1.5 text-caption text-muted-foreground">
          {loading ? t("正在读取本机磁盘…") : error ? t("读取失败，重新打开可重试。") : t("暂无可选磁盘。")}
        </p> : null}
      </DropdownMenu.Content>
    </DropdownMenu.Portal>
  </DropdownMenu.Root>;
}

export default function FileAccessPanel({ bridge, snapshot, guided = false, onSaved, confirm }: {
  bridge: BridgeModel;
  snapshot: Snapshot;
  guided?: boolean;
  onSaved: () => void;
  confirm: (value: Confirmation) => void;
}) {
  const saved = snapshot.file_access;
  const initialRoots = saved?.roots ?? snapshot.config.roots;
  const savedKey = saved ? accessPolicyKey(saved) : JSON.stringify(Object.entries(initialRoots).sort());
  return <AccessEditor key={savedKey} bridge={bridge} saved={saved} initialRoots={initialRoots} warnings={snapshot.file_access_warnings ?? []} networkAliases={snapshot.file_access_network_aliases ?? []} platform={snapshot.platform} development={snapshot.profile === "development"} guided={guided} onSaved={onSaved} confirm={confirm} />;
}

function AccessEditor({ bridge, saved, initialRoots, warnings, networkAliases, platform, development, guided, onSaved, confirm }: {
  bridge: BridgeModel;
  saved: FileAccessPolicy | null;
  initialRoots: FileAccessPolicy["roots"];
  warnings: string[];
  networkAliases: string[];
  platform?: string;
  development: boolean;
  guided: boolean;
  onSaved: () => void;
  confirm: (value: Confirmation) => void;
}) {
  const { t, diagnostic } = useLanguage();
  const prefix = useId();
  const [mode, setMode] = useState<FileAccessMode>(saved?.mode ?? "folders");
  const [roots, setRoots] = useState(initialRoots);
  const [networkRoots, setNetworkRoots] = useState<Record<string, string>>(saved?.network_roots ?? {});
  const [disks, setDisks] = useState<string[] | null>(saved?.disks ?? null);
  const disksRef = useRef<string[] | null>(saved?.disks ?? null);
  const [enableAllOperations, setEnableAllOperations] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [addingNetwork, setAddingNetwork] = useState<false | "folders" | "full">(false);
  const [networkInput, setNetworkInput] = useState("");
  const autoSave = !guided && hasFileGrant(saved);
  const folders = Object.entries(roots);
  const attachedNetworkFolders = Object.entries(networkRoots);
  const [draftNetworkPaths, setDraftNetworkPaths] = useState<string[]>([]);
  const knownNetworkAliasSet = new Set(networkAliases);
  const isFolderNetworkRoot = (alias: string, path: string) =>
    path.startsWith("\\\\") || knownNetworkAliasSet.has(alias) || draftNetworkPaths.includes(path);
  const hasFolderNetworkRoots = folders.some(([alias, path]) => isFolderNetworkRoot(alias, path));
  const canAddNetworkFolder = (platform === "windows" || platform === "macos") && !development;
  const macNetwork = platform === "macos" && canAddNetworkFolder;
  const volumes = useNetworkMounts(macNetwork && (!!addingNetwork || hasFolderNetworkRoots || attachedNetworkFolders.length > 0));
  const networkPathPlaceholder = "\\\\server\\share\\folder";
  const modeChanged = saved !== null && saved.mode !== mode;
  const diskConfirmationRequired = !autoSave && modeChanged && mode === "full" && !enableAllOperations;
  const policy = editFileAccessPolicy(enableAllOperations ? null : saved, mode, roots, disks, networkRoots);
  const showFolders = mode === "folders" || (!diskConfirmationRequired && accessOperations.some(operation => policy[operation] === "folders"));
  const showDisks = diskConfirmationRequired || accessOperations.some(operation => policy[operation] === "all_local");
  const missingFolder = showFolders && !folders.length;
  const missingDisk = showDisks && disks?.length === 0;
  const canEnableAll = saved !== null && (autoSave ? !completeScope(saved) : modeChanged || !completeScope(saved));
  const changed = !saved || accessPolicyKey(policy) !== accessPolicyKey(saved);
  const effectiveScopeItems = saved ? [
    ...(accessOperations.some(op => saved[op] === "all_local")
      ? saved.disks?.map(alias => diskLabel(t, alias)) ?? [t("所有磁盘")] : []),
    ...Object.entries(saved.roots)
      .filter(([alias]) => accessOperations.some(op => saved[op] === "folders" && folderGrantEnabled(saved, op, alias)))
      .map(([, path]) => path),
    ...Object.values(saved.network_roots ?? {}),
  ] : [];
  const effectiveScope = effectiveScopeItems.length > 3
    ? t("{0} 等 {1} 项", effectiveScopeItems.slice(0, 2).join(", "), effectiveScopeItems.length)
    : effectiveScopeItems.join(", ");
  const busy = !!bridge.busy;
  const canSave = !busy && !missingFolder && !missingDisk && !diskConfirmationRequired && changed;

  const updateDisks = (next: string[] | null) => {
    disksRef.current = next;
    setDisks(next);
  };

  const restoreSaved = () => {
    if (!saved) return;
    setMode(saved.mode);
    setRoots(saved.roots);
    setNetworkRoots(saved.network_roots ?? {});
    updateDisks(saved.disks ?? null);
    setEnableAllOperations(false);
    setError(null);
  };

  const commitPolicy = async ({
    nextMode,
    nextRoots,
    nextNetworkRoots,
    nextDisks,
    enableAll,
    successMessage,
    reportError = false,
    force = false,
  }: {
    nextMode: FileAccessMode;
    nextRoots: FileAccessPolicy["roots"];
    nextNetworkRoots?: Record<string, string>;
    nextDisks: string[] | null;
    enableAll: boolean;
    successMessage: string;
    reportError?: boolean;
    force?: boolean;
  }) => {
    const resolvedNetworkRoots = nextNetworkRoots ?? networkRoots;
    const nextPolicy = editFileAccessPolicy(enableAll ? null : saved, nextMode, nextRoots, nextDisks, resolvedNetworkRoots);
    if (!force && saved && accessPolicyKey(nextPolicy) === accessPolicyKey(saved)) {
      return { ok: true as const };
    }
    setError(null);
    const edit = { expected_mode: saved?.mode ?? null, enable_all_operations: enableAll };
    const result = await bridge.run(
      t("正在保存文件授权"),
      "save_file_access",
      { policy: nextPolicy, edit },
      successMessage,
      reportError,
    );
    if (!result.ok) setError(result.error);
    return result;
  };

  const removeFolder = async (name: string) => {
    const removedPath = roots[name];
    const nextRoots = Object.fromEntries(Object.entries(roots).filter(([key]) => key !== name));
    if (!autoSave) {
      setRoots(nextRoots);
      if (removedPath) {
        setDraftNetworkPaths(previous => previous.filter(item => item !== removedPath));
      }
      setError(null);
      return;
    }
    if (!Object.keys(nextRoots).length) {
      setError(t("最后一个文件夹仍在共享。请先添加替代文件夹，再移除此项。"));
      return;
    }
    await commitPolicy({
      nextMode: mode,
      nextRoots,
      nextDisks: disksRef.current,
      enableAll: false,
      successMessage: bridge.snapshot?.exec_enabled
        ? t("已移除文件夹并保存；失去授权的命令已停止")
        : t("已移除文件夹并保存"),
    });
  };

  const selectFolder = async () => {
    setError(null);
    const result = await bridge.run<string | null>(
      t("正在选择目录"),
      "pick_directory",
      { existing: [...Object.values(roots), ...Object.values(saved?.roots ?? {})] },
      undefined,
      false,
    );
    if (!result.ok) {
      setError(result.error);
      return;
    }
    const path = result.data;
    if (!path) return;
    if (
      Object.values(roots).some(existing =>
        platform === "windows" ? existing.toLowerCase() === path.toLowerCase() : existing === path,
      )
    ) {
      if (autoSave) toast.info(t("该文件夹已在授权列表中"));
      return;
    }
    const previousRoots = roots;
    const nextRoots = { ...roots, [folderAlias(path, roots)]: path };
    setRoots(nextRoots);
    if (!autoSave) return;
    const switchingFromFull = saved !== null && saved.mode !== mode;
    const savedResult = await commitPolicy({
      nextMode: mode,
      nextRoots,
      nextDisks: disksRef.current,
      enableAll: switchingFromFull && completeScope(saved),
      successMessage: switchingFromFull
        ? (bridge.snapshot?.exec_enabled ? t("已切换为指定文件夹并保存；失去授权的命令已停止") : t("已切换为指定文件夹并保存"))
        : t("已添加文件夹并保存"),
    });
    if (!savedResult.ok) setRoots(previousRoots);
  };

  const pickNetworkFolder = async (networkMount: string) => {
    setError(null);
    const result = await bridge.run<string | null>(
      t("正在选择目录"), "pick_directory", { networkMount }, undefined, false,
    );
    if (!result.ok) setError(result.error);
    else if (result.data) setNetworkInput(result.data);
  };

  const addNetworkFolder = async (target: "folders" | "full") => {
    const raw = networkInput.trim();
    if (!raw || busy) return;
    setError(null);
    const existingList = [
      ...Object.values(roots),
      ...Object.values(networkRoots),
      ...Object.values(saved?.roots ?? {}),
      ...Object.values(saved?.network_roots ?? {}),
    ];
    const result = await bridge.run<string>(
      t("正在验证网络路径"),
      "resolve_network_folder",
      { path: raw, existing: existingList },
      undefined,
      false,
    );
    if (!result.ok) {
      setError(result.error);
      return;
    }
    const resolved = result.data;
    if (!autoSave) setDraftNetworkPaths(previous => [...previous, resolved]);
    if (target === "full") {
      if (Object.values(networkRoots).some(existing => existing.toLowerCase() === resolved.toLowerCase())) {
        if (autoSave) toast.info(t("该文件夹已在授权列表中"));
        setNetworkInput("");
        setAddingNetwork(false);
        return;
      }
      const previousNetwork = networkRoots;
      const alias = folderAlias(resolved, { ...roots, ...networkRoots }, true);
      const nextNetwork = { ...networkRoots, [alias]: resolved };
      setNetworkRoots(nextNetwork);
      if (!autoSave) {
        setNetworkInput("");
        setAddingNetwork(false);
        return;
      }
      const savedResult = await commitPolicy({
        nextMode: mode,
        nextRoots: roots,
        nextNetworkRoots: nextNetwork,
        nextDisks: disksRef.current,
        enableAll: false,
        successMessage: t("已添加网络路径并保存"),
      });
      if (savedResult.ok) {
        setNetworkInput("");
        setAddingNetwork(false);
      } else {
        setNetworkRoots(previousNetwork);
      }
      return;
    }
    if (Object.values(roots).some(existing => existing.toLowerCase() === resolved.toLowerCase())) {
      if (autoSave) toast.info(t("该文件夹已在授权列表中"));
      setNetworkInput("");
      setAddingNetwork(false);
      return;
    }
    const previousRoots = roots;
    const nextRoots = { ...roots, [folderAlias(resolved, roots)]: resolved };
    setRoots(nextRoots);
    if (!autoSave) {
      setNetworkInput("");
      setAddingNetwork(false);
      return;
    }
    const switchingFromFull = saved !== null && saved.mode !== mode;
    const savedResult = await commitPolicy({
      nextMode: mode,
      nextRoots,
      nextDisks: disksRef.current,
      enableAll: switchingFromFull && completeScope(saved),
      successMessage: switchingFromFull
        ? (bridge.snapshot?.exec_enabled ? t("已切换为指定文件夹并保存；失去授权的命令已停止") : t("已切换为指定文件夹并保存"))
        : t("已添加网络路径并保存"),
    });
    if (savedResult.ok) {
      setNetworkInput("");
      setAddingNetwork(false);
    } else {
      setRoots(previousRoots);
    }
  };

  const removeAttachedNetworkFolder = async (name: string) => {
    const nextNetwork = Object.fromEntries(Object.entries(networkRoots).filter(([key]) => key !== name));
    setError(null);
    if (!autoSave) {
      setNetworkRoots(nextNetwork);
      return;
    }
    await commitPolicy({
      nextMode: mode,
      nextRoots: roots,
      nextNetworkRoots: nextNetwork,
      nextDisks: disksRef.current,
      enableAll: false,
      successMessage: t("已移除网络路径并保存"),
    });
  };

  const carryFolderNetworkRoots = () => {
    const carried: Record<string, string> = { ...networkRoots };
    const seen = new Set(Object.values(carried).map(path => path.toLowerCase()));
    for (const [alias, path] of Object.entries(roots)) {
      if (!isFolderNetworkRoot(alias, path) || seen.has(path.toLowerCase())) continue;
      const safeAlias = isReservedDiskAlias(alias) || Object.prototype.hasOwnProperty.call(carried, alias)
        ? folderAlias(path, carried, true)
        : alias;
      carried[safeAlias] = path;
      seen.add(path.toLowerCase());
    }
    return carried;
  };

  const handleModeChange = async (nextMode: FileAccessMode) => {
    if (nextMode === mode) return;
    setError(null);
    setAddingNetwork(false);
    setNetworkInput("");
    const carryNetworkToFolders = () => {
      const merged: Record<string, string> = { ...roots };
      const seen = new Set(Object.values(merged).map(path => path.toLowerCase()));
      for (const [alias, path] of Object.entries(networkRoots)) {
        if (seen.has(path.toLowerCase())) continue;
        const safeAlias = Object.prototype.hasOwnProperty.call(merged, alias)
          ? folderAlias(path, merged)
          : alias;
        merged[safeAlias] = path;
        seen.add(path.toLowerCase());
      }
      return merged;
    };
    if (!autoSave) {
      if (nextMode === "full") {
        setNetworkRoots(carryFolderNetworkRoots());
      } else if (!Object.keys(roots).length && Object.keys(networkRoots).length) {
        setRoots(carryNetworkToFolders());
      }
      setMode(nextMode);
      setEnableAllOperations(false);
      return;
    }
    if (saved && nextMode === saved.mode) {
      restoreSaved();
      return;
    }
    if (nextMode === "full") {
      const nextNetworkRoots = carryFolderNetworkRoots();
      confirm({
        title: t("切换到整机磁盘授权？"),
        description: t("开启后，Muse 可搜索、读取和写入所选本机磁盘中当前系统账户可访问的文件。确认后将立即生效。"),
        action: t("确认切换"),
        execute: async () => (await commitPolicy({
          nextMode: "full",
          nextRoots: roots,
          nextNetworkRoots,
          nextDisks: disksRef.current,
          enableAll: true,
          successMessage: t("已切换为整机磁盘授权并保存"),
          reportError: true,
        })).ok,
      });
      return;
    }
    const previousMode = mode;
    const previousRoots = roots;
    const nextRoots = !Object.keys(roots).length && Object.keys(networkRoots).length
      ? carryNetworkToFolders()
      : roots;
    setMode("folders");
    if (nextRoots !== roots) setRoots(nextRoots);
    if (!Object.keys(nextRoots).length) return;
    const result = await commitPolicy({
      nextMode: "folders",
      nextRoots,
      nextNetworkRoots: {},
      nextDisks: disksRef.current,
      enableAll: saved !== null && completeScope(saved),
      successMessage: bridge.snapshot?.exec_enabled
        ? t("已切换为指定文件夹并保存；失去授权的命令已停止")
        : t("已切换为指定文件夹并保存"),
    });
    if (!result.ok) {
      setMode(previousMode);
      setRoots(previousRoots);
    }
  };

  const handleDiskPickerClose = async () => {
    if (!autoSave || !saved) return;
    const currentDisks = disksRef.current;
    const savedDisks = saved.disks ?? null;
    if (sameDiskSelection(currentDisks, savedDisks)) return;
    if (currentDisks?.length === 0) {
      updateDisks(savedDisks);
      setError(t("未更改磁盘授权。请至少选择一个磁盘再关闭列表。"));
      return;
    }
    const result = await commitPolicy({
      nextMode: mode,
      nextRoots: roots,
      nextDisks: currentDisks,
      enableAll: false,
      successMessage: bridge.snapshot?.exec_enabled
        ? t("磁盘范围已更新并保存；失去授权的命令已停止")
        : t("磁盘范围已更新并保存"),
    });
    if (!result.ok) updateDisks(savedDisks);
  };

  const enableAllInPlace = async () => {
    if (!autoSave || busy || missingFolder || missingDisk) return;
    await commitPolicy({
      nextMode: mode,
      nextRoots: roots,
      nextDisks: disksRef.current,
      enableAll: true,
      successMessage: t("已对当前范围启用搜索、读取和写入"),
    });
  };

  const executeInitialSave = async () => {
    setError(null);
    const edit = { expected_mode: saved?.mode ?? null, enable_all_operations: enableAllOperations };
    const result = await bridge.run(t("正在保存文件授权"), "save_file_access", { policy, edit }, t("文件授权已保存"), false);
    if (!result.ok) setError(result.error);
    else if (guided) onSaved();
    return result.ok;
  };

  const save = async () => {
    if (autoSave || !canSave) return;
    if (mode === "full") {
      confirm({
        title: t("确认使用整机磁盘授权？"),
        description: t("保存后，Muse 可搜索、读取和写入所选本机磁盘中当前系统账户可访问的文件。确认后将立即生效。"),
        action: t("确认保存"),
        execute: executeInitialSave,
      });
      return;
    }
    await executeInitialSave();
  };

  return (
    <form id="setup-file-access" tabIndex={-1} className="flex min-w-0 flex-col gap-5 focus-visible:outline focus-visible:outline-ring" onSubmit={event => {
      event.preventDefault();
      if (!autoSave) void save();
    }}>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <CardTitle>{t("文件管理")}</CardTitle>
        {!autoSave ? (
          <Button type="submit" size="sm" disabled={!canSave}>
            {guided ? t("确认并继续") : t("保存授权")}
          </Button>
        ) : null}
      </div>
      {warnings.length > 0 ? (
        <div role="status" className="flex flex-col gap-2 rounded-md border border-status-warning/40 bg-status-warning/5 px-3 py-2 text-caption text-status-warning">
          {warnings.map((warning, index) => (
            <p key={index} className="break-words">{diagnostic(warning)}</p>
          ))}
          {autoSave && saved ? (
            <Button
              type="button"
              variant="outline"
              size="sm"
              className="self-start"
              disabled={busy}
              onClick={() => void commitPolicy({
                nextMode: saved.mode,
                nextRoots: saved.roots,
                nextNetworkRoots: saved.network_roots ?? {},
                nextDisks: saved.disks ?? null,
                enableAll: false,
                successMessage: t("已清理失效目录并保存"),
                force: true,
              })}
            >
              {t("清理失效条目并保存")}
            </Button>
          ) : null}
        </div>
      ) : null}
      {!autoSave && saved && changed && bridge.snapshot?.exec_enabled && (
        <p className="text-sm text-muted-foreground">{t("保存后，失去授权的命令将停止，其他项目继续运行。")}</p>
      )}
      {effectiveScope && (changed || error) ? (
        <Notice title={t("当前仍沿用已保存授权")} tone="warning">
          <span className="break-all">
            {t("当前仍生效的范围为 {0}。新设置保存成功后才会生效。", effectiveScope)}
          </span>
        </Notice>
      ) : null}
      <fieldset disabled={busy} className="m-0 flex min-w-0 flex-col gap-5 border-0 p-0">
        <div className="flex min-w-0 flex-col gap-3.5">
          <p className="text-sm font-medium text-foreground">{t("选择 Muse 的文件管理方式")}</p>
          <div className="grid min-w-0 gap-2" data-slot="radio-group" role="radiogroup" aria-label={t("选择 Muse 的文件管理方式")}>
            {modes.map(({ key, label }) => (
              <label key={key} className="flex min-w-0 cursor-pointer items-center gap-2.5 rounded-md border px-3 py-2.5 text-sm text-foreground transition-[border-color,background-color] hover:border-ring/70 has-checked:border-foreground/50 has-checked:bg-accent/50 has-disabled:cursor-not-allowed">
                <input
                  type="radio"
                  name={`${prefix}-access-mode`}
                  value={key}
                  checked={mode === key}
                  className="shrink-0 accent-primary focus-visible:outline focus-visible:outline-ring"
                  onChange={() => void handleModeChange(key)}
                />
                <span>{key === "full" && !autoSave && canEnableAll && !enableAllOperations ? t("管理本机磁盘") : t(label)}</span>
              </label>
            ))}
          </div>
        </div>
        <div className="flex min-w-0 flex-col gap-3.5">
          <p className="text-caption text-muted-foreground">
            {autoSave && modeChanged && missingFolder ? t("请至少添加一个文件夹以完成切换，添加后将自动保存。") : diskConfirmationRequired
              ? t("切换到磁盘模式前，请确认对所选范围启用全部操作。")
              : modeChanged && !enableAllOperations && !autoSave
                ? t("各文件夹只保留当前授权范围内的搜索、读取和写入权限。")
                : canEnableAll && !enableAllOperations
                  ? t("调整范围时会保留当前的搜索、读取和写入权限。")
                  : mode === "full"
                    ? t("Muse 可搜索、读取和写入所选磁盘中当前系统账户可访问的文件。")
                    : t("Muse 可搜索、读取和写入所选文件夹及其子文件夹。")}
          </p>
          {showDisks ? (
            <div className="flex min-w-0 flex-col gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <DiskPicker
                  selected={disks}
                  disabled={busy}
                  onChange={selection => { updateDisks(selection); setError(null); }}
                  onClose={() => void handleDiskPickerClose()}
                />
                {canAddNetworkFolder && !diskConfirmationRequired ? (
                  <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => { setAddingNetwork(value => value === "full" ? false : "full"); setError(null); }}>
                    <Network data-icon="inline-start" />
                    {t("添加网络目录")}
                  </Button>
                ) : null}
                {macNetwork && !diskConfirmationRequired && attachedNetworkFolders.length > 0 ? (
                  <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={() => void volumes.refresh()}>
                    <RefreshCw data-icon="inline-start" />
                    {t("刷新")}
                  </Button>
                ) : null}
              </div>
              {canAddNetworkFolder && !diskConfirmationRequired && !macNetwork && addingNetwork === "full" ? (
                <div className="flex flex-wrap items-center gap-2 rounded-md border px-3 py-2">
                  <Input
                    value={networkInput}
                    placeholder={networkPathPlaceholder}
                    aria-label={t("网络共享路径")}
                    autoComplete="off"
                    className="min-w-48 flex-1 font-mono text-caption"
                    onChange={event => setNetworkInput(event.target.value)}
                    onKeyDown={event => {
                      if (event.key === "Enter") {
                        event.preventDefault();
                        void addNetworkFolder("full");
                      }
                    }}
                  />
                  <Button type="button" size="sm" disabled={busy || !networkInput.trim()} onClick={() => void addNetworkFolder("full")}>
                    {t("添加")}
                  </Button>
                  <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={() => { setAddingNetwork(false); setNetworkInput(""); setError(null); }}>
                    {t("取消")}
                  </Button>
                </div>
              ) : null}
              {!diskConfirmationRequired && attachedNetworkFolders.map(([name, path]) => (
                <div
                  key={name}
                  id={guided ? undefined : setupRootTarget(name)}
                  tabIndex={-1}
                  className="flex min-w-0 items-center gap-2 rounded-md border px-3 py-2 focus-visible:outline focus-visible:outline-ring"
                >
                  <NetworkStatus path={path} network={true} volumes={macNetwork ? volumes : undefined} />
                  <AppTooltip content={t("移除目录")}>
                    <Button variant="ghost" type="button" size="icon-sm" aria-label={t("移除目录 {0}", name)} disabled={busy} onClick={() => void removeAttachedNetworkFolder(name)}>
                      <Trash2 />
                    </Button>
                  </AppTooltip>
                </div>
              ))}
              {!diskConfirmationRequired && attachedNetworkFolders.length > 0 ? (
                <p className="text-caption text-muted-foreground">
                  {t("网络目录仅支持文件读写与按需搜索，不支持命令执行；共享离线时不影响本机目录。")}
                </p>
              ) : null}
            </div>
          ) : null}
          {showDisks && platform === "macos" ? (
            <div className="flex flex-col gap-2">
              <p className="text-caption text-muted-foreground">
                {t("建议开启完全磁盘访问权限，开启后访问桌面、文稿或下载文件夹时将不会被系统弹窗打断。")}
              </p>
              <Button
                type="button"
                size="sm"
                className="self-start"
                disabled={busy}
                onClick={async () => {
                  setError(null);
                  const result = await bridge.run(t("正在打开系统隐私设置"), "open_tool_setup", { tool: "macos_full_disk_access" }, undefined, false);
                  if (!result.ok) setError(result.error);
                }}
              >
                {t("设置完全磁盘访问权限")}
              </Button>
            </div>
          ) : null}
          {showFolders ? (
            <div className="flex min-w-0 flex-col gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <Button id={guided ? undefined : "add-directory"} type="button" variant="outline" size="sm" disabled={busy} onClick={() => void selectFolder()}>
                  <FolderOpen data-icon="inline-start" />
                  {t("选择文件夹")}
                </Button>
                {canAddNetworkFolder ? (
                  <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => { setAddingNetwork(value => value === "folders" ? false : "folders"); setError(null); }}>
                    <Network data-icon="inline-start" />
                    {t("添加网络目录")}
                  </Button>
                ) : null}
                {macNetwork && hasFolderNetworkRoots ? (
                  <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={() => void volumes.refresh()}>
                    <RefreshCw data-icon="inline-start" />
                    {t("刷新")}
                  </Button>
                ) : null}
              </div>
              {canAddNetworkFolder && !macNetwork && addingNetwork === "folders" ? (
                <div className="flex flex-wrap items-center gap-2 rounded-md border px-3 py-2">
                  <Input
                    value={networkInput}
                    placeholder={networkPathPlaceholder}
                    aria-label={t("网络共享路径")}
                    autoComplete="off"
                    className="min-w-48 flex-1 font-mono text-caption"
                    onChange={event => setNetworkInput(event.target.value)}
                    onKeyDown={event => {
                      if (event.key === "Enter") {
                        event.preventDefault();
                        void addNetworkFolder("folders");
                      }
                    }}
                  />
                  <Button type="button" size="sm" disabled={busy || !networkInput.trim()} onClick={() => void addNetworkFolder("folders")}>
                    {t("添加")}
                  </Button>
                  <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={() => { setAddingNetwork(false); setNetworkInput(""); setError(null); }}>
                    {t("取消")}
                  </Button>
                </div>
              ) : null}
              {folders.map(([name, path]) => (
                <div
                  key={name}
                  id={guided ? undefined : setupRootTarget(name)}
                  tabIndex={-1}
                  className="flex min-w-0 items-center gap-2 rounded-md border px-3 py-2 focus-visible:outline focus-visible:outline-ring"
                >
                  <NetworkStatus path={path} network={isFolderNetworkRoot(name, path)} volumes={macNetwork ? volumes : undefined} />
                  <AppTooltip content={t("移除目录")}>
                    <Button variant="ghost" type="button" size="icon-sm" aria-label={t("移除目录 {0}", name)} disabled={busy} onClick={() => void removeFolder(name)}>
                      <Trash2 />
                    </Button>
                  </AppTooltip>
                </div>
              ))}
              {hasFolderNetworkRoots ? (
                <p className="text-caption text-muted-foreground">
                  {t("网络目录仅支持文件读写与按需搜索，不支持命令执行；共享离线时不影响本机目录。")}
                </p>
              ) : null}
            </div>
          ) : null}
          {canEnableAll ? (
            autoSave ? (
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="self-start"
                disabled={busy || missingFolder || missingDisk}
                onClick={() => void enableAllInPlace()}
              >
                {t("对当前范围启用搜索、读取和写入")}
              </Button>
            ) : (
              <label className="flex items-start gap-2 text-sm">
                <input
                  type="checkbox"
                  className="mt-1 shrink-0 accent-primary focus-visible:outline focus-visible:outline-ring"
                  checked={enableAllOperations}
                  onChange={event => { setEnableAllOperations(event.target.checked); setError(null); }}
                />
                {t("对所选范围启用搜索、读取和写入")}
              </label>
            )
          ) : null}
          {missingFolder ? (
            autoSave ? (
              <div className="flex flex-wrap items-center gap-2">
                {!modeChanged && <p className="text-caption text-muted-foreground">
                  {t("请至少保留一个文件夹；添加新文件夹后将自动保存。")}
                </p>}
                <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={restoreSaved}>
                  {t("恢复已保存设置")}
                </Button>
              </div>
            ) : (
              <p className="text-caption text-muted-foreground">{t("请选择至少一个文件夹。")}</p>
            )
          ) : null}
          {missingDisk ? (
            autoSave ? (
              <div className="flex flex-wrap items-center gap-2">
                <p className="text-caption text-muted-foreground">{t("请至少选择一个磁盘，关闭列表后将自动保存。")}</p>
                <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={restoreSaved}>
                  {t("恢复已保存设置")}
                </Button>
              </div>
            ) : (
              <p className="text-caption text-muted-foreground">{t("请至少选择一个磁盘。")}</p>
            )
          ) : null}
          {macNetwork && addingNetwork ? (
            <NetworkFolderDialog
              volumes={volumes}
              value={networkInput}
              onChange={value => { setNetworkInput(value); setError(null); }}
              onPick={pickNetworkFolder}
              onClose={() => { setAddingNetwork(false); setNetworkInput(""); setError(null); }}
              onAdd={() => void addNetworkFolder(addingNetwork)}
              error={error}
              busy={busy}
              autoSave={autoSave}
            />
          ) : error ? <FieldError>{diagnostic(error)}</FieldError> : null}
        </div>
      </fieldset>
    </form>
  );
}
