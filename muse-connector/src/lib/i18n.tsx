import { createContext, useCallback, useContext, useEffect, type Context, type ReactNode } from "react";
import { english, japanese, korean } from "@/lib/messages";

export type Language = "zh-CN" | "en" | "ja" | "ko";
type Message = keyof typeof english;
export type Translate = (message: Message, ...values: (string | number)[]) => string;

export function detectBrowserLanguage(): Language {
  if (typeof navigator === "undefined") return "en";
  const candidates = navigator.languages?.length ? navigator.languages : navigator.language ? [navigator.language] : [];
  for (const raw of candidates) {
    const primary = raw.trim().split(/[.@]/)[0]?.split(/[-_]/)[0]?.toLowerCase();
    if (primary === "zh" || primary === "zho" || primary === "chi") return "zh-CN";
    if (primary === "ja" || primary === "jpn") return "ja";
    if (primary === "ko" || primary === "kor") return "ko";
    if (primary === "en" || primary === "eng" || primary === "c" || primary === "posix") return "en";
  }
  return "en";
}

// Persist Context identity across Vite HMR module reloads (e.g. when messages.ts updates)
// so already-mounted providers and hot-reloaded consumers never split across two contexts.
const LANGUAGE_CONTEXT_KEY = Symbol.for("muselink.languageContext");
type GlobalWithLanguageContext = typeof globalThis & {
  [LANGUAGE_CONTEXT_KEY]?: Context<Language>;
};
const LanguageContext: Context<Language> =
  (globalThis as GlobalWithLanguageContext)[LANGUAGE_CONTEXT_KEY] ??
  ((globalThis as GlobalWithLanguageContext)[LANGUAGE_CONTEXT_KEY] = createContext<Language>("en"));
const catalogs: Record<Exclude<Language, "zh-CN">, Record<Message, string>> = { en: english, ja: japanese, ko: korean };
const diagnosticPatterns = [
  [/^读取连接器状态失败：([\s\S]+)$/, "读取连接器状态失败：{0}"],
  [/^本地 API 正常，隧道不可用：([\s\S]+)$/, "本地 API 正常，隧道不可用：{0}"],
  [/^The local API is (?:healthy; the|running, but the) tunnel is unavailable:\s*([\s\S]+)$/, "本地 API 正常，隧道不可用：{0}"],
  [/^ローカル API は正常ですが、トンネルを利用できません:\s*([\s\S]+)$/, "本地 API 正常，隧道不可用：{0}"],
  [/^로컬 API는 정상이지만 터널을 사용할 수 없습니다:\s*([\s\S]+)$/, "本地 API 正常，隧道不可用：{0}"],
  [/^文件服务无法监听：([\s\S]+)$/, "文件服务无法监听：{0}"],
  [/^文件服务已停止，隧道清理失败：([\s\S]+)$/, "文件服务已停止，隧道清理失败：{0}"],
  [/^文件授权配置需要修复：([\s\S]+)$/, "文件授权配置需要修复：{0}"],
  [/^The file authorization configuration needs repair:\s*([\s\S]+)$/, "文件授权配置需要修复：{0}"],
  [/^ファイル認可設定の修復が必要です:\s*([\s\S]+)$/, "文件授权配置需要修复：{0}"],
  [/^파일 권한 구성을 복구해야 합니다:\s*([\s\S]+)$/, "文件授权配置需要修复：{0}"],
  [/^已跳过失效或无效的授权目录 ([^（]+)（([^）]+)）：([\s\S]+)；其余授权继续生效，请在「文件权限」页修复保存$/, "已跳过失效或无效的授权目录 {0}（{1}）：{2}；其余授权继续生效，请在「文件权限」页修复保存"],
  [/^Skipped stale or invalid authorized folder ([^ ]+) \(([^)]+)\):\s*([\s\S]+); remaining permissions stay active — repair and save on the File Access page$/, "已跳过失效或无效的授权目录 {0}（{1}）：{2}；其余授权继续生效，请在「文件权限」页修复保存"],
  [/^無効または利用できない許可フォルダー ([^（]+)（([^）]+)）をスキップしました:\s*([\s\S]+)。残りの権限は引き続き有効です。「ファイル権限」ページで修復して保存してください$/, "已跳过失效或无效的授权目录 {0}（{1}）：{2}；其余授权继续生效，请在「文件权限」页修复保存"],
  [/^만료되었거나 올바르지 않은 승인 폴더 ([^(]+)\(([^)]+)\)을\(를\) 건너뛰었습니다:\s*([\s\S]+)\. 나머지 권한은 계속 유지되며 '파일 권한' 페이지에서 복구 후 저장하세요$/, "已跳过失效或无效的授权目录 {0}（{1}）：{2}；其余授权继续生效，请在「文件权限」页修复保存"],
  [/^端口 (\d+) 被其他进程占用；本应用未取得服务归属$/, "端口 {0} 被其他进程占用；本应用未取得服务归属"],
  [/^检测到 HTTPS 端口 (\d+) 已配置 Tailscale Serve（仅内网），已拒绝自动开启公网 Funnel；如需仅 Tailnet 内网访问，请在连接页切换为 Tailscale Serve$/, "检测到 HTTPS 端口 {0} 已配置 Tailscale Serve（仅内网），已拒绝自动开启公网 Funnel；如需仅 Tailnet 内网访问，请在连接页切换为 Tailscale Serve"],
  [/^HTTPS 端口 (\d+) 当前已开启公网 Tailscale Funnel，已拒绝按仅内网模式接管；请先关闭 Funnel 或切换至 Tailscale Funnel 模式$/, "HTTPS 端口 {0} 当前已开启公网 Tailscale Funnel，已拒绝按仅内网模式接管；请先关闭 Funnel 或切换至 Tailscale Funnel 模式"],
  [/^检测到 HTTPS 端口 (\d+) 已配置 Tailscale Serve（仅内网）；如需仅 Tailnet 访问，请在连接页切换为 Tailscale Serve$/, "检测到 HTTPS 端口 {0} 已配置 Tailscale Serve（仅内网）；如需仅 Tailnet 访问，请在连接页切换为 Tailscale Serve"],
  [/^HTTPS 端口 (\d+) 当前已开启公网 Funnel，与仅 Tailnet 内网模式不符$/, "HTTPS 端口 {0} 当前已开启公网 Funnel，与仅 Tailnet 内网模式不符"],
  [/^HTTPS 端口 (\d+) 含其他应用的转发，已拒绝覆盖或撤销$/, "HTTPS 端口 {0} 含其他应用的转发，已拒绝覆盖或撤销"],
  [/^HTTPS 端口 (\d+) 路由结构未知，未改变转发$/, "HTTPS 端口 {0} 路由结构未知，未改变转发"],
  [/^HTTPS 端口 (\d+) 正被其他 TCP 转发使用$/, "HTTPS 端口 {0} 正被其他 TCP 转发使用"],
  [/^从 HTTPS 端口 (\d+) 起连续 10 个候选端口均被占用或结构冲突，无法自动重定位$/, "从 HTTPS 端口 {0} 起连续 10 个候选端口均被占用或结构冲突，无法自动重定位"],
  [/^Tailscale 配置结构未知（顶层键：([\s\S]+)），未改变转发$/, "Tailscale 配置结构未知（顶层键：{0}），未改变转发"],
  [/^Tailnet 尚未启用 Funnel，请先在浏览器打开链接完成授权后重试：([\s\S]+)$/, "Tailnet 尚未启用 Funnel，请先在浏览器打开链接完成授权后重试：{0}"],
  [/^Tailnet 尚未启用 Serve，请先在浏览器打开链接完成授权后重试：([\s\S]+)$/, "Tailnet 尚未启用 Serve，请先在浏览器打开链接完成授权后重试：{0}"],
  [/^([\s\S]+)。请确认 Tailscale 管理台 Access controls 已开启 Funnel，并检查本机代理\/VPN 是否已将 Tailscale 进程与域名设为直连$/, "{0}。请确认 Tailscale 管理台 Access controls 已开启 Funnel，并检查本机代理/VPN 是否已将 Tailscale 进程与域名设为直连"],
  [/^(命令超时（[^）]+），子进程已取消)（输出：([\s\S]+)）$/, "{0}（输出：{1}）"],
  [/^命令超时（([^）]+)，等待 (\d+) 秒），子进程已取消$/, "命令超时（{0}，等待 {1} 秒），子进程已取消"],
  [/^命令超时（等待 (\d+) 秒），子进程已取消$/, "命令超时（等待 {0} 秒），子进程已取消"],
  [/^切换失败：([\s\S]+)；原连接已恢复$/, "切换失败：{0}；原连接已恢复"],
  [/^切换失败：([\s\S]+)；原连接恢复失败，请检查运行日志$/, "切换失败：{0}；原连接恢复失败，请检查运行日志"],
  [/^worktree has uncommitted changes; commit them in the worktree before merging$/, "隔离副本内尚有未提交改动，请先在副本目录提交后再合并"],
  [/^primary repository has uncommitted changes; commit or stash them before merging$/, "主项目仓库尚有未提交改动，请先 commit 或 stash 后再合并"],
  [/^managed worktree has already been cleaned up$/, "隔离副本已被清理，无法合并"],
  [/^git merge failed and was aborted:\s*([\s\S]+)$/, "Git 合并冲突或失败，已自动回滚：{0}"],
  [/^upstream dependency ([^ ]+) failed or unavailable$/, "上游前置任务 {0} 异常终止或不可用"],
  [/^upstream dependency failed or unavailable$/, "上游前置任务异常终止或不可用"],
  [/^interrupted while preparing workspace$/, "准备工作区时应用中断"],
  [/^host or MuseLink restarted while task was active; worker session may be disconnected$/, "任务执行期间应用或电脑重启，原 Agent 会话可能已断开"],
  [/^awaiting local or remote approval$/, "等待本机或远程确认"],
  [/^approved for delivery to Muse$/, "已同意发送给 Muse"],
  [/^released to local MCP inbox$/, "已放行至本机 Agent 任务队列"],
  [/^denied by user$/, "已被用户拒绝"],
  [/^task state or assignee changed; review the latest status and confirm again$/, "任务状态或执行者已变化，请核对最新状态后再确认"],
  [/^task escalated to user; requires manual desktop confirmation to resume$/, "此任务已转人工介入，请在桌面端手动确认后恢复"],
  [/^handoff counter reached maximum limit; create a follow-up task instead$/, "交接次数已达上限，请新建后续任务继续"],
] as const satisfies readonly (readonly [RegExp, Message])[];

export function LanguageProvider({ language, children }: { language: Language; children: ReactNode }) {
  useEffect(() => {
    document.documentElement.lang = language;
    document.title = language === "zh-CN" ? "MuseLink" : catalogs[language]["MuseLink"];
  }, [language]);

  return <LanguageContext.Provider value={language}>{children}</LanguageContext.Provider>;
}

let reverseDiagnosticLookup: Map<string, Message> | null = null;
function canonicalDiagnosticKey(message: string): Message | null {
  if (Object.prototype.hasOwnProperty.call(english, message)) return message as Message;
  if (!reverseDiagnosticLookup) {
    reverseDiagnosticLookup = new Map();
    for (const catalog of [english, japanese, korean]) {
      for (const [zh, translated] of Object.entries(catalog)) {
        if (!reverseDiagnosticLookup.has(translated)) {
          reverseDiagnosticLookup.set(translated, zh as Message);
        }
      }
    }
  }
  return reverseDiagnosticLookup.get(message) ?? null;
}

export function useLanguage() {
  const language = useContext(LanguageContext);
  const t = useCallback<Translate>((message, ...values) => {
    const pattern = language === "zh-CN" ? message : (catalogs[language][message] ?? message);
    return values.length ? pattern.replace(/\{(\d+)\}/g, (placeholder, index) => String(values[Number(index)] ?? placeholder)) : pattern;
  }, [language]);

  const diagnostic = useCallback(function formatDiagnostic(message: string): string {
    const canonical = canonicalDiagnosticKey(message);
    if (canonical) return t(canonical);
    for (const [pattern, key] of diagnosticPatterns) {
      const match = pattern.exec(message);
      if (match) return t(key, ...match.slice(1).map(formatDiagnostic));
    }
    return message;
  }, [t]);

  return { language, t, diagnostic };
}
