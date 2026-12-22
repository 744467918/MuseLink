import type { AgentBrandKey } from "@/components/tasks/brand-logos";
import type { LocalCliTool } from "@/lib/use-bridge";

export interface CliToolMeta {
  tool: LocalCliTool;
  label: string;
  brand: AgentBrandKey;
  pickerKind: string;
  windowsPlaceholder: string;
  unixPlaceholder: string;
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

export function cliToolMeta(tool: LocalCliTool): CliToolMeta {
  return CLI_TOOL_META_MAP[tool] ?? CLI_TOOL_META_MAP.claude;
}
