import type { AgentBrandKey } from "@/components/tasks/brand-logos";
import type { LocalCliTool, TargetWorker } from "@/lib/use-bridge";

export interface CliToolMeta {
  tool: LocalCliTool;
  label: string;
  brand: AgentBrandKey;
  pickerKind: string;
  windowsPlaceholder: string;
  unixPlaceholder: string;
}

export interface TargetWorkerMeta {
  worker: TargetWorker;
  label: string;
  brand: AgentBrandKey;
  managed: boolean;
}

const CLI_TOOL_META_MAP: Record<LocalCliTool, CliToolMeta> = {
  claude: {
    tool: "claude",
    label: "Claude Code",
    brand: "claude",
    pickerKind: "cli_claude",
    windowsPlaceholder: "C:\\Users\\you\\.local\\bin\\claude.exe",
    unixPlaceholder: "/usr/local/bin/claude",
  },
  codex: {
    tool: "codex",
    label: "Codex",
    brand: "openai",
    pickerKind: "cli_codex",
    windowsPlaceholder: "D:\\CodexPortable\\app\\resources\\codex.exe",
    unixPlaceholder: "/usr/local/bin/codex",
  },
  antigravity: {
    tool: "antigravity",
    label: "Antigravity",
    brand: "antigravity",
    pickerKind: "cli_antigravity",
    windowsPlaceholder: "C:\\Users\\you\\AppData\\Local\\agy\\bin\\agy.exe",
    unixPlaceholder: "~/.local/bin/agy",
  },
};

const EXTERNAL_WORKER_META_MAP: Record<Exclude<TargetWorker, LocalCliTool>, TargetWorkerMeta> = {
  cursor: { worker: "cursor", label: "Cursor", brand: "cursor", managed: false },
  workbuddy: { worker: "workbuddy", label: "WorkBuddy", brand: "workbuddy", managed: false },
  codebuddy: { worker: "codebuddy", label: "CodeBuddy", brand: "codebuddy", managed: false },
  dsh: { worker: "dsh", label: "DeepSeek Harness", brand: "deepseek", managed: false },
  omp: { worker: "omp", label: "omp", brand: "omp", managed: false },
  opencode: { worker: "opencode", label: "OpenCode", brand: "opencode", managed: false },
  windsurf: { worker: "windsurf", label: "Windsurf", brand: "mcp", managed: false },
  cline: { worker: "cline", label: "Cline", brand: "cline", managed: false },
};

export function isManagedCliTool(worker: TargetWorker | null | undefined): worker is LocalCliTool {
  return worker === "claude" || worker === "codex" || worker === "antigravity";
}

export function cliToolMeta(tool: LocalCliTool): CliToolMeta {
  return CLI_TOOL_META_MAP[tool] ?? CLI_TOOL_META_MAP.claude;
}

export function targetWorkerMeta(worker: TargetWorker): TargetWorkerMeta {
  if (isManagedCliTool(worker)) {
    const meta = CLI_TOOL_META_MAP[worker];
    return { worker, label: meta.label, brand: meta.brand, managed: true };
  }
  return (
    EXTERNAL_WORKER_META_MAP[worker] ?? {
      worker,
      label: worker,
      brand: "mcp",
      managed: false,
    }
  );
}
