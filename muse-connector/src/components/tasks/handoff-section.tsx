import { useEffect, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { ChevronRight, Eye, FileText, FolderOpen, Image as ImageIcon } from "lucide-react";
import { toast } from "sonner";
import { useLanguage } from "@/lib/i18n";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { MarkdownView } from "@/components/tasks/markdown-view";
import { formatBytes, type HandoffFileEntry, type HandoffFilePreview } from "@/lib/use-bridge";

function isImagePath(path: string): boolean {
  return /\.(png|jpe?g|webp|gif)$/i.test(path);
}

export function HandoffSection({
  taskId,
  files,
  onOpenFolder,
}: {
  taskId: string;
  files: HandoffFileEntry[];
  onOpenFolder: (taskId: string) => void;
}) {
  const { t, diagnostic } = useLanguage();
  const [preview, setPreview] = useState<HandoffFilePreview | null>(null);
  const [loadingPath, setLoadingPath] = useState<string | null>(null);

  useEffect(() => {
    setPreview(null);
    setLoadingPath(null);
  }, [taskId]);

  const openPreview = async (relPath: string) => {
    if (!isTauri()) return;
    setLoadingPath(relPath);
    try {
      const data = await invoke<HandoffFilePreview>("read_task_handoff_preview", {
        taskId,
        relPath,
      });
      setPreview(data);
    } catch (err) {
      toast.error(diagnostic(err instanceof Error ? err.message : String(err)));
    } finally {
      setLoadingPath(null);
    }
  };

  if (files.length === 0) {
    return null;
  }

  return (
    <>
      <details className="group min-w-0 rounded-[10px] border border-border/80 bg-card/40 px-3 py-2">
        <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-xs font-medium text-muted-foreground select-none hover:text-foreground">
          <span className="inline-flex items-center gap-1.5">
            <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
            {t("交接文件")}
          </span>
          {files.length > 0 ? (
            <span className="text-[11px] tabular-nums opacity-75">{files.length}</span>
          ) : null}
        </summary>
        <div className="mt-2 flex flex-col gap-2 border-t border-border/60 pt-2">
          {files.length === 0 ? (
            <span className="text-caption text-muted-foreground">
              {t("报告、截图、日志等非代码交付件会自动存放在此任务的独立交接目录中，不污染代码仓库。")}
            </span>
          ) : (
            <div className="flex flex-col gap-1">
              {files.map((file) => (
                <button
                  key={file.rel_path}
                  type="button"
                  disabled={loadingPath === file.rel_path}
                  onClick={() => void openPreview(file.rel_path)}
                  className="group/file flex w-full cursor-pointer items-center justify-between gap-2 rounded bg-muted/40 px-2.5 py-1.5 text-left text-xs transition-colors hover:bg-muted/70"
                >
                  <span className="inline-flex min-w-0 flex-1 items-center gap-1.5">
                    {isImagePath(file.rel_path) ? (
                      <ImageIcon className="size-3.5 shrink-0 text-muted-foreground" />
                    ) : (
                      <FileText className="size-3.5 shrink-0 text-muted-foreground" />
                    )}
                    <code className="truncate font-mono text-foreground">{file.rel_path}</code>
                  </span>
                  <span className="inline-flex shrink-0 items-center gap-2 text-muted-foreground">
                    <span className="tabular-nums">{formatBytes(file.size_bytes)}</span>
                    <Eye className="size-3.5 opacity-60 transition-opacity group-hover/file:opacity-100" />
                  </span>
                </button>
              ))}
            </div>
          )}
          <Button
            size="sm"
            variant="outline"
            className="h-7 w-fit px-2 text-xs"
            onClick={() => onOpenFolder(taskId)}
          >
            <FolderOpen data-icon="inline-start" />
            {t("打开交接文件夹")}
          </Button>
        </div>
      </details>

      <Dialog open={preview !== null} onOpenChange={(open) => { if (!open) setPreview(null); }}>
        <DialogContent className="flex max-h-[86vh] max-w-3xl flex-col rounded-xl">
          <DialogHeader>
            <DialogTitle className="font-mono text-sm break-all">{preview?.rel_path}</DialogTitle>
            <DialogDescription className="text-xs">
              {preview ? `${formatBytes(preview.size_bytes)} · ${preview.mime}` : ""}
            </DialogDescription>
          </DialogHeader>
          {preview ? (
            <div className="min-h-0 flex-1 overflow-auto rounded-md border bg-muted/25 p-3">
              {preview.kind === "image" && preview.data_url ? (
                <div className="flex justify-center">
                  <img
                    src={preview.data_url}
                    alt={preview.rel_path}
                    className="max-h-[60vh] rounded object-contain"
                  />
                </div>
              ) : preview.kind === "markdown" && preview.text !== undefined && preview.text !== null ? (
                <MarkdownView content={preview.text} />
              ) : preview.kind === "text" && preview.text !== undefined && preview.text !== null ? (
                <pre className="whitespace-pre-wrap break-words font-mono text-xs text-foreground">
                  {preview.text}
                </pre>
              ) : (
                <p className="text-caption text-muted-foreground">
                  {preview.truncated
                    ? t("文件体积超出内联预览上限，请点击「打开交接文件夹」使用本机应用查看。")
                    : t("二进制文件不支持直接文本预览，请点击「打开交接文件夹」查看。")}
                </p>
              )}
              {preview.truncated && (preview.kind === "markdown" || preview.kind === "text") ? (
                <p className="mt-2 border-t pt-2 text-[11px] text-muted-foreground">
                  {t("内容较长，仅展示前 256 KiB 预览。")}
                </p>
              ) : null}
            </div>
          ) : null}
          {preview && (preview.kind === "binary" || preview.truncated) ? (
            <DialogFooter>
              <Button size="sm" variant="outline" onClick={() => onOpenFolder(taskId)}>
                <FolderOpen data-icon="inline-start" />
                {t("打开交接文件夹")}
              </Button>
            </DialogFooter>
          ) : null}
        </DialogContent>
      </Dialog>
    </>
  );
}
