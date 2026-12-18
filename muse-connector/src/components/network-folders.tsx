import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { FolderOpen, Network, RefreshCw } from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { FieldError } from "@/components/ui/field";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { Input } from "@/components/ui/input";

type Mount = [path: string, kind: string];

export function useNetworkMounts(enabled: boolean) {
  const [mounts, setMounts] = useState<Mount[] | null>();
  const request = useRef(0);
  const refresh = useCallback(async () => {
    const id = ++request.current;
    const next = await invoke<Mount[]>("list_network_mounts").catch(() => null);
    if (request.current === id) setMounts(next);
  }, []);
  useEffect(() => {
    if (!enabled) return;
    void refresh();
    window.addEventListener("focus", refresh);
    return () => {
      request.current++;
      window.removeEventListener("focus", refresh);
    };
  }, [enabled, refresh]);
  return { mounts, refresh };
}

type VolumeState = ReturnType<typeof useNetworkMounts>;

function FinderButton({ reconnect = false }: { reconnect?: boolean }) {
  const { t } = useLanguage();
  const button = (
    <Button type="button" size="sm" variant="outline" className={reconnect ? "h-8" : undefined} onClick={() => {
      void invoke("open_network_finder").catch(() => toast.error(t("请打开访达，按 ⌘K 连接服务器。")));
    }}>
      <FolderOpen />{t("打开访达")}
    </Button>
  );
  if (!reconnect) return button;
  return (
    <Tooltip>
      <TooltipTrigger asChild>{button}</TooltipTrigger>
      <TooltipContent className="max-w-72 leading-relaxed">
        {t("在访达中按 ⌘K 重新连接。挂载到原路径后即可恢复访问。")}
      </TooltipContent>
    </Tooltip>
  );
}

export function NetworkStatus({ path, network, volumes }: { path: string; network: boolean; volumes?: VolumeState }) {
  const { t } = useLanguage();
  if (!network || !volumes) return (
    <>
      <span className="min-w-0 flex-1 break-all text-caption">{path}</span>
      {network && <Badge variant="outline">{t("网络目录")}</Badge>}
    </>
  );
  const { mounts, refresh } = volumes;
  const normalized = path.normalize().replace(/^\/(tmp|var|etc)(?=\/|$)/, "/private/$1");
  const mounted = mounts?.some(([root]) => normalized === root.normalize() || normalized.startsWith(root.normalize() + "/"));
  return (
    <>
      <Network className="size-4 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1 truncate text-caption" title={path}>{path}</span>
      <Badge variant="outline">
        {mounted !== undefined && (
          <span aria-hidden="true" className={`size-1.5 rounded-full ${mounted ? "bg-status-success" : "bg-status-warning"}`} />
        )}
        {mounts === undefined ? t("正在加载") : mounts === null ? t("未能读取") : mounted ? t("已挂载") : t("未挂载")}
      </Badge>
      {mounted === false && <FinderButton reconnect />}
      <Button type="button" size="icon-sm" variant="ghost" aria-label={t("刷新")} onClick={refresh}><RefreshCw /></Button>
    </>
  );
}

export function NetworkFolderDialog({ volumes, value, onChange, onPick, onAdd, onClose, error, busy, autoSave }: {
  volumes: VolumeState;
  value: string;
  onChange: (path: string) => void;
  onPick: (mount: string) => void;
  onAdd: () => void;
  onClose: () => void;
  error: string | null;
  busy: boolean;
  autoSave: boolean;
}) {
  const { t, diagnostic } = useLanguage();
  const { mounts, refresh } = volumes;
  return (
    <Dialog open onOpenChange={open => { if (!open && !busy) onClose(); }}>
      <DialogContent className="min-w-0 grid-cols-1" showCloseButton={!busy}>
        <DialogHeader>
          <DialogTitle>{t("添加网络目录")}</DialogTitle>
          <DialogDescription>{t("选择共享中的文件夹，或输入已挂载的目录路径。")}</DialogDescription>
        </DialogHeader>
        <fieldset disabled={busy} className="flex min-w-0 flex-col gap-4">
          <div className="flex items-center justify-between">
            <span className="text-sm font-medium">{t("已挂载的网络存储")}</span>
            <Button type="button" size="sm" variant="ghost" onClick={refresh}><RefreshCw />{t("刷新")}</Button>
          </div>
          <div className="max-h-52 divide-y overflow-y-auto rounded-lg border" aria-live="polite">
            {mounts?.length ? mounts.map(([path, kind]) => (
              <div key={path} className="flex items-center gap-3 p-3">
                <Network className="size-5 shrink-0 text-muted-foreground" />
                <div className="min-w-0 flex-1">
                  <p className="truncate text-sm font-medium">{path.split("/").pop()}</p>
                  <p className="break-all text-caption text-muted-foreground">{kind === "smbfs" ? "SMB" : kind.toUpperCase()} · {path}</p>
                </div>
                <Button type="button" variant="outline" size="sm" onClick={() => onPick(path)}>{t("选择文件夹")}</Button>
              </div>
            )) : (
              <p className="p-5 text-center text-sm text-muted-foreground">
                {mounts === undefined ? t("正在加载") : mounts === null ? t("无法读取挂载列表，请刷新或手动输入路径。") : t("尚未挂载网络存储")}
              </p>
            )}
          </div>
          <div className="flex items-center justify-between gap-3">
            <p className="text-caption text-muted-foreground">{t("在访达中按 ⌘K 连接服务器，返回后列表自动刷新。")}</p>
            <FinderButton />
          </div>
          <label className="grid min-w-0 gap-2 text-sm font-medium">
            {t("网络共享路径")}
            <Input value={value} placeholder="/Volumes/Share/folder" autoComplete="off"
              onChange={event => onChange(event.target.value)}
              onKeyDown={event => {
                if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  onAdd();
                }
              }} />
          </label>
          {error && <FieldError>{diagnostic(error)}</FieldError>}
        </fieldset>
        <DialogFooter>
          <Button type="button" variant="outline" disabled={busy} onClick={onClose}>{t("取消")}</Button>
          <Button type="button" disabled={busy || !value.trim()} onClick={onAdd}>
            {busy ? t("正在加载") : autoSave ? t("添加并保存") : t("添加")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
