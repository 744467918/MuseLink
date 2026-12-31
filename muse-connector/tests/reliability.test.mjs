// Run with pnpm -C muse-connector test:reliability (or node --test muse-connector/tests/reliability.test.mjs).
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { test, before, after } from "node:test";
import { fileURLToPath } from "node:url";
import { build } from "vite";
import { chromium } from "playwright-core";

const projectDir = resolve(dirname(fileURLToPath(import.meta.url)), "..");
let browser;
const assets = new Map();
const tokens = ["A", "B", "C"].map(id => ({
  id, note: id, display_name: id, enabled: true, effective_exec: true, token_hint: "test-" + id, grant_version: "v1-" + id,
}));
const grant = id => ({ token_id: id, token_label: id, grant_id: "grant-" + id, tier: "sandbox",
  expires_at_ms: Date.now() + 600000, running_jobs: 0, active_sessions: 0 });
const log = (seq, id = "A", code = 403, path = "needle") => ({ kind: "audit", seq, persisted: true,
  text: JSON.stringify({ ts: new Date().toISOString(), endpoint: "/agent/v1/read", path, code,
    token_id: id, token_name: "A" }) });

before(async () => {
  const { output } = await build({
    root: projectDir,
    logLevel: "error",
    build: { write: false, rollupOptions: { input: resolve(projectDir, "tests/reliability.jsx") } },
  });
  for (const asset of output) {
    assets.set("/" + asset.fileName, asset.type === "chunk" ? asset.code : asset.source);
  }
  const entry = output.find(a => a.isEntry).fileName;
  const css = output.find(a => a.fileName.endsWith(".css")).fileName;
  assets.set("/approval/icon.png", await readFile(resolve(projectDir, "src-tauri/icons/128x128.png")));
  assets.set("/", '<link rel="stylesheet" href="/' + css + '"><div id="root"></div><script type="module" src="/' + entry + '"></script>');
  for (const file of ["index.html", "app.js", "app.css"]) {
    assets.set("/approval/" + file, await readFile(resolve(projectDir, "src-tauri/src/core/remote_approval_assets/" + file)));
  }
  browser = await chromium.launch(process.env.CHROME_PATH ? { executablePath: process.env.CHROME_PATH } : { channel: "chrome" });
});
after(async () => browser?.close());

async function setup(t, remote = false, patch = {}) {
  const page = await browser.newPage({ locale: "zh-CN", viewport: { width: 720, height: 680 } });
  const errors = [];
  page.on("pageerror", e => errors.push(e.message));
  page.setDefaultTimeout(10000);
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  await page.route("**/*", route => {
    const path = new URL(route.request().url()).pathname;
    const body = assets.get(path);
    if (!body) return route.abort();
    const contentType = path.endsWith(".svg") ? "image/svg+xml" : path.endsWith(".png") ? "image/png" : path.endsWith(".css") ? "text/css" : path.endsWith(".js") ? "text/javascript" : "text/html";
    return route.fulfill({ contentType: contentType + "; charset=utf-8", body });
  });
  const state = { authenticated: true, csrf_token: "fake", seq: 10, exec_enabled: true,
    timed_grants: [], tokens, ...patch };
  if (remote) {
    await page.addInitScript(initial => {
      if (initial.language) localStorage.setItem("ml_approval_lang", initial.language);
      window.calls = [];
      window.fetch = async (path, options) => {
        if (path.includes("/poll?")) return new Promise(resolve => {
          window.poll = next => {
            delete window.poll;
            resolve(Response.json(next));
          };
        });
        if (options?.method === "POST") {
          calls.push({ command: path, args: JSON.parse(options.body) });
          return Response.json({ outcome: { revoked_grants: 1, skipped_grants: 0, aborted_jobs: 0, cleared_sessions: 0 } });
        }
        return Response.json(initial);
      };
    }, state);
  }
  await page.goto(remote ? "http://qa.invalid/approval/index.html" : "http://qa.invalid/");
  const update = async patch => {
    Object.assign(state, patch);
    if (remote) {
      await page.waitForFunction(() => !!window.poll);
      await page.evaluate(data => window.poll(data), state);
      await page.waitForFunction(() => !!window.poll);
    } else {
      await page.evaluate(data => window.renderQA(data), patch);
    }
  };
  if (!remote) await update(state);
  return { page, update, calls: () => page.evaluate(() => window.calls) };
}

for (const remote of [false, true]) {
  const surface = remote ? "remote" : "desktop";
  test(surface + " keeps empty selection through polls and token changes", async t => {
    const { page, update } = await setup(t, remote);
    const toggle = page.locator(remote ? "#timed-switch" : "#auto-exec-switch");
    await toggle.click();
    const selected = page.locator(remote ? '[name="tm-token-choice"]:checked' : '[name="timed-grant-token"]:checked');
    const ack = page.locator(remote ? "#tm-ack-checkbox" : '[role="dialog"] input[type=checkbox]:not([name])');
    await ack.check();
    await selected.click();
    for (const next of [tokens, tokens, tokens.slice(1, 2)]) {
      await update({ tokens: next });
      assert.equal(await selected.count(), 0);
      assert.equal(await ack.isChecked(), false);
    }
    await update({ tokens });
    const choices = page.locator(remote ? '[name="tm-token-choice"]' : '[name="timed-grant-token"]');
    for (const next of [[{ ...tokens[0], enabled: false }, ...tokens.slice(1)], tokens.slice(1)]) {
      await choices.first().click();
      await ack.check();
      await update({ tokens: next });
      assert.equal(await selected.count(), 0);
      assert.equal(await ack.isChecked(), false);
      await update({ tokens });
    }
    assert.equal(await selected.count(), 0);
  });

  test(surface + " requires one explicit choice when moving multiple grants to full", async t => {
    const { page, update } = await setup(t, remote);
    await page.locator(remote ? "#timed-switch" : "#auto-exec-switch").click();
    const choices = page.locator(remote ? '[name="tm-token-choice"]' : '[name="timed-grant-token"]');
    const selected = () => choices.evaluateAll(inputs => inputs.map(input => input.checked));
    const tier = full => remote ? page.locator(full ? "#tm-tier-full" : "#tm-tier-sandbox")
      : page.getByRole("button", { name: full ? "完全放行" : "沙箱内免审批", exact: true });
    assert.equal(await choices.first().evaluate(el => el.type), "checkbox");
    // Deselect A, then choose B before A. Neither click order nor list order should decide.
    for (const index of [0, 1, 0]) await choices.nth(index).click();
    assert.deepEqual(await selected(), [true, true, false]);
    await tier(true).click();
    assert.equal(await choices.first().evaluate(el => el.type), "radio");
    assert.deepEqual(await selected(), [false, false, false]);
    await update({ tokens: [...tokens].reverse() });
    assert.deepEqual(await selected(), [false, false, false]);
    await choices.first().click();
    await tier(false).click();
    await update({ tokens });
    await tier(true).click();
    assert.deepEqual(await selected(), [false, false, true]);
    await choices.first().click();
    assert.deepEqual(await selected(), [true, false, false]);
  });

  test(surface + " rejects invalid durations and resets long confirmations", async t => {
    const { page } = await setup(t, remote);
    await page.locator(remote ? "#timed-switch" : "#auto-exec-switch").click();
    const button = (id, name) => remote ? page.locator(id) : page.getByRole("button", { name, exact: true });
    const ack = page.locator(remote ? "#tm-ack-checkbox" : '[role="dialog"] input[type=checkbox]:not([name])');
    const confirm = remote ? page.locator("#tm-confirm-btn") : page.getByRole("dialog").getByRole("button", { name: /^确认/ });
    const long = page.locator(remote ? "#tm-long-confirm-input" : '[aria-labelledby="long-duration-label"]');
    for (const days of [false, true]) {
      await button(days ? "#tm-tier-sandbox" : "#tm-tier-full", days ? "沙箱内免审批" : "完全放行").click();
      await button(days ? "#tm-custom-days-btn" : "#tm-custom-btn", days ? "自定义天数" : "自定义小时").click();
      const input = page.getByRole("spinbutton", { name: /小时|天/ });
      for (const raw of ["", "0", "-1", "1.5", days ? "8" : "25"]) {
        await input.fill(raw);
        assert.equal(await input.inputValue(), raw);
        assert.equal(await input.getAttribute("aria-invalid"), "true");
        await ack.check();
        assert(await confirm.isDisabled());
      }
      for (const raw of days ? ["1", "2", "7"] : ["4", "5", "24"]) {
        await input.fill(raw);
        assert.equal(await input.getAttribute("aria-invalid"), "false");
        assert.equal(await ack.isChecked(), false);
        const required = Number(raw) > (days ? 1 : 4);
        assert.equal(await long.isVisible(), required);
        if (required) {
          assert.equal(await long.inputValue(), "");
          await long.fill(raw);
        }
        await ack.check();
      }
      await page.locator(remote ? '[name="tm-token-choice"]' : '[name="timed-grant-token"]').nth(1).click();
      assert.equal(await long.inputValue(), "");
      assert.equal(await ack.isChecked(), false);
    }
  });

  test(surface + " submits only confirmed valid inputs after refresh", async t => {
    const { page, update, calls } = await setup(t, remote, { run_id: "confirmed" });
    await page.locator(remote ? "#timed-switch" : "#auto-exec-switch").click();
    const ack = page.locator(remote ? "#tm-ack-checkbox" : '[role="dialog"] input[type=checkbox]:not([name])');
    const confirm = remote ? page.locator("#tm-confirm-btn") : page.getByRole("dialog").getByRole("button", { name: /^确认/ });
    await ack.check();
    await (remote ? page.locator("#tm-custom-btn") : page.getByText("自定义小时", { exact: true })).click();
    assert.equal(await ack.isChecked(), false);
    await page.getByRole("spinbutton", { name: /小时/ }).fill("1");
    await ack.check();
    await update({ tokens });
    assert(await ack.isChecked());
    await confirm.click();
    const [{ args }] = await calls();
    assert.deepEqual(remote ? args.token_ids : args.tokenIds, ["A"]);
    assert.deepEqual(args.expected, { run_id: "confirmed", targets: { A: { grant_version: "v1-A", grant_id: null } } });
    assert.equal(remote ? args.duration_sec : args.durationSec, 3600);
  });

  test(surface + " shows risk details without a toggle and keeps grant actions visible", async t => {
    const { page } = await setup(t, remote);
    await page.setViewportSize(remote ? { width: 390, height: 690 } : { width: 480, height: 400 });
    await page.locator(remote ? "#timed-switch" : "#auto-exec-switch").click();
    const confirm = remote ? page.locator("#tm-confirm-btn") : page.getByRole("dialog").getByRole("button", { name: "确认开启" });
    const body = page.locator(remote ? "#timed-modal-backdrop .modal-body" : '[data-slot="dialog-content"] > .overflow-y-auto');
    assert.equal(await body.locator("details").count(), 0);
    const subtitle = page.locator(remote ? "#tm-lead" : '[data-slot="dialog-description"]');
    const mutedColor = await subtitle.evaluate(el => getComputedStyle(el).color);
    await body.getByText("限定在写受限沙箱内").waitFor();
    await body.evaluate(el => { el.scrollTop = el.scrollHeight; });
    await page.getByText("网络请求与高危拦截").waitFor();
    const box = await confirm.boundingBox();
    const content = await body.boundingBox();
    assert(box.y >= content.y + content.height - 1);
    assert(box.y + box.height <= page.viewportSize().height);
    await (remote ? page.locator("#tm-tier-full") : page.getByRole("button", { name: "完全放行", exact: true })).click();
    await body.getByText("网络访问与本机数据读取").waitFor();
    assert.equal(await subtitle.evaluate(el => getComputedStyle(el).color), mutedColor);
    assert.equal(await body.locator("details").count(), 0);
  });

  for (const abortChoice of [true, false]) {
    test(surface + " revocation defaults to aborting running jobs and preserves choices across polls: " + abortChoice, async t => {
      const active = { ...grant("A"), running_jobs: 1, active_sessions: 1 };
      const { page, update, calls } = await setup(t, remote, { timed_grants: [active] });
      await page.locator(remote ? "#timed-switch" : "#auto-exec-switch").click();
      const modal = page.getByRole("dialog");
      const abort = modal.getByRole("checkbox", { name: /同时中止/ });
      const sessions = modal.getByRole("checkbox", { name: /同时清空/ });
      assert(await abort.isChecked());
      assert(!await sessions.isChecked());
      if (!abortChoice) {
        await abort.uncheck();
      }
      await sessions.check();
      // Live running_jobs changes must never silently reset user checkboxes.
      await update({ timed_grants: [{ ...active, running_jobs: 2 }] });
      assert.equal(await abort.isChecked(), abortChoice);
      assert(await sessions.isChecked());
      await (remote ? page.locator("#rm-confirm-btn") : modal.getByRole("button", { name: /^收回/ })).click();
      const [{ args }] = await calls();
      assert.equal(remote ? args.abort_running : args.abortRunning, abortChoice);
      assert.equal(remote ? args.clear_sessions : args.clearSessions, true);
      if (remote) await page.getByText("已收回 1 项授权", { exact: true }).waitFor();
    });
  }

  test(surface + " sends grant IDs for both single revoke and select all", async t => {
    const timed_grants = [grant("A"), grant("B")];
    const { page, calls } = await setup(t, remote, { timed_grants });
    const item = remote ? page.locator("#timed-list .btn-ghost").first()
      : page.getByRole("button", { name: "收回授权", exact: true }).first();
    await item.click();
    const first = (await calls())[0].args;
    assert.deepEqual(remote ? first.grant_ids : first.grantIds, ["grant-A"]);
    await page.locator(remote ? "#timed-switch" : "#auto-exec-switch").click();
    await (remote ? page.locator("#rm-confirm-btn") : page.getByRole("button", { name: "收回 2 项授权" })).click();
    const second = (await calls())[1].args;
    assert.deepEqual(remote ? second.grant_ids : second.grantIds, ["grant-A", "grant-B"]);
  });

  test(surface + " selection tracks grants across concurrent additions and renewals", async t => {
    const { page, update, calls } = await setup(t, remote, { timed_grants: [grant("A")] });
    await page.setViewportSize({ width: 480, height: 400 });
    await page.locator(remote ? "#timed-switch" : "#auto-exec-switch").click();
    const choices = page.locator(remote ? "#rm-grant-list input" : '[role="dialog"] input[type=checkbox]');
    await choices.first().waitFor();
    await update({ timed_grants: [grant("A"), grant("B")] });
    assert.equal(await choices.nth(1).isChecked(), false);
    await update({ timed_grants: [{ ...grant("A"), grant_id: "renewed" }] });
    assert.equal(await choices.first().isChecked(), false);
    await choices.first().click();
    await (remote ? page.locator("#rm-confirm-btn") : page.getByRole("button", { name: "收回 1 项授权" })).click();
    const [{ args }] = await calls();
    assert.deepEqual(remote ? args.grant_ids : args.grantIds, ["renewed"]);
  });
}

test("last folder, failed save, and replacement preserve the visible saved scope", async t => {
  const { page, calls, update } = await setup(t);
  const remove = name => page.getByRole("button", { name: "移除目录 " + name }).click();
  await update({ fail: true });
  await remove("two");
  await page.getByText("save failed").waitFor();
  assert.match(await page.getByRole("alert").first().innerText(), /one.*two/);
  await update({ fail: false });
  await remove("two");
  assert.deepEqual((await calls()).at(-1).args.policy.roots, { one: "/qa/one" });
  await remove("one");
  await page.getByText(/最后一个文件夹仍在共享/).waitFor();
  assert.equal((await calls()).length, 2);
  await page.locator("#add-directory").click(); // cancelled
  await page.getByText("/qa/one", { exact: true }).waitFor();
  await update({ path: "/qa/replacement" });
  await page.locator("#add-directory").click();
  await remove("one");
  assert.deepEqual((await calls()).at(-1).args.policy.roots, { replacement: "/qa/replacement" });
});

test("empty folder draft, cancelled picker and last disk do not narrow the displayed effective scope", async t => {
  const full = { mode: "full", roots: {}, disks: ["drive-c", "drive-d"],
    search: "all_local", read: "all_local", write: "all_local" };
  const { page, calls, update } = await setup(t, false, { file_access: full });
  await page.locator('input[value="folders"]').click();
  await page.locator("#add-directory").click();
  await page.getByText(/当前仍生效的范围.*C:.*D:/).waitFor();
  await page.getByText("恢复已保存设置").click();
  assert(await page.locator('input[value="full"]').isChecked());
  const disks = page.getByRole("button", { name: "选择磁盘" });
  const uncheck = async name => {
    await disks.click();
    await page.getByRole("menuitemcheckbox", { name }).click();
    await page.keyboard.press("Escape");
  };
  await uncheck("D:");
  assert.deepEqual((await calls()).at(-1).args.policy.disks, ["drive-c"]);
  await uncheck("C:");
  await page.getByText(/未更改磁盘授权/).waitFor();
  assert.equal((await calls()).length, 2);
  assert.equal(await disks.innerText(), "C:");
  await update({ fail: true, path: "/qa/project" });
  await page.locator('input[value="folders"]').click();
  await page.locator("#add-directory").click();
  await page.getByText(/当前仍生效的范围.*C:/).waitFor();
  await page.getByText("恢复已保存设置").click();
  assert.equal(await disks.innerText(), "C:");
});

test("failed sandbox probe disables effective controls and offers a recovery path", async t => {
  const { page, update, calls } = await setup(t, false, {
    exec_enabled: false, exec_available: false, sandbox_backend: "unsupported",
  });
  assert.equal(await page.locator("#exec-enabled-switch").getAttribute("aria-checked"), "true");
  assert(await page.locator("#exec-enabled-switch").isEnabled());
  await page.getByText("已暂停", { exact: true }).waitFor();
  await page.getByText("系统沙箱不可用，命令执行已暂停", { exact: true }).waitFor();
  await page.getByText(/Seatbelt/).waitFor();
  assert.equal(await page.locator("details").count(), 0);
  assert.equal(await page.getByText("取消自动恢复").count(), 0);
  await page.getByRole("button", { name: "重新检测" }).click();
  assert.deepEqual((await calls()).map(call => call.command), ["recheck_sandbox"]);
  await page.locator("#exec-enabled-switch").click();
  assert.deepEqual((await calls()).at(-1), { command: "set_exec_enabled", args: { enabled: false } });
  await update({ desktop: { exec_enabled: false } });
  assert.equal(await page.locator("#exec-enabled-switch").getAttribute("aria-checked"), "false");
  assert(await page.locator("#exec-enabled-switch").isDisabled());
  await page.getByText("沙箱不可用", { exact: true }).waitFor();
  await page.getByText("系统沙箱不可用", { exact: true }).waitFor();
  assert.equal(await page.locator("#auto-exec-switch").count(), 0);
  await update({ platform: "linux" });
  await page.getByText(/bubblewrap/).waitFor();
  await update({ sandbox_backend: "linux_landlock", exec_enabled: true, exec_available: true });
  assert(await page.locator("#auto-exec-switch").isEnabled());
});

async function choose(page, id, name) {
  await page.locator(id).click();
  await page.getByRole("option", { name, exact: true }).click();
}

async function exportFixture(t) {
  const fixture = await setup(t, false, { view: "export", open: false });
  const { page, update } = fixture;
  const show = async (audit, runtime = [], extra = {}) => {
    await update({ open: false });
    await page.evaluate(data => { window.batches = data; }, { audit, runtime });
    await update({ open: true, ...extra });
  };
  const notice = page.getByRole("dialog").getByRole("alert");
  const button = name => page.getByRole("button", { name, exact: true });
  return { ...fixture, notice, show, button };
}

test("read failure discards old results, retry reads disk and total failure cannot export", async t => {
  const { page, notice, show, button, calls } = await exportFixture(t);
  await show([log(1)]);
  await page.getByText(/匹配完成 · 共 1 条/).waitFor();
  await show("reject", "reject");
  await notice.getByText(/目前没有可导出的记录/).waitFor();
  assert.equal(await button("导出可用日志").count(), 0);
  await page.evaluate(rows => { window.batches = { audit: rows, runtime: [] }; }, [log(2)]);
  await notice.getByRole("button", { name: "重试", exact: true }).click();
  await page.getByText(/匹配完成 · 共 1 条/).waitFor();
  const reads = await page.evaluate(() => window.reads.slice(-2));
  assert(reads.every(r => r.command === "read_export_logs" && !r.args.history));
  assert.deepEqual(await calls(), []);
});

test("partial exports require consent and preserve source, query and memory-only entries", async t => {
  const { page, notice, show, button, calls } = await exportFixture(t);
  const unsaved = { ...log(1, "A", 403, "wanted"), persisted: false };
  await show({ error: "disk error", entries: [unsaved, log(2, "B")] }, "reject");
  await notice.getByText(/符合筛选条件的 2 条/).waitFor();
  assert(await button("导出 (2)").isDisabled());
  await choose(page, "#export-token", "A");
  await page.locator("#export-query").fill("wanted");
  await notice.getByText(/符合筛选条件的 1 条/).waitFor();
  assert(await button("导出 (1)").isDisabled());
  assert.deepEqual(await calls(), []);
  await button("导出可用日志").click();
  const [save] = await calls();
  assert.equal(save.command, "export_logs");
  assert.equal(save.args.redactPrivate, true);
  assert.equal(JSON.parse(save.args.content).path, "wanted");
  await show([unsaved], []);
  await notice.getByText("部分日志仅保存在内存中").waitFor();
});

test("unrelated category failure does not block export, and save failure supports retry", async t => {
  const { page, notice, show, button, calls } = await exportFixture(t);
  await show([log(1)], "reject");
  await notice.getByText(/未能读取/).waitFor();
  await choose(page, "#export-scope", "访问日志");
  await notice.waitFor({ state: "hidden" });
  await page.evaluate(() => { window.failSave = true; });
  await button("导出 (1)").click();
  await notice.getByText("日志未能保存").waitFor();
  await page.evaluate(() => { window.failSave = false; });
  await button("重新保存").click();
  await notice.waitFor({ state: "hidden" });
  assert.equal((await calls()).length, 2);
  await button("导出 (1)").waitFor();
});

test("late data is ignored and local history is opt-in, filterable and reversible", async t => {
  const { page, update, show, button, notice } = await exportFixture(t);
  await page.evaluate(() => {
    window.batches = { audit: new Promise(resolve => { window.late = resolve; }), runtime: [] };
  });
  await update({ open: true });
  await page.getByText("正在匹配日志…").waitFor();
  await show([]);
  await page.evaluate(old => window.late([old]), log(9));
  await page.getByText(/暂无符合条件的日志/).waitFor();
  assert(await button("导出 (0)").isDisabled());
  await show(Array.from({ length: 1001 }, (_, i) => log(i + 1, "A", 200, i ? "new" : "old")));
  await page.getByText(/匹配完成 · 共 1000 条日志/).waitFor();
  await button("导出 (1000)").waitFor();
  assert.equal(await notice.count(), 0);
  await page.locator("#export-history").click();
  await button("导出 (1001)").waitFor();
  await page.locator("#export-query").fill("old");
  await button("导出 (1)").waitFor();
  await page.locator("#export-history").click();
  await button("导出 (0)").waitFor();
  assert.equal(await page.locator("#export-query").inputValue(), "old");
  await show({ entries: [log(1)], truncated: true, error: null });
  await page.locator("#export-history").click();
  await notice.getByText(/部分可用/).waitFor();
  await page.getByText("部分历史记录缺失或已截断。").waitFor();
});

test("large history can be narrowed after the size notice without submitting oversized content", async t => {
  const { page, show, notice, button, calls } = await exportFixture(t);
  await show([], []);
  await page.evaluate(() => {
    window.batches.audit = Array.from({ length: 4200 }, (_, i) => ({
      kind: "audit", seq: i + 1, persisted: true,
      text: JSON.stringify({ code: 200, path: i ? "x".repeat(8192) : "only-this-entry" }),
    }));
  });
  await page.locator("#export-history").click();
  await button("导出 (4200)").click();
  await notice.getByText("导出文件过大").waitFor();
  assert.deepEqual(await calls(), []);
  await page.locator("#export-query").fill("only-this-entry");
  await notice.waitFor({ state: "hidden" });
  await page.getByRole("button", { name: /^CSV/ }).click();
  await button("导出 (1)").click();
  const [exported] = await calls();
  assert.equal(exported.args.format, "csv");
  assert.equal(exported.args.filter.query, "only-this-entry");
  assert.equal(exported.args.content, undefined);
});

test("missing Muse requires explicit reselection and legacy names cannot match IDs", async t => {
  const { page, update } = await setup(t, false, { view: "export", open: false, tokens: [] });
  await page.evaluate(logs => { window.batches.audit = logs; }, [log(1), log(2, "B"), log(3, null)]);
  await update({ open: true, filter: "id:gone" });
  await page.getByText("当前筛选的 Muse 已移除", { exact: true }).waitFor();
  assert.equal(await page.locator("#export-token").innerText(), "已移除的 Muse");
  assert(await page.getByRole("button", { name: "导出 (0)" }).isDisabled());
  await page.locator("#export-token").click();
  await page.getByText("已删除（历史记录）", { exact: true }).waitFor();
  await page.getByRole("option", { name: "A", exact: true }).click();
  await page.getByText(/共 1 条日志/).waitFor();
  await choose(page, "#export-token", "A · B");
  await page.getByText(/共 1 条日志/).waitFor();
  await update({ open: false });
  await update({ open: true, filter: "id:gone" });
  await page.getByRole("button", { name: "切换为全部 Muse", exact: true }).click();
  await page.getByText(/共 3 条日志/).waitFor();
});

test("deleted Muse filter guides to clear-logs dialog with deleted-Muse and all-logs scopes", async t => {
  const { page, calls } = await setup(t, false, {
    view: "logs",
    tokens: [{ id: "active-1", note: "Active", display_name: "Active", token_hint: "act1", enabled: true, effective_exec: true }],
  });
  await page.getByText(/访问日志和运行日志各取最近 1,000 条/).waitFor();
  await page.waitForFunction(() => window.reads.length >= 2);
  await page.evaluate(rows => rows.forEach(window.emitLog), [
    log(1, "active-1", 200, "alive"),
    log(2, "deleted-1", 200, "archived-entry"),
  ]);
  await page.locator("#log-token").click();
  await page.getByText("已删除（历史记录）", { exact: true }).waitFor();
  await page.getByRole("option", { name: "A", exact: true }).click();
  await page.getByText("该 Muse 令牌已删除", { exact: true }).waitFor();
  await page.getByRole("button", { name: "前往清除日志", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.waitFor();
  assert(await dialog.locator('input[value="deleted_muses"]').isChecked());
  await dialog.getByRole("button", { name: "清除日志", exact: true }).click();
  assert.deepEqual((await calls()).at(-1), { command: "clear_logs", args: { scope: "deleted_muses" } });
  await dialog.waitFor({ state: "hidden" });

  await page.getByRole("button", { name: "前往清除日志", exact: true }).click();
  await dialog.waitFor();
  await dialog.locator('input[value="all"]').click();
  await dialog.getByRole("button", { name: "清除日志", exact: true }).click();
  assert.deepEqual((await calls()).at(-1), { command: "clear_logs", args: { scope: "all" } });
});

test("paused counts use the current Muse, result, time and query filters", async t => {
  const { page } = await setup(t, false, { view: "logs" });
  await page.getByText(/访问日志和运行日志各取最近 1,000 条/).waitFor();
  await choose(page, "#log-token", "A");
  await choose(page, "#log-result", "错误与警告");
  await choose(page, "#log-time", "今天");
  await page.locator("#log-query").fill("needle");
  await page.getByRole("button", { name: "暂停同步" }).click();
  const old = log(6);
  old.text = JSON.stringify({ ...JSON.parse(old.text), ts: "2000-01-01T00:00:00Z" });
  await page.evaluate(rows => rows.forEach(window.emitLog), [
    log(1), log(2, "B"), log(3, null), log(4, "A", 200), log(5, "A", 403, "other"), old,
  ]);
  await page.getByRole("button", { name: "继续同步 (1)" }).waitFor();
  await page.getByRole("button", { name: "继续同步 (1)" }).click();
  assert.equal(await page.locator(".log-row").count(), 1);
});

for (const range of ["最近 5 分钟", "今天"]) {
  test("paused rows keep their time anchor across " + range, async t => {
    const { page } = await setup(t, false, { view: "logs" });
    await choose(page, "#log-time", range);
    const now = await page.evaluate(() => new Date(2026, 0, 15, 23, 59, 59).getTime());
    const at = (seq, offset, path) => {
      const row = log(seq, "A", 403, path);
      return { ...row, text: JSON.stringify({ ...JSON.parse(row.text), ts: new Date(now + offset).toISOString() }) };
    };
    await page.clock.setFixedTime(new Date(now));
    await page.evaluate(row => window.emitLog(row), at(1, -299000, "previous"));
    const rows = page.locator(".log-row");
    await rows.waitFor();
    await page.getByRole("button", { name: "暂停同步" }).click();
    await page.clock.setFixedTime(new Date(now + 2000));
    await page.evaluate(batch => batch.forEach(window.emitLog), [at(2, -299000, "expired"), at(3, 2000, "current")]);
    const resume = page.getByRole("button", { name: "继续同步 (1)" });
    await resume.waitFor();
    assert.match(await rows.innerText(), /previous/);
    await resume.click();
    assert.match(await rows.innerText(), /current/);
  });
}

test("desktop orders events, initial extras, overlapping pulls and restarted services", async t => {
  const { page } = await setup(t, false, { view: "bridge" });
  const state = (revision, run_id = "a") => ({ run_id, revision, profile: "development", exec_enabled: revision === 1 });
  const event = data => page.evaluate(row => window.snapshotEvent(row), data);
  const pull = async (data, index = 0) => {
    await page.waitForFunction(i => pendingSnapshots.length > i, index);
    await page.evaluate(([row, i]) => pendingSnapshots.splice(i, 1)[0](row), [data, index]);
  };
  const snapshot = async () => JSON.parse(await page.locator("#bridge").textContent());
  await page.waitForFunction(() => pendingSnapshots.length);
  await event(state(3));
  await pull({ ...state(1), platform: "macos", autostart: true });
  await page.waitForFunction(() => document.body.textContent.includes("macos"));
  assert.equal((await snapshot()).exec_enabled, false);
  await page.evaluate(() => { refreshState(); refreshState(); });
  await pull({ ...state(6), platform: "windows" }, 1);
  await pull(state(4));
  await event(state(5));
  await page.waitForFunction(() => document.body.textContent.includes("windows"));
  assert.equal((await snapshot()).revision, 6);
  await event(state(0, "b"));
  await event(state(9));
  await page.waitForFunction(() => JSON.parse(document.querySelector("#bridge").textContent).run_id === "b");
  assert.equal((await snapshot()).revision, 0);
});

test("remote revoke wins over late poll, equal sequence can refresh and restart resets it", async t => {
  const { page, update } = await setup(t, true, { run_id: "a", timed_grants: [grant("A")] });
  await page.evaluate(() => {
    const original = window.fetch;
    window.fetch = (path, opt) => opt?.method === "POST"
      ? Promise.resolve(Response.json({ state: { authenticated: true, run_id: "a", seq: 12, host_name: "new", timed_grants: [], tokens: [] }, outcome: { revoked_grants: 1 } }))
      : original(path, opt);
  });
  await page.locator("#timed-list .btn-ghost").first().click();
  const host = page.locator("#host-label");
  await host.getByText(/new/).waitFor();
  await update({ seq: 11, host_name: "old" });
  assert.equal(await page.locator("#timed-list .btn-ghost").count(), 0);
  await update({ seq: 12, revision: 3, host_name: "equal", timed_grants: [] });
  await update({ seq: 12, revision: 2, host_name: "earlier capture", timed_grants: [grant("A")] });
  assert.equal(await page.locator("#timed-list .btn-ghost").count(), 0);
  assert.match(await host.innerText(), /equal/);
  await update({ run_id: "b", seq: 0, host_name: "restart" });
  await update({ run_id: "a", seq: 14, host_name: "old" });
  assert.match(await host.innerText(), /restart/);
});

test("unresolved names and unknown stores do not offer selective cleanup", async t => {
  const { page, update } = await setup(t, false, { view: "logs" });
  await page.waitForFunction(() => window.reads.length >= 2);
  await page.evaluate(rows => rows.forEach(window.emitLog), [log(1, null), log(2, "deleted")]);
  await page.locator("#log-token").click();
  await page.getByText("未关联 Muse", { exact: true }).waitFor();
  await page.getByRole("option", { name: "A", exact: true }).click();
  await page.getByText(/未关联到具体 Muse/).waitFor();
  assert.equal(await page.getByText("前往清除日志").count(), 0);
  await choose(page, "#log-token", "A · deleted");
  await page.getByText("前往清除日志").click();
  await update({ token_store_state: "invalid" });
  assert(await page.locator('input[value="deleted_muses"]').isDisabled());
  assert(await page.getByRole("dialog").getByRole("button", { name: "清除日志", exact: true }).isDisabled());
});

for (const remote of [false, true]) {
  const surface = remote ? "remote" : "desktop";
  for (const [language, full] of Object.entries({ "zh-CN": "完全放行", en: "Full Access", ja: "完全許可", ko: "전체 허용" })) {
    test(surface + " keeps the selected grant visible at confirmation in " + language, async t => {
      const { page } = await setup(t, remote, { language });
      const size = remote ? { width: 390, height: 690 } : { width: 480, height: 400 };
      await page.setViewportSize(size);
      const trigger = page.locator(remote ? "#timed-switch" : "#auto-exec-switch");
      await trigger.press("Space");
      const dialog = page.getByRole("dialog");
      await dialog.waitFor();
      const choices = page.locator(remote ? '[name="tm-token-choice"]' : '[name="timed-grant-token"]');
      await choices.first().press("Space");
      await choices.nth(1).press("Space");
      await (remote ? page.locator("#tm-tier-full") : dialog.getByRole("button", { name: full, exact: true })).click();
      const body = page.locator(remote ? "#timed-modal-backdrop .modal-body" : '[data-slot="dialog-content"] > .overflow-y-auto');
      await body.evaluate(el => { el.scrollTop = el.scrollHeight; });
      const ack = page.locator(remote ? "#tm-ack-checkbox" : '[role="dialog"] input[type=checkbox]:not([name])');
      await ack.press("Space");
      assert(await ack.isChecked());
      const summary = page.locator(remote ? "#tm-lead" : '[data-slot="grant-summary"]');
      const label = await summary.innerText();
      assert(label.includes("B") && label.includes(full) && label.includes("30"), label);
      for (const target of [summary, ack, page.locator(remote ? "#tm-confirm-btn" : '[data-slot="dialog-footer"] button').last()]) {
        const box = await target.boundingBox();
        assert(box && box.y >= 0 && box.y + box.height <= size.height && box.x >= 0 && box.x + box.width <= size.width);
      }
      if (process.env.MUSE_QA_SHOTS) await page.screenshot({ path: resolve(process.env.MUSE_QA_SHOTS, surface + "-" + language + ".png") });
      await page.keyboard.press("Escape");
      await dialog.waitFor({ state: "hidden" });
    });
  }
  test(surface + " single Muse select has a name and a keyboard target", async t => {
    const { page } = await setup(t, remote, { tokens: [tokens[0]] });
    await page.locator(remote ? "#timed-switch" : "#auto-exec-switch").click();
    const select = page.getByRole("dialog").getByRole("combobox", { name: /Muse/ });
    await select.focus();
    assert(await select.evaluate(el => el === document.activeElement));
  });
}

test("paused list stays frozen while the export includes later matches", async t => {
  const { page } = await setup(t, false, { view: "logs" });
  await page.waitForFunction(() => window.reads.length >= 2);
  const add = row => page.evaluate(entry => {
    window.batches.audit.push(entry);
    window.emitLog(entry);
  }, row);
  await add(log(1));
  await page.locator(".log-row").first().waitFor();
  await page.getByRole("button", { name: "暂停同步" }).click();
  await add(log(2));
  await page.getByRole("button", { name: "继续同步 (1)" }).waitFor();
  assert.equal(await page.locator(".log-row").count(), 1);
  await page.getByRole("button", { name: "导出日志", exact: true }).click();
  await page.getByText(/匹配完成 · 共 2 条/).waitFor();
  await page.getByText(/包括暂停后新增的记录/).waitFor();
});

test("remote countdown uses host time and never puts the timer in a live alert", async t => {
  const { page } = await setup(t, true, {
    server_now_ms: 1000, timed_grants: [{ ...grant("A"), expires_at_ms: 601000 }],
  });
  const timer = page.locator(".banner-timer");
  await timer.waitFor();
  assert.match(await timer.innerText(), /09:59|10:00/);
  assert(!(await timer.evaluate(el => !!el.closest('[role="alert"],[aria-live="polite"]'))));
  await page.locator("#timed-banner button").focus();
});

test("remote authentication loss invalidates a deferred command response", async t => {
  const { page } = await setup(t, true, { timed_grants: [grant("A")] });
  await page.waitForFunction(() => !!window.poll);
  await page.evaluate(() => {
    const original = window.fetch;
    window.fetch = (path, opt) => opt?.method === "POST" ? new Promise(resolve => {
      window.finish = () => resolve(Response.json({ state: { authenticated: true, seq: 99, tokens: [], host_name: "stale" } }));
    }) : original(path, opt);
  });
  await page.locator("#timed-list .btn-ghost").first().click();
  await page.evaluate(() => window.poll({ authenticated: false }));
  await page.locator("#pair-view").waitFor();
  await page.evaluate(() => window.finish());
  assert(await page.locator("#console-view").isHidden());
});

test("a store that becomes unreadable while running blocks selective cleanup", async t => {
  const { page, update } = await setup(t, false, { view: "logs" });
  await page.evaluate(() => { window.unreadableStore = true; });
  await update({ clearOpen: true, clearDefaultScope: "deleted_muses" });
  const dialog = page.getByRole("dialog");
  await dialog.getByText("当前无法读取 Muse 令牌配置，暂不能按已删除 Muse 清理。").waitFor();
  assert(await dialog.locator('input[value="deleted_muses"]').isDisabled());
  assert(await dialog.getByRole("button", { name: "清除日志", exact: true }).isDisabled());
  assert(!(await dialog.locator('input[value="all"]').isChecked()));
});

test("remote resume requests a fresh state and a new pairing retires old polls", async t => {
  const { page } = await setup(t, true, { run_id: "a", seq: 42, host_name: "before" });
  await page.waitForFunction(() => !!window.poll);
  await page.evaluate(() => {
    const original = window.fetch;
    window.fetch = (path, opt) => {
      if (path.endsWith("/pair")) return Promise.resolve(Response.json({
        authenticated: true, run_id: "a", seq: 1, host_name: "paired", tokens: [],
      }));
      if (path.includes("/poll?")) window.pollPath = path;
      return original(path, opt);
    };
    document.dispatchEvent(new Event("visibilitychange"));
  });
  assert.match(await page.evaluate(() => window.pollPath), /since=0&/);
  await page.evaluate(() => { window.oldPoll = window.poll; });
  await page.locator("#logout-btn").click();
  await page.locator("#pair-code-input").fill("AAAABBBBCCCC");
  await page.locator("#pair-submit-btn").click();
  const host = page.locator("#host-label");
  await host.getByText(/paired/).waitFor();
  await page.evaluate(() => window.oldPoll({ authenticated: true, run_id: "a", seq: 43, host_name: "old" }));
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(resolve)));
  assert.match(await host.innerText(), /paired/);
});

test("clearing logs discards buffered events, frozen rows and late delivery", async t => {
  const { page } = await setup(t, false, { view: "logs" });
  await page.waitForFunction(() => window.reads.length >= 2);
  await page.evaluate(row => window.emitLog(row), log(1));
  await page.locator(".log-row").first().waitFor();
  await page.getByRole("button", { name: "暂停同步" }).click();
  await page.evaluate(([old, kept]) => {
    window.emitLog(old);
    window.batches.audit = { entries: [kept], gap: false, last_seq: 4, error: null };
    window.emitClear();
  }, [log(2), log(4, "A", 200, "retained")]);
  const rows = page.locator(".log-row");
  await rows.filter({ hasText: "retained" }).waitFor();
  await page.evaluate(([old, current]) => {
    window.emitLog(old);
    window.emitLog(current);
  }, [log(2), log(5, "A", 200, "later")]);
  await rows.filter({ hasText: "later" }).waitFor();
  assert.equal(await rows.count(), 2);
  assert.equal(await rows.filter({ hasText: "needle" }).count(), 0);
});

test("desktop announces grant transitions once despite host clock skew and timer ticks", async t => {
  const { page } = await setup(t, false, { view: "timer" });
  const tick = (time, active = true) => page.evaluate(([server_now_ms, timed_grants]) => {
    window.renderQA({ server_now_ms, timed_grants, received_at: Date.now(), received_tick: performance.now() });
  }, [time, active ? [{ ...grant("A"), expires_at_ms: 601000 }] : []]);
  await tick(1000);
  const timer = page.getByRole("timer");
  const status = page.getByRole("status");
  assert.match(await timer.textContent(), /09:59|10:00/);
  assert.equal(await timer.getAttribute("aria-live"), "off");
  assert.match(await status.textContent(), /授权已生效/);
  await status.evaluate(el => {
    window.changes = [];
    new MutationObserver(() => window.changes.push(el.textContent)).observe(el, {
      childList: true, characterData: true, subtree: true,
    });
  });
  await tick(2000);
  await tick(542000);
  await tick(543000);
  await tick(544000, false);
  const changes = await page.evaluate(() => window.changes);
  assert.equal(changes.length, 2);
  assert.match(changes[0], /授权将在一分钟内结束/);
  assert.match(changes[1], /授权已结束/);
});

for (const remote of [false, true]) {
  const surface = remote ? "remote" : "desktop";
  test(surface + " drops stale consent on rotation, renewal and restart", async t => {
    const { page, update } = await setup(t, remote, { run_id: "original" });
    await page.locator(remote ? "#timed-switch" : "#auto-exec-switch").click();
    const ack = page.locator(remote ? "#tm-ack-checkbox" : '[role="dialog"] input[type=checkbox]:not([name])');
    const confirm = remote ? page.locator("#tm-confirm-btn") : page.getByRole("dialog").getByRole("button", { name: /^确认/ });
    await ack.check();
    // Changing an unrelated token must not disrupt the current confirmation.
    const rotated = tokens.map(tok => ({ ...tok, token_hint: "new-" + tok.id, grant_version: "v2-" + tok.id }));
    await update({ tokens: [tokens[0], ...rotated.slice(1)] });
    assert(await ack.isChecked());
    await update({ tokens: rotated });
    assert(!(await ack.isChecked()), "a rotated credential needs fresh confirmation");
    assert(await confirm.isDisabled());
    await ack.check();
    await update({ tokens: rotated.map(tok => ({ ...tok, grant_version: "v3-" + tok.id })) });
    assert(!(await ack.isChecked()), "a permission change needs fresh confirmation");
    await ack.check();
    await update({ timed_grants: [grant("A")] });
    assert(!(await ack.isChecked()), "the new grant would now be overwritten");
    await ack.check();
    await update({ timed_grants: [{ ...grant("A"), running_jobs: 1 }] });
    assert(await ack.isChecked());
    await update({ timed_grants: [{ ...grant("A"), grant_id: "replacement" }] });
    assert(!(await ack.isChecked()));
    await ack.check();
    await update({ run_id: "second", seq: 0 });
    assert(await ack.isHidden() || !(await ack.isChecked()));
  });
}

test("a conflicting grant response requires fresh consent, keeps error across refresh poll, and never retries", async t => {
  const { page, update } = await setup(t, true, { run_id: "host" });
  await page.evaluate(() => {
    const original = window.fetch;
    window.attempts = 0;
    window.fetch = (path, options) => {
      if (path.endsWith("/timed-grants") && options?.method === "POST") {
        window.attempts++;
        return Promise.resolve(Response.json({ error: "grant_changed" }, { status: 409 }));
      }
      return original(path, options);
    };
  });
  await page.locator("#timed-switch").click();
  const ack = page.locator("#tm-ack-checkbox");
  const confirm = page.locator("#tm-confirm-btn");
  await ack.check();
  await confirm.click();
  await page.locator("#tm-error").waitFor({ state: "visible" });
  assert.match(await page.locator("#tm-error").textContent(), /重新确认/);
  assert(!(await ack.isChecked()));
  assert(await confirm.isDisabled());
  assert.equal(await page.evaluate(() => window.attempts), 1);

  // When the triggered refresh poll delivers the rotated grant_version, #tm-error must stay visible.
  await update({
    seq: 11,
    tokens: tokens.map((tok, idx) => idx === 0 ? { ...tok, grant_version: "v2-rotated" } : tok),
  });
  assert(await page.locator("#tm-error").isVisible(), "conflict banner must remain visible after immediate poll refresh");
});

test("remote modal traps Shift+Tab on open and restores focus to trigger on Escape", async t => {
  const { page } = await setup(t, true, { run_id: "focus" });
  const trigger = page.locator("#timed-switch");
  await trigger.focus();
  await trigger.press("Space");
  const modal = page.locator("#timed-modal-backdrop");
  await modal.waitFor({ state: "visible" });
  // Shift+Tab immediately after modal container focus must stay inside modal (not escape behind it).
  await page.keyboard.press("Shift+Tab");
  assert(await modal.evaluate(el => el.contains(document.activeElement)));
  // Tab from the last stop wraps cleanly to the first stop inside the modal.
  await page.keyboard.press("Tab");
  assert(await modal.evaluate(el => el.contains(document.activeElement)));
  await page.keyboard.press("Escape");
  await modal.waitFor({ state: "hidden" });
  assert(await trigger.evaluate(el => el === document.activeElement));
});

test("clear logs allows missing empty store without flashing errors and keeps full clear usable when invalid", async t => {
  const { page, update, calls } = await setup(t, false, { view: "logs", token_store_state: "missing", tokens: [] });
  await page.evaluate(() => { window.deferCanPrune = true; });
  await update({ clearOpen: true, clearDefaultScope: "deleted_muses" });
  const dialog = page.getByRole("dialog");
  await dialog.waitFor();
  // While can_prune_audit is still in flight, must NOT flash the untrusted error copy.
  assert.equal(await dialog.getByText("当前无法读取 Muse 令牌配置，暂不能按已删除 Muse 清理。").count(), 0);
  await page.evaluate(() => window.resolveCanPrune(true));
  await page.waitForFunction(() => !document.querySelector('input[value="deleted_muses"]').disabled);
  await dialog.getByRole("button", { name: "清除日志", exact: true }).click();
  assert.deepEqual((await calls()).at(-1), { command: "clear_logs", args: { scope: "deleted_muses" } });

  // When token_store_state becomes invalid, selective cleanup is blocked but clearing all logs remains usable.
  await page.evaluate(() => { window.deferCanPrune = false; });
  await update({ token_store_state: "invalid", clearOpen: true, clearDefaultScope: "deleted_muses" });
  await dialog.getByText("当前无法读取 Muse 令牌配置，暂不能按已删除 Muse 清理。").waitFor();
  assert(await dialog.getByRole("button", { name: "清除日志", exact: true }).isDisabled());
  await dialog.locator('input[value="all"]').click();
  assert(!(await dialog.getByRole("button", { name: "清除日志", exact: true }).isDisabled()));
});

test("history archive failure renders a single diagnostic message without duplicating across log kinds", async t => {
  const { page, show, notice } = await exportFixture(t);
  await show([], []);
  await page.evaluate(() => { window.rejectOpenHistory = "archive snapshot failed"; });
  await page.locator("#export-history").click();
  await notice.waitFor();
  const text = await notice.innerText();
  assert.equal((text.match(/archive snapshot failed/g) ?? []).length, 1, text);
});

for (const remote of [false, true]) {
  test(`${remote ? "remote" : "desktop"} multi-select grant summary always keeps the exact Muse count visible`, async t => {
    const longTokens = [
      ["t1", "Workstation Alpha Very Long Name"],
      ["t2", "Studio Beta Secondary Machine"],
      ["t3", "Research Gamma Build Runner"],
    ].map(([id, name]) => ({
      id, note: name, display_name: name, enabled: true, effective_exec: true, token_hint: "test-" + id, grant_version: "v1-" + id,
    }));
    const { page } = await setup(t, remote, { tokens: longTokens });
    await page.setViewportSize({ width: 390, height: 520 });
    await page.locator(remote ? "#timed-switch" : "#auto-exec-switch").click();
    const choices = page.locator(remote ? '[name="tm-token-choice"]' : '[name="timed-grant-token"]');
    for (let i = 0; i < longTokens.length; i += 1) {
      if (!(await choices.nth(i).isChecked())) await choices.nth(i).check();
    }
    const summary = page.locator(remote ? "#tm-lead" : '[data-slot="grant-summary"]');
    const text = await summary.innerText();
    assert(text.includes("Workstation Alpha"), text);
    assert(text.includes("等 3 个 Muse"), text);
    if (remote) {
      const targetTitle = await page.locator("#tm-target").getAttribute("title");
      assert(targetTitle?.includes("Workstation Alpha Very Long Name") && targetTitle?.includes("Research Gamma Build Runner"), targetTitle);
    } else {
      await page.locator('[data-slot="grant-summary"] > span:first-child').hover();
      const tip = page.getByRole("tooltip");
      await tip.waitFor();
      const targetTitle = await tip.innerText();
      assert(targetTitle.includes("Workstation Alpha Very Long Name") && targetTitle.includes("Research Gamma Build Runner"), targetTitle);
    }
  });
}

test("remote narrow 320px Japanese 7-day multi-select keeps Muse name visible without horizontal overflow", async t => {
  const longTokens = [
    ["t1", "Workstation Alpha Very Long Name"],
    ["t2", "Studio Beta Secondary Machine"],
    ["t3", "Research Gamma Build Runner"],
  ].map(([id, name]) => ({
    id, note: name, display_name: name, enabled: true, effective_exec: true, token_hint: "test-" + id, grant_version: "v1-" + id,
  }));
  const { page } = await setup(t, true, { tokens: longTokens, language: "ja" });
  await page.setViewportSize({ width: 320, height: 568 });
  await page.locator("#timed-switch").click();
  const choices = page.locator('[name="tm-token-choice"]');
  for (let i = 0; i < longTokens.length; i += 1) {
    if (!(await choices.nth(i).isChecked())) await choices.nth(i).check();
  }
  await page.locator("#tm-custom-days-btn").click();
  await page.locator("#tm-days-input").fill("7");
  const targetBox = await page.locator("#tm-target").boundingBox();
  const overflow = await page.evaluate(() => {
    const el = document.getElementById("tm-lead");
    return el.scrollWidth - el.clientWidth;
  });
  assert(targetBox && targetBox.width > 40, `expected #tm-target to stay visible, got ${JSON.stringify(targetBox)}`);
  assert(overflow <= 1, `expected no horizontal overflow on #tm-lead, got ${overflow}px`);
});

test("settings search backend switches between built-in and external command with test flow", async t => {
  const { page, calls } = await setup(t, false, { view: "settings", platform: "windows", everything_bundled: true });

  // Switch Auto -> Built-in index only (saves immediately)
  await page.locator("#search-backend-select").click();
  await page.getByRole("option", { name: "仅内置索引" }).click();
  let recorded = await calls();
  assert.equal(recorded[0].command, "save_search_backend");
  assert.equal(recorded[0].args.settings.mode, "built_in");

  // Switch to External search command (shows form without saving yet)
  await page.locator("#search-backend-select").click();
  await page.getByRole("option", { name: "外部搜索命令" }).click();
  assert.equal((await calls()).length, 1);

  // Clicking Save without executable gives an inline validation error without calling backend
  await page.getByRole("button", { name: "保存外部搜索" }).click();
  await page.getByText("请先填写程序路径，或点击「清除配置」重置。").waitFor();
  assert.equal((await calls()).length, 1);

  // Open and close the setup guide dialog (focus lands on Close button so Copy tooltip stays hidden)
  await page.getByRole("button", { name: "接入说明" }).click();
  await page.getByRole("heading", { name: "外部搜索接入说明" }).waitFor();
  assert.equal(await page.getByRole("tooltip").count(), 0);
  await page.getByRole("button", { name: "关闭" }).last().click();

  // Pick executable, clear unsaved draft with confirmation modal (only save_search_backend(built_in) + pick_executable recorded), then pick again, test, and save
  await page.getByRole("button", { name: "选择文件" }).click();
  assert.equal(await page.locator("#external-search-executable").inputValue(), "C:\\Tools\\arke-wrapper.exe");
  await page.getByRole("button", { name: "清除配置" }).click();
  await page.getByRole("alertdialog").getByRole("heading", { name: "清除外部搜索配置？" }).waitFor();
  await page.getByRole("alertdialog").getByRole("button", { name: "清除配置" }).click();
  assert.equal(await page.locator("#external-search-executable").inputValue(), "");
  assert.equal((await calls()).length, 2);

  await page.getByRole("button", { name: "选择文件" }).click();
  assert.equal(await page.locator("#external-search-executable").inputValue(), "C:\\Tools\\arke-wrapper.exe");
  await page.locator("#external-search-args").fill("--api\nsearch");
  await page.getByRole("button", { name: "测试搜索" }).click();
  await page.getByText("测试通过（耗时 42 ms）：外部返回 5 条，通过授权范围校验 2 条。").waitFor();
  await page.getByRole("button", { name: "保存外部搜索" }).click();

  recorded = await calls();
  const saveExternal = recorded.find(c => c.command === "save_search_backend" && c.args.settings.mode === "external_command");
  assert(saveExternal, "expected save_search_backend for external_command");
  assert.equal(saveExternal.args.settings.external.executable, "C:\\Tools\\arke-wrapper.exe");
  assert.deepEqual(saveExternal.args.settings.external.args, ["--api", "search"]);
  assert.equal(saveExternal.args.settings.external.fallback_to_built_in, true);

  // Editing args or executable re-enables Save immediately after a saved external configuration
  const saveButton = page.getByRole("button", { name: "保存外部搜索" });
  assert.equal(await saveButton.isDisabled(), true);
  await page.locator("#external-search-args").fill("--api\nsearch\n--json");
  assert.equal(await saveButton.isDisabled(), false);
  await page.locator("#external-search-args").fill("--api\nsearch");
  assert.equal(await saveButton.isDisabled(), true);
  await page.locator("#external-search-executable").fill("C:\\Tools\\custom-adapter.exe");
  assert.equal(await saveButton.isDisabled(), false);

  // Canceling clear keeps saved external config intact; confirming clears it to auto
  await page.getByRole("button", { name: "清除配置" }).click();
  await page.getByRole("alertdialog").getByRole("heading", { name: "清除外部搜索配置？" }).waitFor();
  await page.getByRole("alertdialog").getByRole("button", { name: "取消" }).click();
  assert.equal(await page.locator("#external-search-executable").inputValue(), "C:\\Tools\\custom-adapter.exe");

  await page.getByRole("button", { name: "清除配置" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "清除配置" }).click();
  await page.waitForFunction(() => !document.querySelector("#external-search-executable"));
  recorded = await calls();
  const clearCall = recorded[recorded.length - 1];
  assert.equal(clearCall.command, "save_search_backend");
  assert.equal(clearCall.args.settings.mode, "auto");
  assert.equal(clearCall.args.settings.external.executable, "");
  assert.deepEqual(clearCall.args.settings.external.args, []);
  assert.equal(await page.locator("#external-search-executable").count(), 0);
});

test("remote pending command and task approvals preserve PIN input and focus across polls", async t => {
  const pendingCommand = {
    id: "apr_cmd_1",
    token_id: "A",
    token_label: "A",
    workspace_path: "E:\\qa\\repo",
    command_preview: "git push --force",
    tier: "always",
    sandboxed: false,
    allow_session: false,
    risk_tags: ["remote_force_push"],
    expires_at_ms: Date.now() + 180000,
  };
  const pendingTask = {
    task_id: "tsk_pending_1",
    title: "Add unit tests",
    goal: "Cover remote approval PIN preservation",
    direction: "muse_to_agent",
    from_label: "A",
    to_label: "Local Agent",
    workspace_mode: "managed_worktree",
    require_plan_review: true,
    acceptance_count: 2,
    out_of_scope_count: 1,
    expires_at_ms: Date.now() + 180000,
  };
  const { page, update, calls } = await setup(t, true, {
    has_pin: true,
    pending_approvals: [pendingCommand],
    pending_task_approvals: [pendingTask],
  });

  const cmdPin = page.locator('#pending-list input[data-approval-pin-id="apr_cmd_1"]');
  const taskPin = page.locator('#task-pending-list input[data-task-pin-id="tsk_pending_1"]');
  await cmdPin.waitFor();
  await taskPin.waitFor();

  await taskPin.fill("654321");
  await cmdPin.fill("123456");
  await cmdPin.focus();

  await update({
    seq: 11,
    has_pin: true,
    pending_approvals: [pendingCommand],
    pending_task_approvals: [pendingTask],
  });

  assert.equal(await cmdPin.inputValue(), "123456");
  assert.equal(await taskPin.inputValue(), "654321");
  assert.equal(
    await page.evaluate(() => document.activeElement?.dataset?.approvalPinId ?? null),
    "apr_cmd_1",
  );

  await page.locator("#pending-list .btn-primary").click();
  const recorded = await calls();
  assert.equal(recorded[0].args.pin, "123456");
  assert.equal(recorded[0].args.decision, "allow_once");
});

test("macOS mounted folder picker confirms the selected subfolder before saving", async t => {
  const path = "/Volumes/NAS/" + "Long folder name/".repeat(8) + "Design";
  const { page, calls, update } = await setup(t, false, {
    profile: "production", mounts: [["/Volumes/NAS", "smbfs"]], path,
  });
  await page.getByRole("button", { name: "添加网络目录" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByText("SMB · /Volumes/NAS").waitFor();
  await dialog.getByText("选择文件夹").click();
  assert.equal((await calls()).at(-1).args.networkMount, "/Volumes/NAS");
  assert.equal(await dialog.getByRole("textbox").inputValue(), path);
  assert.equal((await calls()).length, 1);
  await dialog.getByText("添加并保存").click();
  await dialog.waitFor({ state: "hidden" });
  assert.equal((await calls()).at(-1).args.policy.roots.Design, path);
  await update({ file_access_network_aliases: ["Design"], mounts: [["/Volumes/NA", "smbfs"]] });
  const offline = page.getByText("未挂载", { exact: true });
  await offline.waitFor();
  const badgeStyle = await offline.getAttribute("class");
  assert.equal(await offline.locator(".bg-status-warning").count(), 1);
  const finder = page.getByRole("button", { name: "打开访达" });
  const pathLabel = page.getByText(path, { exact: true }).first();
  const rowItems = [pathLabel, offline, finder,
    page.getByRole("button", { name: "移除目录 Design" })];
  const centers = await Promise.all(rowItems.map(async item => {
    const { y, height } = await item.boundingBox();
    return y + height / 2;
  }));
  assert(Math.max(...centers) - Math.min(...centers) < 2);
  await finder.hover();
  await page.getByRole("tooltip").filter({ hasText: "⌘K" }).waitFor();
  await offline.hover();
  await pathLabel.hover();
  await page.getByRole("tooltip").filter({ hasText: path }).waitFor();
  await update({ mounts: [["/Volumes/NAS", "smbfs"]] });
  await page.getByRole("button", { name: "刷新" }).click();
  const mounted = page.getByText("已挂载", { exact: true });
  await mounted.waitFor();
  assert.equal(await mounted.getAttribute("class"), badgeStyle);
  assert.equal(await mounted.locator(".bg-status-success").count(), 1);
});

test("macOS disk mode keeps manual entry and reports validation errors inside the dialog", async t => {
  const { page, calls, update } = await setup(t, false, { profile: "production",
    file_access: { mode: "full", roots: {}, search: "all_local", read: "all_local", write: "all_local" } });
  await page.getByRole("button", { name: "添加网络目录" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByText("尚未挂载网络存储").waitFor();
  await update({ mounts: null });
  await dialog.getByRole("button", { name: "刷新" }).click();
  await dialog.getByText(/无法读取挂载列表/).waitFor();
  await dialog.getByRole("textbox").fill("smb://example.invalid");
  await dialog.getByText("添加并保存").click();
  await dialog.getByText("invalid mount").waitFor();
  assert.equal((await calls()).length, 1);
  await dialog.getByRole("textbox").fill("/Volumes/Share");
  await dialog.getByText("添加并保存").click();
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual((await calls()).at(-1).args.policy.network_roots, { Share: "/Volumes/Share" });
});

test("development keeps the network folder entry hidden", async t => {
  const { page } = await setup(t);
  assert.equal(await page.getByRole("button", { name: /添加网络/ }).count(), 0);
});

test("remote handoff reminder stays dismissed across poll and reload, and resets on run_id change or logout", async t => {
  const handoff = {
    task_id: "tsk_handoff_reload_1",
    short_code: "#7",
    title: "Review {1} handoff layout",
    token_id: "A",
    token_label: "Muse A (Design)",
    to: { kind: "muse", token_id: "A", label: "Muse A (Design)" },
    created_at: new Date().toISOString(),
  };
  const { page, update } = await setup(t, true, {
    device: { id: "rad_reload_1", label: "QA Chrome" },
    run_id: "run_reload_1",
    awaiting_muse_handoffs: [handoff],
  });

  const noticeItems = page.locator("#handoff-notice-list .handoff-notice-item");
  await noticeItems.first().waitFor();
  assert.equal(await noticeItems.count(), 1);
  assert.ok((await page.locator("#handoff-notice-list .handoff-notice-text").first().textContent()).includes("Review {1} handoff layout"));

  await page.locator("#handoff-notice-list .handoff-notice-head button").first().click();
  assert.equal(await noticeItems.count(), 0);
  assert.equal(await page.locator("#handoff-notice").evaluate(el => el.classList.contains("hidden")), true);

  // Stays hidden across subsequent polls in the same session.
  await update({ seq: 11, awaiting_muse_handoffs: [handoff] });
  assert.equal(await noticeItems.count(), 0);

  // Stays hidden across a full page reload within the same (device.id, run_id) session.
  await page.reload();
  await page.waitForFunction(() => !!window.poll);
  assert.equal(await noticeItems.count(), 0);
  assert.equal(await page.locator("#handoff-notice").evaluate(el => el.classList.contains("hidden")), true);

  // Resets when the backend run_id changes (service restart).
  await update({ seq: 12, run_id: "run_reload_2", awaiting_muse_handoffs: [handoff] });
  await noticeItems.first().waitFor();
  assert.equal(await noticeItems.count(), 1);
  assert.equal(await page.evaluate(() => sessionStorage.getItem("ml_approval_dismissed_handoffs")), null);

  // Dismissing again persists under the new run_id, and signing out clears sessionStorage.
  await page.locator("#handoff-notice-list .handoff-notice-head button").first().click();
  assert.equal(await noticeItems.count(), 0);
  assert.ok(await page.evaluate(() => sessionStorage.getItem("ml_approval_dismissed_handoffs")?.includes("run_reload_2")));
  await page.locator("#logout-btn").click();
  await page.locator("#pair-view").waitFor({ state: "visible" });
  assert.equal(await page.evaluate(() => sessionStorage.getItem("ml_approval_dismissed_handoffs")), null);
});

const modelTools = ["codex", "claude", "antigravity"].map((tool, index) => ({
  tool, label: ["Codex", "Claude Code", "Antigravity"][index], available: true, source: "auto",
}));
const modelState = {
  language: "en", desktop: {agent_task_cli_models: {codex: "saved-model"}},
  remote_approval: {enabled: false},
  cli_runner: {detected_tools: modelTools, runs: [], auto_run_tool: "codex"},
  agent_tasks: {enabled: true, mcp_running: true, pending_approvals: [], mcp_clients: [],
    spaces: [{space_id: "default", name: "default", active_tasks: 1, total_tasks: 1}]},
};
const modelTask = {
  task_id: "qa", space_id: "default", token_label: "Muse", status: "queued", workspace_mode: "inplace",
  effective_cwd: "demo", handoff_files: [], disk_usage: {total_bytes: 0}, revision: 1,
  clarifications: [], revisions: [], events: [], created_at: "2026-01-01T00:00:00Z", updated_at: "2026-01-01T00:00:00Z",
  spec: {title: "Demo", goal: "Example", root: "demo", cwd: "", acceptance_criteria: [],
    out_of_scope: [], scope_paths: [], context_refs: [], depends_on: [], timeout_sec: 600, max_revisions: 3},
};

test("model manager stays compact and saves edits together", async t => {
  const {page, calls} = await setup(t, false, {...modelState, view: "connect"});
  const manage = page.getByRole("button", {name: "Manage models"});
  assert.equal(await manage.getAttribute("aria-expanded"), "false");
  await manage.click();
  await page.getByRole("button", {name: /Codex · Model/}).click();
  await page.getByRole("button", {name: "No model override", exact:true}).click();
  await page.getByRole("combobox", {name: /Codex · Reasoning effort/}).click();
  await page.getByRole("option", {name: "High", exact:true}).click();
  await page.getByRole("button", {name: /Antigravity · Model/}).click();
  await page.getByRole("button", {name: "Load models from agy"}).click();
  await page.getByRole("button", {name: /Model Two/}).click();
  assert.equal((await calls()).length, 0);
  await page.getByRole("button", {name:"Save changes"}).click();
  assert.deepEqual((await calls()).at(-1), {
    command:"set_cli_models",
    args:{changes:{codex:"",antigravity:"model-two"}, effortChanges:{codex:"high"}},
  });
  await page.getByText("Codex · No model override · High", {exact:true}).waitFor();
});

test("choosing a model directly from the dropdown never starts a task and overrides last one run", async t => {
  const {page, calls} = await setup(t, false, {...modelState, view:"page", taskRows:[modelTask]});
  const choose = page.getByRole("button", {name:/Choose tool and model/});
  const run = page.getByRole("button", {name:"Run now",exact:true});
  for (const model of ["manual-model",""]) {
    await choose.click();
    const search = page.getByRole("textbox", {name:"Search or enter a model ID"});
    if (model) {
      await page.getByRole("group", {name:"Reasoning effort"}).getByRole("button", {name:"High", exact:true}).click();
      await search.fill(model);
      await search.press("Enter");
    } else {
      await search.press("ArrowUp");
      await page.keyboard.press("Enter");
    }
    assert.equal((await calls()).length, model ? 0 : 1);
    assert.ok((await choose.innerText()).includes(model || "No model override"));
    await run.click();
    const expectedArgs = model
      ? {taskId:"qa", tool:"codex", model, effort:"high", expectedChangeSeq:0}
      : {taskId:"qa", tool:"codex", model, expectedChangeSeq:0};
    assert.deepEqual((await calls()).at(-1), {command:"run_agent_task_with_cli",args:expectedArgs});
    await page.getByText("Codex · saved-model", {exact:true}).waitFor();
  }
});

test("model dropdown searches local candidates, cancels cleanly, and switches tools inline", async t => {
  const {page, calls} = await setup(t, false, {...modelState, view:"page", taskRows:[modelTask]});
  await page.setViewportSize({width:680, height:500});
  const choose = page.getByRole("button", {name:/Choose tool and model/});
  await choose.click();
  // Codex cached candidate is visible immediately without an extra network round-trip.
  await page.getByRole("button", {name:"gpt-6.3-astra", exact:true}).waitFor();
  const search = page.getByRole("textbox", {name:"Search or enter a model ID"});
  await search.click();
  const beforeFilter = await search.boundingBox();
  await search.fill("x".repeat(129));
  await search.press("Enter");
  await page.getByText("Model IDs can have up to 128 characters").waitFor();
  assert.equal(await search.getAttribute("aria-invalid"), "true");
  assert.deepEqual(await search.boundingBox(), beforeFilter);
  await page.keyboard.press("Escape");
  await search.waitFor({state:"hidden"});
  assert.match(await choose.innerText(), /saved-model/);
  await choose.click();
  await search.fill("custom");
  await search.press("Enter");
  assert.equal(await choose.getAttribute("aria-label"), "Choose tool and model · Codex · custom/model");
  await choose.click();
  await page.getByRole("group", {name:"Execution tool"}).getByRole("button", {name:"Claude Code", exact:true}).click();
  await page.getByRole("button", {name:"sonnet", exact:true}).waitFor();
  const name = "test-model-" + "a".repeat(110);
  await search.fill(name);
  await search.press("Enter");
  assert.equal((await calls()).length, 0);
  assert.equal(await choose.getAttribute("aria-label"), "Choose tool and model · Claude Code · " + name);
  const run = page.getByRole("button", {name:"Run now",exact:true});
  const bounds = await run.boundingBox();
  assert.ok(bounds.x + bounds.width <= 680 && bounds.y + bounds.height <= 500);
  await run.click();
  assert.deepEqual((await calls()).at(-1), {command:"run_agent_task_with_cli",args:{taskId:"qa",tool:"claude",model:name,expectedChangeSeq:0}});
});

test("task model summaries show configured, alias, MCP self-report, and Unknown for legacy tasks", async t => {
  const record = {run_id:"1", started_at:modelTask.created_at, claimed:true, worker_id:"w", handoff:0,
    tool:"codex", source:"once", requested:"test-model", requested_effort:"high", configured:{name:"local-profile", source:"user", alias:false}, reported:[]};
  const task = {...modelTask, status:"running", worker:{worker_id:"w",worker_kind:"codex"},cli_executions:[record]};
  const {page, update} = await setup(t, false, {...modelState, view:"page", taskRows:[task]});
  await page.getByText(/test-model · High/).first().waitFor();
  assert.equal(await page.getByText(/local-profile/).count(), 0);
  await page.getByRole("button",{name:"Model details"}).click();
  await page.getByText(/local-profile/).first().waitFor();
  await page.keyboard.press("Escape");
  await update({revision:2, taskRows:[{...task,cli_executions:[{...record,reported:["first","second"]}]}]});
  await page.getByText(/Multiple models/).first().waitFor();
  // Configured-only run (with alias) displays model and Alias badge.
  await update({revision:3, taskRows:[{...task,cli_executions:[{...record,requested:null,requested_effort:null,reported:[],configured:{name:"opusplan",source:"user",alias:true}}]}]});
  await page.getByText("opusplan", {exact:true}).first().waitFor();
  await page.getByText("Alias", {exact:true}).first().waitFor();
  // Executed task with empty config/report shows Unknown in detail.
  await update({revision:4, taskRows:[{...task, cli_executions:[{...record,requested:null,requested_effort:null,configured:null,reported:[]}]}]});
  await page.getByText("Unknown", {exact:true}).first().waitFor();
  // Legacy v0.7.2 task (no cli_executions, no mcp_reported_model) opens cleanly without cluttering subtitle with Unknown.
  await update({revision:5, taskRows:[{...task, cli_executions:undefined, mcp_reported_model:undefined}]});
  await page.getByText(task.spec.title).first().waitFor();
  assert.equal(await page.getByText("Unknown", {exact:true}).count(), 0);
  // External MCP self-reported model shows even without cli_executions.
  await update({revision:6, taskRows:[{...task, cli_executions:undefined, mcp_reported_model:"claude-external-v1"}]});
  await page.getByText("claude-external-v1", {exact:true}).first().waitFor();
});

const endedRun = {
  run_id: "finished", tool: "claude", source: "once", requested: "DeepSeek-V4-Pro[1M]",
  reported: ["DeepSeek-V4-Pro[1m]"], started_at: modelTask.created_at, finished_at: modelTask.updated_at,
  worker_id: "test-worker", claimed: true, handoff: 0, outcome: "exited",
};
const claimedTask = {
  ...modelTask, worker: {worker_id: "test-worker", worker_name: "Claude Code", worker_kind: "claude"},
  cli_executions: [endedRun], status: "running", handoff_count: 0, last_change_seq: 42,
};

test("interrupted launch replaces running in list and canvas and requires confirmation to reopen", async t => {
  const task = {...claimedTask, cli_interrupted:true, cli_executions:[{...endedRun, outcome:"failed", reported:[]}]};
  const run = {task_id:task.task_id, tool:"claude", state:"failed", error:"Command unavailable"};
  const {page, calls} = await setup(t, false, {...modelState, view:"page", taskRows:[task],
    cli_runner:{...modelState.cli_runner, auto_run_enabled:true, runs:[run]}});
  await page.setViewportSize({width:1050,height:700});
  await page.getByRole("button",{name:/Default space/}).first().click();
  const interrupted = page.getByText("Interrupted", {exact:true});
  await interrupted.nth(1).waitFor();
  assert.equal(await page.getByText("Running",{exact:true}).count(),0);
  await page.getByText("Claude Code exited without submitting a result.").waitFor();
  await page.getByText("Command unavailable").waitFor();
  const reopen = page.getByRole("button",{name:"Reopen task",exact:true});
  await reopen.click();
  const dialog = page.getByRole("dialog");
  await dialog.getByText(/Reopening does not start the task automatically/).waitFor();
  await dialog.getByRole("button",{name:"Cancel"}).click();
  assert.deepEqual(await calls(),[]);
  await page.getByText("Canvas view",{exact:true}).click();
  await interrupted.nth(1).waitFor();
  await reopen.click();
  await dialog.getByRole("button",{name:"Reopen task"}).click();
  const actions = await calls();
  assert.equal(actions.length,1);
  assert.equal(actions[0].command,"requeue_agent_task");
  assert.equal(actions[0].args.expectedChangeSeq,42);
});

test("reopened tasks keep the stop reminder unless the previous local worker has exited", async t => {
  const task = {...claimedTask, status:"queued", worker:null, handoff_count:1,
    previous_attempt:{worker:claimedTask.worker, changed_files:[], reason:"Retry", released_by:"user"}};
  const {page, update} = await setup(t,false,{...modelState,view:"page",taskRows:[task]});
  await page.getByText("Retry",{exact:true}).first().waitFor();
  const hint = page.getByText(/MuseLink cannot stop it remotely/);
  assert.equal(await hint.count(),0);
  for (const [index, patch] of [{worker_id:"other"},{handoff:1},{finished_at:null},{claimed:false}].entries()) {
    await update({revision:index+2,taskRows:[{...task,cli_executions:[{...endedRun,...patch}]}]});
    await hint.first().waitFor();
  }
});

test("model history normalizes Claude context notation only, without hiding model changes", async t => {
  const {page, update} = await setup(t, false, {...modelState,view:"page",taskRows:[claimedTask]});
  await page.getByRole("button",{name:"Model details"}).click();
  const warning = page.getByText("CLI reported a different model", {exact:true});
  const popoverWarning = page.locator("[data-slot='popover-content']").getByText("CLI reported a different model", {exact:true});
  await page.getByText(/Reported by CLI/).first().waitFor();
  assert.equal(await warning.count(),0);
  assert.equal(await page.getByText(/This run/).count(),0);
  for (const [index, reported] of ["DeepSeek-V4-Pro[200k]","deepseek-V4-Pro[1m]","Other[1m]"].entries()) {
    await update({revision:index+2,taskRows:[{...claimedTask,cli_executions:[{...endedRun,reported:[reported]}]}]});
    await page.locator("[data-slot='popover-content']").getByText(reported,{exact:true}).waitFor();
    assert.equal(await popoverWarning.count(),1);
    assert.equal(await warning.count(),2);
  }
  await update({revision:6,taskRows:[{...claimedTask,cli_executions:[{...endedRun,tool:"codex"}]}]});
  await page.locator("[data-slot='popover-content']").getByText("DeepSeek-V4-Pro[1m]",{exact:true}).waitFor();
  assert.equal(await popoverWarning.count(),1);
  assert.equal(await warning.count(),2);
});

test("model sidebar keeps the merge label on one line with long model names", async t => {
  const task = {...claimedTask, status:"completed", worktree_has_unmerged:true, worktree_branch:"qa",
    cli_executions:[{...endedRun, reported:["extra-long-model-".repeat(7)]}]};
  const {page} = await setup(t, false, {...modelState,language:"zh-CN",view:"page",taskRows:[task]});
  await page.setViewportSize({width:920,height:650});
  await page.getByRole("button",{name:/默认空间/}).first().click();
  const merge = page.getByText("待合并",{exact:true}).first();
  await merge.waitFor();
  const label = page.locator(
    '[data-model-label="' +
      "Claude Code · CLI 自报 · " +
      task.cli_executions[0].reported[0] +
      " · CLI 自报与指定模型不同" +
      '"]',
  );
  await label.waitFor();
  assert.equal(await label.evaluate(el => el.querySelector(".sr-only")?.textContent.trim()), "Claude Code ·");
  const result = await merge.evaluate(el => {
    const r = document.createRange();
    r.selectNodeContents(el.lastChild);
    const row = el.closest('[role="button"]');
    return { lines:r.getClientRects().length, fits:row.scrollWidth <= row.clientWidth+1 };
  });
  assert.deepEqual(result,{lines:1, fits:true});
});

test("switching to a model that does not support the current effort clears incompatible effort before launch and save", async t => {
  // 1. LaunchModelPopover: Codex medium -> gpt-6.3-astra (supports low/high/xhigh/persistent, not medium)
  const {page, calls} = await setup(t, false, {...modelState, view:"page", taskRows:[modelTask]});
  const choose = page.getByRole("button", {name:/Choose tool and model/});
  const run = page.getByRole("button", {name:"Run now", exact:true});
  await choose.click();
  await page.getByRole("group", {name:"Reasoning effort"}).getByRole("button", {name:"Medium", exact:true}).click();
  assert.match(await choose.innerText(), /Medium/);
  await page.getByRole("button", {name:"gpt-6.3-astra", exact:true}).click();
  assert.ok(!(await choose.innerText()).includes("Medium"), "incompatible effort should be cleared from trigger");
  await run.click();
  assert.deepEqual((await calls()).at(-1), {
    command: "run_agent_task_with_cli",
    args: {taskId:"qa", tool:"codex", model:"gpt-6.3-astra", expectedChangeSeq:0},
  });

  // 2. DefaultEditor: selecting medium then switching to gpt-6.3-astra resets effort to CLI default
  const {page: connectPage, calls: connectCalls} = await setup(t, false, {
    ...modelState,
    view: "connect",
    desktop: {agent_task_cli_models: {codex: "saved-model"}, agent_task_cli_efforts: {codex: "medium"}},
  });
  await connectPage.getByRole("button", {name:"Manage models"}).click();
  await connectPage.getByRole("button", {name:/Codex · Model/}).click();
  await connectPage.getByRole("button", {name:"gpt-6.3-astra", exact:true}).click();
  await connectPage.getByRole("button", {name:"Save changes"}).click();
  assert.deepEqual((await connectCalls()).at(-1), {
    command: "set_cli_models",
    args: {changes:{codex:"gpt-6.3-astra"}, effortChanges:{codex:""}},
  });
});

test("model search promotes exact delimited short prefixes, syncs keyboard highlight with Enter, and respects IME composition", async t => {
  const {page} = await setup(t, false, {...modelState, view:"page", taskRows:[modelTask]});
  const choose = page.getByRole("button", {name:/Choose tool and model/});
  await choose.click();
  const search = page.getByRole("textbox", {name:"Search or enter a model ID"});
  await search.fill("gpt-6.3");

  const items = page.locator("[data-model-item]");
  await items.first().waitFor();
  assert.equal(await items.nth(0).innerText(), "Use “gpt-6.3”");
  assert.equal(await items.nth(0).getAttribute("data-highlighted"), "true");
  assert.equal(await items.nth(1).innerText(), "gpt-6.3-astra");
  assert.equal(await items.nth(1).getAttribute("data-highlighted"), null);

  // Simulated IME composition Enter must not commit prematurely.
  await search.evaluate(el => {
    el.dispatchEvent(new KeyboardEvent("keydown", {key:"Enter", bubbles:true, cancelable:true, isComposing:true}));
  });
  assert.equal(await search.isVisible(), true);

  // ArrowDown moves highlight to the suffixed candidate and Enter picks that highlighted item.
  await search.press("ArrowDown");
  assert.equal(await items.nth(1).getAttribute("data-highlighted"), "true");
  await search.press("Enter");
  assert.equal(await choose.getAttribute("aria-label"), "Choose tool and model · Codex · gpt-6.3-astra");

  // Re-opening and typing the short prefix again keeps the exact custom ID highlighted first on Enter.
  await choose.click();
  await search.fill("gpt-6.3");
  assert.equal(await items.nth(0).innerText(), "Use “gpt-6.3”");
  assert.equal(await items.nth(0).getAttribute("data-highlighted"), "true");
  await search.press("Enter");
  assert.equal(await choose.getAttribute("aria-label"), "Choose tool and model · Codex · gpt-6.3");
});

test("targeted tasks show assignment badge, preselect target tool, warn on override, and invoke reassign IPC", async t => {
  const targetedTask = {
    ...modelTask,
    last_change_seq: 7,
    target_worker: "claude",
    effective_target_worker: "claude",
    routing_generation: 0,
    spec: {...modelTask.spec, target_worker: "claude"},
  };
  const {page, calls} = await setup(t, false, {...modelState, view:"page", taskRows:[targetedTask]});

  // Bottom launch picker keeps its brand badge and focuses on model selection without duplicating tool switching.
  const choose = page.getByRole("button", {name:/Choose tool and model/});
  assert.match(await choose.getAttribute("aria-label"), /Claude Code/);

  await choose.click();
  assert.equal(await page.getByRole("group", {name:"Execution tool"}).count(), 0);
  await page.keyboard.press("Escape");

  // Inline route assignment lets user reassign directly with expectedChangeSeq.
  const badgeBtn = page.getByRole("button", {name:"Execution tool · Claude Code"});
  await badgeBtn.click();
  await page.getByText("Reassign execution tool").waitFor();
  await page.getByRole("button", {name:"Codex", exact:true}).click();
  assert.deepEqual((await calls()).at(-1), {
    command: "override_agent_task_worker",
    args: {taskId:"qa", newTool:"codex", expectedChangeSeq:7},
  });
});

test("connect agent displays Codex Desktop detection source and toggles allowed auto-run tools", async t => {
  const desktopTools = [
    {tool:"codex", label:"Codex", available:true, source:"desktop_app", source_detail:"Codex Desktop", executable:"C:\\Program Files\\Codex\\resources\\codex.exe"},
    {tool:"claude", label:"Claude Code", available:true, source:"auto", executable:"C:\\bin\\claude.exe"},
    {tool:"antigravity", label:"Antigravity", available:false, source:"none"},
  ];
  const {page, calls} = await setup(t, false, {
    ...modelState,
    view: "connect",
    cli_runner: {
      detected_tools: desktopTools,
      allowed_auto_tools: ["claude"],
      auto_run_enabled: true,
      auto_run_tool: null,
      permission_mode: "workspace_auto",
      runs: [],
    },
  });

  await page.getByText("Available · Desktop").waitFor();
  const group = page.getByRole("group", {name:"Allowed auto-run tools"});
  await group.getByRole("button", {name:"Codex", exact:true}).click();
  assert.deepEqual((await calls()).at(-1), {
    command: "set_agent_task_allowed_auto_tools",
    args: {tools:["codex", "claude"]},
  });

  await group.getByRole("button", {name:"Claude Code", exact:true}).click();
  assert.deepEqual((await calls()).at(-1), {
    command: "set_agent_task_allowed_auto_tools",
    args: {tools:[]},
  });
});

test("connect agent blocks auto-run toggle when allow-list is empty and allows revoking unavailable checked tools", async t => {
  const mixedTools = [
    {tool:"codex", label:"Codex", available:false, source:"none"},
    {tool:"claude", label:"Claude Code", available:true, source:"auto", executable:"C:\\bin\\claude.exe"},
  ];
  const {page, calls} = await setup(t, false, {
    ...modelState,
    view: "connect",
    cli_runner: {
      detected_tools: mixedTools,
      allowed_auto_tools: ["codex"],
      auto_run_enabled: false,
      auto_run_tool: null,
      permission_mode: "workspace_auto",
      runs: [],
    },
  });

  // P0-02: No available tool is allowed -> total switch is disabled and hint is shown.
  const toggle = page.getByRole("switch", {name:"Auto-start tasks after confirmation"});
  assert.equal(await toggle.isDisabled(), true);
  await page.getByText("Select at least one available tool below before turning on automatic execution").waitFor();

  // P1-04: Unavailable Codex is checked, so user CAN still click to revoke it.
  const group = page.getByRole("group", {name:"Allowed auto-run tools"});
  const codexBtn = group.getByRole("button", {name:"Codex", exact:true});
  assert.equal(await codexBtn.isDisabled(), false);
  await codexBtn.click();
  assert.deepEqual((await calls()).at(-1), {
    command: "set_agent_task_allowed_auto_tools",
    args: {tools:[]},
  });

  // Edge case: when auto_run_enabled is already true but no available tool remains allowed, show explicit warning.
  const {page: pageOn} = await setup(t, false, {
    ...modelState,
    view: "connect",
    cli_runner: {
      detected_tools: mixedTools,
      allowed_auto_tools: [],
      auto_run_enabled: true,
      auto_run_tool: null,
      permission_mode: "workspace_auto",
      runs: [],
    },
  });
  await pageOn.getByText("Automatic execution is on, but no currently available tool is allowed; tasks will stay queued").waitFor();
});

test("unavailable targeted task disables direct run and targeted launch passes expectedChangeSeq", async t => {
  const onlyClaude = [
    {tool:"claude", label:"Claude Code", available:true, source:"auto", executable:"C:\\bin\\claude.exe"},
    {tool:"codex", label:"Codex", available:false, source:"none"},
  ];
  const unavailableTargetTask = {
    ...modelTask,
    last_change_seq: 11,
    target_worker: "codex",
    effective_target_worker: "codex",
    routing_generation: 0,
    spec: {...modelTask.spec, target_worker: "codex"},
  };
  const {page, calls} = await setup(t, false, {
    ...modelState,
    view: "page",
    cli_runner: {
      detected_tools: onlyClaude,
      allowed_auto_tools: ["claude"],
      auto_run_enabled: false,
      auto_run_tool: "claude",
      permission_mode: "workspace_auto",
      runs: [],
    },
    taskRows: [unavailableTargetTask],
  });

  // P1-05: Direct run button is disabled when targeted Codex is unavailable (no silent fallback to Claude).
  const runBtn = page.getByRole("button", {name:"Run now"});
  assert.equal(await runBtn.isDisabled(), true);

  // Reassigning an unavailable targeted task goes through the single inline route control above.
  assert.equal(await page.getByRole("button", {name:/Choose tool and model/}).count(), 0);
  await page.getByRole("button", {name:"Execution tool · Codex"}).click();
  await page.getByRole("button", {name:"Claude Code", exact:true}).click();
  assert.deepEqual((await calls()).at(-1), {
    command: "override_agent_task_worker",
    args: {taskId:"qa", newTool:"claude", expectedChangeSeq:11},
  });

  // Ready targeted task omits explicit tool override when unchanged and sends expectedChangeSeq (P1-06).
  const readyClaudeTask = {
    ...unavailableTargetTask,
    last_change_seq: 12,
    target_worker: "claude",
    effective_target_worker: "claude",
    spec: {...modelTask.spec, target_worker: "claude"},
  };
  const {page: page2, calls: calls2} = await setup(t, false, {
    ...modelState,
    view: "page",
    cli_runner: {
      detected_tools: onlyClaude,
      allowed_auto_tools: ["claude"],
      auto_run_enabled: false,
      auto_run_tool: "claude",
      permission_mode: "workspace_auto",
      runs: [],
    },
    taskRows: [readyClaudeTask],
  });
  await page2.getByRole("button", {name:"Run now"}).click();
  assert.deepEqual((await calls2()).at(-1), {
    command: "run_agent_task_with_cli",
    args: {taskId:"qa", model:undefined, expectedChangeSeq:12},
  });
});

test("model search promotes existing exact ID over suffixed recent match and syncs Tab + ArrowDown + Enter focus", async t => {
  const {page} = await setup(t, false, {
    ...modelState,
    view: "page",
    cli_models: {
      configured: {},
      recent: {codex: ["gpt-6.3-astra"]},
      available: {codex: ["gpt-6.3"]},
      model_labels: {},
      effort_options: {},
    },
    taskRows: [modelTask],
  });
  const choose = page.getByRole("button", {name:/Choose tool and model/});
  await choose.click();
  const search = page.getByRole("textbox", {name:"Search or enter a model ID"});
  await search.fill("gpt-6.3");

  const items = page.locator("[data-model-item]");
  await items.first().waitFor();
  // P1-10: Existing exact match `gpt-6.3` in available group is promoted ahead of `gpt-6.3-astra` in recent group.
  assert.equal(await items.nth(0).innerText(), "gpt-6.3");
  assert.equal(await items.nth(0).getAttribute("data-highlighted"), "true");
  assert.equal(await items.nth(1).innerText(), "gpt-6.3-astra");

  // P1-11: Tab into first model button, press ArrowDown, then press Enter -> picks second item consistently.
  await search.press("Tab");
  await page.keyboard.press("ArrowDown");
  assert.equal(await items.nth(1).getAttribute("data-highlighted"), "true");
  await page.keyboard.press("Enter");
  assert.equal(await choose.getAttribute("aria-label"), "Choose tool and model · Codex · gpt-6.3-astra");
});

test("external MCP target (Cursor) shows neutral MCP guidance instead of unavailable warning and restores original after override", async t => {
  const cursorTask = {
    ...modelTask,
    last_change_seq: 15,
    target_worker: "cursor",
    effective_target_worker: "cursor",
    routing_generation: 0,
    spec: {...modelTask.spec, target_worker: "cursor"},
  };
  const {page} = await setup(t, false, {...modelState, view:"page", taskRows:[cursorTask]});

  await page.getByRole("button", {name:"Execution tool · Cursor"}).waitFor();
  await page.getByText("Locked to Cursor (other Agents cannot claim it). Copy the prompt for Cursor, or reassign above.").waitFor();
  assert.equal(await page.getByText(/currently unavailable/i).count(), 0);
  assert.equal(await page.getByRole("button", {name:"Run now"}).count(), 0);
  await page.getByRole("button", {name:"Copy for Cursor"}).waitFor();

  // When overridden to Codex, header menu offers restoring back to Cursor.
  const overriddenCursorTask = {
    ...cursorTask,
    last_change_seq: 16,
    routing_override: "codex",
    effective_target_worker: "codex",
    routing_generation: 1,
  };
  const {page: page2, calls: calls2} = await setup(t, false, {...modelState, view:"page", taskRows:[overriddenCursorTask]});
  await page2.getByRole("button", {name:"Execution tool · Codex"}).click();
  await page2.getByRole("button", {name:"Restore original (Cursor)"}).click();
  assert.deepEqual((await calls2()).at(-1), {
    command: "override_agent_task_worker",
    args: {taskId:"qa", newTool:null, expectedChangeSeq:16},
  });
});

test("post-merge unmerged worktree requires destructive discard with forceUnmerged=true while clean merged uses safe cleanup", async t => {
  const postMergeDirtyTask = {
    ...modelTask,
    status: "completed",
    last_change_seq: 21,
    worktree_branch: "muselink/qa-post-merge",
    worktree_merged: true,
    worktree_cleaned: false,
    worktree_has_unmerged: true,
    disk_usage: { record_bytes: 1024, handoff_bytes: 0, worktree_bytes: 4096, total_bytes: 5120 },
  };
  const {page, calls} = await setup(t, false, {
    ...modelState,
    view: "page",
    taskRows: [postMergeDirtyTask],
  });

  await page.getByRole("button", {name:"More task actions"}).click();
  const discardItem = page.getByRole("button", {name:"Discard isolated copy"});
  await discardItem.waitFor();
  assert.equal(await page.getByRole("button", {name:"Clean up copy"}).count(), 0);
  await discardItem.click();
  await page.getByText(/previously merged, but new unmerged changes were made afterward/i).waitFor();
  await page.getByRole("button", {name:"Discard changes"}).click();
  assert.deepEqual((await calls()).at(-1), {
    command: "discard_task_worktree",
    args: {taskId:"qa", forceUnmerged:true, expectedChangeSeq:21},
  });

  // Clean merged worktree still uses safe cleanup with forceUnmerged=false.
  const cleanMergedTask = {
    ...postMergeDirtyTask,
    last_change_seq: 22,
    worktree_has_unmerged: false,
  };
  const {page: page2, calls: calls2} = await setup(t, false, {
    ...modelState,
    view: "page",
    taskRows: [cleanMergedTask],
  });
  await page2.getByRole("button", {name:"More task actions"}).click();
  await page2.getByRole("button", {name:"Clean up copy"}).click();
  await page2.getByRole("button", {name:"Clean up worktree"}).click();
  assert.deepEqual((await calls2()).at(-1), {
    command: "discard_task_worktree",
    args: {taskId:"qa", forceUnmerged:false, expectedChangeSeq:22},
  });
});

test("trash dialog displays delete failure inline inside modal and offers record-only switch", async t => {
  const errText = "Git timed out while exporting the isolated worktree patch; worktree kept.";
  const terminalTask = {
    ...modelTask,
    status: "completed",
    worktree_branch: "muselink/qa-trash",
    worktree_merged: false,
    worktree_cleaned: false,
    worktree_has_unmerged: true,
    disk_usage: { record_bytes: 1024, handoff_bytes: 0, worktree_bytes: 4096, total_bytes: 5120 },
  };
  const {page, calls} = await setup(t, false, {
    ...modelState,
    view: "page",
    taskRows: [terminalTask],
    commandErrors: { delete_agent_task_to_trash: errText },
  });

  await page.getByRole("button", {name:"More task actions"}).click();
  await page.getByRole("button", {name:/Move to (Trash|Recycle Bin)/i}).click();
  const dialog = page.getByRole("dialog");
  await dialog.waitFor();
  await dialog.getByRole("button", {name:/Move to (Trash|Recycle Bin)/i}).click();

  // B9: Error must be visibly rendered inside the modal dialog itself.
  const alert = dialog.getByRole("alert");
  await alert.waitFor();
  assert.ok((await alert.innerText()).includes(errText));

  // Clicking the escape button unchecks worktree cleanup and clears the inline error.
  await dialog.getByRole("button", {name:"Move task record only instead"}).click();
  assert.equal(await dialog.getByRole("alert").count(), 0);
  const wtSwitch = dialog.getByRole("switch");
  assert.equal(await wtSwitch.getAttribute("aria-checked"), "false");
  assert.equal((await calls()).at(-1).command, "delete_agent_task_to_trash");
});

test("hovering another model item while keyboard focus is on a model button keeps highlight synced with Enter", async t => {
  const {page} = await setup(t, false, {
    ...modelState,
    view: "page",
    cli_models: {
      configured: {},
      recent: {codex: ["gpt-6.3-astra"]},
      available: {codex: ["gpt-6.3"]},
      model_labels: {},
      effort_options: {},
    },
    taskRows: [modelTask],
  });
  const choose = page.getByRole("button", {name:/Choose tool and model/});
  await choose.click();
  const search = page.getByRole("textbox", {name:"Search or enter a model ID"});
  await search.fill("gpt-6.3");

  const items = page.locator("[data-model-item]");
  await items.first().waitFor();
  // Focus button 0 (`gpt-6.3`) via Tab, then hover mouse over button 1 (`gpt-6.3-astra`).
  await search.press("Tab");
  await items.nth(1).hover();
  // C3: Highlight must stay on focused button 0 and Enter must select button 0.
  assert.equal(await items.nth(0).getAttribute("data-highlighted"), "true");
  assert.equal(await items.nth(1).getAttribute("data-highlighted"), null);
  await page.keyboard.press("Enter");
  assert.equal(await choose.getAttribute("aria-label"), "Choose tool and model · Codex · gpt-6.3");
});

test("Issue #73: revision heartbeats never livelock slow list_agent_tasks and approval immediately applies authoritative status", async t => {
  const awaitingTask = {
    ...modelTask,
    status: "awaiting_approval",
    last_change_seq: 30,
  };
  const {page, update, calls} = await setup(t, false, {
    ...modelState,
    view: "page",
    revision: 1,
    agent_tasks: {
      ...modelState.agent_tasks,
      change_seq: 30,
      pending_approvals: [{ task_id: awaitingTask.task_id }],
      spaces: [
        {
          space_id: "default",
          name: "默认空间",
          archived: false,
          total_tasks: 1,
          active_tasks: 1,
          archived_tasks: 0,
          awaiting_approval: 1,
          needs_attention: 1,
        },
      ],
    },
    taskRows: [awaitingTask],
  });

  // Initial load completes and shows Confirm task button.
  const confirmBtn = page.getByRole("button", {name:"Confirm task"});
  await confirmBtn.waitFor();
  const initialCalls = await page.evaluate(() => window.listTaskCalls ?? 0);

  // Enable deferred list_agent_tasks and simulate 3 consecutive 1.5s fastPoll revision bumps
  // with unchanged task summary: must NOT fire extra list_agent_tasks calls!
  await page.evaluate(() => { window.deferListTasks = true; });
  await update({ revision: 2 });
  await update({ revision: 3 });
  await update({ revision: 4 });
  assert.equal(
    await page.evaluate(() => window.listTaskCalls ?? 0),
    initialCalls,
    "unchanged snap.revision polls must not trigger extra list_agent_tasks calls",
  );

  // Trigger a real task-changed event while list_agent_tasks is deferred, then trigger another one:
  // single-flight must keep only 1 in-flight call and coalesce trailing dirty without dropping the first response!
  await page.evaluate(() => {
    window.emitTasksChanged(31);
    window.emitTasksChanged(32);
  });
  await page.waitForFunction((n) => (window.listTaskCalls ?? 0) === n, initialCalls + 1);

  // Click Confirm task while list_agent_tasks is STILL stuck deferred!
  await confirmBtn.click();
  // Authoritative return from decide_agent_task_approval must IMMEDIATELY transition UI out of awaiting_approval
  // and remove the Confirm task button BEFORE list_agent_tasks resolves (preventing double-click errors!).
  await page.waitForFunction(() => !document.body.innerText.includes("Confirm task"));
  assert.equal((await calls()).some((c) => c.command === "decide_agent_task_approval"), true);

  // Release the first deferred list_agent_tasks (updating taskRows to queued) and verify trailing coalesced refresh runs once.
  await update({ taskRows: [{ ...awaitingTask, status: "queued", last_change_seq: 99 }] });
  await page.evaluate(() => {
    const fn = window.pendingListTasks?.shift();
    if (fn) fn();
  });
  await page.waitForFunction((n) => (window.listTaskCalls ?? 0) === n, initialCalls + 2);
  await page.evaluate(() => {
    window.deferListTasks = false;
    while (window.pendingListTasks?.length) window.pendingListTasks.shift()();
  });
});

test("Issue #73: opening trash dialog hydrates live disk_usage via single-task get_agent_task", async t => {
  const staleDiskTask = {
    ...modelTask,
    status: "completed",
    worktree_branch: "muselink/qa-hydrate",
    worktree_merged: true,
    worktree_cleaned: false,
    worktree_has_unmerged: false,
    disk_usage: { record_bytes: 0, handoff_bytes: 0, worktree_bytes: 0, total_bytes: 0 },
  };
  const freshDiskTask = {
    ...staleDiskTask,
    worktree_has_unmerged: true,
    disk_usage: { record_bytes: 2048, handoff_bytes: 1024, worktree_bytes: 1048576, total_bytes: 1051648 },
  };
  const {page} = await setup(t, false, {
    ...modelState,
    view: "page",
    taskRows: [staleDiskTask],
    taskDetails: { [staleDiskTask.task_id]: freshDiskTask },
  });

  await page.getByRole("button", {name:"More task actions"}).click();
  await page.getByRole("button", {name:/Move to (Trash|Recycle Bin)/i}).click();
  const dialog = page.getByRole("dialog");
  await dialog.waitFor();
  // Live hydrated worktree size (1.00 MiB) and unmerged warning appear from get_agent_task!
  await dialog.getByText(/1\.00 MiB/).waitFor();
  assert.ok((await page.evaluate(() => window.getTaskCalls ?? 0)) >= 1);
});

const taskPage = {
  ...modelState, view: "page", agent_tasks: { ...modelState.agent_tasks, change_seq: 30 },
};
const completedCopy = {
  ...modelTask, status: "completed", worktree_branch: "muselink/qa",
  worktree_merged: true, worktree_cleaned: false, worktree_has_unmerged: false,
  disk_usage: { record_bytes: 0, handoff_bytes: 0, worktree_bytes: 0, total_bytes: 0 },
};
const liveCopy = {
  ...completedCopy, worktree_has_unmerged: true,
  disk_usage: { record_bytes: 2048, handoff_bytes: 1024, worktree_bytes: 1048576, total_bytes: 1051648 },
};
const trashAction = /Move to (Trash|Recycle Bin)/i;
async function openTaskTrash(page) {
  await page.getByRole("button", {name:"More task actions"}).click();
  await page.getByRole("button", {name:trashAction}).click();
  const dialog = page.getByRole("dialog");
  await dialog.waitFor();
  return dialog;
}

for (const batch of [false, true]) {
  test("Issue #73: stale list cannot restore " + (batch ? "batch" : "single") + " approval actions", async t => {
    const row = {...modelTask, status:"awaiting_approval", last_change_seq:30};
    const rows = batch ? [row, {...row, task_id:"qa2"}] : [row];
    const {page, calls} = await setup(t, false, {...taskPage, taskRows:rows});
    const name = batch ? "Approve all (2)" : "Confirm task";
    const approve = page.getByRole("button", {name, exact:true});
    await approve.waitFor();
    await page.evaluate(() => { window.deferListTasks = true; window.emitTasksChanged(31); });
    await page.waitForFunction(() => window.pendingListTasks?.length === 1);
    await approve.click();
    if (batch) await page.getByRole("alertdialog").getByRole("button", {name, exact:true}).click();
    await page.waitForFunction(n => window.calls.filter(c => c.command === "decide_agent_task_approval").length === n, rows.length);
    await page.evaluate(() => window.pendingListTasks.shift()());
    await page.waitForFunction(() => window.pendingListTasks.length === 1);
    await page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))));
    assert.equal(await page.getByRole("button", {name:"Confirm task", exact:true}).count(), 0);
    await page.evaluate(rows => window.pendingListTasks.shift()(rows), rows.map(r => ({...r, status:"queued", last_change_seq:99})));
    await approve.waitFor({state:"hidden"});
    assert.equal((await calls()).filter(c => c.command === "decide_agent_task_approval").length, rows.length);
  });
}

test("Issue #73: a failed list preserves a coalesced reload and bounds consecutive failures", async t => {
  const {page} = await setup(t, false, {...taskPage, taskRows:[], deferLists:true});
  await page.waitForFunction(() => window.pendingListTasks?.length === 1);
  for (const seq of [31,32]) {
    await page.evaluate(n => {
      window.emitTasksChanged(n);
      window.pendingListTasks.shift()([], "failed");
    }, seq);
    if (seq === 31) await page.waitForFunction(() => window.listTaskCalls === 2);
  }
  assert.equal(await page.evaluate(() => window.listTaskCalls), 2);
  await page.evaluate(() => window.emitTasksChanged(33));
  await page.waitForFunction(() => window.listTaskCalls === 3);
  await page.evaluate(row => window.pendingListTasks.shift()([row]), modelTask);
  await page.getByRole("button", {name:"Run now", exact:true}).waitFor();
});

test("Issue #73: a missing notification target consumes one nonce after a single extra read", async t => {
  const {page, update} = await setup(t, false, {...taskPage, taskRows:[modelTask]});
  await page.getByRole("button", {name:"Run now", exact:true}).waitFor();
  const initial = await page.evaluate(() => window.listTaskCalls);
  await update({focusRequest:{nonce:123, taskId:"archived"}, deferLists:true});
  await page.waitForFunction(() => window.pendingListTasks?.length === 1);
  await page.evaluate(() => window.pendingListTasks.shift()([]));
  await page.waitForFunction(() => window.consumedFocus === 1);
  await update({revision:42});
  assert.equal(await page.evaluate(() => window.listTaskCalls), initial + 1);
});

test("Issue #73: live details preserve record-only choice and never present unmeasured zero as disk usage", async t => {
  const {page, calls} = await setup(t, false, {...taskPage, taskRows:[completedCopy], deferDetails:true});
  await page.getByRole("button", {name:"More task actions"}).click();
  assert.equal(await page.getByText("Disk usage: 0 B", {exact:true}).count(), 0);
  await page.getByRole("button", {name:trashAction}).click();
  const dialog = page.getByRole("dialog");
  const move = dialog.getByRole("button", {name:trashAction});
  const toggle = dialog.getByRole("switch");
  await toggle.click();
  assert.ok(await move.isDisabled());
  await page.evaluate(fresh => window.pendingDetails.shift().resolve(fresh), liveCopy);
  await dialog.getByText(/1\.00 MiB/).waitFor();
  assert.equal(await toggle.getAttribute("aria-checked"), "false");
  await move.click();
  assert.deepEqual((await calls()).at(-1).args, {
    taskId:"qa", includeWorktree:false, forceUnmergedWorktree:false,
  });
});

test("Issue #73: stale, rejected and null trash details cannot authorize cleanup and retry recovers", async t => {
  const {page, calls} = await setup(t, false, {...taskPage, taskRows:[completedCopy], deferDetails:true});
  const first = await openTaskTrash(page);
  await first.getByRole("button", {name:"Cancel"}).click();
  await first.waitFor({state:"hidden"});
  const dialog = await openTaskTrash(page);
  const move = dialog.getByRole("button", {name:trashAction});
  const retry = dialog.getByRole("button", {name:"Retry"});
  await page.evaluate(row => window.pendingDetails.shift().resolve(row), liveCopy);
  assert.ok(await move.isDisabled());
  await page.evaluate(() => window.pendingDetails.shift().reject(new Error("offline")));
  await retry.waitFor();
  assert.ok(await move.isDisabled());
  await retry.click();
  await page.evaluate(() => window.pendingDetails.shift().resolve(null));
  await retry.waitFor();
  assert.ok(await move.isDisabled());
  assert.equal((await calls()).length, 0);
  await retry.click();
  await page.evaluate(row => window.pendingDetails.shift().resolve(row), liveCopy);
  await dialog.getByText(/1\.00 MiB/).waitFor();
  assert.ok(await move.isEnabled());
});

test("archive lets the mouse reach the last task in a long group", async t => {
  const taskRows = Array.from({length:16}, (_, index) => ({
    ...liveCopy, archived:true, task_id:"archived-" + index,
    spec:{...liveCopy.spec, title:"Demo " + index},
  }));
  const {page} = await setup(t, false, {
    ...taskPage, archiveView:true, taskRows,
    agent_tasks:{...taskPage.agent_tasks, spaces:[{...taskPage.agent_tasks.spaces[0], archived_tasks:taskRows.length}]},
  });
  const first = page.getByText("Demo 0", {exact:true});
  const last = page.getByText("Demo 15", {exact:true});
  await first.hover();
  await page.mouse.wheel(0, 1100);
  await page.waitForFunction(() => {
    const buttons = document.querySelectorAll('[role="dialog"] button');
    const last = [...buttons].filter(button => button.textContent.trim() === "Unarchive").at(-1);
    if (!last) return false;
    const box = last.getBoundingClientRect();
    return last.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2));
  });
  assert.ok((await last.boundingBox()).y < 680);
  await page.getByRole("button", {name:"Unarchive", exact:true}).last().click({trial:true});
});

test("Issue #73: archive ignores late and closed responses and supports same-count refresh", async t => {
  const row = {...liveCopy, archived:true};
  const summary = n => ({...taskPage.agent_tasks, spaces:[{...taskPage.agent_tasks.spaces[0], archived_tasks:n}]});
  const {page, update} = await setup(t, false, {
    ...taskPage, archiveView:true, agent_tasks:summary(1), deferLists:true,
  });
  await page.waitForFunction(() => window.pendingListTasks?.length === 1);
  assert.deepEqual(await page.evaluate(() => window.lastListOptions), {spaceId:null,includeArchived:true,includeDiskUsage:true});
  await update({agent_tasks:summary(0)});
  await page.waitForFunction(() => window.pendingListTasks.length === 2);
  await page.evaluate(old => {
    window.pendingListTasks.pop()([]);
    window.pendingListTasks.pop()([old]);
  }, row);
  const refresh = page.getByRole("button", {name:"Refresh", exact:true});
  await page.waitForFunction(() => !document.body.innerText.includes("Loading"));
  assert.equal(await page.getByText("Demo",{exact:true}).count(), 0);
  await refresh.click();
  await update({open:false});
  await update({open:true});
  await page.waitForFunction(() => window.pendingListTasks.length === 2);
  await page.evaluate(old => {
    window.pendingListTasks.pop()([]);
    window.pendingListTasks.pop()([old]);
  }, row);
  await page.waitForFunction(() => !document.body.innerText.includes("Loading"));
  assert.equal(await page.getByText("Demo",{exact:true}).count(), 0);
  await refresh.click();
  await page.evaluate(r => window.pendingListTasks.pop()([r]), row);
  await page.getByText("Demo", {exact:true}).waitFor();
  await update({revision:99});
  assert.equal(await page.evaluate(() => window.listTaskCalls), 5);
});

test("Issue #73: manual refresh rechecks the selected worktree after external merge", async t => {
  const row = {...completedCopy, worktree_merged:false, worktree_has_unmerged:true, last_change_seq:30};
  const {page, update} = await setup(t, false, {...taskPage, taskRows:[row]});
  await page.waitForFunction(() => window.getTaskCalls === 1);
  await update({
    taskRows:[{...row, worktree_has_unmerged:false}],
    taskDetails:{qa:{...completedCopy,last_change_seq:31,disk_usage:liveCopy.disk_usage}},
  });
  await page.getByRole("button",{name:"Refresh",exact:true}).click();
  await page.waitForFunction(() => window.listTaskCalls === 2 && window.getTaskCalls === 2);
  await page.getByRole("button",{name:"More task actions"}).click();
  await page.getByText("Clean up copy",{exact:true}).waitFor();
  assert.equal(await page.getByText("Discard isolated copy",{exact:true}).count(),0);
});

test("reassignment menu strictly uses backend connected_mcp_workers and ignores substring client names", async t => {
  const targeted = {
    ...modelTask,
    last_change_seq: 18,
    target_worker: "codex",
    effective_target_worker: "codex",
    routing_generation: 0,
    spec: {...modelTask.spec, target_worker: "codex"},
  };
  const {page} = await setup(t, false, {
    ...modelState,
    view: "page",
    taskRows: [targeted],
    agent_tasks: {
      ...modelState.agent_tasks,
      connected_mcp_workers: ["cursor"],
      mcp_clients: [
        {
          client_id: "company-mcp",
          name: "company-mcp",
          worker_kind: null,
          first_seen_at: "2026-12-25T00:00:00Z",
          last_seen_at: "2026-12-25T00:00:00Z",
          request_count: 2,
        },
        {
          client_id: "cursor-other",
          name: "cursor-other",
          worker_kind: "cursor-other",
          first_seen_at: "2026-12-25T00:00:00Z",
          last_seen_at: "2026-12-25T00:00:00Z",
          request_count: 1,
        },
        {
          client_id: "cursor",
          name: "cursor/0.49.0",
          worker_kind: "cursor",
          first_seen_at: "2026-12-25T00:00:00Z",
          last_seen_at: "2026-12-25T00:00:00Z",
          request_count: 5,
        },
      ],
    },
  });
  await page.getByRole("button", {name: "Execution tool · Codex"}).click();
  await page.getByText("Connected local MCP").waitFor();
  await page.getByRole("button", {name: "Cursor"}).waitFor();
  assert.equal(await page.getByRole("button", {name: "omp"}).count(), 0);
});

test("remote approval console renders effective_target_worker route on pending collaboration tasks", async t => {
  const {page} = await setup(t, true, {
    has_pin: false,
    pending_approvals: [],
    pending_task_approvals: [
      {
        task_id: "tsk_remote_target_1",
        space_id: "default",
        token_id: "tok_1",
        token_label: "Muse Work",
        target_worker: "claude",
        effective_target_worker: "cursor",
        routing_generation: 1,
        direction: "muse_to_agent",
        from: {kind: "muse", token_id: "tok_1", label: "Muse Work"},
        to: {kind: "agent"},
        title: "Verify remote target display",
        goal: "Ensure mobile reviewer sees effective assigned worker",
        root: "workspace",
        cwd: "app",
        spec_hash: "sha256-demo",
        workspace_mode: "managed_worktree",
        require_plan_review: true,
        acceptance_count: 1,
        out_of_scope_count: 1,
        created_at: "2026-12-25T00:00:00Z",
        expires_in_sec: 300,
      },
    ],
  });
  await page.locator("#task-pending-list").getByText("Muse Work → Cursor").waitFor();
});

test("P2-01: remote approval console localizes collaboration task errors across all four languages", async t => {
  const cases = [
    ["zh-CN", "task_not_awaiting_approval", "不在待确认状态"],
    ["zh-CN", "task is not awaiting approval", "不在待确认状态"],
    ["zh-CN", "task_not_found", "不存在"],
    ["zh-CN", "task_being_deleted", "正在移除"],
    ["zh-CN", "task_approval_expired", "超时失效"],
    ["zh-CN", "agent_tasks_unavailable", "未开启本机 Agent 协作"],
    ["zh-CN", "agent tasks are disabled", "未开启本机 Agent 协作"],
    ["zh-CN", "task_or_space_archived", "已归档"],
    ["zh-CN", "internal_error", "处理失败"],
    ["zh-CN", "unexpected_test_code", "操作未完成"],
    ["en", "task_not_awaiting_approval", "no longer awaiting approval"],
    ["en", "task_or_space_archived", "archived"],
    ["en", "internal_error", "Could not complete"],
    ["en", "unexpected_test_code", "Action could not be completed"],
    ["ja", "task_not_awaiting_approval", "確認待ちではありません"],
    ["ja", "task_or_space_archived", "アーカイブ済み"],
    ["ja", "unexpected_test_code", "操作を完了できませんでした"],
    ["ko", "task_not_awaiting_approval", "확인 대기 상태가 아닙니다"],
    ["ko", "task_or_space_archived", "보관되어"],
    ["ko", "unexpected_test_code", "작업을 완료하지 못했습니다"],
  ];
  for (const [locale, errorCode, expected] of cases) {
    const {page} = await setup(t, true, {
      language: locale,
      has_pin: false,
      pending_approvals: [],
      pending_task_approvals: [
        {
          task_id: `tsk_err_${locale}_${errorCode}`,
          space_id: "default",
          token_id: "tok_1",
          token_label: "Muse",
          title: "Error localization test",
          goal: "Trigger localized error toast",
          root: "work",
          cwd: "repo",
          spec_hash: "sha256-err",
          workspace_mode: "managed_worktree",
          require_plan_review: true,
          acceptance_count: 1,
          out_of_scope_count: 1,
          created_at: "2026-12-26T00:00:00Z",
          expires_in_sec: 300,
        },
      ],
    });
    await page.evaluate((code) => {
      const original = window.fetch;
      window.fetch = (path, options) => {
        if (path.includes("/task-approvals/") && options?.method === "POST") {
          return Promise.resolve(Response.json({ error: code }, { status: 409 }));
        }
        return original(path, options);
      };
    }, errorCode);
    await page.locator(`#task-pending-list button`).first().click();
    await page.locator("#toast").waitFor({ state: "visible" });
    const toast = await page.locator("#toast").textContent();
    assert.ok(toast && toast.includes(expected), `[${locale}/${errorCode}] expected "${expected}", got "${toast}"`);
    assert.ok(!toast.includes(errorCode), `[${locale}/${errorCode}] leaked raw code "${errorCode}"`);
    await page.close();
  }
});

test("Issue #74: remote Full tier allows 1-3 days with exposure callout and blocks >24h without PIN", async t => {
  const {page, update} = await setup(t, true, { exposure: "public", exposure_channel: "cloudflare_named", has_pin: false });
  await page.locator("#timed-switch").click();
  await page.locator("#tm-custom-days-btn").click();
  const daysInput = page.locator("#tm-days-input");
  await daysInput.fill("5");
  await page.locator("#tm-tier-full").click();
  // P2-08: switching Sandbox (5 days) -> Full preserves invalid "5" instead of silently clamping to "3".
  assert.equal(await daysInput.inputValue(), "5");
  assert.equal(await daysInput.getAttribute("aria-invalid"), "true");
  assert.equal(await page.locator("#tm-confirm-btn").isDisabled(), true);
  // P2-09: exposure_channel distinguishes Cloudflare Named Tunnel vs Tailscale Funnel vs Tailscale Serve.
  await page.locator("#tm-exposure-callout").waitFor({ state: "visible" });
  assert.ok((await page.locator("#tm-exposure-callout").textContent()).includes("Cloudflare"));
  await update({ exposure: "public", exposure_channel: "tailscale_funnel" });
  assert.ok((await page.locator("#tm-exposure-callout").textContent()).includes("Tailscale Funnel"));
  await update({ exposure: "tailnet", exposure_channel: "tailscale_serve" });
  assert.ok((await page.locator("#tm-exposure-callout").textContent()).includes("Tailnet"));
  // P2-09: unknown exposure_channel falls back conservatively to legacy exposure="public" (never "local").
  await update({ exposure: "public", exposure_channel: "unknown_future_channel" });
  assert.ok((await page.locator("#tm-exposure-callout").textContent()).includes("公网 HTTPS"));
  await update({ exposure: "local", exposure_channel: "local" });
  await page.locator("#tm-exposure-callout").waitFor({ state: "visible" });
  // Return to public for remaining validation assertions.
  await update({ exposure: "public", exposure_channel: "cloudflare_named" });
  await daysInput.fill("4");
  await page.locator("#tm-preset-900").click();
  await page.locator("#tm-custom-days-btn").click();
  assert.equal(await daysInput.inputValue(), "4");
  assert.equal(await daysInput.getAttribute("aria-invalid"), "true");
  assert.equal(await page.locator("#tm-confirm-btn").isDisabled(), true);
  await daysInput.fill("3");
  assert.equal(await daysInput.getAttribute("aria-invalid"), "false");
  await page.locator("#tm-long-confirm-input").fill("3");
  await page.locator("#tm-ack-checkbox").check();
  await page.locator("#tm-pin-missing-notice").waitFor({ state: "visible" });
  assert.equal(await page.locator("#tm-confirm-btn").isDisabled(), true);
});

test("Issue #74: desktop Full tier allows 1-3 days with exposure callout and rejects 4 days", async t => {
  const {page} = await setup(t, false, {
    desktop: { exec_enabled: true, provider: { kind: "cloudflare_named", tunnel_id: "t1", hostname: "a.example" } },
  });
  await page.locator("#auto-exec-switch").click();
  await page.getByRole("button", { name: "自定义天数", exact: true }).click();
  const daysInput = page.getByRole("spinbutton", { name: /天/ });
  await daysInput.fill("5");
  await page.getByRole("button", { name: "完全放行", exact: true }).click();
  // P2-08: switching Sandbox (5 days) -> Full and re-clicking Custom Days preserves "5".
  assert.equal(await daysInput.inputValue(), "5");
  assert.equal(await daysInput.getAttribute("aria-invalid"), "true");
  await page.getByRole("button", { name: "自定义天数", exact: true }).click();
  assert.equal(await daysInput.inputValue(), "5");
  assert.equal(await daysInput.getAttribute("aria-invalid"), "true");
  await page.locator('[data-slot="exposure-callout"]').waitFor({ state: "visible" });
  assert.ok((await page.locator('[data-slot="exposure-callout"]').textContent()).includes("Cloudflare"));
  // P2-09: switching desktop providerKind resets acknowledged checkbox.
  await daysInput.fill("3");
  assert.equal(await daysInput.getAttribute("aria-invalid"), "false");
  assert.ok((await page.locator("#long-duration-label").textContent()).includes("24 小时"));
  const ackBox = page.locator('[role="dialog"] input[type=checkbox]:not([name])');
  await ackBox.check();
  assert.equal(await ackBox.isChecked(), true);
  await page.evaluate(() => window.renderQA({ desktop: { exec_enabled: true, provider: { kind: "tailscale" } } }));
  assert.equal(await ackBox.isChecked(), false);
});

test("B-01: remote approval console localizes full_grant_conflict across all four languages", async t => {
  const cases = [
    ["zh-CN", "已有其他 Muse 开启了完全放行"],
    ["en", "Another Muse already has an active Full grant"],
    ["ja", "別の Muse で完全自動承認が有効です"],
    ["ko", "다른 Muse에 전체 허용이 이미 활성화되어 있습니다"],
  ];
  for (const [locale, expected] of cases) {
    const {page} = await setup(t, true, { language: locale, run_id: "r1", has_pin: false });
    await page.evaluate(() => {
      const original = window.fetch;
      window.fetch = (path, options) => {
        if (path.endsWith("/timed-grants") && options?.method === "POST") {
          return Promise.resolve(Response.json({ error: "full_grant_conflict" }, { status: 409 }));
        }
        return original(path, options);
      };
    });
    await page.locator("#timed-switch").click();
    await page.locator("#tm-tier-full").click();
    await page.locator("#tm-ack-checkbox").check();
    await page.waitForFunction(() => !document.getElementById("tm-confirm-btn").disabled, null, { timeout: 10000 });
    await page.locator("#tm-confirm-btn").click();
    await page.locator("#tm-error").waitFor({ state: "visible" });
    const msg = await page.locator("#tm-error").textContent();
    assert.ok(msg && msg.includes(expected), `[${locale}] expected "${expected}", got "${msg}"`);
    await page.close();
  }
});

test("C-01: remote approval console localizes full_single_token_only distinctly from full_grant_conflict", async t => {
  const cases = [
    ["zh-CN", "完全放行仅支持逐个 Muse 令牌单独开启", "已有其他 Muse 开启了完全放行"],
    ["en", "only be enabled for one Muse token at a time", "Another Muse already has an active Full grant"],
    ["ja", "Muse トークンごとに 1 つずつ有効にしてください", "別の Muse で完全自動承認が有効です"],
    ["ko", "Muse 토큰 하나씩만 활성화할 수 있습니다", "다른 Muse에 전체 허용이 이미 활성화되어 있습니다"],
  ];
  for (const [locale, expected, forbidden] of cases) {
    const {page} = await setup(t, true, { language: locale, run_id: "r1", has_pin: false });
    await page.evaluate(() => {
      const original = window.fetch;
      window.fetch = (path, options) => {
        if (path.endsWith("/timed-grants") && options?.method === "POST") {
          return Promise.resolve(Response.json({ error: "full_single_token_only" }, { status: 400 }));
        }
        return original(path, options);
      };
    });
    await page.locator("#timed-switch").click();
    await page.locator("#tm-tier-full").click();
    await page.locator("#tm-ack-checkbox").check();
    await page.waitForFunction(() => !document.getElementById("tm-confirm-btn").disabled, null, { timeout: 10000 });
    await page.locator("#tm-confirm-btn").click();
    await page.locator("#tm-error").waitFor({ state: "visible" });
    const msg = await page.locator("#tm-error").textContent();
    assert.ok(msg && msg.includes(expected), `[${locale}] expected "${expected}", got "${msg}"`);
    assert.ok(!msg.includes(forbidden), `[${locale}] must not show conflict message: "${msg}"`);
    await page.close();
  }
});

test("Phase 3: batch accept dialog preselects only clean delivered tasks and prunes stale snapshots", async t => {
  const mkReviewTask = (id, title, seq, latestResult) => ({
    ...modelTask,
    task_id: id,
    space_id: "default",
    status: "awaiting_review",
    last_change_seq: seq,
    spec: { ...modelTask.spec, title },
    latest_result: latestResult,
  });
  const mkResult = (taskId, driftWarnings) => ({
    task_id: taskId,
    status: "awaiting_review",
    revision: 1,
    git_evidence: {
      git_available: true,
      workspace_mode: "inplace",
      new_commits: [],
      task_changed_files: ["src/app.ts"],
      preexisting_dirty_files: [],
      sensitive_paths_touched: [],
      out_of_scope_paths_touched: [],
      diff_stat: "1 file changed",
      drift_warnings: driftWarnings,
      evidence_complete: true,
    },
    handoff_files: [],
    verification_runs: [],
    checklist: [{ criterion: "ok", status: "passed", evidence: "" }],
    failed_attempts: [],
    unverified: [],
    side_effects: [],
    summary: "done",
    summary_truncated: false,
    submitted_at: "2026-12-26T00:00:00Z",
  });

  // 1. All-drift -> 0 preselected.
  const drift1 = mkReviewTask("tsk_ba_d1", "Drift One", 10, mkResult("tsk_ba_d1", ["drift!"]));
  const drift2 = mkReviewTask("tsk_ba_d2", "Drift Two", 11, mkResult("tsk_ba_d2", ["drift!"]));
  const {page, update, calls} = await setup(t, false, {
    ...modelState,
    language: "zh-CN",
    view: "page",
    taskRows: [drift1, drift2],
  });
  await page.getByRole("button", { name: "批量验收（2）" }).click();
  let dialog = page.getByRole("dialog");
  assert.equal(await dialog.locator('input[type="checkbox"]:checked').count(), 0);
  await dialog.getByRole("button", { name: "取消" }).click();

  // 2. Drift + missing result -> 0 preselected, missing-result badge visible.
  const missing = mkReviewTask("tsk_ba_m1", "No Result", 12, null);
  await update({ taskRows: [drift1, missing] });
  await page.evaluate(() => window.emitTasksChanged(2));
  await page.getByRole("button", { name: "批量验收（2）" }).click();
  dialog = page.getByRole("dialog");
  assert.equal(await dialog.locator('input[type="checkbox"]:checked').count(), 0);
  await dialog.getByText("缺少交付结果").waitFor();
  await dialog.getByRole("button", { name: "取消" }).click();

  // 2b. Missing version sequence -> checkbox disabled & warning badge visible.
  const noSeqTask = { ...mkReviewTask("tsk_ba_ns", "No Seq", 13, mkResult("tsk_ba_ns", [])), last_change_seq: undefined };
  await update({ taskRows: [drift1, noSeqTask] });
  await page.evaluate(() => window.emitTasksChanged(25));
  await page.getByRole("button", { name: "批量验收（2）" }).click();
  dialog = page.getByRole("dialog");
  assert.equal(await dialog.locator('input[type="checkbox"]:checked').count(), 0);
  await dialog.getByText("缺少版本序号").waitFor();
  assert.equal(await dialog.locator('input[type="checkbox"]').nth(1).isDisabled(), true);
  await dialog.getByRole("button", { name: "取消" }).click();

  // 3. Drift + clean -> only clean preselected; bumping last_change_seq prunes & shows notice.
  const cleanResult = mkResult("tsk_ba_c1", []);
  const clean = mkReviewTask("tsk_ba_c1", "Clean Task", 20, cleanResult);
  await update({
    taskRows: [drift1, clean],
    batchAcceptOutcome: { accepted_ids: [], skipped: [{ task_id: "tsk_ba_c1", reason: "task_changed" }] },
  });
  await page.evaluate(() => window.emitTasksChanged(3));
  await page.getByRole("button", { name: "批量验收（2）" }).click();
  dialog = page.getByRole("dialog");
  assert.equal(await dialog.locator('input[type="checkbox"]:checked').count(), 1);
  // Bump clean task sequence while dialog is open -> auto-uncheck & show notice.
  await update({ taskRows: [drift1, mkReviewTask("tsk_ba_c1", "Clean Task", 21, cleanResult)] });
  await page.evaluate(() => window.emitTasksChanged(4));
  await dialog.getByRole("status").waitFor();
  assert.equal(await dialog.locator('input[type="checkbox"]:checked').count(), 0);
  // Re-check updated task and submit -> sends expected snapshot { items: [{ task_id, expected_space_id, expected_change_seq }], note: null }.
  await dialog.locator('input[type="checkbox"]').nth(1).check();
  await dialog.getByRole("button", { name: "验收已选（1）" }).click();
  const batchCall = (await calls()).find((c) => c.command === "batch_accept_agent_tasks");
  assert.deepEqual(batchCall.args, {
    items: [{ task_id: "tsk_ba_c1", expected_space_id: "default", expected_change_seq: 21 }],
    note: null,
  });
  await dialog.getByTestId("batch-accept-skipped-list").waitFor();
  await dialog.getByText("tsk_ba_c1").waitFor();
  await dialog.locator('[data-slot="dialog-footer"]').getByRole("button", { name: "关闭" }).click();

  // 4. P1-05: 4 skipped tasks including 2 identical titles -> dialog stays open and shows ALL task IDs and reasons.
  const dup1 = mkReviewTask("t-dup-1", "Duplicate Task", 30, mkResult("t-dup-1", []));
  const dup2 = mkReviewTask("t-dup-2", "Duplicate Task", 31, mkResult("t-dup-2", []));
  const sk3 = mkReviewTask("t-3", "Third Task", 32, mkResult("t-3", []));
  const sk4 = mkReviewTask("t-4", "Fourth Task", 33, mkResult("t-4", []));
  await update({
    taskRows: [dup1, dup2, sk3, sk4],
    batchAcceptOutcome: {
      accepted_ids: [],
      skipped: [
        { task_id: "t-dup-1", reason: "task_changed" },
        { task_id: "t-dup-2", reason: "space_changed" },
        { task_id: "t-3", reason: "not_awaiting_review" },
        { task_id: "t-4", reason: "task_archived" },
      ],
    },
  });
  await page.evaluate(() => window.emitTasksChanged(30));
  await page.getByRole("button", { name: "批量验收（4）" }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "验收已选（4）" }).click();
  const skippedList = dialog.getByTestId("batch-accept-skipped-list");
  await skippedList.waitFor();
  for (const [id, reason] of [
    ["t-dup-1", "内容已更新"],
    ["t-dup-2", "已移出原空间"],
    ["t-3", "状态已变化"],
    ["t-4", "已归档"],
  ]) {
    await skippedList.getByText(id).waitFor();
    await skippedList.getByText(reason).waitFor();
  }
  assert.equal(await skippedList.getByText("Duplicate Task").count(), 2);
  await dialog.locator('[data-slot="dialog-footer"]').getByRole("button", { name: "关闭" }).click();
  await dialog.waitFor({ state: "hidden" });

  // 5. >50 selected tasks automatically chunk into 50 + 5 backend calls without exceeding backend limit.
  const manyTasks = Array.from({ length: 55 }, (_, i) =>
    mkReviewTask(`tsk_chunk_${i}`, `Chunk Task ${i}`, 100 + i, mkResult(`tsk_chunk_${i}`, [])),
  );
  const callsBeforeChunk = (await calls()).filter((c) => c.command === "batch_accept_agent_tasks").length;
  await update({
    taskRows: manyTasks,
    batchAcceptOutcome: { accepted_ids: ["ok"], skipped: [] },
  });
  await page.evaluate(() => window.emitTasksChanged(160));
  await page.getByRole("button", { name: "批量验收（55）" }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "验收已选（55）" }).click();
  await dialog.waitFor({ state: "hidden" });
  const chunkCalls = (await calls())
    .filter((c) => c.command === "batch_accept_agent_tasks")
    .slice(callsBeforeChunk);
  assert.equal(chunkCalls.length, 2);
  assert.equal(chunkCalls[0].args.items.length, 50);
  assert.equal(chunkCalls[1].args.items.length, 5);

  // 6. P1-01a: 101 tasks where chunk 1 accepts 49 + skips 1 and chunk 2 fails ->
  // shows full 4-group summary (49 accepted, 1 skipped, 50 uncertain, 1 unsent) and refreshes list.
  const tasks101 = Array.from({ length: 101 }, (_, i) =>
    mkReviewTask(`tsk_p101_${i}`, `P101 Task ${i}`, 300 + i, mkResult(`tsk_p101_${i}`, [])),
  );
  await update({
    taskRows: tasks101,
    batchAcceptOutcome: null,
    batchAcceptOutcomes: [
      {
        ok: true,
        data: {
          accepted_ids: tasks101.slice(0, 49).map((x) => x.task_id),
          skipped: [{ task_id: "tsk_p101_49", reason: "task_changed" }],
        },
      },
      { ok: false, error: "chunk2 failed" },
    ],
  });
  await page.evaluate(() => window.emitTasksChanged(400));
  const listCallsBefore101 = await page.evaluate(() => window.listTaskCalls ?? 0);
  await page.getByRole("button", { name: "批量验收（101）" }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "验收已选（101）" }).click();
  const list101 = dialog.getByTestId("batch-accept-skipped-list");
  await list101.waitFor();
  await dialog.getByText("已验收 49 条，跳过 1 条，结果未确认 50 条，未发送 1 条。").waitFor();
  await dialog.getByText("chunk2 failed").waitFor();
  assert.equal(await list101.locator('[data-testid="batch-accept-uncertain-item"]').count(), 50);
  assert.equal(await list101.locator('[data-testid="batch-accept-unsent-item"]').count(), 1);
  assert.ok((await page.evaluate(() => window.listTaskCalls ?? 0)) > listCallsBefore101);
  await dialog.locator('[data-slot="dialog-footer"]').getByRole("button", { name: "关闭" }).click();

  // 7. P1-01b: 3 tasks where chunk 1 throws with 0 prior results -> STILL refreshes list & marks 3 uncertain.
  const tasks3 = [
    mkReviewTask("tsk_throw_0", "Throw Task 0", 500, mkResult("tsk_throw_0", [])),
    mkReviewTask("tsk_throw_1", "Throw Task 1", 501, mkResult("tsk_throw_1", [])),
    mkReviewTask("tsk_throw_2", "Throw Task 2", 502, mkResult("tsk_throw_2", [])),
  ];
  await update({
    taskRows: tasks3,
    batchAcceptOutcomes: [{ throwError: "ipc lost" }],
  });
  await page.evaluate(() => window.emitTasksChanged(510));
  const listCallsBeforeThrow = await page.evaluate(() => window.listTaskCalls ?? 0);
  await page.getByRole("button", { name: "批量验收（3）" }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "验收已选（3）" }).click();
  const throwList = dialog.getByTestId("batch-accept-skipped-list");
  await throwList.waitFor();
  await dialog.getByText("ipc lost").waitFor();
  assert.equal(await throwList.locator('[data-testid="batch-accept-uncertain-item"]').count(), 3);
  assert.ok((await page.evaluate(() => window.listTaskCalls ?? 0)) > listCallsBeforeThrow);
  await dialog.locator('[data-slot="dialog-footer"]').getByRole("button", { name: "关闭" }).click();

  // 8. P1-01c: Mid-submit push removes 1 of 3 items -> button count & checkboxes stay synchronized.
  const tasksMid = [
    mkReviewTask("tsk_mid_0", "Mid Task 0", 600, mkResult("tsk_mid_0", [])),
    mkReviewTask("tsk_mid_1", "Mid Task 1", 601, mkResult("tsk_mid_1", [])),
    mkReviewTask("tsk_mid_2", "Mid Task 2", 602, mkResult("tsk_mid_2", [])),
  ];
  await update({
    taskRows: tasksMid,
    batchAcceptOutcomes: [{ defer: true }],
  });
  await page.evaluate(() => window.emitTasksChanged(610));
  await page.getByRole("button", { name: "批量验收（3）" }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "验收已选（3）" }).click();
  await page.waitForFunction(() => (window.pendingBatchAccept?.length ?? 0) === 1);
  // Push removes tsk_mid_2 while submission is in-flight.
  await update({ taskRows: tasksMid.slice(0, 2) });
  await page.evaluate(() => window.emitTasksChanged(611));
  await page.waitForFunction(
    () => document.querySelectorAll('[role="dialog"] input[type="checkbox"]').length === 2,
  );
  assert.equal(await dialog.locator('input[type="checkbox"]:checked').count(), 2);
  await dialog.getByRole("button", { name: "验收已选（2）" }).waitFor();
  // Resolve deferred call as failed -> stays open in resultSummary mode and closes cleanly.
  await page.evaluate(() => window.pendingBatchAccept.shift().resolve({ ok: false, error: "aborted" }));
  await dialog.getByTestId("batch-accept-skipped-list").waitFor();
  await dialog.locator('[data-slot="dialog-footer"]').getByRole("button", { name: "关闭" }).click();

  // 9. P1-01d: Same-ID last_change_seq bump mid-submit keeps 3 rows, syncs 2 checked & button (2),
  // empty error falls back to localized text, and failed batch never auto-retries.
  await update({
    taskRows: tasksMid,
    batchAcceptOutcomes: [{ defer: true }],
  });
  await page.evaluate(() => window.emitTasksChanged(620));
  const callsBeforeSeqBump = (await calls()).filter((c) => c.command === "batch_accept_agent_tasks").length;
  await page.getByRole("button", { name: "批量验收（3）" }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "验收已选（3）" }).click();
  await page.waitForFunction(() => (window.pendingBatchAccept?.length ?? 0) === 1);
  const bumpedRows = [
    tasksMid[0],
    tasksMid[1],
    mkReviewTask("tsk_mid_2", "Mid Task 2", 603, mkResult("tsk_mid_2", [])),
  ];
  await update({ taskRows: bumpedRows });
  await page.evaluate(() => window.emitTasksChanged(621));
  await page.waitForFunction(
    () => document.querySelectorAll('[role="dialog"] input[type="checkbox"]:checked').length === 2,
  );
  assert.equal(await dialog.locator('input[type="checkbox"]').count(), 3);
  await dialog.getByRole("button", { name: "验收已选（2）" }).waitFor();
  await page.evaluate(() => window.pendingBatchAccept.shift().resolve({ ok: false, error: "" }));
  await dialog.getByTestId("batch-accept-skipped-list").waitFor();
  await dialog.getByRole("alert").getByText("请求失败").waitFor();
  const callsAfterSeqBump = (await calls()).filter((c) => c.command === "batch_accept_agent_tasks").length;
  assert.equal(callsAfterSeqBump, callsBeforeSeqBump + 1);
  await dialog.locator('[data-slot="dialog-footer"]').getByRole("button", { name: "关闭" }).click();
});

test("Issue #75: remote approval console renders WorkBuddy, CodeBuddy, and DeepSeek Harness routes", async t => {
  const {page} = await setup(t, true, {
    has_pin: false,
    pending_approvals: [],
    pending_task_approvals: [
      ["workbuddy", "WorkBuddy"],
      ["codebuddy", "CodeBuddy"],
      ["dsh", "DeepSeek Harness"],
    ].map(([worker, _label], idx) => ({
      task_id: `tsk_i75_${idx}`,
      space_id: "default",
      token_id: "tok_1",
      token_label: "Muse",
      target_worker: worker,
      effective_target_worker: worker,
      routing_generation: 0,
      direction: "muse_to_agent",
      from: {kind: "muse", token_id: "tok_1", label: "Muse"},
      to: {kind: "agent"},
      title: `Route ${worker}`,
      goal: "Check label",
      root: "work",
      cwd: "repo",
      spec_hash: "sha256-i75",
      workspace_mode: "managed_worktree",
      require_plan_review: true,
      acceptance_count: 1,
      out_of_scope_count: 1,
      created_at: "2026-12-26T00:00:00Z",
      expires_in_sec: 300,
    })),
  });
  for (const label of ["WorkBuddy", "CodeBuddy", "DeepSeek Harness"]) {
    await page.locator("#task-pending-list").getByText(`Muse → ${label}`).waitFor();
  }
});

for (const remote of [false, true]) {
  const surface = remote ? "remote" : "desktop";
  test(`${surface}: per-grant Adjust button preselects token and tier when all tokens are granted`, async t => {
    const activeTokens = tokens.slice(0, 2);
    const activeGrants = [
      { ...grant("A"), tier: "sandbox" },
      { ...grant("B"), tier: "full", expires_at_ms: Date.now() + 2 * 86400 * 1000 },
    ];
    const { page } = await setup(t, remote, {
      tokens: activeTokens,
      timed_grants: activeGrants,
      has_pin: false,
    });
    if (remote) {
      assert.equal(await page.locator("#timed-add-row").isVisible(), false);
      await page.locator("#timed-list .btn-outline").nth(1).click();
      assert.equal(await page.locator("#tm-tier-full").evaluate(el => el.classList.contains("active")), true);
      assert.equal(await page.locator('[name="tm-token-choice"]').nth(1).isChecked(), true);
    } else {
      assert.equal(await page.getByRole("button", { name: "+ 为其他 Muse 开启" }).count(), 0);
      await page.getByRole("button", { name: "调整", exact: true }).nth(1).click();
      const dialog = page.getByRole("dialog");
      await dialog.getByRole("heading", { name: "要开启完全放行吗？" }).waitFor();
      assert.equal(await dialog.locator('[name="timed-grant-token"]').nth(1).isChecked(), true);
    }
  });
}

test("tasks: batch accept quick selection bar handles clean only, select all, clear, and drift warning", async t => {
  const makeReviewTask = (id, title, driftWarnings = []) => ({
    ...modelTask,
    task_id: id,
    space_id: "default",
    status: "awaiting_review",
    last_change_seq: 10,
    spec: { ...modelTask.spec, title },
    latest_result: {
      task_id: id,
      status: "awaiting_review",
      revision: 1,
      git_evidence: {
        git_available: true,
        workspace_mode: "managed_worktree",
        new_commits: [],
        task_changed_files: [],
        preexisting_dirty_files: [],
        sensitive_paths_touched: [],
        out_of_scope_paths_touched: [],
        diff_stat: "",
        drift_warnings: driftWarnings,
        evidence_complete: true,
      },
      verification_runs: [],
      checklist: [],
      summary: "ok",
      summary_truncated: false,
      submitted_at: "2026-12-26T00:00:00Z",
    },
  });
  const rows = [
    makeReviewTask("tsk_qs_1", "Clean 1"),
    makeReviewTask("tsk_qs_2", "Clean 2"),
    makeReviewTask("tsk_qs_3", "Drift 1", ["external change"]),
  ];
  const { page } = await setup(t, false, {
    ...modelState,
    language: "zh-CN",
    view: "page",
    taskRows: rows,
    taskDetails: Object.fromEntries(rows.map(r => [r.task_id, r])),
  });
  await page.getByRole("button", { name: "批量验收（3）" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByText("共 3 条待验收").waitFor();
  await dialog.getByText("含告警 1 条").waitFor();
  await dialog.getByRole("button", { name: "验收已选（2）" }).waitFor();

  await dialog.getByRole("button", { name: "全选", exact: true }).click();
  await dialog.getByRole("button", { name: "验收已选（3）" }).waitFor();
  await dialog.getByText("已勾选 1 条含漂移警告或缺少交付结果的任务，请确认已逐项核对。").waitFor();

  await dialog.getByRole("button", { name: "仅选干净项", exact: true }).click();
  await dialog.getByRole("button", { name: "验收已选（2）" }).waitFor();
  assert.equal(await dialog.getByText("已勾选 1 条含漂移警告或缺少交付结果的任务，请确认已逐项核对。").count(), 0);

  await dialog.getByRole("button", { name: "全选", exact: true }).click();
  await dialog.getByRole("button", { name: "清空", exact: true }).click();
  await dialog.getByRole("button", { name: "验收已选（0）" }).waitFor();
  assert.equal(await dialog.getByRole("button", { name: "验收已选（0）" }).isDisabled(), true);
});

test("Phase 5 P2-01/02/03: remote mixed banner, live badge language switch, and cross-poll Adjust focus recovery", async t => {
  const activeTokens = tokens.slice(0, 2);
  const mixedGrants = [
    { ...grant("A"), tier: "sandbox" },
    { ...grant("B"), tier: "full", expires_at_ms: Date.now() + 2 * 86400 * 1000 },
  ];
  const { page, update } = await setup(t, true, {
    tokens: activeTokens,
    timed_grants: mixedGrants,
    has_pin: false,
  });

  // P2-01 + P2-02: mixed Full + Sandbox banner never implies both are Full, and conn-badge updates immediately on language switch.
  const expectedByLocale = [
    ["zh-CN", "另含 1 个沙箱免审批", "监听中"],
    ["en", "+1 sandbox", "Listening"],
    ["ja", "ほかサンドボックス 1 件", "監視中"],
    ["ko", "샌드박스 1개 포함", "대기 중"],
  ];
  for (const [locale, bannerSub, connLabel] of expectedByLocale) {
    await page.locator("#lang-toggle-btn").click();
    await page.locator(`.lang-option[data-lang="${locale}"]`).click();
    const bannerText = await page.locator("#timed-banner").innerText();
    assert.ok(bannerText.includes(bannerSub), `[${locale}] expected "${bannerSub}" in "${bannerText}"`);
    assert.equal(await page.locator("#conn-badge").innerText(), connLabel);
  }

  // P2-03: opening Adjust for B, surviving a poll DOM rebuild, then cancelling restores focus to the rebuilt Adjust button for B.
  await page.locator('#timed-list [data-adjust-token-id="B"]').click();
  await update({ seq: 11, timed_grants: mixedGrants });
  await page.locator("#tm-cancel-btn").click();
  const focusedToken = await page.evaluate(() => document.activeElement?.dataset?.adjustTokenId ?? null);
  assert.equal(focusedToken, "B");

  // P2-03 fallback: if B's grant disappears mid-dialog, focus falls back cleanly to #timed-switch.
  await page.locator('#timed-list [data-adjust-token-id="B"]').click();
  await update({ seq: 12, timed_grants: [mixedGrants[0]] });
  await page.locator("#tm-cancel-btn").click();
  const fallbackId = await page.evaluate(() => document.activeElement?.id ?? null);
  assert.equal(fallbackId, "timed-switch");
});

test("v0.7.5 mesh safety notice: layered Connection checklist, per-OS help tooltip, and separate Serve/Funnel/Cloudflare exposure copy", async t => {
  // 1. Desktop Connection page (Windows): Serve shows plain-language notice + `?` per-OS hardening tooltip + read-only mesh audit button.
  const { page, update } = await setup(t, false, {
    view: "connection",
    platform: "windows",
    desktop: { exec_enabled: true, provider: { kind: "tailscale_serve", tunnel_id: "", hostname: "", https_port: 8443 } },
  });
  const notice = page.locator('[data-slot="tailscale-mesh-notice"]');
  await notice.waitFor({ state: "visible" });
  const serveText = await notice.innerText();
  assert.ok(serveText.includes("同网设备默认可互访"));
  assert.ok(serveText.includes("文件共享或远程桌面"));
  await notice.getByRole("button", { name: "只读自查" }).waitFor({ state: "visible" });

  // Hovering the `?` icon reveals the OS-specific hardening tooltip with the active port.
  const helpBtn = notice.locator('[data-slot="tailscale-mesh-help"]');
  await helpBtn.hover();
  const winTip = await page.locator('[role="tooltip"]').innerText();
  assert.ok(winTip.includes("Windows 收紧方式"));
  assert.ok(winTip.includes("135/139/445"));
  assert.ok(winTip.includes("3389"));
  assert.ok(winTip.includes("HTTPS :8443"));

  // macOS platform switches tooltip to macOS paths (and warns against Shields Up).
  await update({ platform: "macos" });
  await helpBtn.hover();
  const macTip = await page.locator('[role="tooltip"]').innerText();
  assert.ok(macTip.includes("系统设置 → 通用 → 共享"));
  assert.ok(macTip.includes("5900"));
  assert.ok(macTip.includes("Shields Up"));
  assert.ok(!macTip.includes("3389"));

  // Linux platform switches tooltip to ufw/firewalld/nftables & tailscale0.
  await update({ platform: "linux" });
  await helpBtn.hover();
  const linuxTip = await page.locator('[role="tooltip"]').innerText();
  assert.ok(linuxTip.includes("tailscale0"));
  assert.ok(linuxTip.includes("ufw / firewalld / nftables"));
  assert.ok(!linuxTip.includes("系统设置 → 通用 → 共享"));

  // Funnel shows distinct copy (public + Tailscale network), not Serve copy.
  await update({ platform: "windows", desktop: { exec_enabled: true, provider: { kind: "tailscale", tunnel_id: "", hostname: "", https_port: 443 } } });
  const funnelText = await notice.innerText();
  assert.ok(funnelText.includes("Funnel 公网可达"));
  assert.ok(!funnelText.includes("同网设备默认可互访"));

  // Cloudflare hides Tailscale mesh notice completely.
  await update({ desktop: { exec_enabled: true, provider: { kind: "cloudflare_named", tunnel_id: "t1", hostname: "a.example", https_port: 443 } } });
  assert.equal(await notice.count(), 0);

  // 2. Remote approval modal: Serve / Funnel / Cloudflare each have distinct, non-mixed exposure descriptions.
  const remote = await setup(t, true, { exposure: "public", exposure_channel: "cloudflare_named", has_pin: true });
  await remote.page.locator("#timed-switch").click();
  await remote.page.locator("#tm-tier-full").click();
  const cfDesc = await remote.page.locator("#tm-exposure-desc").innerText();
  assert.ok(cfDesc.includes("公网可达"));
  assert.ok(!cfDesc.includes("Tailnet"));

  await remote.update({ exposure: "public", exposure_channel: "tailscale_funnel" });
  const fnDesc = await remote.page.locator("#tm-exposure-desc").innerText();
  assert.ok(fnDesc.includes("公网可达"));
  assert.ok(fnDesc.includes("Tailnet"));

  await remote.update({ exposure: "tailnet", exposure_channel: "tailscale_serve" });
  const svDesc = await remote.page.locator("#tm-exposure-desc").innerText();
  assert.ok(svDesc.includes("Tailnet"));
  assert.ok(svDesc.includes("文件共享或远程桌面"));
});

test("v0.8.0 Phase 1b: Direction A advice card hides suggested_options, forwards evaluate_advice, and never blocks approve/accept", async t => {
  const advisedTask = {
    ...modelTask,
    task_id: "tsk_adv_1",
    status: "awaiting_review",
    worker: { worker_kind: "codex", worker_id: "w1", worker_name: "Codex" },
    assistant_advices: [
      {
        id: "adv_1",
        actor: "muse:Blue",
        stance: "caution",
        summary: "Please double-check edge case handling.",
        referenced_guardrails: [],
        suggested_options: ["Draft Choice A", "Draft Choice B"],
        task_status: "awaiting_review",
        created_at: "2026-12-28T00:00:00Z",
      },
      {
        id: "adv_2",
        actor: "muse:Blue",
        stance: "support",
        summary: "Core auth validation looks clean.",
        referenced_guardrails: [],
        suggested_options: [],
        task_status: "awaiting_review",
        created_at: "2026-12-28T00:01:00Z",
      },
    ],
    advice_eval_count: 0,
    latest_result: {
      task_id: "tsk_adv_1",
      status: "awaiting_review",
      revision: 1,
      git_evidence: {
        git_available: true,
        server_finalized_commit: true,
        has_uncommitted_changes: false,
        workspace_mode: "managed_worktree",
        branch: "muselink/tsk_adv_1",
        base_commit: "aaa111",
        head_commit: "bbb222",
        new_commits: [],
        task_changed_files: [],
        preexisting_dirty_files: [],
        sensitive_paths_touched: [],
        out_of_scope_paths_touched: [],
        diff_stat: "",
        drift_warnings: [],
        evidence_complete: true,
      },
      verification_runs: [],
      checklist: [],
      summary: "Done.",
      summary_truncated: false,
      submitted_at: "2026-12-28T00:00:00Z",
    },
  };
  const { page, calls } = await setup(t, false, {
    ...modelState,
    language: "zh-CN",
    view: "page",
    taskRows: [advisedTask],
    taskDetails: { tsk_adv_1: advisedTask },
  });

  // Source label + highest-risk stance stay expanded even when a later `support` note exists;
  // misleading suggested_options buttons are gone, and `support` does not render a second forward button.
  await page.getByText("Blue · 预审意见").waitFor();
  await page.getByText("Please double-check edge case handling.").waitFor();
  assert.equal(await page.getByRole("button", { name: "Draft Choice A" }).count(), 0);
  assert.equal(await page.getByRole("button", { name: "Draft Choice B" }).count(), 0);
  assert.equal(await page.getByRole("button", { name: "转交 Codex 核实" }).count(), 1);

  // Server-finalized commit badge is visible.
  await page.getByText("已本地提交", { exact: true }).waitFor();

  // Accept button stays enabled right away without dismissing advice.
  const acceptBtn = page.getByRole("button", { name: "验收通过" });
  assert.equal(await acceptBtn.isDisabled(), false);

  // Adopting advice populates the revision feedback box; clearing it keeps pure evaluate_advice payload.
  await page.getByRole("button", { name: "填入打回意见" }).click();
  const feedbackInput = page.getByPlaceholder("验收意见（打回返工时必填）");
  assert.equal(await feedbackInput.inputValue(), "Please double-check edge case handling.");
  await feedbackInput.fill("");

  // Forwarding advice sends reply_agent_task with action: "evaluate_advice".
  await page.getByRole("button", { name: "转交 Codex 核实" }).click();
  await page.waitForFunction(
    () => window.calls.some((c) => c.command === "reply_agent_task"),
  );
  const replyCall = (await calls()).find((c) => c.command === "reply_agent_task");
  assert.equal(replyCall.args.taskId, "tsk_adv_1");
  assert.equal(replyCall.args.req.action, "evaluate_advice");
  assert.equal(replyCall.args.req.message, "Please double-check edge case handling.");

  // Dismissing advice collapses it cleanly.
  await page.getByRole("button", { name: "收起", exact: true }).click();
  assert.equal(await page.getByRole("button", { name: "收起", exact: true }).count(), 0);
});

test("v0.8.0 Phase 1b: space editor supports claim-only pool (disable_auto_cli) and result shows uncommitted badge", async t => {
  const uncommittedTask = {
    ...modelTask,
    task_id: "tsk_unc_1",
    status: "awaiting_review",
    latest_result: {
      task_id: "tsk_unc_1",
      status: "awaiting_review",
      revision: 1,
      git_evidence: {
        git_available: true,
        server_finalized_commit: false,
        has_uncommitted_changes: true,
        workspace_mode: "managed_worktree",
        new_commits: [],
        task_changed_files: [],
        preexisting_dirty_files: [],
        sensitive_paths_touched: [],
        out_of_scope_paths_touched: [],
        diff_stat: "",
        drift_warnings: [],
        evidence_complete: true,
      },
      verification_runs: [],
      checklist: [],
      summary: "Edited file, pending commit.",
      summary_truncated: false,
      submitted_at: "2026-12-28T00:00:00Z",
    },
  };
  const { page, calls } = await setup(t, false, {
    ...modelState,
    language: "zh-CN",
    view: "page",
    taskRows: [uncommittedTask],
    taskDetails: { tsk_unc_1: uncommittedTask },
  });

  // Uncommitted changes warning badge is visible.
  await page.getByText("含未提交改动", { exact: true }).waitFor();

  // Open Edit Space dialog, switch to Workflow tab, and pick claim-only mode.
  await page.getByRole("button", { name: "空间操作" }).first().click();
  await page.getByText("编辑空间", { exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("tab", { name: /协作流转/ }).click();
  await dialog.locator("#space-policy-worker").click();
  await page.getByRole("option", { name: "仅等待外部认领（不自动启动 CLI）" }).click();
  assert.equal(
    await dialog.getByText(/该工具当前未开启自动启动/).count(),
    0,
  );
  await dialog.getByRole("button", { name: "保存设置" }).click();
  await page.waitForFunction(
    () => window.calls.some((c) => c.command === "update_task_space"),
  );
  const updateCall = (await calls()).find((c) => c.command === "update_task_space");
  assert.equal(updateCall.args.policy?.disable_auto_cli, true);
  assert.equal(updateCall.args.policy?.default_worker ?? null, null);
});

test("v0.8.0 Phase 3: desktop scheduled grants section skips next and creates via quick template", async t => {
  const now = Date.now();
  const { page, calls } = await setup(t, false, {
    language: "zh-CN",
    tokens: [
      {
        id: "tok_sched_1",
        grant_version: "gv1",
        muse_name: "BlueBean",
        note: "main",
        token_hint: "mfa_...1234",
        enabled: true,
        effective_exec: true,
      },
    ],
    scheduled_grants: {
      rules: [
        {
          id: "sch_night_1",
          label: "夜间队列",
          token_id: "tok_sched_1",
          tier: "sandbox",
          pattern: { kind: "recurring", weekdays: [1, 2, 3, 4, 5, 6, 7], start_minute_of_day: 0, duration_sec: 28800 },
          status: "enabled",
          skip_next_start_ms: null,
          mute_pre_alert: false,
          idle_windows_count: 0,
          idle_since_ms: null,
          last_activated_at_ms: null,
          last_skipped_reason: null,
          created_at_ms: now - 10000,
          updated_at_ms: now - 10000,
        },
      ],
      upcoming_alerts: [],
      tampered_alert: null,
      storage_backend: "dpapi",
    },
  });

  await page.getByText("定时允许 Muse 自动执行命令", { exact: true }).waitFor();
  await page.getByText("夜间队列", { exact: true }).waitFor();
  await page.getByRole("button", { name: "暂停", exact: true }).click();
  await page.waitForFunction(() => window.calls.some((c) => c.command === "set_scheduled_grant_status"));
  const pauseCall = (await calls()).find((c) => c.command === "set_scheduled_grant_status");
  assert.equal(pauseCall.args.ruleId, "sch_night_1");
  assert.equal(pauseCall.args.enabled, false);

  await page.getByRole("button", { name: "新建定时" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("combobox", { name: "重复" }).click();
  await page.getByRole("option", { name: "每天" }).click();
  await dialog.getByRole("button", { name: "8h", exact: true }).click();
  await dialog.getByRole("button", { name: "创建定时" }).click();
  await page.waitForFunction(() => window.calls.some((c) => c.command === "upsert_scheduled_grant"));
  const upsertCall = (await calls()).find((c) => c.command === "upsert_scheduled_grant");
  assert.equal(upsertCall.args.input.tier, "sandbox");
  assert.equal(upsertCall.args.input.pattern.kind, "recurring");
  assert.equal(upsertCall.args.input.pattern.duration_sec, 28800);
});

test("v0.8.0 Phase 3: remote approval console renders quiet 5-min alert bar, read-only schedules stop, and task plan review", async t => {
  const now = Date.now();
  const { page, calls } = await setup(t, true, {
    language: "zh-CN",
    server_now_ms: now,
    scheduled_grants: [
      {
        id: "sch_night_1",
        label: "夜间队列",
        token_id: "A",
        tier: "sandbox",
        pattern: { kind: "recurring", weekdays: [1, 2, 3, 4, 5, 6, 7], start_minute_of_day: 0, duration_sec: 28800 },
        status: "enabled",
        skip_next_start_ms: null,
        mute_pre_alert: false,
      },
    ],
    upcoming_alerts: [
      {
        rule_id: "sch_night_1",
        label: "夜间队列",
        token_id: "A",
        token_label: "A",
        tier: "sandbox",
        start_at_ms: now + 180000,
        duration_sec: 28800,
        starts_in_sec: 180,
        muted: false,
      },
    ],
    pending_task_reviews: [
      {
        task_id: "tsk_rev_1",
        review_seq: 42,
        kind: "plan",
        title: "Refactor auth helper",
        root: "work",
        cwd: "src",
        token_label: "BlueBean",
        worker_label: "codex",
        summary: "Update token refresh helper cleanly",
        items: ["src/auth.rs"],
        warnings: [],
        changed_files_count: 1,
        has_uncommitted_changes: false,
        server_finalized_commit: false,
        updated_at: "2026-12-28T00:00:00Z",
      },
    ],
  });

  // 1. Quiet 5-min alert bar & skip-once carries expected_start_at_ms (P1-05).
  await page.locator("#schedule-alert-banner").getByText("即将按预约自动放行 · 夜间队列").waitFor();
  await page.locator("#schedule-alert-banner").getByRole("button", { name: "跳过本次" }).click();
  await page.waitForFunction(() =>
    window.calls.some((c) => c.command === "/approval/api/scheduled-grants/sch_night_1/skip-next"),
  );
  const skipCall = (await calls()).find(
    (c) => c.command === "/approval/api/scheduled-grants/sch_night_1/skip-next",
  );
  assert.equal(skipCall.args.expected_start_at_ms, now + 180000);

  // 2. Read-only schedules card & repeated PIN-free emergency stop on same page (P1-04).
  await page.locator("#scheduled-section").getByText("夜间队列").waitFor();
  await page.locator("#scheduled-emergency-btn").click();
  await page.waitForFunction(() =>
    window.calls.filter((c) => c.command === "/approval/api/scheduled-grants/emergency-stop").length === 1,
  );
  await page.waitForFunction(() => !document.getElementById("scheduled-emergency-btn").disabled);
  await page.locator("#scheduled-emergency-btn").click();
  await page.waitForFunction(() =>
    window.calls.filter((c) => c.command === "/approval/api/scheduled-grants/emergency-stop").length === 2,
  );

  // 3. Collaboration plan review card: empty reject is blocked client-side (P2-01),
  //    approve_plan sends expected_review_seq (P0-03).
  await page.locator("#task-review-section").getByText("Refactor auth helper").waitFor();
  await page.locator("#task-review-section").getByRole("button", { name: "打回计划" }).click();
  assert.equal(
    (await calls()).filter((c) => c.command === "/approval/api/task-reviews/tsk_rev_1/decide").length,
    0,
  );
  await page.locator("#task-review-section").getByRole("button", { name: "批准计划" }).click();
  await page.waitForFunction(() =>
    window.calls.some((c) => c.command === "/approval/api/task-reviews/tsk_rev_1/decide"),
  );
  const reviewCall = (await calls()).find(
    (c) => c.command === "/approval/api/task-reviews/tsk_rev_1/decide",
  );
  assert.equal(reviewCall.args.action, "approve_plan");
  assert.equal(reviewCall.args.expected_review_seq, 42);
});

test("v0.8.0 Phase 4: settings health poll interval selector saves chosen interval", async t => {
  const { page, calls } = await setup(t, false, {
    view: "settings",
    language: "zh-CN",
    desktop: {
      exec_enabled: true,
      health_poll_interval_sec: 30,
      provider: { kind: "tailscale", tunnel_id: "", hostname: "", https_port: 443 },
    },
  });
  await page.locator("#health-poll-interval").click();
  await page.getByRole("option", { name: "60 秒" }).click();
  await page.waitForFunction(() => window.calls.some((c) => c.command === "set_health_poll_interval"));
  const call = (await calls()).find((c) => c.command === "set_health_poll_interval");
  assert.equal(call.args.intervalSec, 60);
});

test("v0.8.0 Phase 4: connection Tailscale read-only mesh audit dialog renders ports and copyable hints", async t => {
  const { page, calls } = await setup(t, false, {
    view: "connection",
    language: "zh-CN",
    platform: "windows",
    desktop: {
      exec_enabled: true,
      provider: { kind: "tailscale_serve", tunnel_id: "", hostname: "", https_port: 443 },
    },
  });
  await page.getByRole("button", { name: "只读自查" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("heading", { name: "组网只读自查" }).waitFor();
  await dialog.getByText("系统文件共享", { exact: true }).waitFor();
  await dialog.getByText("端口 445", { exact: true }).waitFor();
  await dialog.getByRole("button", { name: "高级：查看终端排查命令" }).click();
  await dialog.getByText("Get-NetFirewallRule -DisplayGroup '*File and Printer Sharing*'").waitFor();
  const call = (await calls()).find((c) => c.command === "run_tailscale_mesh_audit");
  assert.ok(call);
});

test("v0.8.0 Phase 4+4b: connect page toggles unknown MCP client sharing and manages enqueue hooks", async t => {
  const { page, calls } = await setup(t, false, {
    view: "connect",
    language: "zh-CN",
    remote_approval: { enabled: false, mode: "remote_preferred", has_pin: false, active_clients: 0, devices: [] },
    cli_runner: { detected_tools: [], auto_run_enabled: false, permission_mode: "workspace_auto", runs: [] },
    agent_tasks: {
      enabled: true,
      mcp_running: true,
      mcp_port: 18796,
      mcp_endpoint: "http://127.0.0.1:18796/mcp",
      mcp_token_hint: "mcp_...fake",
      default_workspace_mode: "managed_worktree",
      spaces: [],
      pending_approvals: [],
      active_count: 0,
      mcp_clients: [],
      discovered_mcp_clients: [
        {
          slug: "acme-agent",
          client_name: "Acme Agent",
          version: "1.2.0",
          last_seen_at: "2026-12-28T00:00:00Z",
          request_count: 4,
          exposed_to_muse: false,
        },
      ],
    },
  });

  // 1. Toggle unknown MCP client visibility to Muse.
  await page.getByText("发现的其他本机 MCP 客户端（1）").waitFor();
  await page.getByRole("switch", { name: "向 Muse 公开 Acme Agent" }).click();
  await page.waitForFunction(() => window.calls.some((c) => c.command === "set_custom_mcp_worker_exposed"));
  const exposeCall = (await calls()).find((c) => c.command === "set_custom_mcp_worker_exposed");
  assert.deepEqual(exposeCall.args, { slug: "acme-agent", exposed: true });

  // 2. Enable global switch to reveal the collapsed hooks card, add a loopback webhook rule, and run manual test.
  const hookCard = page.locator('[data-slot="enqueue-hooks-card"]');
  await hookCard.getByRole("switch", { name: "开启或关闭外部工具自动唤醒" }).click();
  await page.waitForFunction(() => window.calls.some((c) => c.command === "save_enqueue_hooks_config"));

  await hookCard.getByRole("button", { name: "添加规则" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.locator("#enqueue-hook-label").fill("Local queue");
  await dialog.locator("#enqueue-hook-kind").click();
  await page.getByRole("option", { name: "本地 HTTP（Webhook）" }).click();
  await dialog.locator("#enqueue-hook-url").fill("http://127.0.0.1:8787/hook");
  await dialog.getByRole("button", { name: "保存规则" }).click();
  await page.waitForFunction(() =>
    window.calls.filter((c) => c.command === "save_enqueue_hooks_config").length >= 2,
  );

  await hookCard.getByRole("button", { name: "测试规则 Local queue" }).click();
  await page.waitForFunction(() => window.calls.some((c) => c.command === "test_enqueue_hook"));
  const testCall = (await calls()).find((c) => c.command === "test_enqueue_hook");
  assert.equal(testCall.args.ruleId, "ehk_qa_1");
});

test("v0.8.0 Phase 4: tasks sidebar and detail surface queued_unclaimed_timeout attention notice", async t => {
  const staleQueuedTask = {
    ...modelTask,
    task_id: "tsk_stale_q1",
    status: "queued",
    needs_attention: true,
    attention_reason: "queued_unclaimed_timeout",
  };
  const { page } = await setup(t, false, {
    ...modelState,
    language: "zh-CN",
    view: "page",
    taskRows: [staleQueuedTask],
    taskDetails: { tsk_stale_q1: staleQueuedTask },
  });
  await page.getByText("任务已排队超过 3 分钟仍无人认领，请检查目标工具是否在线，或手动复制指令交由本机 Agent 认领。").waitFor();
});

test("v0.8.0 Phase 5 QA: health poll defaults to 15s when unset, failed mesh audit avoids green check, hook filter rejects comma-only", async t => {
  // 1. P1-12: unset health_poll_interval_sec shows 15s default.
  const { page: settingsPage } = await setup(t, false, {
    view: "settings",
    language: "zh-CN",
    desktop: {
      exec_enabled: true,
      health_poll_interval_sec: null,
      provider: { kind: "tailscale", tunnel_id: "", hostname: "", https_port: 443 },
    },
  });
  await settingsPage.locator("#health-poll-interval").getByText("15 秒（默认）").waitFor();

  // 2. P1-13: failed port scan coverage shows warning instead of green all-clear.
  const { page: connPage } = await setup(t, false, {
    view: "connection",
    language: "zh-CN",
    platform: "windows",
    desktop: {
      exec_enabled: true,
      provider: { kind: "tailscale_serve", tunnel_id: "", hostname: "", https_port: 443 },
    },
    mesh_audit_report: {
      platform: "windows",
      checked_at: "2026-12-28T00:00:00Z",
      severity: "info",
      tailscale_installed: true,
      tailscale_running: true,
      exposure_mode: "tailscale_serve",
      peer_count: 1,
      port_scan_coverage: "failed",
      health_warnings: ["部分只读检查未能完成，请稍后重试。"],
      risky_ports: [],
      hints: [],
    },
  });
  await connPage.getByRole("button", { name: "只读自查" }).click();
  const auditDialog = connPage.getByRole("dialog");
  await auditDialog.getByText("未能读取本机监听端口列表，无法确认端口暴露情况，请稍后重试。").waitFor();
  assert.equal(await auditDialog.getByText("未发现暴露在非回环地址的高风险共享或远程端口").count(), 0);

  // 3. P2-05: hook dialog validates required/non-loopback target before saving (spaces now use safe toggle chips).
  const { page: hookPage, calls: hookCalls } = await setup(t, false, {
    view: "connect",
    language: "zh-CN",
    remote_approval: { enabled: false, mode: "remote_preferred", has_pin: false, active_clients: 0, devices: [] },
    cli_runner: { detected_tools: [], auto_run_enabled: false, permission_mode: "workspace_auto", runs: [] },
    enqueue_hooks: { config: { enabled: true, rules: [] }, recent_runs: [] },
    agent_tasks: {
      enabled: true,
      mcp_running: true,
      mcp_port: 18796,
      mcp_endpoint: "http://127.0.0.1:18796/mcp",
      mcp_token_hint: "mcp_...fake",
      default_workspace_mode: "managed_worktree",
      spaces: [],
      pending_approvals: [],
      active_count: 0,
      mcp_clients: [],
      discovered_mcp_clients: [],
    },
  });
  const hookCard = hookPage.locator('[data-slot="enqueue-hooks-card"]');
  await hookCard.getByRole("button", { name: "添加规则" }).click();
  const hDialog = hookPage.getByRole("dialog");
  await hDialog.locator("#enqueue-hook-label").fill("Invalid hook");
  await hDialog.locator("#enqueue-hook-kind").click();
  await hookPage.getByRole("option", { name: "本地 HTTP（Webhook）" }).click();
  await hDialog.locator("#enqueue-hook-url").fill("   ");
  await hDialog.getByRole("button", { name: "保存规则" }).click();
  await hDialog.getByText("请填写带端口的 HTTP 回环地址。").waitFor();
  assert.equal((await hookCalls()).filter((c) => c.command === "save_enqueue_hooks_config").length, 0);
});

test("v0.8.0 Phase 5 QA: scheduled grant dialog preserves 0.5h precision and resists background poll resets", async t => {
  const pausedHalfHourRule = {
    id: "sch_half_1",
    label: "30m window",
    token_id: "tok_a",
    tier: "sandbox",
    pattern: { kind: "recurring", weekdays: [1, 2, 3, 4, 5], start_minute_of_day: 60, duration_sec: 1800 },
    status: "paused_user",
    rule_revision: 7,
    skip_next_start_ms: null,
    mute_pre_alert: false,
    idle_windows_count: 0,
    idle_since_ms: null,
    last_activated_at_ms: null,
    last_skipped_reason: null,
    created_at_ms: 1700000000000,
    updated_at_ms: 1700000001234,
  };
  const { page, calls } = await setup(t, false, {
    language: "zh-CN",
    desktop: { exec_enabled: true, provider: { kind: "tailscale_serve", tunnel_id: "", hostname: "", https_port: 443 } },
    tokens: [
      { id: "tok_a", note: "Alpha", enabled: true, effective_exec: true, effective_read: true, effective_write: true, effective_search: true, token_hint: "mfa_...a", grant_version: "gv1" },
    ],
    scheduled_grants: {
      rules: [pausedHalfHourRule],
      upcoming_alerts: [],
      tampered_alert: null,
      storage_backend: "windows_dpapi",
    },
  });
  await page.getByRole("button", { name: "编辑", exact: true }).click();
  const dialog = page.getByRole("dialog");
  // P1-07: 1800s displays as 30 minutes (01:00–01:30), not rounded to 1h.
  await dialog.getByText("共 30 分钟", { exact: true }).waitFor();
  await dialog.getByText("当前为暂停状态，保存后需在列表手动启用").waitFor();

  // Edit label, then simulate a background snapshot poll with fresh tokens array reference (P1-06).
  await dialog.locator("#sched-label").fill("30m renamed");
  await page.evaluate(() => {
    window.renderQA({
      tokens: [
        { id: "tok_a", note: "Alpha", enabled: true, effective_exec: true, effective_read: true, effective_write: true, effective_search: true, token_hint: "mfa_...a", grant_version: "gv2" },
      ],
    });
  });
  // Input and preserved 30-minute range must NOT be clobbered!
  assert.equal(await dialog.locator("#sched-label").inputValue(), "30m renamed");
  await dialog.getByText("共 30 分钟", { exact: true }).waitFor();

  await dialog.getByRole("button", { name: "保存修改" }).click();
  await page.waitForFunction(() => window.calls.some((c) => c.command === "upsert_scheduled_grant"));
  const upsert = (await calls()).find((c) => c.command === "upsert_scheduled_grant");
  assert.equal(upsert.args.input.pattern.duration_sec, 1800);
  assert.equal(upsert.args.input.expected_revision, 7);
  assert.equal(upsert.args.input.expected_updated_at_ms, 1700000001234);
  assert.equal(upsert.args.input.label, "30m renamed");
});

const tokenPage = {
  view: "connection", guiding: false, tokens: [], agent_tasks: { enabled: true },
  desktop: { provider: { kind: "tailscale_serve", tunnel_id: "", hostname: "", https_port: 8443 } },
};

test("phase5f first-use guide and editor explicitly require human decisions on new tokens", async t => {
  const { page, calls, update } = await setup(t, false, { ...tokenPage, view: "setup-guide" });
  await page.getByRole("button", { name: "生成 Muse 专用令牌" }).click();
  const first = (await calls()).find(c => c.command === "create_agent_token").args.draft;
  assert.equal(first.scopes.agent_tasks, true);
  assert.equal(first.agent_task_role, "dispatch_only");
  assert.equal(first.require_task_approval, true);
  assert.equal(first.agent_task_inbox_mode, "strict_approval");
  await update({ view: "connection" });
  await page.getByRole("button", { name: "新建 Muse 专用令牌" }).click();
  const dialog = page.getByRole("dialog");
  assert.equal(await dialog.getByRole("switch", { name: /审批与验收任务/ }).isChecked(), false);
  await dialog.getByRole("button", { name: "生成专用令牌" }).click();
  const drafts = (await calls()).filter(c => c.command === "create_agent_token");
  assert.equal(drafts.length, 2);
  assert.deepEqual(drafts[1].args.draft, first);
});

test("phase5f first-use guide does not grant latent collaboration when globally disabled", async t => {
  const { page, calls } = await setup(t, false, {
    ...tokenPage, view: "setup-guide", agent_tasks: { enabled: false },
  });
  await page.getByRole("button", { name: "生成 Muse 专用令牌" }).click();
  const draft = (await calls()).find(c => c.command === "create_agent_token").args.draft;
  assert.equal(draft.scopes.agent_tasks, false);
});

test("phase5f saved permission removal requires fresh opt-in for decisions after reopening", async t => {
  const token = { ...tokens[0], roots: null, scopes: { read: true, write: true, search: true, exec: false, agent_tasks: true } };
  const { page, calls } = await setup(t, false, { ...tokenPage, tokens: [token] });
  const dialog = page.getByRole("dialog");
  const edit = async () => {
    await page.getByRole("button", { name: "编辑令牌" }).click();
    await dialog.waitFor();
  };
  const save = async () => {
    await dialog.getByRole("button", { name: "保存修改" }).click();
    await dialog.waitFor({ state: "hidden" });
    return (await calls()).filter(c => c.command === "update_agent_token").at(-1).args.update;
  };
  const decisions = dialog.getByRole("switch", { name: /审批与验收任务/ });
  for (const name of ["写入与建目录", "Agent 任务协作", "读取与列目录"]) {
    await edit();
    assert.equal(await decisions.isChecked(), true);
    await dialog.getByRole("switch", { name }).click();
    assert.equal(await decisions.isChecked(), false);
    assert.equal(await decisions.isDisabled(), true);
    const limited = await save();
    if (name === "写入与建目录") assert.equal(limited.agent_task_role, "assistant_only");
    else assert.equal(limited.scopes.agent_tasks, false);
    await edit();
    await dialog.getByRole("switch", { name }).click();
    if (name === "读取与列目录") await dialog.getByRole("switch", { name: "Agent 任务协作" }).click();
    assert.equal(await decisions.isEnabled(), true);
    assert.equal(await decisions.isChecked(), false);
    const restricted = await save();
    assert.equal(restricted.agent_task_role, "dispatch_only");
    assert.equal(restricted.require_task_approval, true);
    await edit();
    assert.equal(await decisions.isChecked(), false);
    await decisions.click();
    const optedIn = await save();
    assert.equal(optedIn.agent_task_role, "full_collab");
    assert.equal(optedIn.require_task_approval, false);
  }
});

test("remote approval console allows resuming paused_user schedules with PIN and blocks non-user-paused rules", async t => {
  const mkRule = (id, label, status, paused_remotely = false) => ({
    id,
    label,
    token_id: "A",
    tier: "sandbox",
    pattern: { kind: "recurring", weekdays: [1, 2, 3, 4, 5], start_minute_of_day: 60, duration_sec: 3600 },
    status,
    paused_remotely,
    rule_revision: 1,
    skip_next_start_ms: null,
    mute_pre_alert: false,
    idle_windows_count: 0,
    idle_since_ms: null,
    last_activated_at_ms: null,
    last_skipped_reason: null,
    created_at_ms: 1700000000000,
    updated_at_ms: 1700000000000,
  });
  const { page, calls } = await setup(t, true, {
    language: "zh-CN",
    has_pin: true,
    scheduled_grants: [
      mkRule("sch_paused_remote", "远程手动暂停规则", "paused_user", true),
      mkRule("sch_paused_desktop", "桌面或急停暂停规则", "paused_user", false),
      mkRule("sch_grant_changed", "权限变更暂停规则", "paused_grant_changed", false),
      mkRule("sch_idle", "闲置暂停规则", "paused_idle", false),
    ],
  });
  await page.locator("#scheduled-list").getByText("远程手动暂停规则").waitFor();
  const list = page.locator("#scheduled-list");
  // Only paused_user with paused_remotely=true gets a Resume button and PIN box.
  const resumeButtons = list.getByRole("button", { name: "恢复", exact: true });
  assert.equal(await resumeButtons.count(), 1);
  const pinInput = list.locator('input[data-schedule-pin-id="sch_paused_remote"]');
  await pinInput.fill("246810");
  await resumeButtons.first().click();
  await page.waitForFunction(() => window.calls.some(c => c.command.includes("/scheduled-grants/sch_paused_remote/resume")));
  const req = (await calls()).find(c => c.command.includes("/scheduled-grants/sch_paused_remote/resume"));
  assert.deepEqual(req.args, { pin: "246810" });
});
