import type { AgentTaskRole, AgentTokenScopes, AgentTokenView, FileAccessMode, FileAccessPolicy, FolderGrant, Snapshot } from "@/lib/use-bridge";
import type { Language, Translate } from "@/lib/i18n";

export function defaultTokenScopes(snapshot: Snapshot): AgentTokenScopes {
  const policy = snapshot.file_access;
  const read = !!policy && policy.read !== "off";
  const write = !!policy && policy.write !== "off";
  const search = !!policy && policy.search !== "off";
  const exec = snapshot.exec_enabled;
  if (!search && !read && !write && !exec) {
    return { search: true, read: true, write: false, exec: false, agent_tasks: false };
  }
  return { search, read, write, exec, agent_tasks: Boolean(snapshot.agent_tasks?.enabled && read && write) };
}

// Both creation paths must send explicit task permissions. Missing fields
// deserialize to the more permissive legacy defaults.
export function tokenTaskPermissions(scopes: AgentTokenScopes, allowDecisions = false) {
  const role: AgentTaskRole = !scopes.agent_tasks
    ? "full_collab"
    : !scopes.write || !scopes.read
      ? "assistant_only"
      : allowDecisions ? "full_collab" : "dispatch_only";
  return { agent_task_role: role, require_task_approval: role === "dispatch_only" };
}

export interface ConnectorCapabilities {
  search: boolean;
  read: boolean;
  write: boolean;
  exec: boolean;
  agent_tasks?: boolean;
  agent_task_role?: AgentTaskRole;
  require_task_approval?: boolean;
}

export function formatTokenLabel(token: Pick<AgentTokenView, "muse_name" | "note" | "token_hint">) {
  const name = token.muse_name?.trim();
  const note = token.note.trim();
  if (name && note) return `${name} (${note})`;
  if (name) return name;
  if (note) return note;
  return token.token_hint;
}

export function tokenCapabilities(token: AgentTokenView, agentTasksEnabled = false): ConnectorCapabilities {
  return {
    search: token.effective_search,
    read: token.effective_read,
    write: token.effective_write,
    exec: token.effective_exec,
    agent_tasks: Boolean(agentTasksEnabled && token.effective_agent_tasks),
    agent_task_role: token.agent_task_role ?? "full_collab",
    require_task_approval: Boolean(token.require_task_approval),
  };
}

export function collabBriefSyncedKey(profile: string) {
  return `muselink:collab-brief-synced:${profile}`;
}

export function markCollabBriefSynced(profile: string) {
  try {
    localStorage.setItem(collabBriefSyncedKey(profile), "1");
  } catch {
    // Ignore storage errors in restricted environments.
  }
}

export function isCollabBriefSynced(profile: string): boolean {
  try {
    return localStorage.getItem(collabBriefSyncedKey(profile)) === "1";
  } catch {
    return false;
  }
}

export const accessOperations = ["search", "read", "write"] as const;

export function folderGrantEnabled(policy: FileAccessPolicy, operation: keyof FolderGrant, alias: string) {
  return policy.folder_grants?.[alias]?.[operation] ?? true;
}

export function editFileAccessPolicy(
  saved: FileAccessPolicy | null,
  mode: FileAccessMode,
  roots: FileAccessPolicy["roots"],
  disks: string[] | null,
  networkRoots: Record<string, string> = {},
): FileAccessPolicy {
  const scope = mode === "full" ? "all_local" : "folders";
  const savedAliases = Object.keys(saved?.roots ?? {});
  const hasRestrictedFolders = (operation: keyof FolderGrant) => !!saved
    && saved[operation] === "folders"
    && savedAliases.some(alias => !folderGrantEnabled(saved, operation, alias));
  const operationScope = (operation: keyof FolderGrant) => {
    if (!saved) return scope;
    if (saved.mode === mode || saved[operation] === "off") return saved[operation];
    return mode === "full" && hasRestrictedFolders(operation) ? "folders" : scope;
  };
  const search = operationScope("search");
  const read = operationScope("read");
  const write = operationScope("write");
  const scopes = [search, read, write];
  const activeNetworkRoots = mode === "full" && scopes.includes("all_local") && Object.keys(networkRoots).length
    ? networkRoots
    : undefined;
  const policy: FileAccessPolicy = {
    mode,
    roots: mode === "folders" || scopes.includes("folders") ? roots : saved?.mode === mode ? saved.roots : {},
    ...(activeNetworkRoots ? { network_roots: activeNetworkRoots } : {}),
    disks: scopes.includes("all_local") ? disks ?? undefined : undefined,
    search,
    read,
    write,
  };
  if (saved?.folder_grants && (saved.mode === mode || scopes.includes("folders"))) {
    const aliasByPath = new Map(savedAliases.map(alias => [saved.roots[alias], alias]));
    const grantsForRoot = (alias: string | undefined, operation: keyof FolderGrant) => {
      if (alias !== undefined && (saved.mode === mode || saved[operation] === "folders")) {
        return folderGrantEnabled(saved, operation, alias);
      }
      if (saved[operation] !== "folders") return true;
      // New folders follow the operation's current policy.
      return savedAliases.some(previous => folderGrantEnabled(saved, operation, previous));
    };
    policy.folder_grants = Object.fromEntries(Object.entries(policy.roots).map(([alias, path]) => {
      const previous = saved.roots[alias] === path ? alias : aliasByPath.get(path);
      return [alias, {
        search: grantsForRoot(previous, "search"),
        read: grantsForRoot(previous, "read"),
        write: grantsForRoot(previous, "write"),
      }];
    }));
  }
  return policy;
}

export function hasFileGrant(policy: FileAccessPolicy | null) {
  return !!policy && accessOperations.some(operation => policy[operation] === "all_local"
    || (policy[operation] === "folders" && Object.keys(policy.roots).some(alias => folderGrantEnabled(policy, operation, alias))));
}

export function accessPolicyKey(policy: FileAccessPolicy) {
  // Snapshot events and IPC replies can serialize object fields in different orders.
  const roots = Object.keys(policy.roots).sort().map(alias => [alias, policy.roots[alias]]);
  const net = policy.network_roots ?? {};
  const networkRoots = Object.keys(net).sort().map(alias => [alias, net[alias]]);
  const grants = policy.folder_grants;
  const folderGrants = grants ? Object.keys(grants).sort().map(alias => {
    const { search, read, write } = grants[alias];
    return [alias, search, read, write];
  }) : null;
  const fields = [policy.mode, policy.search, policy.read, policy.write, roots, networkRoots, folderGrants];
  return JSON.stringify(policy.disks ? [...fields, [...policy.disks].sort()] : fields);
}

export const agentCredentialIssue = (t: Translate) => ({
  title: t("生成 Muse 专用令牌？"),
  description: t("连接开启时，持有此令牌的 Muse 可以按已保存的搜索、读取与写入权限访问本机文件。令牌应填入 Muse 安全卡片。"),
  action: t("生成专用令牌"),
  busy: t("正在生成 Muse 专用令牌"),
  done: t("Muse 专用令牌已生成"),
});

export function agentTrial(
  t: Translate,
  policy: FileAccessPolicy | null,
  preferredAlias?: string | null,
  token?: AgentTokenView | null,
) {
  const tokenAllowedRoots = token?.roots ? new Set(token.roots) : null;
  const allowsOp = (key: "read" | "search") => {
    if (token && !token.scopes[key]) return false;
    if (!policy) return false;
    if (policy[key] === "all_local") {
      if (!tokenAllowedRoots) return true;
      return (token?.effective_roots.length ?? 0) > 0;
    }
    return policy[key] === "folders"
      && Object.keys(policy.roots).some(alias =>
        folderGrantEnabled(policy, key, alias) && (!tokenAllowedRoots || tokenAllowedRoots.has(alias)),
      );
  };
  const operation = (["read", "search"] as const).find(allowsOp);
  const aliases = policy && operation && policy[operation] === "folders"
    ? Object.keys(policy.roots)
      .filter(alias => folderGrantEnabled(policy, operation, alias) && (!tokenAllowedRoots || tokenAllowedRoots.has(alias)))
      .sort()
    : [];
  const alias = preferredAlias && aliases.includes(preferredAlias) ? preferredAlias : aliases[0] ?? "";
  const folder = alias ? t("目录 {0}", JSON.stringify(alias)) : t("已授权的磁盘");

  if (operation === "read") return {
    aliases, alias, operation,
    prepare: alias ? t("请在目录「{0}」准备一份无敏感内容的 hello.txt。", alias) : t("请准备一份已授权、可以安全试读的文件。"),
    instruction: alias
      ? t("在 {0} 读取 hello.txt。若样本尚未准备，请先问我试读文件路径。", folder)
      : t("先问我要试读的文件路径，再在该路径所对应的授权目录内读取文件。"),
    confirm: t("我已在 Muse 读到文件"),
  };
  if (operation === "search") return {
    aliases, alias, operation,
    prepare: alias ? t("请选一个目录「{0}」里已知的文件名。", alias) : t("请选一个已授权磁盘里已知的文件名。"),
    instruction: t("先问我要找的文件名，再在{0}中搜索，返回实际匹配的路径。若索引仍在建立，请等候并重试。", folder),
    confirm: t("我已在 Muse 找到文件"),
  };
  return {
    aliases, alias, operation,
    prepare: t("你可以在 Muse 核对已授权的目录和权限。"),
    instruction: t("调用 GET /agent/v1/roots，告诉我各操作已授权的目录。确认授权即可，无需创建文件。"),
    confirm: t("我已在 Muse 核对授权"),
  };
}

export function deviceRenameBrief(language: Language, origin: string, deviceName: string, id: string) {
  const endpoint = `${origin}/agent/v1/device-name/confirm`;
  const body = JSON.stringify({ update_id: id });
  if (language === "ko") return `HTTPS 주소가 ${origin}인 기존 Custom Connector를 찾아 표시 이름을 「Muse 로컬 파일 - ${deviceName}」으로 변경하고, 커넥터 지침의 기기 이름도 「${deviceName}」으로 업데이트해 주세요. 기존 엔드포인트, 도구, 인증 정보는 그대로 유지하세요. 커넥터를 특정하거나 수정할 수 없다면 중단하고 알려 주세요.
변경이 완료되면 이 커넥터의 기존 전용 인증 정보를 사용해 Content-Type: application/json, 요청 본문 ${body}로 POST ${endpoint}를 전송해 주세요. 확인 요청이 실패하면 실제 HTTP 상태 코드와 오류 내용을 알려 주세요.`;
  if (language === "ja") return `HTTPS アドレスが ${origin} の既存の Custom Connector を見つけて、表示名を「Muse ローカルファイル - ${deviceName}」に更新し、コネクタの指示内のデバイス名も「${deviceName}」に更新してください。既存のエンドポイント、ツール、認証情報はそのまま使ってください。コネクタを特定できない、または更新できない場合は、止めて私に知らせてください。
変更が成功したら、このコネクタの既存の専用認証情報を使って、Content-Type: application/json、ボディ ${body} で POST ${endpoint} を送信してください。確認が失敗した場合は、HTTP ステータスとエラーを報告してください。`;
  if (language === "en") return `Find my existing Custom Connector for ${origin}. Rename it to “Muse Local Files - ${deviceName}” and use “${deviceName}” as the device name in its instructions. Keep its existing endpoint, tools, and credentials. If you cannot identify or update that connector, stop and tell me.
After the change succeeds, use this connector's existing dedicated credential to send POST ${endpoint} with Content-Type: application/json and body ${body}. If the confirmation fails, report the HTTP status and error.`;
  return `请找到 HTTPS 地址为 ${origin} 的现有 Custom Connector，把显示名称更新为「Muse 本机文件 - ${deviceName}」，并把连接器指令中的设备名称更新为「${deviceName}」。沿用原有地址、工具和专用凭证。如果无法确定连接器或无法修改，请停下来告诉我。
改名成功后，请使用该连接器已有的专用凭证发送 POST ${endpoint}，Content-Type 为 application/json，请求体为 ${body}。回执失败时，请告诉我实际 HTTP 状态码和错误。`;
}

export function connectorBrief(
  language: Language,
  origin: string,
  trialInstruction: string,
  deviceName: string,
  capabilities: ConnectorCapabilities | boolean = true,
  tokenNote = "",
  tailnetOnly = false,
  platform = "windows",
) {
  const caps: ConnectorCapabilities = typeof capabilities === "boolean"
    ? { search: true, read: true, write: true, exec: capabilities }
    : capabilities;
  const trimmedNote = tokenNote.trim();
  const isLinux = platform === "linux";
  const isMac = platform === "macos";
  const shellModesHint = isLinux
    ? "\"sh\" / \"bash\""
    : isMac
      ? "\"zsh\" / \"bash\" / \"sh\""
      : "\"powershell\" / \"cmd\"";
  const osDisplayName = isLinux ? "Linux" : isMac ? "macOS" : "Windows";

  if (language === "ko") {
    const noteLine = trimmedNote ? `\n이 토큰의 용도 메모(로컬 참고용): ${trimmedNote}` : "";
    const namingConflictRule = trimmedNote
      ? `같은 이름의 커넥터가 이미 다른 토큰(또는 다른 URL)에서 사용 중이라면 기존 인증 정보를 덮어쓰지 말고, 기존 커넥터를 유지한 채 메모를 접미사로 붙인 별도 커넥터(예: 「Muse 로컬 파일 - ${deviceName} (${trimmedNote})」)를 만들지 먼저 물어봐 주세요. 동일한 토큰을 갱신하는 경우에만 기존 커넥터를 덮어쓰세요.`
      : `같은 이름의 커넥터가 이미 다른 토큰(또는 다른 URL)에서 사용 중이라면 기존 인증 정보를 덮어쓰지 말고, 기존 토큰을 교체할지 다른 이름으로 새 커넥터를 만들지 먼저 물어봐 주세요.`;
    const serveHint = tailnetOnly
      ? `\n현재 주소는 Tailscale Serve(동일 Tailnet 내부 전용) 모드입니다. 최초 연결 검증이나 일반 요청이 시간 초과·도달 불가 또는 무응답 연결 종료(RemoteDisconnected / Empty reply 등)로 실패하면 다음 순서로 확인해 주세요. (1) HTTP 프록시가 있는 샌드박스나 클라우드 환경에서 실행 중인 경우 .ts.net 주소는 기본 외부 출구가 아니라 해당 환경이 Tailnet용으로 예약한 프록시 경로/포트를 사용해야 할 수 있습니다(기본 출구를 타면 응답 없이 연결이 끊겨 기기 오프라인이나 앱 미실행으로 오인하기 쉬우므로 기기 상태를 판단하기 전에 프록시 라우팅부터 확인하세요). (2) Muse와 이 컴퓨터가 같은 Tailnet에 속해 있고 MagicDNS와 HTTPS Certificates가 켜져 있는지 확인하세요. (3) 같은 Tailnet 밖에 있는 경우에만 MuseLink를 잠시 공개 모드(Tailscale Funnel)로 전환해 검증을 마친 뒤 다시 Tailscale Serve로 되돌리도록 안내해 주세요.`
      : "";
    const introduction = deviceName
      ? `기기 「${deviceName}」용으로 이름이 「Muse 로컬 파일 - ${deviceName}」인 Custom Connector를 설정해 주세요. HTTPS 기본 URL은 ${origin}, API 접두사는 /agent/v1입니다.${noteLine}
커넥터를 생성하거나 이름을 변경하기 전에 기기 이름을 저에게 확인해 주세요. ${namingConflictRule}
이 커넥터는 기기 「${deviceName}」 전용입니다. 제가 기기를 지정하지 않았거나 이름이 모호한 경우 어느 기기를 사용할지 물어봐 주세요. 제가 이 기기를 지정했다면 반드시 이 커넥터만 사용하고, 사용할 수 없는 경우 다른 기기로 전환하지 말고 그 사실을 보고해 주세요. 아래 설정 테스트에도 이 커넥터를 사용해 주세요.`
      : `이름이 「Muse 로컬 파일」인 Custom Connector를 설정해 주세요. HTTPS 기본 URL은 ${origin}, API 접두사는 /agent/v1입니다.${noteLine}`;
    const lines: string[] = [
      "- GET /agent/v1/roots는 roots.search, roots.read, roots.write(및 exec 허용 여부)와 함께 exec_cwd_required_roots(디스크/시스템 루트 별칭: 명령 실행 시 빈 cwd 불가), network_roots(SMB/UNC 네트워크 폴더: 파일 접근 전용, exec 불가), 읽기 전용 write_capabilities 요약(인라인 쓰기 한도 및 대용량 청크 raw 업로드 지원·한도), exec_capabilities 요약(기본/최대 타임아웃, 출력 제한, 쓰기 제한 모드; 로컬 경로 미노출), 그리고 search_index_status(HTTP 409 방지를 위한 사전 인덱스 상태 확인)를 반환합니다.",
      "- GET /agent/v1/connection은 현재 터널 방식(provider), 노출 범위(exposure: \"tailnet\" 또는 \"public\"), https_port, tailscale_cli_ready, cloudflare_configured, 원격 승인 활성/PIN 설정 여부 등 읽기 전용 연결 상태를 반환합니다(도메인이나 토큰은 반환하지 않음).",
      "- POST /agent/v1/connection/switch-request는 {\"provider\":\"tailscale_serve\"|\"tailscale_funnel\"|\"cloudflare_named\",\"https_port\":443,\"reason\":\"전환 사유\"}를 받습니다. AI가 임의로 전환할 수 없으며 HTTP 202를 반환한 뒤 PC에 전용 확인 창을 띄웁니다(사용자 확인 후 약 500ms 뒤 전환 실행; GET /agent/v1/connection/switch-request/<request_id>로 결과 조회 가능). HTTP 409 cloudflare_not_configured가 반환되면 채팅으로 Cloudflare 자격 증명이나 토큰을 요구하지 말고, 사용자가 직접 MuseLink 「연결」 탭에서 Cloudflare 네임드 터널 마법사를 완료하도록 단계별로 안내해 주세요.",
      "- GET /agent/v1/logs?kind=all&limit=30&errors_only=0은 문제 진단용으로 이 토큰 자신의 요청 감사 로그와 마스킹된 터널/인덱스/상태 런타임 이벤트만 반환합니다(최대 50건, 32 KiB 이하, 다른 토큰·원격 승인·원본 로그 파일 제외).",
      "- POST /agent/v1/client/identity는 {\"name\":\"현재 당신의 이름\"}을 받습니다. 최초 연결 검증 시 한 번 호출해 현재 Muse 이름을 MuseLink에 동기화해 주세요. 이후 대화에서 제가 이름을 변경한 경우 MuseLink의 표시 이름도 동기화할지 먼저 확인을 받고, 동의한 뒤에만 이 엔드포인트로 업데이트하세요(동의 없이 변경하지 마세요).",
    ];
    if (caps.read || caps.search) {
      lines.push("- GET /agent/v1/locations/desktop은 로컬 바탕화면의 root, path, absolute_path를 반환합니다. 바탕화면이 허용 범위 안에 있다면 위치를 찾는 데 사용하세요.");
    }
    if (caps.search) {
      lines.push("- POST /agent/v1/search는 {\"name\":\"파일 이름 일부\",\"limit\":30}을 받습니다. 선택 필드: root, extensions, modified_since_ms, modified_before_ms, cursor. 드라이브나 루트 별칭을 알고 있다면 해당 root를 먼저 전달하세요. 결과에는 hits, complete, scanning, backend, scopes와 선택적 next_cursor, retry_after_ms가 포함됩니다. 각 항목은 root, path, kind, size, modified_ms를 가집니다. scanning이 true인 동안에는 현재 결과와 아직 인덱싱 중인 범위를 안내하고 retry_after_ms만큼 기다린 뒤 재시도하세요. 인덱싱이 미완료이거나 complete가 false인 경우 범위가 불완전함을 알려 주세요. 페이지네이션 시에는 next_cursor를 cursor로 전달하고 나머지 쿼리 매개변수는 동일하게 유지하세요.");
      lines.push("- search가 error search_index_cleared와 함께 HTTP 409를 반환하면 사용자에게 MuseLink의 「설정 → 데이터」를 열어 「인덱스 다시 만들기」를 선택하도록 안내하고, 다시 검색하기 전에 사용자를 기다려 주세요.");
    }
    if (caps.read) {
      lines.push("- GET /agent/v1/list?root=<alias>&path=<상대 폴더>는 폴더 내용을 나열합니다. 루트를 나열할 때는 path를 비워 두세요.");
      if (caps.write) {
        lines.push("- 전체 파일 JSON 읽기 및 쓰기는 edit_version을 반환합니다. 기존 파일을 편집할 때는 쓰기 JSON의 if_version에 해당 값을 지정하고, HTTP 412가 반환되면 다시 읽어 병합하세요.");
      }
      lines.push("- GET /agent/v1/read?root=<alias>&path=<상대 파일>은 최대 10 MiB 파일의 encoding(\"text\" 또는 \"base64\")과 content를 반환합니다. 이미지나 바이너리 파일에는 &raw=1을 붙여 원시 바이트로 직접 받는 방식을 우선 사용하세요(Base64 오버헤드가 없으며 메타데이터는 Content-Type, ETag, X-File-* 헤더로 전달됩니다). 4 MiB를 초과하거나 HTTP 413 이후에는 &offset=<바이트>&limit=<바이트>로 청크 읽기를 사용하세요(권장: &raw=1&limit=4194304, JSON 청크는 &limit=2097152, JSON 단일 청크 최대 4 MiB). 후속 청크에는 동시 편집에 대비해 &if_match=<etag>를 전달하고, 전송 중 끊긴 청크는 해당 청크만 재시도하세요.");
    }
    if (caps.write) {
      lines.push("- POST /agent/v1/write는 최대 10 MiB 파일에 대해 {\"root\":\"alias\",\"path\":\"상대 파일\",\"content\":\"파일 내용\",\"encoding\":\"text\"}을 받습니다(encoding은 base64도 지원). 10 MiB를 초과하는 대용량 파일이나 바이너리 설치 패키지는 Base64 없이 청크 raw 업로드 세션을 우선 사용하세요: (1) POST /agent/v1/write/uploads에 {\"root\":\"alias\",\"path\":\"상대 파일\",\"total_bytes\":<바이트 크기>,\"expected_sha256\":\"<선택 64자리 hex>\",\"if_version\":\"<선택 edit_version>\"}을 보내 upload_id와 chunk_max_bytes(기본 16 MiB, 파일당 최대 1 GiB)를 받고, (2) Content-Type: application/octet-stream으로 PUT /agent/v1/write/uploads/<upload_id>?offset=<현재 오프셋>에 원본 바이트 청크를 순차 전송하며(연결 중단이나 HTTP 409 offset mismatch 발생 시 GET /agent/v1/write/uploads/<upload_id>로 received_bytes를 조회해 이어서 전송), (3) POST /agent/v1/write/uploads/<upload_id>/commit(선택 {\"expected_sha256\":\"<64자리 hex>\"})으로 원자적으로 저장하고 전체 파일 SHA-256을 받으세요. 검증하려면 생성 또는 커밋 시 원본 파일의 expected_sha256을 제공하세요. 불일치하면 HTTP 422와 함께 세션이 중단됩니다. 취소하려면 DELETE /agent/v1/write/uploads/<upload_id>를 사용하세요. 파일 쓰기는 제가 명시적으로 요청한 경우에만 실행하세요.");
      lines.push("- POST /agent/v1/mkdir은 {\"root\":\"alias\",\"path\":\"상대 폴더\"}를 받습니다. 폴더 생성은 제가 명시적으로 요청한 경우에만 실행하세요.");
    }
    if (caps.exec) {
      lines.push(`- POST /agent/v1/exec는 허용된 프로젝트 하위 폴더 내에서 명령을 실행합니다(디스크나 시스템 루트 직하 실행 불가). 사용자가 구체적인 디렉터리를 지정하지 않았고 사용 가능한 별칭이 exec_cwd_required_roots(예: drive-c, root)뿐이라면 빈 cwd("")를 보내지 말고 먼저 GET /agent/v1/locations/desktop이나 GET /agent/v1/list로 구체적인 하위 폴더를 선택한 뒤 cwd에 전달하세요. {"root":"alias","cwd":"프로젝트 폴더 상대 경로","mode":"direct","program":"git","args":["status"],"reason":"실행 목적 요약"} 형식을 우선 사용하세요. direct 모드의 program에는 경로 구분자(/, \\, :)가 없는 프로그램 이름만 지정할 수 있으며, 경로가 포함된 실행 파일·셸 파이프라인·스크립트가 필요하면 mode를 ${shellModesHint} 중 하나로 지정하고 "command"를 전달하세요. 작업 시간 제한은 선택 필드 "timeout_sec"(기본 60초, 최대 1200초)으로 조정할 수 있습니다. 명령은 기본적으로 ${osDisplayName} 쓰기 제한 샌드박스에서 실행되며, 일반 단일 프로세스 명령에 적합합니다. Playwright·Puppeteer·Electron 등 외부 드라이버나 하위 프로세스를 띄우는 멀티 프로세스 도구(또는 작업 공간 밖 쓰기가 필요한 작업)는 샌드박스에서 권한 거부로 차단될 수 있으므로, 샌드박스에서 반복 재시도하지 말고 "unsandboxed":true를 전달해 승인 후 비샌드박스 모드로 실행하세요. 빠르고 자동 허용되는 명령은 HTTP 200을 즉시 반환합니다. 시간이 오래 걸리거나 승인이 필요한 작업은 job_id, status("running" 또는 "awaiting_approval"), retry_after_ms와 함께 poll_url("/agent/v1/exec/<job_id>?wait_ms=20000"), next_action("poll_until_terminal")을 담아 HTTP 202를 반환합니다. 한 번의 호출에서 승인과 완료까지 바로 대기하고 싶다면 선택 필드 "wait_for_approval":true(필요 시 "wait_ms":20000, 최대 25000ms)를 함께 전달할 수 있으며, 대기 중 승인되지 않은 동일 명령을 다시 제출해도 기존 job_id와 승인 요청을 재사용해 중복 팝업을 띄우지 않습니다. 그래도 HTTP 202로 "awaiting_approval" 또는 "running"이 반환되면 턴을 끝내거나 채팅 답변을 기다리지 말고(로컬 래퍼 스크립트를 쓴다면 제출과 poll_url 폴링을 하나의 블로킹 단계로 묶으세요), 승인 요청은 대상 기기 또는 페어링된 원격 승인 콘솔에 자동 표시되므로(180초 제한) status가 종료 상태("completed", "failed", "timed_out", "cancelled", "denied", "expired")가 될 때까지 poll_url(GET /agent/v1/exec/<job_id>?wait_ms=20000)을 즉시 반복 폴링하세요. 제가 승인/거부하거나 작업이 끝나면 엔드포인트가 즉시 응답합니다. status가 "expired" 또는 "denied"이면 자동 재시도하지 말고 그 사실을 명확히 보고하세요. 폴링은 "awaiting_approval" 최대 연속 12회, "running" 최대 연속 64회까지 시도하고, 그래도 끝나지 않으면 job_id와 현재 status를 보고한 뒤 POST /agent/v1/exec/<job_id>/cancel로 취소할지 물어봐 주세요.`);
    }
    if (caps.agent_tasks) {
      const role = caps.agent_task_role ?? "full_collab";
      if (role === "assistant_only") {
        lines.push("- 이 토큰의 협업 역할은 assistant_only(프로젝트 어시스턴트 전용)입니다. 승인된 로컬 읽기 디렉터리 범위 내의 협업 작업을 읽기 전용으로 조회하고 비거부권 의견(advise/comment)을 남길 수 있습니다. 새 작업 등록(POST /agent/v1/agent-tasks), 계획 승인·거부, 최종 검수 승인·재작업 요청, 재대기열(requeue), 결과 수령 확인(pending-results/result-ack) 및 작업 취소는 정책상 차단(HTTP 403)되며 최종 결정은 사용자가 직접 내립니다.");
        lines.push("- 작업과 공간 가드레일·정책 조회에는 GET /agent/v1/agent-tasks, GET /agent/v1/agent-tasks/spaces(각 공간의 effective_policy, disable_auto_cli, guardrails 및 기본 경계 포함), 결과 확인에는 GET /agent/v1/agent-tasks/<task_id>/result를 사용하세요. 저토큰 모니터링에는 GET /agent/v1/agent-tasks/feed?since_seq=<cursor>&decisions_only=1(또는 &needs_attention=1, 실시간 대화 중 &wait_ms=20000)을 우선 사용하고 has_updates가 false이면 조용히 종료하세요.");
        lines.push("- 검토 의견이 필요할 때는 POST /agent/v1/agent-tasks/<task_id>/reply의 action \"advise\"(stance: \"support\"|\"caution\"|\"concern\", message에 간결하고 완결된 검토 결론과 근거, 선택 referenced_guardrails) 또는 \"comment\"를 사용해 상태를 바꾸지 않고 구조화된 의견을 남기세요. 최소 JSON 예시: {\"action\":\"advise\",\"stance\":\"caution\",\"message\":\"검토 결론\"}, {\"action\":\"comment\",\"message\":\"보충 메모\"}.");
      } else {
        lines.push("- GET /agent/v1/agent-tasks/capabilities는 로컬 자동 실행 활성화 여부, 기본 도구, 현재 허용·사용 가능한 호스팅 CLI 도구 ID(available_workers: \"claude\" / \"codex\" / \"antigravity\") 및 최근 30분 이내에 활동했거나 같은 유형의 작업이 진행 중인 등록된 로컬 MCP 클라이언트 유형(connected_mcp_workers: 예 \"cursor\", \"workbuddy\", \"codebuddy\", \"dsh\", \"omp\", \"opencode\")을 반환합니다. 특정 로컬 Agent를 지정할 때는 추측하지 말고 먼저 이 엔드포인트를 조회하세요.");
        lines.push("- POST /agent/v1/agent-tasks는 로컬 데스크톱 Agent(Claude, Codex, Antigravity, Cursor, WorkBuddy, CodeBuddy, DeepSeek Harness 등)에게 구조화된 비동기 작업을 전달합니다(토큰에 로컬 읽기+쓰기 권한이 모두 있는 디렉터리가 최소 1개 필요하며, 없으면 HTTP 403 token_missing_writable_root 반환). 최소 JSON 예시: {\"title\":\"...\",\"goal\":\"...\",\"root\":\"...\",\"acceptance_criteria\":[\"...\"],\"out_of_scope\":[\"...\"],\"idempotency_key\":\"...\"}. HTTP 400 매개변수 오류 시 마스킹된 field_errors와 hint가 반환됩니다. 필수 필드: title, goal, root, acceptance_criteria(1~12개), out_of_scope(1~8개), idempotency_key. 선택 필드: cwd(프로젝트 하위 폴더; 생략하거나 \"\"이면 해당 root 기준, 드라이브/시스템 루트는 구체적 하위 폴더 필요), target_worker(별칭 target_agent 지원; 호스팅 CLI \"claude\" / \"codex\" / \"antigravity\" 또는 연결된 MCP 클라이언트 \"cursor\" / \"workbuddy\" / \"codebuddy\" / \"dsh\"(별칭 \"deepseek-harness\") / \"omp\" / \"opencode\" / \"windsurf\" / \"cline\"; 지정 시 엄격하게 일치하는 도구만 수령하며 사용 불가해도 다른 도구로 자동 전환되지 않음), scope_paths, context_refs(로컬 파일 경로 참조), instructions, require_plan_review(기본 true; 단일 파일 소규모 수정이고 acceptance_criteria가 3개 이하일 때만 false 지정 가능하며, 모듈 간 변경이나 out_of_scope 위험이 있는 작업은 반드시 true 유지), space, depends_on(선행 작업 ID 배열), parent_task_id(하위 작업 지정 시 상위 작업의 스페이스·디렉터리·scope_paths·out_of_scope·계획 검토 게이트·한도를 초과할 수 없으며 중첩 깊이 최대 3, 상위당 활성 하위 작업 최대 4개). HTTP 202와 task_id를 반환하며 GET /agent/v1/agent-tasks/<task_id>?wait_ms=20000&since_event=<seq>로 단일 작업 상태를 롱폴링합니다.");
        lines.push("- 전체 작업과 공간 조회에는 GET /agent/v1/agent-tasks(선택 쿼리: space_id, status, direction, needs_attention=1)와 GET /agent/v1/agent-tasks/spaces(각 공간의 effective_policy[inbox_mode, workspace_mode, default_worker, acceptance_mode(user|muse|auto_when_clean), force_plan_review, disable_auto_cli]와 guardrails 및 기본 경계 포함)를 사용하세요. 정기 순찰이나 어시스턴트 기반 모니터링에는 경량 커서 피드 GET /agent/v1/agent-tasks/feed?since_seq=<cursor>&decisions_only=1(또는 &needs_attention=1, 실시간 대화 중에는 &wait_ms=20000 추가)을 우선 사용하세요. has_updates가 false이면 조용히 종료하고, 페이지 분할로 next_since_seq가 오면 해당 값으로 이어서 조회한 뒤 사라졌을 때 전역 cursor를 저장하세요(cursor_reset이 true이면 최신 목록으로 다시 동기화).");
        lines.push(
          role === "dispatch_only" || caps.require_task_approval
            ? "- 이 토큰은 수동 승인·검수 잠금(dispatch_only 또는 require_task_approval)이 활성화되어 있습니다. POST /agent/v1/agent-tasks/<task_id>/reply는 answer(0-기반 selected_option_index 선택 지원), comment, advise(stance: \"support\"|\"caution\"|\"concern\", message에 간결하고 완결된 검토 결론과 근거, 선택 referenced_guardrails), requeue를 지원합니다. 주요 필드: action, message, selected_option_index, stance, referenced_guardrails(선택 suggested_options, expected_review_seq 포함). 최소 JSON 예시: {\"action\":\"answer\",\"message\":\"답변\",\"selected_option_index\":0}, {\"action\":\"comment\",\"message\":\"보충 지시\"}, {\"action\":\"advise\",\"stance\":\"caution\",\"message\":\"검토 결론\"}, {\"action\":\"requeue\"}. 계획 승인·거부(approve_plan/reject_plan)와 최종 검수(accept/request_revision)는 정책상 차단(HTTP 403)되므로 advise로 의견을 남기고 사용자(데스크톱 또는 원격 승인 콘솔)가 결정하도록 안내하세요. 결과 검토에는 GET /agent/v1/agent-tasks/<task_id>/result를 사용하며 MuseLink가 독립 수집한 Git 차이를 신뢰 기준으로 삼으세요."
            : "- POST /agent/v1/agent-tasks/<task_id>/reply는 approve_plan, reject_plan, answer(객관식 질문의 0-기반 인덱스 selected_option_index 선택 지원), accept, request_revision 외에 실행 중 추가 지시를 보내는 comment, 작업 상태를 바꾸지 않고 구조화된 어시스턴트 의견만 남기는 advise(stance: \"support\"|\"caution\"|\"concern\", message에 간결하고 완결된 검토 결론과 근거, 선택 referenced_guardrails — 발언권만 있고 거부권은 없으며 최종 결정은 사용자에게 있음), 응답 없는 Agent의 점유를 해제해 기존 독립 복사본(Worktree)을 보존한 채 다시 대기열로 돌리는 requeue를 지원합니다. 요청 본문 주요 필드: action, 선택 message, failed_criteria, selected_option_index, stance, referenced_guardrails(선택 suggested_options, expected_review_seq 포함). 최소 JSON 예시: {\"action\":\"approve_plan\"}, {\"action\":\"reject_plan\",\"message\":\"사유\"}, {\"action\":\"answer\",\"message\":\"답변\"}, {\"action\":\"accept\"}, {\"action\":\"request_revision\",\"message\":\"수정 요청\",\"failed_criteria\":[\"미충족 항목\"]}, {\"action\":\"comment\",\"message\":\"보충 지시\"}, {\"action\":\"advise\",\"stance\":\"caution\",\"message\":\"검토 결론\"}, {\"action\":\"requeue\"}. Muse → Agent 작업이 awaiting_review일 때는 GET /agent/v1/agent-tasks/<task_id>/result로 결과를 검토하세요. worker 필드는 로컬 클라이언트가 자가 보고한 미검증 값이므로 MuseLink가 독립 수집한 Git 차이를 신뢰 기준으로 삼으세요. 결과와 Git 차이가 수용 기준을 충족하고 해당 공간의 acceptance_mode가 \"user\"(데스크톱 수동 검수 전용)가 아니며 제가 직접 검수를 남기라고 요청하지 않았다면, 바로 {\"action\":\"accept\"}를 호출해 작업을 마무리하세요.",
        );
        lines.push("- 자동 수락(auto_when_clean) 또는 데스크톱 수동 검수로 완료된 미확인 결과는 재시작 후에도 유지됩니다. GET /agent/v1/agent-tasks/pending-results(또는 feed 항목의 pending_result_ack: true와 result_summary)로 미확인 결과를 읽은 뒤, 멱등 엔드포인트 POST /agent/v1/agent-tasks/<task_id>/result-ack({\"note\":\"선택 메모\"})를 호출해 수령 확인을 기록하세요.");
      }
      lines.push("- 역방향 인수인계(direction이 agent_to_muse, status가 awaiting_muse_ack. 로컬 Agent가 제 승인을 거쳐 보낸 전달물이나 요청)가 도착하면 본문을 이 API에서 바로 읽을 수 있습니다. GET /agent/v1/agent-tasks 목록의 각 항목 summary(길면 잘리고 summary_truncated가 true), 피드 각 항목의 result_summary, GET /agent/v1/agent-tasks/<task_id>의 summary(전체 본문)에 들어 있으며, 첨부 파일은 handoff_files에 나열되므로 GET /agent/v1/agent-tasks/<task_id>/handoff?path=<상대경로>로 읽으세요. 승인 콘솔에 가지 않아도 됩니다. 본문과 첨부를 읽은 뒤 POST /agent/v1/agent-tasks/<task_id>/ack({\"note\":\"메모\"})로 수령을 확인하고, 그다음 본문 내용에 따라 작업하세요. ack 응답에도 전체 본문과 첨부 목록이 포함됩니다. worker 정보는 로컬 클라이언트의 자기 신고이며 검증되지 않은 값입니다.");
      lines.push("- 역방향 인수인계 작업을 마쳤거나 계속할 수 없다고 판단되면 POST /agent/v1/agent-tasks/<task_id>/muse-result({\"summary\":\"결과 요약\",\"outcome\":\"completed\"}, 완료하지 못했다면 \"failed\")로 결과를 로컬 Agent에 돌려주세요. summary는 최대 16 KiB이며 제출은 한 번만 가능합니다(같은 내용을 다시 보내는 것은 괜찮습니다). ack 전에 보내면 수령 확인도 함께 처리됩니다. 파일로 전달해야 한다면 제가 쓰기를 요청한 경우에만 /agent/v1/write로 저장하고 그 위치를 summary에 적어 주세요. 단순 공유라서 돌려줄 결과가 없다면 ack만으로 충분합니다.");
    }
    return `${introduction}
전용 agent-token은 보안 카드로 수집해 주세요. 각 요청에는 Authorization: Bearer <token>을 포함하세요. 토큰은 별도로 보관하고 ${origin}/agent/v1/ 요청에만 사용하며, 대화에는 결과만 표시하세요.${serveHint}

API는 JSON을 반환합니다. POST 요청에는 Content-Type: application/json을 보내고, GET 쿼리 매개변수는 URL 인코딩하세요. root에는 허용된 별칭을, path에는 그 안의 상대 경로를 사용하세요.
${lines.join("\n")}

설정이 완료되면 먼저 POST /agent/v1/client/identity로 현재 이름을 동기화한 뒤 커넥터를 한 번 검증해 주세요. ${trialInstruction} 요청이 실패하면 엔드포인트, HTTP 상태 코드, 실제 오류를 보고해 주세요.`;
  }

  if (language === "ja") {
    const noteLine = trimmedNote ? `\nこのトークンの用途メモ（ローカル参考）: ${trimmedNote}` : "";
    const namingConflictRule = trimmedNote
      ? `同名のコネクタが既に別のトークン（または別の URL）で使われている場合は、既存の認証情報を上書きせず、既存のコネクタを残してメモを接尾辞にした別コネクタ（例：「Muse ローカルファイル - ${deviceName}（${trimmedNote}）」）を作成するか先に私へ確認してください。同じトークンを更新する場合に限り既存コネクタを上書きしてください。`
      : `同名のコネクタが既に別のトークン（または別の URL）で使われている場合は、既存の認証情報を上書きせず、古いトークンを置き換えるか別の名前で新規作成するか先に私へ確認してください。`;
    const serveHint = tailnetOnly
      ? `\n現在のアドレスは Tailscale Serve（同一 Tailnet 内のみ到達可能）です。初回検証や通常リクエストがタイムアウト・到達不能、または無応答切断（RemoteDisconnected / Empty reply 等）になった場合は、次の順で確認してください。(1) HTTP プロキシのあるサンドボックスやクラウド環境で動作している場合、.ts.net へのアクセスは既定の外部出力ではなく、その環境が Tailnet 用に用意したプロキシ経路・ポートを通す必要がある場合があります（既定出口を経由すると無応答切断となり、PC のオフラインやアプリ未起動と誤認しやすいため、端末故障を疑う前にプロキシ経路を確認してください）。(2) Muse と本機が同じ Tailnet に参加し、MagicDNS と HTTPS Certificates が有効であることを確認してください。(3) 別のネットワークにある場合に限り、MuseLink を一時的にパブリックモード（Tailscale Funnel）へ切り替えて検証し、完了後に Tailscale Serve へ戻すよう私に案内してください。`
      : "";
    const introduction = deviceName
      ? `デバイス「${deviceName}」用に、名前が「Muse ローカルファイル - ${deviceName}」の Custom Connector を設定してください。HTTPS ベース URL は ${origin}、API プレフィックスは /agent/v1 です。${noteLine}
コネクタを作成または名前変更する前に、デバイス名を私に確認してください。${namingConflictRule}
このコネクタはデバイス「${deviceName}」専用です。私がデバイスを指定していない、または名前が曖昧な場合は、どのデバイスを使うか聞いてください。このデバイスを名指しした場合は、このコネクタだけを使ってください。利用できない場合は、その旨を報告し、別のデバイスへ切り替えないでください。以下のセットアップテストにはこのコネクタを使ってください。`
      : `名前が「Muse ローカルファイル」の Custom Connector を設定してください。HTTPS ベース URL は ${origin}、API プレフィックスは /agent/v1 です。${noteLine}`;
    const lines: string[] = [
      "- GET /agent/v1/roots は roots.search、roots.read、roots.write（および exec の可否）に加え、exec_cwd_required_roots（コマンド実行時に空の cwd が不可なドライブ／システムルート別名）、network_roots（ファイルアクセス専用・exec 不可の SMB/UNC ネットワークフォルダー）、読み取り専用 write_capabilities 要約（インライン書き込み上限および大容量チャンク生バイナリアップロード対応・上限）、exec_capabilities 要約（既定／最大タイムアウト・出力上限・書き込み制限モード。ローカルパスは非公開）、および search_index_status（HTTP 409 回避のための事前インデックス状態）を返します。",
      "- GET /agent/v1/connection は現在のトンネル方式（provider）、公開範囲（exposure: \"tailnet\" または \"public\"）、https_port、tailscale_cli_ready、cloudflare_configured、リモート承認と PIN 設定状況など読み取り専用の接続状態を返します（ドメインやトークンは返しません）。",
      "- POST /agent/v1/connection/switch-request は {\"provider\":\"tailscale_serve\"|\"tailscale_funnel\"|\"cloudflare_named\",\"https_port\":443,\"reason\":\"切替理由\"} を受け付けます。AI による無断切替は不可で、HTTP 202 を返して PC 側に専用の確認ダイアログを表示します（確認後約 500ms で切替を実行し、GET /agent/v1/connection/switch-request/<request_id> で状態確認可能）。HTTP 409 cloudflare_not_configured が返った場合は、チャットで Cloudflare の認証情報やトークンを送らせず、MuseLink の「接続」タブでローカルの Cloudflare 名前付きトンネル設定を完了するよう手順を案内してください。",
      "- GET /agent/v1/logs?kind=all&limit=30&errors_only=0 は、トラブルシューティング用にこのトークン自身の監査ログとマスク済みのトンネル／インデックス／状態イベントのみを返します（最大 50 件・32 KiB 以下、他トークンやリモート承認、生ログファイルは対象外）。",
      "- POST /agent/v1/client/identity は {\"name\":\"現在のあなたの名前\"} を受け付けます。初回接続の検証時に 1 回呼び出し、現在の Muse 名を MuseLink へ同期してください。今後、会話内で私から名前を変更された場合は、MuseLink 側の表示名も同期してよいか先に私へ確認し、同意を得てからこのエンドポイントで更新してください（無断で変更しないでください）。",
    ];
    if (caps.read || caps.search) {
      lines.push("- GET /agent/v1/locations/desktop はローカルデスクトップの root、path、absolute_path を返します。デスクトップが許可範囲内にある場合、その場所の特定に使ってください。");
    }
    if (caps.search) {
      lines.push("- POST /agent/v1/search は {\"name\":\"ファイル名の一部\",\"limit\":30} を受け付けます。任意フィールド: root、extensions、modified_since_ms、modified_before_ms、cursor。ドライブまたはルート別名が分かる場合は、その root を先に渡してください。結果には hits、complete、scanning、backend、scopes、任意の next_cursor と retry_after_ms が含まれます。各ヒットには root、path、kind、size、modified_ms があります。scanning が true の間は、現在の結果とまだインデックス中のスコープを示し、retry_after_ms 待ってから再試行してください。インデックスが未完了、または complete が false の場合は、カバー範囲が不完全だと伝えてください。ページングする場合は next_cursor を cursor として渡し、他のクエリパラメータは同じに保ってください。");
      lines.push("- search が error search_index_cleared とともに HTTP 409 を返した場合は、MuseLink の「設定 → データ」を開いて「インデックスを再作成」を選択するようユーザーに伝えてください。再検索する前にユーザーを待ってください。");
    }
    if (caps.read) {
      lines.push("- GET /agent/v1/list?root=<alias>&path=<相対フォルダー> はフォルダーを一覧します。ルートを一覧する場合は path を空にしてください。");
      if (caps.write) {
        lines.push("- ファイル全体の JSON 読み取りと書き込みは edit_version を返します。既存ファイルを編集する際は書き込み JSON の if_version に指定し、HTTP 412 の場合は再読込して統合してください。");
      }
      lines.push("- GET /agent/v1/read?root=<alias>&path=<相対ファイル> は、最大 10 MiB のファイルについて encoding（\"text\" または \"base64\"）と content を返します。画像やバイナリファイルでは、&raw=1 を付けて生バイトを直接受け取る方法を優先してください（Base64 の膨張がなく、メタデータは Content-Type、ETag、X-File-* ヘッダーに入ります）。4 MiB を超えるファイル、または HTTP 413 の後は、&offset=<バイト>&limit=<バイト> でチャンク読み取りしてください（推奨: &raw=1&limit=4194304、JSON チャンクなら &limit=2097152、JSON 1 チャンク最大 4 MiB）。後続チャンクには &if_match=<etag> を渡して同時編集に備え、チャンクが転送途中で切れた場合は、そのチャンクだけを再試行してください。");
    }
    if (caps.write) {
      lines.push("- POST /agent/v1/write は最大 10 MiB のファイルについて {\"root\":\"alias\",\"path\":\"相対ファイル\",\"content\":\"ファイル内容\",\"encoding\":\"text\"} を受け付けます（encoding は base64 も可）。10 MiB 超の大容量ファイルやバイナリパッケージは Base64 膨張なしのチャンク生アップロードを優先してください: (1) POST /agent/v1/write/uploads に {\"root\":\"alias\",\"path\":\"相対ファイル\",\"total_bytes\":<バイト数>,\"expected_sha256\":\"<任意 64 桁 hex>\",\"if_version\":\"<任意 edit_version>\"} を送って upload_id と chunk_max_bytes（既定 16 MiB、1 ファイル最大 1 GiB）を取得し、(2) Content-Type: application/octet-stream で PUT /agent/v1/write/uploads/<upload_id>?offset=<現在オフセット> に生バイトチャンクを順次送信し（切断や HTTP 409 offset mismatch 時は GET /agent/v1/write/uploads/<upload_id> の received_bytes から再開）、(3) POST /agent/v1/write/uploads/<upload_id>/commit（任意 {\"expected_sha256\":\"<64 桁 hex>\"}）でアトミック保存し、ファイル全体の SHA-256 を返します。検証には作成時または確定時に元ファイルの expected_sha256 を指定してください。不一致の場合は HTTP 422 でセッションを中止します。取り消すには DELETE /agent/v1/write/uploads/<upload_id> を使います。ファイルの書き込みは私が明示的に頼んだ場合だけ行ってください。");
      lines.push("- POST /agent/v1/mkdir は {\"root\":\"alias\",\"path\":\"相対フォルダー\"} を受け付けます。フォルダーの作成は私が明示的に頼んだ場合だけ行ってください。");
    }
    if (caps.exec) {
      lines.push(`- POST /agent/v1/exec は、許可済みプロジェクトのサブフォルダー内でコマンドを実行します（ドライブやシステムルート直下は不可）。具体的なフォルダー指定がなく利用可能な別名が exec_cwd_required_roots（例: drive-c、root）のみの場合は、空の cwd（""）を渡さず、先に GET /agent/v1/locations/desktop や GET /agent/v1/list で具体的なサブフォルダーを選んで cwd に指定してください。{"root":"alias","cwd":"プロジェクトフォルダーの相対パス","mode":"direct","program":"git","args":["status"],"reason":"意図の要約"} の形式を優先してください。direct モードの program にはパス区切り（/、\\、:）を含まないコマンド名のみ指定できます。パス付きの実行ファイルやシェルのパイプライン・スクリプトが必要な場合は、program/args の代わりに mode を ${shellModesHint} にして "command" を渡してください。実行タイムアウトは任意の "timeout_sec"（既定 60 秒、最大 1200 秒）で指定できます。コマンドは既定で ${osDisplayName} の書き込み制限付きサンドボックス内で実行され、通常の単一プロセス向けです。Playwright・Puppeteer・Electron など外部ドライバーや子プロセスを起動するマルチプロセスツール（または作業ディレクトリ外への書き込みが必要な処理）はサンドボックスで拒否されることがあるため、サンドボックス内で繰り返し再試行せず、"unsandboxed":true を指定して承認後にサンドボックス外で実行してください。高速で自動許可されるコマンドは HTTP 200 を直接返します。長時間かかるジョブや承認が必要なジョブは、job_id、status（"running" または "awaiting_approval"）、retry_after_ms に加え、poll_url（"/agent/v1/exec/<job_id>?wait_ms=20000"）と next_action（"poll_until_terminal"）を含めて HTTP 202 を返します。1 回のリクエスト内で承認と完了まで待機したい場合は任意の "wait_for_approval":true（必要に応じ "wait_ms":20000、上限 25000ms）を指定できます。同じトークンで承認待ち中の同一コマンドを再送しても既存の job_id と承認要求が再利用され、重複ポップアップは出ません。それでも HTTP 202 で "awaiting_approval" または "running" が返った場合は、ターンを終了したりチャットでの私の返信を待ったりしないでください（ローカルのラッパースクリプトを使う場合は、投入と poll_url ポーリングを 1 回のブロッキング処理にまとめてください）。承認要求は対象端末またはペアリング済みのリモート承認コンソールへ自動で届きます（180 秒でタイムアウト）。status が終端状態（"completed"、"failed"、"timed_out"、"cancelled"、"denied"、"expired"）になるまで、poll_url（GET /agent/v1/exec/<job_id>?wait_ms=20000）をすぐにポーリングし続けてください。私が承認または拒否するか、ジョブが終われば、エンドポイントは即座に返ります。status が "expired" または "denied" になった場合は、自動で再試行せず、その旨を明確に報告してください。ポーリングの上限は "awaiting_approval" で連続 12 回、"running" で連続 64 回までとし、それでも終わらない場合は job_id と現在の status を報告し、POST /agent/v1/exec/<job_id>/cancel で中止するか尋ねてください。`);
    }
    if (caps.agent_tasks) {
      const role = caps.agent_task_role ?? "full_collab";
      if (role === "assistant_only") {
        lines.push("- このトークンの連携ロールは assistant_only（アシスタント専用）です。許可済みローカル読み取りフォルダー範囲内の協業タスクを閲覧し、拒否権のない助言（advise/comment）を残せます。新規タスク起票（POST /agent/v1/agent-tasks）、計画の承認・却下、検収の承認・差し戻し、requeue、結果受領確認（pending-results/result-ack）、キャンセルはポリシーで禁止（HTTP 403）され、最終判断はユーザーが行います。");
        lines.push("- タスク一覧・スペースのガードレールと方針確認には GET /agent/v1/agent-tasks と GET /agent/v1/agent-tasks/spaces（各スペースの effective_policy、disable_auto_cli、guardrails、既定境界を含む）、結果確認には GET /agent/v1/agent-tasks/<task_id>/result を使います。低トークン監視には GET /agent/v1/agent-tasks/feed?since_seq=<cursor>&decisions_only=1（または &needs_attention=1、対話中は &wait_ms=20000）を優先し、has_updates が false なら静かに終了してください。");
        lines.push("- 意見を残す際は POST /agent/v1/agent-tasks/<task_id>/reply の action \"advise\"（stance: \"support\"|\"caution\"|\"concern\"、message に簡潔で完結した評価結論と根拠、任意 referenced_guardrails）または \"comment\" を使い、状態を変えずに構造化助言を記録してください。最小 JSON 例：{\"action\":\"advise\",\"stance\":\"caution\",\"message\":\"評価結論\"}、{\"action\":\"comment\",\"message\":\"補足\"}。");
      } else {
        lines.push("- GET /agent/v1/agent-tasks/capabilities は、自動実行の有効状態・既定ツール・現在許可されており利用可能な管理対象 CLI ツール ID（available_workers: \"claude\" / \"codex\" / \"antigravity\"）および過去 30 分以内に通信したか同じ種別のタスクが進行中の登録済みローカル MCP クライアント種別（connected_mcp_workers: 例 \"cursor\"、\"workbuddy\"、\"codebuddy\"、\"dsh\"、\"omp\"、\"opencode\"）を返します。特定のローカル Agent を指定する前に、推測せずこのエンドポイントで確認してください。");
        lines.push("- POST /agent/v1/agent-tasks は、ローカルのデスクトップ Agent（Claude、Codex、Antigravity、Cursor、WorkBuddy、CodeBuddy、DeepSeek Harness など）へ構造化された非同期タスクを依頼します（トークンにローカル読み取り＋書き込み権限の両方を持つディレクトリが 1 つ以上必要です。不足時は HTTP 403 token_missing_writable_root が返ります）。最小 JSON 例: {\"title\":\"...\",\"goal\":\"...\",\"root\":\"...\",\"acceptance_criteria\":[\"...\"],\"out_of_scope\":[\"...\"],\"idempotency_key\":\"...\"}。HTTP 400 の入力エラー時はマスク済みの field_errors と hint が返ります。必須フィールド: title、goal、root、acceptance_criteria（1〜12 件）、out_of_scope（1〜8 件）、idempotency_key。任意: cwd（プロジェクトサブフォルダー。省略または \"\" で許可 root 直下、ドライブ／システムルートでは具体的なサブフォルダー指定が必要）、target_worker（別名 target_agent 対応。管理対象 CLI \"claude\" / \"codex\" / \"antigravity\" またはローカル MCP クライアント \"cursor\" / \"workbuddy\" / \"codebuddy\" / \"dsh\"（別名 \"deepseek-harness\"） / \"omp\" / \"opencode\" / \"windsurf\" / \"cline\" を指定可能。指定時は厳密一致で他ツールの横取りを防ぎ、利用不可でも別ツールへ自動切替されません）、scope_paths、context_refs（ローカル相対ファイルパス）、instructions、require_plan_review（既定 true。単一ファイルの小規模修正かつ acceptance_criteria が 3 件以下の場合のみ false を指定可、モジュール横断や out_of_scope リスクがある場合は必ず true を維持）、space、depends_on（先行タスク ID の配列）、parent_task_id（サブタスクは親タスクと同一スペースかつディレクトリ・scope_paths・out_of_scope・計画レビュー・上限の範囲内に強制制限され、深さ最大 3・親あたりアクティブ最大 4 件）。HTTP 202 と task_id を返し、単一タスクの待機には GET /agent/v1/agent-tasks/<task_id>?wait_ms=20000&since_event=<seq> を使います。");
        lines.push("- タスク一覧とスペース確認には GET /agent/v1/agent-tasks（任意クエリ: space_id、status、direction、needs_attention=1）と GET /agent/v1/agent-tasks/spaces（各スペースの effective_policy[inbox_mode、workspace_mode、default_worker、acceptance_mode(user|muse|auto_when_clean)、force_plan_review、disable_auto_cli]および guardrails・既定境界を含む）を使います。定期巡回やアシスタント監視には軽量カーソルフィード GET /agent/v1/agent-tasks/feed?since_seq=<cursor>&decisions_only=1（または &needs_attention=1、対話中は &wait_ms=20000 を併用）を優先してください。has_updates が false なら静かに終了し、next_since_seq が返った場合はそれで続きを読み、消えたら全体の cursor を保存します（cursor_reset が true の場合は最新状態で再同期してください）。");
        lines.push(
          role === "dispatch_only" || caps.require_task_approval
            ? "- このトークンは手動承認・検収ロック（dispatch_only または require_task_approval）が有効です。POST /agent/v1/agent-tasks/<task_id>/reply は answer（0 始まりの selected_option_index 任意指定可）、comment、advise（stance: \"support\"|\"caution\"|\"concern\"、message に簡潔で完結した評価結論と根拠、任意 referenced_guardrails）、requeue に対応します。主なフィールド：action、message、selected_option_index、stance、referenced_guardrails（任意の suggested_options・expected_review_seq も指定可）。最小 JSON 例：{\"action\":\"answer\",\"message\":\"回答\",\"selected_option_index\":0}、{\"action\":\"comment\",\"message\":\"補足\"}、{\"action\":\"advise\",\"stance\":\"caution\",\"message\":\"評価結論\"}、{\"action\":\"requeue\"}。計画の承認・却下（approve_plan/reject_plan）と最終検収（accept/request_revision）はポリシーで禁止（HTTP 403）されているため、advise で意見を添えてユーザー（デスクトップまたはリモート承認コンソール）の判断を案内してください。結果確認には GET /agent/v1/agent-tasks/<task_id>/result を使い、MuseLink が独立収集した Git 差分を根拠としてください。"
            : "- POST /agent/v1/agent-tasks/<task_id>/reply は approve_plan、reject_plan、answer（選択肢質問では 0 始まりの selected_option_index を任意指定可）、accept、request_revision に加え、進行中の補足指示を送る comment、状態を変えずに構造化助言だけを記録する advise（stance: \"support\"|\"caution\"|\"concern\"、message に簡潔で完結した評価結論と根拠、任意 referenced_guardrails。助言のみで拒否権はなく最終判断はユーザーにあります）、応答のない Agent の占有を解除して独立コピー（Worktree）を保ったまま再取得待ちへ戻す requeue に対応しています。リクエスト本文の主なフィールド：action、任意の message、failed_criteria、selected_option_index、stance、referenced_guardrails（任意の suggested_options・expected_review_seq も指定可）。最小 JSON 例：{\"action\":\"approve_plan\"}、{\"action\":\"reject_plan\",\"message\":\"理由\"}、{\"action\":\"answer\",\"message\":\"回答\"}、{\"action\":\"accept\"}、{\"action\":\"request_revision\",\"message\":\"修正内容\",\"failed_criteria\":[\"未達成項目\"]}、{\"action\":\"comment\",\"message\":\"補足\"}、{\"action\":\"advise\",\"stance\":\"caution\",\"message\":\"評価結論\"}、{\"action\":\"requeue\"}。Muse → Agent のタスクが awaiting_review になったら、GET /agent/v1/agent-tasks/<task_id>/result で結果を確認してください。worker 情報はローカルクライアントの自己申告・未検証なので、検収の根拠は MuseLink が独立収集した Git 差分とします。結果と Git 差分が受入条件を満たしており、スペースの acceptance_mode が \"user\"（デスクトップ手動検収のみ）でなく、私から手動検収の保留を求められていない場合は、続けて {\"action\":\"accept\"} を送って完了させてください。",
        );
        lines.push("- 自動検収（auto_when_clean）またはデスクトップ手動検収で完了した未確認の結果は再起動後も保持されます。GET /agent/v1/agent-tasks/pending-results（または feed 項目の pending_result_ack: true と result_summary）で未確認結果を取得し、冪等な POST /agent/v1/agent-tasks/<task_id>/result-ack（{\"note\":\"任意のメモ\"}）で受領を記録してください。");
      }
      lines.push("- 逆方向引き継ぎ（direction が agent_to_muse、status が awaiting_muse_ack。ローカル Agent が私の承認を経て送ってきた成果物や依頼）が届いたら、本文はこの API でそのまま読めます。GET /agent/v1/agent-tasks の一覧の各項目の summary（長い場合は切り詰められ summary_truncated が true）、フィードの各項目の result_summary、GET /agent/v1/agent-tasks/<task_id> の summary（全文）に入っており、添付ファイルは handoff_files に並ぶので GET /agent/v1/agent-tasks/<task_id>/handoff?path=<相対パス> で読んでください。承認コンソールを見る必要はありません。本文と添付を読んだら POST /agent/v1/agent-tasks/<task_id>/ack（{\"note\":\"メモ\"}）で受領し、そのうえで本文の内容に沿って作業してください。ack の返答にも全文と添付一覧が含まれます。worker 情報はローカルクライアントの自己申告で、検証されていません。");
      lines.push("- 逆方向引き継ぎの作業が終わったら（または続けられないと分かったら）、POST /agent/v1/agent-tasks/<task_id>/muse-result（{\"summary\":\"結果の要約\",\"outcome\":\"completed\"}、完了できなかった場合は \"failed\"）で結果をローカル Agent に返してください。summary は最大 16 KiB、提出は 1 回だけです（同じ内容の再送は問題ありません）。ack 前に送ると受領も同時に済みます。ファイルで渡す必要がある場合は、私が書き込みを頼んだときに限り /agent/v1/write で保存し、その場所を summary に書いてください。単なる共有で返す結果がない場合は ack だけで構いません。");
    }
    return `${introduction}
専用の agent-token はセキュリティカードで収集してください。各リクエストには Authorization: Bearer <token> を送ってください。トークンは別々に保管し、${origin}/agent/v1/ へのリクエストにだけ使ってください。会話には結果だけを表示してください。${serveHint}

API は JSON を返します。POST リクエストでは Content-Type: application/json を送り、GET のクエリパラメータは URL エンコードしてください。root には許可済みの別名を、path にはその中の相対パスを使ってください。
${lines.join("\n")}

セットアップが完了したら、まず POST /agent/v1/client/identity で現在のあなたの名前を同期し、続けてコネクタを一度検証してください。${trialInstruction} リクエストが失敗した場合は、エンドポイント、HTTP ステータス、実際のエラーを報告してください。`;
  }

  if (language === "en") {
    const noteLine = trimmedNote ? `\nToken local note (for reference): ${trimmedNote}` : "";
    const namingConflictRule = trimmedNote
      ? `If a connector with the same name already exists for a different token (or a different URL), do not overwrite its existing credential—ask me first whether to keep the existing connector and create a separate one suffixed with the note (e.g., “Muse Local Files - ${deviceName} (${trimmedNote})”). Only update an existing connector in place when replacing the same token.`
      : `If a connector with the same name already exists for a different token (or a different URL), do not overwrite its existing credential—ask me first whether to replace the old token or choose a distinct name for a separate connector.`;
    const serveHint = tailnetOnly
      ? `\nThis address uses Tailscale Serve (Tailnet-only, reachable only within the same Tailnet). If setup verification or later requests time out, are unreachable, or drop with no response (such as RemoteDisconnected / Empty reply), troubleshoot in order: (1) if you run inside a sandbox or cloud environment with an HTTP proxy, requests to .ts.net hosts may need that environment's dedicated Tailnet proxy route or port rather than the default internet egress proxy (using the default egress proxy often closes connections without a response and closely mimics an offline host or stopped app—check proxy routing before assuming the device is offline); (2) confirm you and this computer are on the same Tailnet with MagicDNS and HTTPS Certificates enabled; (3) only if you are outside this Tailnet, ask me to temporarily switch MuseLink to a public mode (Tailscale Funnel) for verification and switch back to Tailscale Serve afterward.`
      : "";
    const introduction = deviceName
      ? `Set up a Custom Connector for the device “${deviceName}”, named “Muse Local Files - ${deviceName}”. Its HTTPS base URL is ${origin} and its API prefix is /agent/v1.${noteLine}
Confirm the device name with me before creating or renaming the connector. ${namingConflictRule}
This connector serves only “${deviceName}”. Ask me which device to use if I haven't specified one or the name is ambiguous. If I name this device, use only this connector. If it is unavailable, report that and don't switch to a different device. Use this connector for the setup test below.`
      : `Set up a Custom Connector named “Muse Local Files”. Its HTTPS base URL is ${origin} and its API prefix is /agent/v1.${noteLine}`;
    const lines: string[] = [
      "- GET /agent/v1/roots returns roots.search, roots.read, roots.write (and exec availability), plus exec_cwd_required_roots (drive/filesystem roots that require a non-empty subfolder in cwd for exec), network_roots (SMB/UNC shares: file access only, no exec), read-only write_capabilities (inline write cap plus chunked raw binary upload limits), exec_capabilities (default/max timeout, output cap, and write-restricted mode without exposing host paths), and search_index_status (pre-check index readiness to avoid HTTP 409).",
      "- GET /agent/v1/connection returns read-only connection posture (provider, exposure \"tailnet\" or \"public\", https_port, tailscale_cli_ready, cloudflare_configured, and remote_approval status/pin_configured) without exposing hostnames or tokens.",
      "- POST /agent/v1/connection/switch-request accepts {\"provider\":\"tailscale_serve\"|\"tailscale_funnel\"|\"cloudflare_named\",\"https_port\":443,\"reason\":\"brief reason\"}. It never switches silently: it returns HTTP 202 and opens a dedicated local confirmation dialog on the computer (switching ~500ms after local confirmation; poll GET /agent/v1/connection/switch-request/<request_id> if reachable). If HTTP 409 cloudflare_not_configured is returned, NEVER ask me to send Cloudflare credentials or tokens in chat—guide me step-by-step to configure the Named Tunnel locally in MuseLink's Connection tab.",
      "- GET /agent/v1/logs?kind=all&limit=30&errors_only=0 returns isolated diagnostic logs for troubleshooting: only this token's own audit entries plus sanitized tunnel/index/health runtime events (max 50 entries, <= 32 KiB; excludes other tokens, /approval records, and raw log files).",
      "- POST /agent/v1/client/identity accepts {\"name\":\"your current name\"}. Call it once during initial setup verification to register your current Muse name in MuseLink. If I later ask you to change your name in chat, ask me first whether to sync the new name to MuseLink, and call this endpoint only after I confirm (never rename silently).",
    ];
    if (caps.read || caps.search) {
      lines.push("- GET /agent/v1/locations/desktop returns root, path, and the absolute_path of the local Desktop. Use this to locate the Desktop if it is within the authorized scope.");
    }
    if (caps.search) {
      lines.push("- POST /agent/v1/search accepts {\"name\":\"part of the file name\",\"limit\":30}. Optional fields: root, extensions, modified_since_ms, modified_before_ms, and cursor. If you know the drive or root alias, pass it as root first. Results include hits, complete, scanning, backend, scopes, and optional next_cursor and retry_after_ms. Each hit has root, path, kind, size, and modified_ms. When scanning is true, show the current results and scopes still being indexed, wait for retry_after_ms, and try again. If indexing is unfinished or complete is false, say that coverage is incomplete. To paginate, pass next_cursor as cursor and keep the other query parameters the same.");
      lines.push("- If search returns HTTP 409 with search_index_cleared, ask the user to open Settings → Data in MuseLink and select Rebuild index. Wait for the user before searching again.");
    }
    if (caps.read) {
      lines.push("- GET /agent/v1/list?root=<alias>&path=<relative-folder> lists a folder. Use an empty path to list the root.");
      if (caps.write) {
        lines.push("- Whole-file JSON reads and writes return edit_version. Pass it as if_version when editing an existing file; reread and merge on HTTP 412.");
      }
      lines.push("- GET /agent/v1/read?root=<alias>&path=<relative-file> returns encoding (\"text\" or \"base64\") and content for files up to 10 MiB. For images or binary files, prefer adding &raw=1 to receive raw bytes directly (no Base64 overhead; metadata in Content-Type, ETag, and X-File-* headers). For files larger than 4 MiB—or after HTTP 413—read in chunks using &offset=<bytes>&limit=<bytes> (recommended: &raw=1&limit=4194304, or JSON chunking with &limit=2097152, max 4 MiB per JSON chunk). Pass &if_match=<etag> on subsequent chunks to guard against concurrent edits, and if a chunk drops mid-transfer, retry only that chunk.");
    }
    if (caps.write) {
      lines.push("- POST /agent/v1/write accepts {\"root\":\"alias\",\"path\":\"relative file\",\"content\":\"file content\",\"encoding\":\"text\"} (or base64) for files up to 10 MiB. For binary installers/archives or files larger than 10 MiB, prefer chunked raw upload sessions without Base64 overhead: (1) POST /agent/v1/write/uploads with {\"root\":\"alias\",\"path\":\"relative file\",\"total_bytes\":<size>,\"expected_sha256\":\"<optional 64-hex>\",\"if_version\":\"<optional edit_version>\"} to get upload_id and chunk_max_bytes (default 16 MiB, max 1 GiB per file); (2) stream raw chunks via PUT /agent/v1/write/uploads/<upload_id>?offset=<bytes> with Content-Type: application/octet-stream (if interrupted or on HTTP 409 offset mismatch, check GET /agent/v1/write/uploads/<upload_id> for received_bytes and resume from there); (3) call POST /agent/v1/write/uploads/<upload_id>/commit (optional {\"expected_sha256\":\"<64-hex>\"}) to commit atomically and return the whole-file SHA-256 digest. For verification, supply the source file’s expected_sha256 at creation or commit. A mismatch aborts the session with HTTP 422. Use DELETE /agent/v1/write/uploads/<upload_id> to abort. Write files only at my explicit request.");
      lines.push("- POST /agent/v1/mkdir accepts {\"root\":\"alias\",\"path\":\"relative folder\"}. Create folders only at my explicit request.");
    }
    if (caps.exec) {
      lines.push(`- POST /agent/v1/exec runs a command inside an authorized project subfolder (never a bare drive or filesystem root). If I did not name a specific folder and the authorized aliases are drive/system roots listed in exec_cwd_required_roots (e.g., drive-c or root), do NOT pass an empty cwd ("")—first pick a concrete subfolder via GET /agent/v1/locations/desktop or GET /agent/v1/list and pass that in cwd. Prefer {"root":"alias","cwd":"relative project folder","mode":"direct","program":"git","args":["status"],"reason":"brief intent"}. In direct mode, "program" accepts only a bare executable name (no /, \\, or : path separators); for path-qualified executables, shell pipelines, or scripts, set mode to ${shellModesHint} and pass "command" instead of program/args. Optional "timeout_sec" sets the per-job timeout (default 60s, max 1200s). Commands run inside a ${osDisplayName} write-restricted sandbox by default, which suits ordinary single-process commands; multi-process runtimes that spawn external drivers/subprocesses (such as Playwright, Puppeteer, or Electron) or tasks needing writes outside the workspace may fail with access denied inside the sandbox—do not retry them repeatedly in sandbox mode; pass "unsandboxed":true to request approval for unsandboxed execution instead. Fast auto-allowed commands return HTTP 200 directly; long-running or approval-required jobs return HTTP 202 with job_id, status ("running" or "awaiting_approval"), retry_after_ms, poll_url ("/agent/v1/exec/<job_id>?wait_ms=20000"), and next_action ("poll_until_terminal"). You can optionally pass "wait_for_approval":true (with optional "wait_ms":20000, max 25000ms) to wait inline for approval and execution in one call; resubmitting an identical still-pending command for the same token automatically reuses the existing job_id and approval request without creating a duplicate prompt. Whenever status is "awaiting_approval" or "running", do NOT end your turn or wait for me to reply in chat (if using a helper wrapper script, combine submit + poll_url polling into one blocking step)—the approval prompt is delivered automatically to the target host or my paired remote approval console (180s timeout). Immediately keep polling poll_url (GET /agent/v1/exec/<job_id>?wait_ms=20000) until status reaches a terminal state ("completed", "failed", "timed_out", "cancelled", "denied", or "expired"). The endpoint returns immediately once I approve/deny or the job finishes. If status becomes "expired" or "denied", report it clearly instead of retrying automatically. Cap polling at 12 consecutive calls for "awaiting_approval" and 64 consecutive calls for "running"; if still unfinished, report the job_id and current status and ask whether to cancel via POST /agent/v1/exec/<job_id>/cancel.`);
    }
    if (caps.agent_tasks) {
      const role = caps.agent_task_role ?? "full_collab";
      if (role === "assistant_only") {
        lines.push("- This token's collaboration role is assistant_only (project assistant). It can read collaboration tasks within its authorized non-network local read roots and post non-veto advice/comments. Dispatching new tasks (POST /agent/v1/agent-tasks), approving/rejecting plans, accepting/requesting revisions, requeuing, reading/acking pending results (pending-results/result-ack), and cancelling tasks are blocked by policy (HTTP 403); final decisions stay with me.");
        lines.push("- Use GET /agent/v1/agent-tasks, GET /agent/v1/agent-tasks/spaces (includes each space's effective_policy, disable_auto_cli, guardrails, and default bounds), and GET /agent/v1/agent-tasks/<task_id>/result to inspect progress and independently collected Git diffs. For low-token monitoring, prefer GET /agent/v1/agent-tasks/feed?since_seq=<cursor>&decisions_only=1 (or &needs_attention=1; add &wait_ms=20000 during active chat) and exit silently when has_updates is false.");
        lines.push("- To share recommendations without mutating task status, call POST /agent/v1/agent-tasks/<task_id>/reply with action \"advise\" (stance \"support\"|\"caution\"|\"concern\", a concise complete conclusion and rationale in message, and optional referenced_guardrails) or \"comment\". Minimal JSON examples: {\"action\":\"advise\",\"stance\":\"caution\",\"message\":\"summary\"}, {\"action\":\"comment\",\"message\":\"note\"}.");
      } else {
        lines.push("- GET /agent/v1/agent-tasks/capabilities returns whether local auto-dispatch is enabled, the default worker, authorized available managed CLI IDs (available_workers: \"claude\", \"codex\", \"antigravity\"), and registered local MCP client kinds active in the last 30 minutes or with a task in progress for that kind (connected_mcp_workers: e.g., \"cursor\", \"workbuddy\", \"codebuddy\", \"dsh\", \"omp\", \"opencode\"). Check this before targeting a specific local Agent instead of guessing.");
        lines.push("- POST /agent/v1/agent-tasks dispatches a structured async task to a local desktop Agent (Claude, Codex, Antigravity, Cursor, WorkBuddy, CodeBuddy, DeepSeek Harness, etc.) connected via local MCP (requires at least one authorized non-network local directory with both read and write permissions, otherwise HTTP 403 token_missing_writable_root is returned). Minimal JSON example: {\"title\":\"...\",\"goal\":\"...\",\"root\":\"...\",\"acceptance_criteria\":[\"...\"],\"out_of_scope\":[\"...\"],\"idempotency_key\":\"...\"}; HTTP 400 validation errors include sanitized field_errors and hint. Required fields: title, goal, root, acceptance_criteria (1-12 items), out_of_scope (1-8 items), idempotency_key. Optional: cwd (project subfolder; omit or pass \"\" for the authorized root itself, while drive/system roots require a concrete subfolder), target_worker (alias: target_agent; pin a managed CLI such as \"claude\", \"codex\", \"antigravity\" or a local MCP client such as \"cursor\", \"workbuddy\", \"codebuddy\", \"dsh\" (alias \"deepseek-harness\"), \"omp\", \"opencode\", \"windsurf\", \"cline\"; strictly enforced against wrong claims and never silently reassigned if unavailable), scope_paths, context_refs (relative local file paths—pass paths rather than remembered code), instructions, require_plan_review (default true; set false only for small single-file edits with <= 3 acceptance criteria, and keep true for cross-module work or tasks with out_of_scope risk), space, depends_on (upstream task IDs), parent_task_id (subtasks are strictly capped to the parent's space, directory, scope_paths, out_of_scope, plan-review gate, and quotas; max depth 3, max 4 active subtasks per parent). Returns HTTP 202 with task_id; long-poll a single task via GET /agent/v1/agent-tasks/<task_id>?wait_ms=20000&since_event=<seq>.");
        lines.push("- Use GET /agent/v1/agent-tasks (optional query: space_id, status, direction, needs_attention=1) and GET /agent/v1/agent-tasks/spaces (includes each space's effective_policy [inbox_mode, workspace_mode, default_worker, acceptance_mode (\"user\"|\"muse\"|\"auto_when_clean\"), force_plan_review, disable_auto_cli] plus guardrails and default bounds for alignment checks) to inspect all tasks and spaces. For scheduled checks or low-token assistant monitoring, prefer the lightweight cursor feed GET /agent/v1/agent-tasks/feed?since_seq=<cursor>&decisions_only=1 (or &needs_attention=1; add &wait_ms=20000 during active chat). Exit silently when has_updates is false; if next_since_seq is returned for pagination, resume with it until omitted, then persist the global cursor (resync if cursor_reset is true).");
        lines.push(
          role === "dispatch_only" || caps.require_task_approval
            ? "- Human-confirmation lock is enabled for this token (dispatch_only or require_task_approval). POST /agent/v1/agent-tasks/<task_id>/reply supports \"answer\" (optional 0-based selected_option_index), \"comment\", \"advise\" (stance \"support\"|\"caution\"|\"concern\", a concise complete conclusion and rationale in message, and optional referenced_guardrails), and \"requeue\". Common fields: action, message, selected_option_index, stance, referenced_guardrails (optional suggested_options and expected_review_seq are also accepted). Minimal JSON examples: {\"action\":\"answer\",\"message\":\"answer\",\"selected_option_index\":0}, {\"action\":\"comment\",\"message\":\"note\"}, {\"action\":\"advise\",\"stance\":\"caution\",\"message\":\"summary\"}, {\"action\":\"requeue\"}. Plan approvals (approve_plan/reject_plan) and final review decisions (accept/request_revision) are blocked by policy (HTTP 403)—post \"advise\" and let me confirm on desktop or remote approval. Review deliverables via GET /agent/v1/agent-tasks/<task_id>/result using MuseLink's independently collected Git diff as truth."
            : "- POST /agent/v1/agent-tasks/<task_id>/reply supports \"approve_plan\", \"reject_plan\", \"answer\" (optionally passing 0-based selected_option_index for multiple-choice clarifications), \"accept\", \"request_revision\", plus \"comment\" (mid-run steering without changing status), \"advise\" (structured assistant recommendation with stance \"support\"|\"caution\"|\"concern\", a concise complete conclusion and rationale in message, and optional referenced_guardrails; voice without veto—never mutates task status so the final decision stays with me), and \"requeue\" (release a stalled or rate-limited worker while preserving its isolated worktree for another Agent). Common body fields: action, optional message, failed_criteria, selected_option_index, stance, and referenced_guardrails (optional suggested_options and expected_review_seq are also accepted). Minimal JSON examples: {\"action\":\"approve_plan\"}, {\"action\":\"reject_plan\",\"message\":\"reason\"}, {\"action\":\"answer\",\"message\":\"answer\"}, {\"action\":\"accept\"}, {\"action\":\"request_revision\",\"message\":\"feedback\",\"failed_criteria\":[\"item\"]}, {\"action\":\"comment\",\"message\":\"note\"}, {\"action\":\"advise\",\"stance\":\"caution\",\"message\":\"summary\"}, and {\"action\":\"requeue\"}. To review a Muse → Agent task in awaiting_review, use GET /agent/v1/agent-tasks/<task_id>/result; worker identity is self-reported and unverified, so rely on MuseLink's independently collected Git diff as the source of truth. Once the result and Git diff satisfy acceptance criteria, the space's acceptance_mode is not \"user\" (desktop-only review), and I have not asked to hold it for manual review, call {\"action\":\"accept\"} to close the task.",
        );
        lines.push("- Completed results produced by auto_when_clean acceptance or desktop manual acceptance remain recoverable across restarts until acknowledged. Read them via GET /agent/v1/agent-tasks/pending-results (or feed items with pending_result_ack: true and result_summary), then call idempotent POST /agent/v1/agent-tasks/<task_id>/result-ack ({\"note\":\"optional note\"}) to mark them received.");
      }
      lines.push("- When a reverse handoff arrives (direction \"agent_to_muse\", status \"awaiting_muse_ack\": a deliverable or request a local Agent sent you after my approval), read its body directly from this API. It is in the summary field of each item from GET /agent/v1/agent-tasks (truncated when long, with summary_truncated set to true), in result_summary on each feed item, and in full in the summary field of GET /agent/v1/agent-tasks/<task_id>. Attached files are listed in handoff_files; read them with GET /agent/v1/agent-tasks/<task_id>/handoff?path=<rel>. There is no need to open the approval console. After reading the body and files, confirm receipt with POST /agent/v1/agent-tasks/<task_id>/ack ({\"note\":\"optional note\"}), then act on what the body asks. The ack response also returns the full body and file list. Worker identity is self-reported by the local client and unverified.");
      lines.push("- When you finish the work in a reverse handoff (or find you cannot continue), return the result to the local Agent with POST /agent/v1/agent-tasks/<task_id>/muse-result ({\"summary\":\"result summary\",\"outcome\":\"completed\"}, or \"failed\" if you could not finish). The summary can be up to 16 KiB and can be submitted once (resending the same content is fine). Sending it before ack also acknowledges the handoff. If you need to hand over files, write them with /agent/v1/write only when I have asked you to, and say where they are in the summary. If the handoff is only for your information and there is nothing to return, ack alone is enough.");
    }
    return `${introduction}
Use a security card to collect the dedicated agent-token. Send Authorization: Bearer <token> on each request. Store it separately and use it only for requests to ${origin}/agent/v1/. Show only the results in the conversation.${serveHint}

The API returns JSON. Send Content-Type: application/json for POST requests and URL-encode GET query parameters. Use the authorized alias as root and the relative path within it as path.
${lines.join("\n")}

Once setup is complete, first call POST /agent/v1/client/identity to sync your current name, then verify the connector once. ${trialInstruction} If a request fails, report the endpoint, HTTP status, and actual error.`;
  }

  const noteLine = trimmedNote ? `\n此令牌 Muse 备注（仅供参考）：${trimmedNote}` : "";
  const namingConflictRule = trimmedNote
    ? `若同名连接器已存在且正在使用另一枚令牌（或指向其他地址），请不要直接覆盖原有凭证，先向我确认是否保留原连接器，并使用备注作为后缀新建独立连接器（例如「Muse 本机文件 - ${deviceName}（${trimmedNote}）」）。仅在确定是更新同一枚令牌时才覆盖现有连接器。`
    : `若同名连接器已存在且正在使用另一枚令牌（或指向其他地址），请不要直接覆盖原有凭证，先询问我是替换旧令牌还是另选不同名称新建独立连接器。`;
  const serveHint = tailnetOnly
    ? `\n当前地址为 Tailscale Serve 内网模式（仅同 Tailnet 内设备可达）。若首次接入或后续调用出现超时、不可达，或连接被远端无响应断开（如 RemoteDisconnected / Empty reply），请按顺序排查：① 若你运行在带 HTTP 代理的沙箱或云端环境中，访问 .ts.net 地址可能需要走该环境为 Tailnet 预留的代理路由或端口，而非默认外网出口（误走默认出口常表现为连接无响应断开，极易误判为设备离线或应用未运行，请先检查代理路由再判断设备状态）；② 确认你所在环境与本机在同一 Tailnet 且已开启 MagicDNS 与 HTTPS Certificates；③ 若确实不在同一 Tailnet，再提醒我临时切换到公网模式（Tailscale Funnel）完成校验后切回 Tailscale Serve。`
    : "";
  const introduction = deviceName
    ? `请为设备「${deviceName}」配置名为「Muse 本机文件 - ${deviceName}」的 Custom Connector。HTTPS 地址为 ${origin}，接口前缀为 /agent/v1。${noteLine}
创建或改名前请向我确认设备名称。${namingConflictRule}
此连接器只对应设备「${deviceName}」。若我没有指定设备，或名称有歧义，请先问我要用哪台。点名这台设备时，只使用此连接器。若设备不可用，请报告情况，不要自动换到其他设备。下方的接入试用请使用此连接器。`
    : `请配置一个名为「Muse 本机文件」的 Custom Connector。HTTPS 地址为 ${origin}，接口前缀为 /agent/v1。${noteLine}`;
  const lines: string[] = [
    "- GET /agent/v1/roots 返回 roots.search、roots.read、roots.write（以及 exec 是否可用），并附带 exec_cwd_required_roots（磁盘或系统根别名，执行命令时不可传空 cwd）、network_roots（SMB/UNC 网络目录，仅支持文件读写与按需搜索、不支持 exec）、只读 write_capabilities 摘要（内联写入上限及分块 raw 二进制流式上传能力与上限）、exec_capabilities 摘要（默认/最大超时、输出上限与写受限模式，不暴露本机路径）及 search_index_status（事前查看索引状态，避免触发 HTTP 409）。",
    "- GET /agent/v1/connection 返回只读连接姿态（provider、exposure 为 \"tailnet\" 或 \"public\"、https_port、tailscale_cli_ready、cloudflare_configured，以及 remote_approval 启用与 PIN 配置状态），绝不返回域名或凭据。",
    "- POST /agent/v1/connection/switch-request 接收 {\"provider\":\"tailscale_serve\"|\"tailscale_funnel\"|\"cloudflare_named\",\"https_port\":443,\"reason\":\"简要原因\"}。绝不静默切换：返回 HTTP 202 并在本机弹出专用确认窗（我本机点确认后约 500ms 再执行切换；同域名下可通过 GET /agent/v1/connection/switch-request/<request_id> 查询状态）。若返回 HTTP 409 cloudflare_not_configured，切勿索要 Cloudflare 凭据或 Token，请分步引导我在本机 MuseLink「连接」页通过命名隧道向导完成配置。",
    "- GET /agent/v1/logs?kind=all&limit=30&errors_only=0 返回受控隔离的排障诊断日志：仅包含此令牌自身的访问审计与脱敏后的连接/隧道/索引/健康事件（单次上限 50 条、≤ 32 KiB，不含其他令牌、/approval 审批记录或原始日志文件）。",
    "- POST /agent/v1/client/identity 接收 {\"name\":\"你的当前名称\"}。首次接入验证时请先调用一次此接口，把你当前的 Muse 名字同步给 MuseLink 便于识别；之后若我在对话中为你改了名字，请先询问我是否同步更新到 MuseLink，得到我明确同意后再调用此接口同步（未经同意切勿擅自改名）。",
  ];
  if (caps.read || caps.search) {
    lines.push("- GET /agent/v1/locations/desktop 返回 root、path 和本机桌面的 absolute_path。需要定位桌面时使用，桌面须在授权范围内。");
  }
  if (caps.search) {
    lines.push("- POST /agent/v1/search 接收 {\"name\":\"文件名的一部分\",\"limit\":30}。可选 root、extensions、modified_since_ms、modified_before_ms 和 cursor。知道磁盘或根目录别名时优先传对应的 root。返回 hits、complete、scanning、backend、scopes 及可选 next_cursor、retry_after_ms。命中含 root、path、kind、size、modified_ms。若 scanning 为 true，按 retry_after_ms 等待后再查，先告知当前有哪些结果及未完成的范围。扫描未结束或 complete 为 false 时，标明覆盖还不完整。分页时把 next_cursor 作为下一次的 cursor，其余查询参数保持一致。");
    lines.push("- 若搜索返回 HTTP 409 且 error 为 search_index_cleared，告诉用户在桌面连接器的「设置 → 数据」中点「重新建立索引」。等待用户操作后再搜索。");
  }
  if (caps.read) {
    lines.push("- GET /agent/v1/list?root=<目录别名>&path=<相对目录> 列出目录。列根目录时 path 填空字符串。");
    if (caps.write) {
      lines.push("- 整文件 JSON 读取与写入均返回 edit_version。编辑已有文件时请在写入 JSON 传入 if_version；收到 HTTP 412 时先重读再合并。");
    }
    lines.push("- GET /agent/v1/read?root=<目录别名>&path=<相对文件> 返回 encoding（text 或 base64）和 content，整文件 JSON 读取上限为 10 MiB。读取图片或二进制文件时优先加 &raw=1 直接获取原始字节流（无 Base64 膨胀，元信息在 Content-Type、ETag 与 X-File-* 响应头中）。文件超过 4 MiB 或收到 HTTP 413 时，使用 &offset=<字节偏移>&limit=<分片字节数> 分片读取（优先 &raw=1&limit=4194304；若需 JSON 则用 &limit=2097152，JSON 单片上限 4 MiB）。后续分片携带 &if_match=<etag> 防止读取中途文件变更；若单个分片传输中断，只需重试该分片。");
  }
  if (caps.write) {
    lines.push("- POST /agent/v1/write 接收 {\"root\":\"目录别名\",\"path\":\"相对文件\",\"content\":\"文件内容\",\"encoding\":\"text\"}（encoding 也可为 base64），单次内联写入上限为 10 MiB。写入超过 10 MiB 的大文件或二进制安装包时，优先走无 Base64 膨胀的分块 raw 流式上传会话：(1) POST /agent/v1/write/uploads 传入 {\"root\":\"目录别名\",\"path\":\"相对文件\",\"total_bytes\":<字节数>,\"expected_sha256\":\"<可选64位hex>\",\"if_version\":\"<可选edit_version>\"} 获取 upload_id 与 chunk_max_bytes（默认单块上限 16 MiB、单文件上限 1 GiB）；(2) 以 Content-Type: application/octet-stream 调用 PUT /agent/v1/write/uploads/<upload_id>?offset=<已传字节偏移> 顺序流式上传原始二进制块（若中途断流或收到 HTTP 409 offset mismatch，调用 GET /agent/v1/write/uploads/<upload_id> 查询已落盘 received_bytes 后从该偏移续传）；(3) 传完后调用 POST /agent/v1/write/uploads/<upload_id>/commit（可补传 {\"expected_sha256\":\"<64位hex>\"}）原子落盘并返回整文件 SHA-256。需要校验时，请在创建或提交时提供源文件的 expected_sha256，不匹配将返回 HTTP 422 并中止会话。取消用 DELETE /agent/v1/write/uploads/<upload_id>。写入仅按我的明确请求执行。");
    lines.push("- POST /agent/v1/mkdir 接收 {\"root\":\"目录别名\",\"path\":\"相对目录\"}，仅按我的明确请求建目录。");
  }
  if (caps.exec) {
    lines.push(`- POST /agent/v1/exec 在已授权的具体项目子目录内执行命令（不可直接传磁盘或系统根目录）。若我未指定具体目录而可用别名仅为 exec_cwd_required_roots 中的磁盘或系统根（如 drive-c、root），切勿传空 cwd（""），请先通过 GET /agent/v1/locations/desktop 或 GET /agent/v1/list 选定一个具体子文件夹再填入 cwd。优先使用直调模式：{"root":"目录别名","cwd":"项目相对路径","mode":"direct","program":"git","args":["status"],"reason":"简要意图"}。直调模式的 program 仅接受裸程序名（不可含 /、\\、: 等路径符号）；若需调用带路径的可执行文件、管道或脚本，请把 mode 设为 ${shellModesHint} 并传 "command"。可通过可选字段 "timeout_sec" 设置单次作业超时（默认 60 秒，最高 1200 秒）。命令默认运行在 ${osDisplayName} 写受限沙箱中，适合常规单进程命令；若需运行会拉起外部驱动/子进程的多进程工具（如 Playwright、Puppeteer、Electron 等）或需写入工作区外目录，沙箱可能返回权限拒绝，请勿在沙箱中反复重试，直接传 "unsandboxed":true 申请人工确认后以非沙箱模式执行。快速且免审批的命令会直接返回 HTTP 200 与完整输出；耗时或需人工审批的任务返回 HTTP 202（含 job_id、status 为 "running" 或 "awaiting_approval"、retry_after_ms，以及 poll_url="/agent/v1/exec/<job_id>?wait_ms=20000" 与 next_action="poll_until_terminal"）。若希望在一次请求里直接等待审批与执行结果，可附带可选字段 "wait_for_approval":true（可配合 "wait_ms":20000，最高 25000ms）；同一令牌在审批尚未过期时重复提交完全相同的命令也会自动复用原 job_id 与审批请求，不会重复弹窗。只要返回 HTTP 202 且状态为 "awaiting_approval" 或 "running"，切勿结束本轮或停下来等我在聊天里回复（若使用本地封装脚本，请把提交与轮询 poll_url 合并为同一步阻塞调用）——审批请求会自动推送至本机弹窗或我已配对的远程审批控制台（统一 180 秒 / 3 分钟有效），请直接持续轮询 poll_url（GET /agent/v1/exec/<job_id>?wait_ms=20000）直到进入终态（"completed"、"failed"、"timed_out"、"cancelled"、"denied"、"expired"）；我一旦点允许/拒绝或任务结束，该接口会立刻返回，无需我回聊天报备。若状态变为 "expired"（审批超时）或 "denied"（已拒绝），请直接告知我，不要自动重试。轮询请设上限："awaiting_approval" 最多连续 12 次，"running" 最多连续 64 次；达到上限仍未结束时，汇报 job_id 与当前状态，并询问是否通过 POST /agent/v1/exec/<job_id>/cancel 中止。`);
  }
  if (caps.agent_tasks) {
    const role = caps.agent_task_role ?? "full_collab";
    if (role === "assistant_only") {
      lines.push("- 此令牌的协作角色为 assistant_only（项目助理专用）。可在已授权本地读取目录范围内只读查看协作任务并发出非否决建议（advise/comment）；派发新任务（POST /agent/v1/agent-tasks）、批准/打回方案、验收通过/打回返工、换人（requeue）、读取/签收待签收结果（pending-results/result-ack）及取消任务均被策略拦截（HTTP 403），最终拍板由我亲自确认。");
      lines.push("- 查看任务与空间条款、策略请使用 GET /agent/v1/agent-tasks 与 GET /agent/v1/agent-tasks/spaces（含 effective_policy、disable_auto_cli、guardrails 与默认边界），复核结果与独立 Git 差集请使用 GET /agent/v1/agent-tasks/<task_id>/result。低 Token 跟进优先调用 GET /agent/v1/agent-tasks/feed?since_seq=<cursor>&decisions_only=1（或 &needs_attention=1，活跃对话期可加 &wait_ms=20000）：若 has_updates 为 false 直接静默结束。");
      lines.push("- 需要发表意见时，调用 POST /agent/v1/agent-tasks/<task_id>/reply 的 action \"advise\"（stance 取 \"support\"|\"caution\"|\"concern\"，在 message 中直接输出精炼、完整的评审结论与依据，可选 referenced_guardrails）或 \"comment\"，在不改动任务主状态的前提下向我提供结构化建议。最小 JSON 示例：{\"action\":\"advise\",\"stance\":\"caution\",\"message\":\"评审结论\"}、{\"action\":\"comment\",\"message\":\"补充说明\"}。");
    } else {
      lines.push("- GET /agent/v1/agent-tasks/capabilities 返回本机自动派单开关、默认工具、当前已获准且可用的托管 CLI 工具 ID（available_workers：\"claude\" / \"codex\" / \"antigravity\"）以及最近 30 分钟内活跃或仍有同类任务进行中的已登记本机 MCP 客户端类型（connected_mcp_workers，如 \"cursor\"、\"workbuddy\"、\"codebuddy\"、\"dsh\"、\"omp\"、\"opencode\"）。需要指定具体本机 Agent 执行时，先查询此接口，不要盲猜本机已安装的工具。");
      lines.push("- POST /agent/v1/agent-tasks 向已接入本机 MCP 的桌面 Agent（Claude、Codex、Antigravity、Cursor、WorkBuddy、CodeBuddy、DeepSeek Harness 等）派发结构化异步任务（令牌须至少具备一个同时拥有读写权限的本地目录，否则返回 HTTP 403 token_missing_writable_root）。最简 JSON 示例：{\"title\":\"...\",\"goal\":\"...\",\"root\":\"...\",\"acceptance_criteria\":[\"...\"],\"out_of_scope\":[\"...\"],\"idempotency_key\":\"...\"}；HTTP 400 参数错误会返回脱敏的 field_errors 与 hint。必填字段：title、goal、root、acceptance_criteria（1–12 条）、out_of_scope（1–8 条）、idempotency_key；可选字段：cwd（项目子目录；省略或传 \"\" 表示授权根目录本身，磁盘/系统根需填具体子目录）、target_worker（支持别名 target_agent；可指定托管 CLI 如 \"claude\" / \"codex\" / \"antigravity\"，也可指定已接入本机 MCP 的客户端如 \"cursor\" / \"workbuddy\" / \"codebuddy\" / \"dsh\"（别名 \"deepseek-harness\"） / \"omp\" / \"opencode\" / \"windsurf\" / \"cline\"；指定后严格匹配防止其他工具误抢，目标不可用时不会静默改派）、scope_paths、context_refs（只传本机相对文件路径，不要凭记忆贴旧代码）、instructions、require_plan_review（默认 true；仅限单文件小改且验收标准不超过 3 条时可显式传 false，跨模块或带 out_of_scope 风险的任务必须保持 true）、space、depends_on（前置任务 ID 列表）、parent_task_id（拆分子任务时强制受父任务空间、目录、scope_paths、out_of_scope、方案审批门控与配额上限约束，最大嵌套深度 3 层、单父任务最多 4 个活跃子任务）。返回 HTTP 202 与 task_id，单任务长轮询使用 GET /agent/v1/agent-tasks/<task_id>?wait_ms=20000&since_event=<seq>。");
      lines.push("- 查看全部协作任务与空间请使用 GET /agent/v1/agent-tasks（可选参数：space_id、status、direction、needs_attention=1）与 GET /agent/v1/agent-tasks/spaces（返回各空间的 effective_policy[inbox_mode、workspace_mode、default_worker、acceptance_mode(user|muse|auto_when_clean)、force_plan_review、disable_auto_cli] 以及 guardrails 对齐条款与默认边界用于对账）。定时巡检或低 Token 助理跟进优先调用轻量游标动态接口 GET /agent/v1/agent-tasks/feed?since_seq=<cursor>&decisions_only=1（或 &needs_attention=1，活跃对话期可加 &wait_ms=20000 长轮询）：若 has_updates 为 false 直接静默结束不打扰我；若分页返回 next_since_seq 请先用它续读，直至该字段消失后再保存全局 cursor（若返回 cursor_reset 为 true 请按最新列表重新同步）。");
      lines.push(
        role === "dispatch_only" || caps.require_task_approval
          ? "- 此令牌已开启人工确认锁（dispatch_only 或 require_task_approval）。POST /agent/v1/agent-tasks/<task_id>/reply 支持 answer（选择题澄清可传 0 基索引 selected_option_index）、comment、advise（stance 取 \"support\"|\"caution\"|\"concern\"，在 message 中直接输出精炼、完整的评审结论与依据，可选 referenced_guardrails）和 requeue。常用字段：action、message、selected_option_index、stance、referenced_guardrails（亦接受可选 suggested_options 与 expected_review_seq）。最小 JSON 示例：{\"action\":\"answer\",\"message\":\"回答\",\"selected_option_index\":0}、{\"action\":\"comment\",\"message\":\"补充说明\"}、{\"action\":\"advise\",\"stance\":\"caution\",\"message\":\"评审结论\"}、{\"action\":\"requeue\"}。方案审批（approve_plan/reject_plan）与最终验收（accept/request_revision）由策略锁定为仅人工拍板（HTTP 403），请通过 advise 附上意见并提醒我在桌面端或远程审批台确认。复核结果请调用 GET /agent/v1/agent-tasks/<task_id>/result 并以 MuseLink 独立采集的 Git 差集为准。"
          : "- POST /agent/v1/agent-tasks/<task_id>/reply 除支持 approve_plan、reject_plan、answer（选择题澄清可传 0 基索引 selected_option_index）、accept、request_revision 外，还支持 comment（对进行中任务追加补充说明而不改主状态）、advise（提交结构化助理意见：stance 取 \"support\"|\"caution\"|\"concern\"，在 message 中直接输出精炼、完整的评审结论与依据，可选 referenced_guardrails；只建言不改状态，最终决策权归我）和 requeue（在原 Agent 断联或触达限额时释放认领，保留独立副本供下一个 Agent 接手）。请求体常用字段：action，以及可选的 message、failed_criteria、selected_option_index、stance、referenced_guardrails（亦接受可选 suggested_options 与 expected_review_seq）。各动作最小 JSON 示例：{\"action\":\"approve_plan\"}、{\"action\":\"reject_plan\",\"message\":\"原因\"}、{\"action\":\"answer\",\"message\":\"回答\"}、{\"action\":\"accept\"}、{\"action\":\"request_revision\",\"message\":\"修改意见\",\"failed_criteria\":[\"未满足项\"]}、{\"action\":\"comment\",\"message\":\"补充说明\"}、{\"action\":\"advise\",\"stance\":\"caution\",\"message\":\"评审结论\"}、{\"action\":\"requeue\"}。Muse → Agent 任务进入 awaiting_review 后，请通过 GET /agent/v1/agent-tasks/<task_id>/result 复核结果；worker 身份由本机客户端自报且未验证，复核请以 MuseLink 独立采集的 Git 差集为准。复核确认结果与 Git 差集均满足验收标准、空间 acceptance_mode 不为 \"user\"（仅桌面人工验收）且我未要求留待人工复核时，请顺手调用 {\"action\":\"accept\"} 结单。",
      );
      lines.push("- 由干净自动验收（auto_when_clean）或桌面人工验收完成的未签收结果在重启后仍会保留。请通过 GET /agent/v1/agent-tasks/pending-results（或 feed 中带 pending_result_ack: true 与 result_summary 的条目）读取未读结果，并调用幂等接口 POST /agent/v1/agent-tasks/<task_id>/result-ack（{\"note\":\"可选备注\"}）记录已签收。");
    }
    lines.push("- 收到反向交接（direction 为 agent_to_muse、状态为 awaiting_muse_ack，即本机 Agent 经我批准后发给你的交付或请求）时，正文可以直接通过本 API 读取：GET /agent/v1/agent-tasks 列表每项的 summary（较长时会截断并标记 summary_truncated 为 true）、feed 每项的 result_summary，以及 GET /agent/v1/agent-tasks/<task_id> 的 summary（完整正文）；附带文件列在 handoff_files 中，用 GET /agent/v1/agent-tasks/<task_id>/handoff?path=<相对路径> 读取，无需到审批台查看。读完正文和附件后调用 POST /agent/v1/agent-tasks/<task_id>/ack（{\"note\":\"签收备注\"}）签收，再按正文内容开始处理；ack 的返回同样包含完整正文与附件清单。worker 身份由本机客户端自报，未经验证。");
    lines.push("- 反向交接的工作完成后（或确认无法继续时），请调用 POST /agent/v1/agent-tasks/<task_id>/muse-result（{\"summary\":\"结果摘要\",\"outcome\":\"completed\"}，未能完成时用 \"failed\"）把结果交回本机 Agent。summary 最多 16 KiB，只能提交一次（重复发送相同内容没有问题）；在 ack 之前提交会同时完成签收。需要通过文件交付时，仅在我明确要求写入的情况下用 /agent/v1/write 保存，并在 summary 中写明位置。如果交接只是告知、没有需要交回的结果，只 ack 即可。");
  }
  return `${introduction}
请用安全卡片收集此连接专用的 agent-token，每次请求发送 Authorization: Bearer <令牌>。使用独立的凭证项，只在请求 ${origin}/agent/v1/ 下的接口时使用。对话中只显示调用结果。${serveHint}

接口返回 JSON。POST 请求发送 Content-Type: application/json。GET 查询参数需做 URL 编码。各路径使用授权别名 root 与该别名内的相对路径 path。
${lines.join("\n")}

接入后请先调用 POST /agent/v1/client/identity 同步你当前的名称，再验证一次。${trialInstruction} 若调用失败，请报告实际接口、HTTP 状态码和错误。`;
}
