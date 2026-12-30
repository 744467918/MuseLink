// Browser-only fixture. Nothing reaches native IPC, a real service, or a user profile.
import { createRoot } from "react-dom/client";
import { useState } from "react";
import { flushSync } from "react-dom";
import Tasks from "@/pages/tasks";
import Connection from "@/pages/connection";
import SetupGuide from "@/components/setup-guide";
import ArchivedCollabDialog from "@/components/archived-collab-dialog";
import Connect from "@/components/local-mcp-card";
import Roots from "@/pages/roots";
import Logs from "@/pages/logs";
import Settings from "@/pages/settings";
import { ConfirmAction } from "@/components/feedback";
import { GrantAnnouncements, GrantTime } from "@/components/grant-time";
import ClearLogsDialog from "@/components/clear-logs-dialog";
import LogExportDialog, { parseLog, filterLogRows } from "@/components/log-export-dialog";
import { TooltipProvider } from "@/components/ui/tooltip";
import { LanguageProvider } from "@/lib/i18n";
import { useBridge } from "@/lib/use-bridge";
import "@/index.css";

const root = createRoot(document.getElementById("root"));
const listeners = {};
window.isTauri = true;
window.calls = [];
window.reads = [];
window.batches = { audit: [], runtime: [] };
window.pendingSnapshots = [];
window.__TAURI_INTERNALS__ = {
  metadata: { currentWindow: { label: "test" } },
  transformCallback: fn => fn,
  async invoke(command, args) {
    if (command === "plugin:event|listen") {
      listeners[args.event] = args.handler;
      return 1;
    }
    if (command === "plugin:window|is_visible") return true;
    if (command === "can_prune_audit") {
      if (window.deferCanPrune) return new Promise(resolve => { window.resolveCanPrune = resolve; });
      return !window.unreadableStore;
    }
    if (command === "list_agent_tasks") {
      window.listTaskCalls = (window.listTaskCalls ?? 0) + 1;
      window.lastListOptions = args;
      if (window.deferListTasks || state.deferLists) {
        return new Promise((resolve, reject) => {
          window.pendingListTasks = window.pendingListTasks ?? [];
          window.pendingListTasks.push((rows = state.taskRows, error) =>
            error ? reject(new Error(error)) : resolve(rows),
          );
        });
      }
      return state.taskRows;
    }
    if (command === "get_agent_task") {
      window.getTaskCalls = (window.getTaskCalls ?? 0) + 1;
      if (state.deferDetails) {
        return new Promise((resolve, reject) => {
          window.pendingDetails ??= [];
          window.pendingDetails.push({ resolve, reject });
        });
      }
      return (
        state.taskDetails?.[args.taskId] ??
        (state.taskRows ?? []).find((t) => t.task_id === args.taskId) ??
        null
      );
    }
    if (command === "cli_model_config") {
      if (state.cli_models) return state.cli_models;
      return {
        configured: { codex: { name: "local-profile", source: "user", alias: false, effort: "medium" } },
        recent: { codex: ["custom/model"] },
        available: { codex: ["gpt-6.3-astra"], claude: ["sonnet", "opus"] },
        model_labels: { antigravity: { "model-one": "Model One (High)" } },
        effort_options: {
          codex: { "gpt-6.3-astra": ["low", "high", "xhigh", "persistent"], "__default__": ["low", "medium", "high"] },
          claude: { "__default__": ["low", "medium", "high", "xhigh", "max"] },
          antigravity: { "__default__": ["none", "low", "medium", "high", "xhigh", "max"] },
        },
      };
    }
    if (command === "agy_models") {
      return [
        { id: "model-one", label: "Model One" },
        { id: "model-two", label: "Model Two" },
      ];
    }
    if (command === "check_legacy") return null;
    if (command === "get_snapshot") return new Promise(resolve => window.pendingSnapshots.push(resolve));
    if (command === "list_network_mounts") {
      if (state.mounts === null) throw new Error("unavailable");
      return state.mounts ?? [];
    }
    if (command === "open_network_finder") return;
    if (command === "list_local_disks") return ["drive-c", "drive-d"];
    if (command === "get_logs" || command === "read_export_logs") {
      window.reads.push({ command, args });
      const entries = await window.batches[args.kind];
      if (entries === "reject") throw new Error("read failed");
      if (!Array.isArray(entries)) return entries;
      return { entries, last_seq: entries.at(-1)?.seq ?? 0, gap: false, error: null };
    }
    if (command === "open_log_history") {
      if (window.rejectOpenHistory) throw new Error(window.rejectOpenHistory);
      const summary = { errors: {}, truncated: [], owners: {} };
      window.archive = [];
      for (const kind of ["audit", "runtime"]) {
        const batch = await window.batches[kind];
        if (batch === "reject" || batch.error) summary.errors[kind] = "read failed";
        if (batch.truncated) summary.truncated.push(kind);
        for (const row of Array.isArray(batch) ? batch : batch.entries ?? []) {
          const parsed = parseLog(row);
          window.archive.push(parsed);
          const obj = parsed.object;
          if (obj?.token_id) summary.owners["id:" + obj.token_id] = obj.token_name;
        }
      }
      return summary;
    }
    if (command === "close_log_history") return;
    if (command === "get_local_mcp_config") {
      return state.local_mcp_config ?? {
        enabled: true,
        running: true,
        port: 18796,
        endpoint: "http://127.0.0.1:18796/mcp",
        token: "mcp_fake_token",
        token_hint: "mcp_...fake",
        default_workspace_mode: "managed_worktree",
      };
    }
    if (command === "pick_executable") {
      window.calls.push({ command, args });
      return window.pickedExecutable ?? "C:\\Tools\\arke-wrapper.exe";
    }
    if (command === "test_external_search") {
      window.calls.push({ command, args });
      return window.testSearchResponse ?? {
        ok: true,
        duration_ms: 42,
        raw_count: 5,
        matched_count: 2,
        complete: true,
        sample_paths: ["work/alpha.txt", "work/beta.txt"],
        error: null,
      };
    }
    if (command === "preview_log_history") {
      const f = args.filter;
      const matches = filterLogRows(window.archive, f.scope, f.query, "all", f.result, Date.now(), f.token);
      return { count: matches.length, unsaved: matches.some(r => !r.record.persisted) };
    }
    if (command === "export_logs") {
      if (args.filter && !args.filter.query && window.archive.reduce((n, r) => n + r.record.text.length, 0) > 32 * 1024 * 1024) throw "EXPORT_TOO_LARGE";
      window.calls.push({ command, args });
      if (window.failSave) throw new Error("Disk full");
      return null;
    }
    if (command === "set_health_poll_interval") {
      window.calls.push({ command, args });
      const nextDesktop = { ...(state.desktop ?? {}), health_poll_interval_sec: args.intervalSec };
      window.renderQA({ desktop: nextDesktop });
      return args.intervalSec;
    }
    if (command === "set_custom_mcp_worker_exposed") {
      window.calls.push({ command, args });
      const nextTasks = {
        ...(state.agent_tasks ?? {}),
        discovered_mcp_clients: (state.agent_tasks?.discovered_mcp_clients ?? []).map((item) =>
          item.slug === args.slug ? { ...item, exposed_to_muse: args.exposed } : item,
        ),
      };
      window.renderQA({ agent_tasks: nextTasks });
      return args.exposed ? [args.slug] : [];
    }
    if (command === "save_enqueue_hooks_config") {
      window.calls.push({ command, args });
      const saved = {
        enabled: Boolean(args.config.enabled),
        rules: (args.config.rules ?? []).map((rule, idx) => ({
          ...rule,
          id: rule.id || `ehk_qa_${idx + 1}`,
        })),
      };
      const nextSnap = {
        config: saved,
        recent_runs: state.enqueue_hooks?.recent_runs ?? [],
      };
      window.renderQA({ enqueue_hooks: nextSnap });
      return nextSnap;
    }
    if (command === "test_enqueue_hook") {
      window.calls.push({ command, args });
      const runView = {
        rule_id: args.ruleId,
        rule_label: "Local queue",
        task_id: "tsk_test",
        event: "hook_test",
        status: "ok",
        duration_ms: 12,
        triggered_at: "2026-12-28T00:00:00Z",
      };
      const nextSnap = {
        config: state.enqueue_hooks?.config ?? { enabled: true, rules: [] },
        recent_runs: [runView, ...(state.enqueue_hooks?.recent_runs ?? [])],
      };
      window.renderQA({ enqueue_hooks: nextSnap });
      return runView;
    }
    throw new Error(command);
  },
};
window.emitClear = () => listeners["bridge-log-gap"]({ payload: "cleared" });
window.emitLog = payload => listeners["bridge-log"]({ payload });
window.emitTasksChanged = (seq = 1) => listeners["agent-tasks-changed"]?.({ payload: seq });

const state = {
  view: "roots", open: true, tokens: [], timed_grants: [],
  file_access: { mode: "folders", roots: { one: "/qa/one", two: "/qa/two" },
    search: "folders", read: "folders", write: "folders" },
};
window.renderQA = (patch) => {
  Object.assign(state, patch);
  const bridge = {
    snapshot: {
      profile: "development", platform: "macos", everything_bundled: false,
      dependencies: { tailscale: true, cloudflared: true },
      status: { state: "connected", effective_https_port: 443 },
      desktop: { exec_enabled: true, search_backend: { mode: "auto", external: { executable: "", args: [], fallback_to_built_in: true } } },
      token_store_state: "loaded", agent_enabled: true, exec_available: true, exec_enabled: true, exec_supported: true,
      index_status: { state: "ready", bytes: 1024 }, home: "/qa/home", log_bytes: 0,
      enqueue_hooks: { config: { enabled: false, rules: [] }, recent_runs: [] },
      exec_sessions: [], ...state, agent_tokens: state.tokens,
    },
    windowVisible: true,
    tailscalePreflight: null,
    async refresh() {},
    async checkTailscalePreflight() {},
    async run(_, command, args) {
      window.calls.push({ command, args });
      if (state.commandErrors?.[command]) {
        return { ok: false, error: state.commandErrors[command] };
      }
      if (command === "resolve_network_folder") return args.path.startsWith("/Volumes/")
        ? { ok: true, data: args.path } : { ok: false, error: "invalid mount" };
      if (command === "pick_directory") return { ok: true, data: state.path ?? null };
      if (command === "save_file_access") {
        if (state.fail) return { ok: false, error: "save failed" };
        window.renderQA({ file_access: args.policy });
      }
      if (command === "create_agent_token") {
        return { ok: true, data: { token: { ...args.draft, id: "qa", token_hint: "qa" }, secret: "fixture" } };
      }
      if (command === "update_agent_token") {
        const tokens = state.tokens.map(token => token.id === args.id ? { ...token, ...args.update } : token);
        window.renderQA({ tokens });
        return { ok: true, data: tokens.find(token => token.id === args.id) };
      }
      if (command === "set_cli_models") {
        const models = { ...state.desktop.agent_task_cli_models };
        const efforts = { ...state.desktop.agent_task_cli_efforts };
        for (const [tool, name] of Object.entries(args.changes ?? {})) {
          if (name) models[tool] = name;
          else delete models[tool];
        }
        for (const [tool, level] of Object.entries(args.effortChanges ?? {})) {
          if (level) efforts[tool] = level;
          else delete efforts[tool];
        }
        window.renderQA({
          desktop: {
            ...state.desktop,
            agent_task_cli_models: models,
            agent_task_cli_efforts: efforts,
          },
        });
      }
      if (command === "save_search_backend") {
        if (state.failSearchBackend) return { ok: false, error: "invalid executable" };
        const nextDesktop = { ...(bridge.snapshot.desktop ?? {}), search_backend: args.settings };
        window.renderQA({ desktop: nextDesktop });
        return { ok: true, data: args.settings };
      }
      if (command === "set_health_poll_interval") {
        const nextDesktop = { ...(bridge.snapshot.desktop ?? {}), health_poll_interval_sec: args.intervalSec };
        window.renderQA({ desktop: nextDesktop });
        return { ok: true, data: args.intervalSec };
      }
      if (command === "set_custom_mcp_worker_exposed") {
        const nextTasks = {
          ...(state.agent_tasks ?? {}),
          discovered_mcp_clients: (state.agent_tasks?.discovered_mcp_clients ?? []).map((item) =>
            item.slug === args.slug ? { ...item, exposed_to_muse: args.exposed } : item,
          ),
        };
        window.renderQA({ agent_tasks: nextTasks });
        return { ok: true, data: args.exposed ? [args.slug] : [] };
      }
      if (command === "run_tailscale_mesh_audit") {
        return {
          ok: true,
          data: state.mesh_audit_report ?? {
            platform: "windows",
            checked_at: "2026-12-28T00:00:00Z",
            severity: "warning",
            tailscale_installed: true,
            tailscale_running: true,
            exposure_mode: "tailscale_serve",
            peer_count: 3,
            health_warnings: [],
            risky_ports: [
              { port: 445, service: "SMB", exposed_non_loopback: true, bind_summary: "0.0.0.0:445" },
            ],
            hints: [
              {
                title: "Restrict SMB",
                description: "Disable unneeded file sharing or block port 445.",
                command: "Get-NetFirewallRule -DisplayGroup '*File and Printer Sharing*'",
              },
            ],
          },
        };
      }
      if (command === "save_enqueue_hooks_config") {
        const saved = {
          enabled: Boolean(args.config.enabled),
          rules: (args.config.rules ?? []).map((rule, idx) => ({
            ...rule,
            id: rule.id || `ehk_qa_${idx + 1}`,
          })),
        };
        const nextSnap = {
          config: saved,
          recent_runs: state.enqueue_hooks?.recent_runs ?? [],
        };
        window.renderQA({ enqueue_hooks: nextSnap });
        return { ok: true, data: nextSnap };
      }
      if (command === "test_enqueue_hook") {
        const runView = {
          rule_id: args.ruleId,
          rule_label: "Local queue",
          task_id: "tsk_test",
          event: "hook_test",
          status: "ok",
          duration_ms: 12,
          triggered_at: "2026-12-28T00:00:00Z",
        };
        const nextSnap = {
          config: state.enqueue_hooks?.config ?? { enabled: true, rules: [] },
          recent_runs: [runView, ...(state.enqueue_hooks?.recent_runs ?? [])],
        };
        window.renderQA({ enqueue_hooks: nextSnap });
        return { ok: true, data: runView };
      }
      if (command === "clear_logs") {
        return { ok: true, data: { removed: state.clearRemoved ?? 2 } };
      }
      if (command === "batch_accept_agent_tasks") {
        if (Array.isArray(state.batchAcceptOutcomes) && state.batchAcceptOutcomes.length > 0) {
          const step = state.batchAcceptOutcomes.shift();
          if (step.defer) {
            return new Promise((resolve, reject) => {
              window.pendingBatchAccept ??= [];
              window.pendingBatchAccept.push({ resolve, reject });
            });
          }
          if (step.throwError) throw new Error(step.throwError);
          if (step.ok === false) return { ok: false, error: step.error ?? "batch failed" };
          return { ok: true, data: step.data };
        }
        return {
          ok: true,
          data: state.batchAcceptOutcome ?? {
            accepted_ids: args.items.map((item) => item.task_id),
            skipped: [],
          },
        };
      }
      if (command === "decide_agent_task_approval") {
        return {
          ok: true,
          data: {
            task_id: args.taskId,
            status: args.approve ? "queued" : "denied",
            last_change_seq: 99,
            terminal_reason: args.approve ? null : "denied by user",
            updated_at: "2026-12-24T10:00:00Z",
          },
        };
      }
      return { ok: true, data: { revoked_grants: 1, skipped_grants: 0, aborted_jobs: 0, cleared_sessions: 0 } };
    },
  };
  flushSync(() => root.render(
    <LanguageProvider language={state.language ?? "zh-CN"}>
      <TooltipProvider>
        {state.view === "connect" ? (
          <div className="mx-auto max-w-3xl">
            <Connect bridge={bridge} snapshot={bridge.snapshot} confirm={() => {}} />
          </div>
        ) : state.view === "setup-guide" ? (
          <SetupGuide
            snapshot={bridge.snapshot} bridge={bridge} deviceName={{ saved: "QA" }}
            storageKey="qa" page="connection" expanded suspended={false} activation={1}
            onExpand={() => {}} onCollapse={() => {}} onDismiss={() => {}} onNavigate={() => {}}
            onHeightChange={() => {}} onProgressChange={() => {}} onTestPublicConnection={() => {}}
            confirm={value => value.execute()}
          />
        ) : state.view === "connection" ? (
          <Connection
            bridge={bridge}
            deviceName={{
              value: "QA-PC",
              draft: "QA-PC",
              saved: "QA-PC",
              dirty: false,
              saving: false,
              setDraft: () => {},
              save: async () => true,
              reset: () => {},
            }}
            confirm={() => {}}
            guideVisible={false}
            guiding={state.guiding ?? true}
            guideCanContinue={false}
            onDirtyChange={() => {}}
            onStartGuide={() => {}}
            onCollapseGuide={() => {}}
          />
        ) : state.view === "page" ? (
          <TasksTest bridge={bridge} />
        ) : state.view === "timer" ? (
          <>
            <GrantAnnouncements snapshot={bridge.snapshot} />
            {state.timed_grants.map(grant => <GrantTime key={grant.grant_id} snapshot={bridge.snapshot} expires={grant.expires_at_ms} />)}
          </>
        ) : state.view === "bridge" ? <BridgeTest /> : state.view === "logs" ? (
          <>
            <Logs
              selected
              bridge={bridge}
              onOpenClearLogs={() => window.renderQA({ clearOpen: true, clearDefaultScope: "deleted_muses" })}
            />
            <ClearLogsDialog
              open={Boolean(state.clearOpen)}
              onOpenChange={clearOpen => window.renderQA({ clearOpen })}
              bridge={bridge}
              defaultScope={state.clearDefaultScope ?? "all"}
            />
          </>
        ) : state.view === "settings" ? (
          <SettingsTest bridge={bridge} />
        ) :
          state.view === "export" ? <LogExportDialog open={state.open} bridge={bridge}
            onOpenChange={open => window.renderQA({ open })} initialTokenFilter={state.filter} /> :
            <Roots bridge={bridge} />}
      </TooltipProvider>
    </LanguageProvider>,
  ));
};

function TasksTest({ bridge }) {
  const [confirmation, setConfirmation] = useState(null);
  return (
    <>
      <div className="flex h-screen">
        {state.archiveView ? (
          <ArchivedCollabDialog open={state.open} onOpenChange={() => {}} bridge={bridge} confirm={setConfirmation} />
        ) : (
          <Tasks
            bridge={bridge}
            confirm={setConfirmation}
            focusTaskRequest={state.focusRequest}
            onConsumeFocusTask={() => {
              window.consumedFocus = (window.consumedFocus ?? 0) + 1;
              window.renderQA({ focusRequest: null });
            }}
          />
        )}
      </div>
      <ConfirmAction
        value={confirmation}
        close={() => setConfirmation(null)}
        busy={!!bridge.busy}
        error={bridge.error}
        restoreFocus={() => {}}
      />
    </>
  );
}

function SettingsTest({ bridge }) {
  const [confirmation, setConfirmation] = useState(null);
  return (
    <>
      <Settings bridge={bridge} confirm={setConfirmation} onManageTokens={() => {}} />
      <ConfirmAction
        value={confirmation}
        close={() => setConfirmation(null)}
        busy={!!bridge.busy}
        error={bridge.error}
        restoreFocus={() => {}}
      />
    </>
  );
}

function BridgeTest() {
  const { snapshot, refresh } = useBridge();
  window.refreshState = () => { void refresh(); };
  window.snapshotEvent = payload => listeners["bridge-snapshot"]({ payload });
  return <output id="bridge">{JSON.stringify(snapshot)}</output>;
}
