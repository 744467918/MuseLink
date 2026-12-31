# 변경 로그

[简体中文](CHANGELOG.md) · [English](CHANGELOG.en.md) · [日本語](CHANGELOG.ja.md) · [한국어](CHANGELOG.ko.md) · [README로 돌아가기](README.ko.md)

이 변경 로그는 MuseLink의 기능 업데이트, 보안 강화 및 버그 수정을 기록하며, 저장소 푸시 및 릴리스와 함께 동기화됩니다.

## [Unreleased]

## [v0.8.0] - 2026-12-31

### 추가됨
- **대용량 파일 청크 `raw` 바이너리 스트리밍 업로드, 이어받기, 선택적 SHA-256 검증 및 원자적 저장 추가** ([#85](https://github.com/Aenvo/MuseLink/issues/85)): 읽기 측 `raw=1`과 대칭되도록 `/agent/v1`에서 `/agent/v1/write/uploads` 청크 바이너리 업로드 세션을 지원합니다(기본 청크당 `16 MiB`·파일당 `1 GiB`). `application/octet-stream` 원시 바이트 스트리밍으로 Base64 팽창과 전체 메모리 버퍼링을 제거하며, 기록된 `offset` 조회 및 이어받기, 전체 파일 SHA-256을 반환하는 원자적 교체(생성 또는 커밋 시 `expected_sha256`을 제공한 경우에만 비교)를 지원합니다(전송 중단이나 해시 불일치 시 기존 파일을 절대 건드리지 않음).
  - OS 핸들 스테이징 및 수명 주기 회수: `core/handle/{mod,windows,unix}.rs`·`core/raw_uploads.rs`·`core/api.rs`·`service.rs`에서 크로스 플랫폼 `StagedWrite`를 구현(검증된 디렉터리 핸들을 고정해 배타적 임시 파일에 기록하고 원자적 교체 전후 디렉터리·대상 파일 식별자를 재검증하며 `if_version` 조건부 쓰기, Linux `renameat2(RENAME_NOREPLACE)` / macOS `renameatx_np(RENAME_EXCL)` 및 미지원 마운트 검증 폴백 지원). 동시 4개 세션·전체 스테이징 `2 GiB`·30분 유휴 자동 회수로 제한하며 토큰 교체/비활성화/폐기, 디렉터리 쓰기 권한 축소, 연결 일시 중지, 업데이트 대기 또는 종료 시 미확정 임시 파일을 즉시 정리하고 `GET /agent/v1/roots`의 `write_capabilities`와 4개 언어 `agent-setup.ts` 연결 안내를 갱신했습니다.
- **읽기 전용 협업 토큰, 토큰별 수동 승인 잠금 및 이상 항목 중심 작업 상세 레이아웃 추가**: 파일 쓰기 권한 없이 협업만 켠 Muse 토큰은 자동으로 쓰기 권한 없는 「읽기 전용 협업」 모드로 동작(진행 조회와 제안만 허용, 작업 등록·승인·검수·취소 차단)하며, 쓰기 권한이 있는 협업 토큰에서는 정방향 「작업 승인 및 검수」 스위치로 Muse의 직접 계획 승인 및 결과 검수 허용 여부를 제어합니다(새 토큰은 기본 꺼짐으로 데스크톱 또는 페어링된 원격 승인 콘솔의 수동 확인으로 제한하며 기존 토큰 호환성 유지). 작업 스페이스 편집은 깔끔한 3탭 대화 상자로 개편했고, 작업 상세 화면은 라운드 인식 사전 검토 의견 카드와 이상 항목 우선 구조로 정비했습니다.
  - 토큰 역할 및 백엔드 강제: `core/agent_tokens.rs`·`core/access_runtime.rs`·`core/agent_tasks/runtime.rs`·`core/api.rs`에 `AgentTaskRole`(`assistant_only` / `dispatch_only` / `full_collab`, 기존 토큰은 하위 호환으로 `full_collab` 유지)과 `require_task_approval`(전역 바로 받기 모드와 스페이스 자동 검수 모두 토큰 단위로 강화)을 추가하고, 백엔드 생성·수정 시 `assistant_only`의 쓰기·명령 권한 및 `comment` 지시 전송 차단과 `dispatch_only`의 확인 잠금 유지를 강제하며, 토큰 하향 시 진행 중 작업을 소급 강화(자동 검수 시 현재 토큰 상태 재검증)하고 하위 작업에 확인 잠금을 상속하며, 비-Worker `comment`/`advise`가 실행·대기 시간 초과를 연장하지 않도록 막고 `/agent/v1/roots`에 `agent_task_role` 노출 및 `/agent/v1/agent-tasks*` HTTP 403 차단을 적용했습니다. `agent-setup.ts`의 4개 언어 연결 안내도 역할과 확인 잠금별로 맞춤 생성합니다.
  - 데스크톱 거버넌스 UI: `agent-connection.tsx`의 2×3 권한 그리드에 연동형 「작업 승인 및 검수」 스위치를 통합(초기 설정과 연결 화면에서 새로 만드는 쓰기 가능 토큰은 기본 꺼짐이며 쓰기·협업 권한을 다시 켜도 별도로 켜기 전까지 꺼짐 유지); `space-edit-dialog.tsx`를 「기본 정보 / 협업 흐름 / 규칙 및 한도」 3탭으로 개편; `task-detail.tsx`·`task-sidebar.tsx`·`diff-viewer.tsx`에서 현재 라운드 사전 검토 의견을 `concern > caution > support` 순으로 집계(재제출 시 이전 라운드 의견 자동 보관, 원클릭 「반려 메모에 채우기」 및 저토큰 「Muse용 복사」 지원)하고 민감/범위 이탈 배지 분리와 이전 재작업 이력을 추가; `approval-dialog.tsx`의 고위험 배지를 시맨틱 `danger` 변형으로 교체했습니다.
- **어시스턴트 협업 최소 루프 완성: 하위 작업 권한 상한, 비거부형 어시스턴트 의견, 구조화 선택지 답변, 관리형 CLI 유계 자동 이어받기**: 하위 작업은 상위 작업의 스페이스·디렉터리·범위·계획 검토 게이트·각종 한도를 엄격히 상속 및 축소하며 데스크톱에서 상·하위 작업 간 양방향 이동을 지원합니다. Muse 어시스턴트는 작업 상태를 변경하지 않고 `advise`로 구조화된 의견과 참조 가드레일을 남길 수 있으며(발언권만 있고 거부권은 없으며 최종 결정은 사용자에게 유지), 명확화 답변 시 선택지 인덱스도 함께 기록합니다. 로컬 관리형 CLI가 승인·명확화·재작업 대기 시점에서 정상 종료된 뒤 사용자가 진행을 승인하면 작업당 최대 10회까지 안전하게 자동 이어받기를 수행하며, 상세 화면에서 최근 수락 시 저장소/참조 변경 알림과 스페이스 가드레일을 확인할 수 있습니다.
  - 하위 작업 권한 상한 및 상·하위 이동: `core/agent_tasks/{model,collaboration,runtime}.rs`에서 `parent_task_id`가 지정된 작업에 동일 스페이스, 하위 디렉터리 제한, `scope_paths` 상속 또는 축소, 상위 `out_of_scope` 병합, `require_plan_review` 약화 금지, 시간 초과/재작업/인계 상한 클램핑, 중첩 깊이 최대 3 및 상위당 활성 하위 작업 최대 4개 제약을 강제하고 `claim_task`에 `SUBTASK PRIVILEGE CAP`를 주입했으며, `task-detail.tsx`에 상위/하위 작업 이동 UI를 추가했습니다.
  - 비거부형 어시스턴트 의견 및 구조화 답변: `model.rs`·`runtime.rs`·`inspection.rs`·`task-detail.tsx`·`task-meta.ts`·`pages/tasks.tsx`에 `POST /agent/v1/agent-tasks/{task_id}/reply`의 `action: "advise"`(요청 필드는 `message`·`stance`·선택 `referenced_guardrails`, 최근 8건 유지, `assistant_advised` 의사결정 이벤트 발행, 상태 비변경, 카드는 「실행 Agent에게 확인 요청」 단일 버튼 제공)와 `action: "answer"`의 `selected_option_index` 검증 및 저장을 추가했습니다.
  - 관리형 CLI 유계 자동 이어받기·데스크톱 가시성·연결 안내: `core/cli_runner.rs`·`runtime.rs`·`service.rs`에 관리형 CLI 세션 전용 `MAX_AUTO_CONTINUES = 10` 자동 이어받기를 구현(`managed_cli_session`이면서 동일 세대 `exit_code == 0` 정상 종료 증거가 있고 `plan_approved`·`plan_rejected`·`clarification_answered`·`revision_requested`·`advice_forwarded`를 받은 경우에만 인계 횟수를 늘리지 않고 재대기열 등록, 비정상 종료/시간 초과/미검증 재시작/에스컬레이션 및 외부 IDE MCP 세션에는 개입하지 않음)했고, `TaskDetailView`에 `last_claim_drift_notices`·`last_claim_stale_context_refs`·스페이스 `guardrails`를 표시하며 4개 언어 `agent-setup.ts`에 `decisions_only`, 스페이스 가드레일, `advise`, `selected_option_index`, `parent_task_id` 안내를 반영했습니다.
- **자동 인계 초안, 참조 변질 감지, 결정론적 토큰 예산 및 스페이스 제약 기반 구축(v0.8.0 2단계)**: 요약 없이 재대기열에 들어가거나 관리형 CLI가 비정상 종료될 때 락 외부에서 Git 변경, 최근 메시지, 계획 요약을 모아 구조화된 인계 초안을 자동 작성하고 이전 Agent 미확인임을 명시합니다. 작업 수락 시 작업 공간 `HEAD` 드리프트와 `context_refs` 내용 변경을 검증하고 누적 이력 필드에 결정론적 상한 예산을 적용하며(핵심 계약과 누적 원장은 절대 잘리지 않으며, 섹션별 온디맨드 조회와 의사결정 전용 피드 필터 지원), 검수 패널에서 「MuseLink 독립 검증」과 「Agent 자체 보고」를 명확히 구분하고 작업 스페이스에 기본 경계와 가드레일(`guardrails`)을 추가했습니다.
  - 자동 초안 및 시작 시 자가 복구: `core/agent_tasks/collaboration.rs`·`core/cli_runner.rs`·`service.rs`에서 `progress_summary`가 없는 `requeue`(시간 초과/실패/재시작 복구 포함) 및 `Planning`/`Running` 상태의 관리형 CLI 비정상 종료 시 락 외부에서 Git 증거, 최근 메시지 3건, `plan.summary`로 `PreviousAttempt`(`auto_drafted: true`)를 자동 작성하고 `claim_task`의 `boundary_notice`와 데스크톱 UI에 미확인 경고를 표시; `store.rs::load_all()` 시작 시 기존 작업에서 `idempotency-index.json` 누락 항목을 자동 복구.
  - 드리프트·변질 검증 및 결정론적 토큰 제어: `runtime.rs`·`git_ops.rs`에서 `claim_task` 락 외부에서 `previous_attempt.head_commit` 및 동일 저장소/상속 상위 작업의 `head_commit`을 비교(`drift_notices`)하고 `core/handle/`을 통해 인가된 일반 파일(2 MiB 이하)의 `spec.context_refs` SHA-256을 검증(민감·보호·리파스·초과 경로는 `spec_hash`를 바꾸지 않고 조용히 건너뛰며 `stale_context_refs` 반환); `McpClaimPayload`의 `upstream_contexts[].summary`(항목당 1.5 KiB/합계 8 KiB), `messages`(최근 8건), `clarifications`(미답변 전체+최근 답변 3건), `previous_result_summary`(2 KiB)에 상한과 잘림 메타데이터 적용; `muselink_get_task`에 선택 `sections` 추가(MCP 도구 총 11개 유지); `/agent/v1/agent-tasks/feed`에 `last_decision_seq` 기반 `decisions_only=true` 필터 추가.
  - 증거 출처 등급 및 스페이스 가드레일: `model.rs`·`mcp_server.rs`·`inspection.rs`·`lib.rs`·`task-detail.tsx`·`pages/tasks.tsx`에서 `VerificationRun` / `ChecklistItem`에 `source` 등급(`self_reported` / `system_verified` / `peer_reviewed`, MCP Worker 제출은 서버에서 `self_reported`로 강제)을 도입하고 검수 화면을 계층 분리; `TaskSpace`에 `default_out_of_scope`, `default_max_handoffs`, `default_max_revisions`, `default_timeout_sec`, `guardrails`(최대 8개·각 120자 이하)를 추가해 `claim_task` 주입, 범위 이탈 검사, `/agent-tasks/spaces` 노출까지 연동(Loop 트리거 UI는 미노출).
- **알람식 예약 자동 승인 및 원격 승인 콘솔 협업 검토 지원**([#68](https://github.com/Aenvo/MuseLink/issues/68), [#74](https://github.com/Aenvo/MuseLink/issues/74), [#77](https://github.com/Aenvo/MuseLink/issues/77), [#80](https://github.com/Aenvo/MuseLink/issues/80)): 데스크톱에서 일회성 또는 반복 시간 제한 자동 승인 규칙을 생성할 수 있으며(Tier 2 샌드박스: 최대 24시간 반복, Tier 3 전체 허용: 단일 창 12시간 이하·예약 합산 24시간 내 12시간 이상 공백·장기 미사용 자동 일시 중지 및 원클릭 재개), 시작 5분 전 조용한 카운트다운 막대를 표시합니다. 원격 승인 콘솔(`/approval`)에서도 예약 조회, PIN 없는 건너뛰기/일시 중지/긴급 중지, 원격에서 개별 일시 중지했고 권한이 변하지 않은 규칙의 재개(전체 허용은 데스크톱 PIN 필수·긴급 중지 및 데스크톱 중지는 PC에서만 재개·로컬 감사 기록 포함), 계획 승인 및 결과 검수를 지원합니다.
  - 서명 및 롤백 방지: `core/scheduled_grants.rs`는 추가 의존성 없는 RFC 2104 HMAC-SHA256과 무작위 생성 키로 일정을 서명하고 단조 개정 앵커를 병행(키는 Windows DPAPI / macOS Keychain / Linux `secret-tool`로 보호 저장, 키링 불가 시 Unix는 `core/token/private.rs` 보호 파일 폴백)하며 결정론적 `exec_scope_fingerprint`에 바인딩해 재시작이나 메모 변경 시 오작동을 방지했습니다(편집 시 일시 중지·건너뛰기·미사용 상태 보존 및 충돌 검증, 창 활성화 전 소비된 회차와 Tier 3 사용 이력을 먼저 영속화해 시계 되돌림 재시작 중복 실행을 차단하고 서머타임 포함 실측 24시간 상한 재검증). 실행 중 창은 메모리에만 존재하며 재시작/일시 중지 중 놓친 창은 소급 적용하지 않습니다.
  - 데스크톱 및 원격 UI: `scheduled-grants-section.tsx`, `scheduled-grant-dialog.tsx`(시작/종료 시각 선택 및 샌드박스 등급 다중 토큰 일괄 생성 지원), `App.tsx` 예고 막대(`expected_start_at_ms` 전달로 오건너뛰기 방지)를 추가하고 실행 중·오프라인 OS 시간대 변경 시에도 로컬 달력 날짜 앵커로 「다음 한 번 건너뛰기」와 다음 실행 시각을 정확히 재계산(날짜 앵커가 없어 시간대·날짜변경선 이동 후 건너뛸 날짜가 불명확한 전체 허용 규칙은 확인 전까지 보수적으로 일시 중지); `remote_approval_api.rs` 및 `remote_approval_assets/*`에 PIN 없는 중지 경로, `POST /api/scheduled-grants/{id}/resume`(원격 개별 일시 중지 `paused_remotely` 상태이고 권한 지문이 변하지 않은 규칙으로 엄격히 제한하며 Tier 3은 데스크톱 PIN 필수·Tier 2는 설정 시 검증 및 로컬 감사 로그 기록 수행; 긴급 중지·PC 중지·권한 변경/유휴 중지 복구 및 생성·편집·삭제는 데스크톱 전용 유지), 다른 시간대에서 조회 시 대상 PC 시간대 안내 및 `POST /api/task-reviews/{id}/decide`(라운드 간 `expected_review_seq` 검증·전 동작 PIN 검증·절대 경로 마스킹·`token_id = None` 준수)를 추가했습니다.
- **통제된 로컬 대기열 알림(Hook) 및 수령 전용 스페이스 지원**([#79](https://github.com/Aenvo/MuseLink/issues/79)): 작업 스페이스를 「외부 수령만 대기(CLI 자동 실행 안 함)」로 설정할 수 있고, 승인된 작업이 대기열에 들어갈 때 마스킹된 메타데이터만 전송하는 기본 꺼짐·데스크톱 전용 대기열 알림(루프백 HTTP Webhook 또는 고정 인수·셸 미사용 로컬 프로그램)을 추가했습니다. 고위험 승인 단계에서는 자동 실행되지 않습니다.
  - 보안 경계: 스페이스 정책에 `disable_auto_cli` 추가. `core/enqueue_hooks.rs`는 `http://127.0.0.1:<port>` / `http://[::1]:<port>` 리터럴만 허용(리다이렉트·프록시 비활성화), 쓰기 허용 폴더 안의 실행 파일(저장·실행 전 이중 차단) 및 네트워크/리파스/셸 실행 파일 거부, `env_clear()`(프록시 환경 변수는 자격 증명 없는 정규화 엔드포인트만 전달) 및 독립 쓰기 보호 버킷(`DynamicWriteProtected.enqueue_hooks`), 전용 슬롯 기반 대기열 제어(테스트 종료나 설정 전환 시 무관한 알림 재발송 방지), 실제 수령 시각 기준 적응형 시간 연장, 최근 실행 기록 내 마스킹된 실패 원인 표시, 전체 프로세스 트리 종료(Windows `ChildJob` / Unix `killpg`), `suspend_for_update` / `shutdown` / 꺼짐 전환 시 즉시 취소·대기를 구현했습니다.
- **Tailscale 읽기 전용 메시 점검, 상태 점검 간격 설정 및 알 수 없는 MCP 클라이언트 선택 공개 추가**([#75](https://github.com/Aenvo/MuseLink/issues/75), [#76](https://github.com/Aenvo/MuseLink/issues/76)): **연결**에 읽기 전용 「읽기 전용 점검」 대화 상자를 추가해 비루프백 주소에 노출된 공유·원격 포트, 같은 Tailnet 기기 수, 상태 알림 및 복사 가능한 강화 명령을 안내합니다(OS 설정 미변경). **설정 → 일반**에 안정 시 상태 점검 간격(`15 / 30 / 60 / 120`초)을 추가했고, 알 수 없는 로컬 MCP 클라이언트는 기본으로 로컬에만 표시하며 **Agent 연결**에서 「Muse에 공개」로 노출할 수 있습니다(30분 유휴 시 자동 숨김).
  - `tunnel.rs::run_tailscale_mesh_audit`, `tailscale-mesh-audit-dialog.tsx`, `service.rs::set_health_poll_interval`, `local-mcp-card.tsx`, `discovered_mcp_clients` 추가.

### 개선
- **호출자 관측성 강화: 대기 초과 경고, 필드 단위 400 오류 및 `/roots` 요약 노출**([#80](https://github.com/Aenvo/MuseLink/issues/80), [#86](https://github.com/Aenvo/MuseLink/pull/86), [@yuxino](https://github.com/yuxino) 기여): 3분 이상 수령되지 않은 대기 작업에 `needs_attention`(`queued_unclaimed_timeout`)을 표시해 데스크톱 목록·상세에서 안내하며, 협업 엔드포인트는 토큰 권한 검증 후 역직렬화를 수행해 유계·마스킹된 `field_errors`(`field`·`code`·`message`, 원본 값·민감 키 비노출)와 `hint`를 반환하고, `GET /agent/v1/roots`에 읽기 전용 `exec_capabilities`와 `search_index_status` 요약을 노출했습니다.
  - `core/api.rs`의 생성·응답 역직렬화를 권한 검증 뒤로 이동하고 최대 16건의 마스킹 진단기(누락·타입/배열 인덱스·허용 열거값·중복 별칭·`<redacted>` 미정의 키)와 컴파일 타임 스키마 동기화 가드를 추가했으며, 4개 언어 `agent-setup.ts`에 `/roots` 요약 필드와 `POST /agent/v1/agent-tasks`·`/reply` 최소 JSON 예시를 보강했습니다.
- **어시스턴트 의견 흐름 간소화 및 Windows 관리형 Worktree 미커밋 전달 마무리 개선**([#78](https://github.com/Aenvo/MuseLink/issues/78)): 어시스턴트 의견 카드의 오해 소지 있는 선택지 버튼을 제거하고 「실행 Agent에게 확인 요청」(`MAX_ADVICE_EVALS = 6`, 재작업 한도 미차감)으로 단순화했으며 직접 승인·검수를 막지 않도록 했습니다. 관리형 Worktree에서 완전성·민감/범위 이탈·드리프트 검사를 통과한 미커밋 변경분은 작업 브랜치에 한해 서버 측 로컬 커밋(자동 merge/push 없음)을 수행하고 커밋/미커밋 상태를 표시합니다.
  - 사용자 확인 기반 관리형 CLI 자동 이어받기 상한을 `MAX_AUTO_CONTINUES = 10`으로 완화하고 `dispatch_only` / `require_task_approval`이 데스크톱과 페어링된 `/approval` 모두를 허용함을 명확히 했습니다.
- **`/agent/v1/exec` 승인 연계 개선: 단일 요청 승인 대기, 구조화 폴링 안내 및 승인 대기 자동 중복 제거**: 비종료 HTTP `202` 응답에 `poll_url`과 `next_action: "poll_until_terminal"`을 포함해 호출자가 턴을 끊지 않고 이어서 폴링하도록 안내하며, 한 번의 요청으로 승인과 실행 완료까지 대기할 수 있는 선택 필드 `wait_for_approval: true`(기본 `false`로 하위 호환 유지)를 추가했습니다. 동일 토큰에서 승인 대기 중인 같은 명령을 다시 제출해도 기존 `job_id`와 승인 요청을 자동 재사용해 중복 팝업을 방지합니다.
  - `core/exec_policy.rs`·`core/exec_runtime.rs`·`core/api.rs`·`service.rs`에 `ExecRequest.wait_for_approval`, `ExecJobView.{poll_url,next_action}`, 토큰 단위 `AwaitingApproval` 중복 제거(`awaiting_approval_dedup` 감사 기록·TTL 미연장) 및 공통 락 외부 대기(`wait_exec_job_view`)를 구현하고 4개 언어 `agent-setup.ts` 폴링·래퍼 가이드를 갱신했습니다.

### 수정
- **협업 토큰에 쓰기 가능 디렉터리가 없을 때의 HTTP 403 오류 코드 분리**([#75](https://github.com/Aenvo/MuseLink/issues/75)): 협업 권한은 켜져 있으나 읽기·쓰기가 모두 가능한 로컬 루트가 없는 경우 `agent_tasks_disabled` 대신 `token_missing_writable_root`를 반환하도록 수정했습니다.
- **Windows 샌드박스 초기화 실패와 Worktree Git 메타데이터 쓰기 거부 진단 안내 구분**([#78](https://github.com/Aenvo/MuseLink/issues/78)): 연결된 Worktree에서 `git commit`이 거부될 때 작업을 조기 해제하지 않고 미커밋 결과를 제출하도록 안내를 보완했습니다.
- **원격 승인 콘솔 긴 텍스트 줄바꿈, 페어링 코드 안내 및 모든 토큰 비활성화 시 권한 페이지 안내 수정**: 모바일·Safari `/approval` 계획 검토 카드에서 긴 위험 태그 넘침과 영단어 중간 줄바꿈을 바로잡고, 페어링 코드 자릿수 오표기, 모든 Muse 토큰이 비활성화됐을 때의 **권한** 페이지 안내, 개발 격리 모드에서의 `/approval` 로컬 노출 배지 표시를 정비했습니다.
  - `core/remote_approval_assets/app.css`·`service.rs::exposure_info`·`remote-approval-panel.tsx`·`pages/roots.tsx` 및 4개 언어 `messages.ts`를 갱신했습니다.

## [v0.7.5] - 2026-12-27

### 추가됨
- **스페이스별 협업 정책, 이상 없을 때 자동 검수, 일괄 검수 및 재시작 복구형 결과 수령 확인 지원**: 이제 작업 스페이스마다 기본 실행 도구, 수신 확인 방식, 기본 작업 공간, 검수 방식(기본값 / 데스크톱 수동 검수 전용 / 이상 없을 때 자동 검수), 그리고 **계획 검토 필수화**를 개별 설정할 수 있습니다. **이상 없을 때 자동 검수**는 Git 증거가 완전하고 드리프트·민감/범위 이탈 경로·실패 항목·되돌릴 수 없는 부작용이 전혀 없을 때만 자동 완료되며, 하나라도 충족하지 않으면 즉시 수동 검토로 전환됩니다. 또한 데스크톱 일괄 검수 팝업(고대비 스크롤, 정상 항목만/전체 선택 빠른 도구 모음, 건너뛴 모든 항목의 ID·사유 내역 및 자동 분할 전송 포함)과 재시작 후에도 미수령 결과가 유실되지 않는 `pending-results` / 멱등 `result-ack` 확인 흐름을 추가했습니다. 기존 사용자는 **연결** 페이지에서 최신 연결 안내를 다시 복사해 Muse에 전달해 주세요.
  - `core/agent_tasks/{model,runtime,inspection}.rs`·`core/api.rs`·`core/mcp_server.rs`·`service.rs`에 `SpacePolicy`·`EffectivePolicy`·`AcceptanceMode`(`user` / `muse` / `auto_when_clean`)·원자적 저장 `update_space_with_policy`를 추가하고, 5계층 라우팅 우선순위(`routing_override > spec.target_worker > space_default_worker`(생성 시 스냅샷) `> global.auto_run_tool`(디스패치 시 동적 조회) `> None`, 미지정 시 자동 실행하지 않으며 수령 전용 대상은 전역 CLI로 강등되지 않음)이 전역 `auto_run_enabled` / `allowed_auto_tools` 허용 목록을 절대 우회하지 않도록 강제했습니다. `evaluate_auto_accept_gate`에서 `git_available`·`evidence_complete == Some(true)`·깨끗한 작업 공간 기준선(관리형 독립 복사본은 메인 저장소의 `HEAD`·브랜치 참조·인덱스/작업 트리 diff·핸들 검증된 허용 범위 미추적 파일을 수집 전후 안정성까지 확인하여 기존 미변경 초안은 오차단하지 않되 덮어쓰기·복원·신규 변경·`HEAD`/브랜치 이동·변경된 서브모듈·범위 밖 미추적 파일·불완전/불안정 스냅샷 시 fail-closed로 수동 검토 전환, 제자리/외부 작업 공간의 오염은 엄격 차단)·드리프트/민감/범위 이탈 경로 0건·미검증 항목 0건·체크리스트 `Failed`/`Blocked` 0건·과거 및 현재 되돌릴 수 없는 부작용 0건을 검증하고, `TaskRecord.result_ack_required`·`result_acked_at` 영속화 및 토큰 격리 `GET /agent/v1/agent-tasks/pending-results`·멱등 `POST /agent/v1/agent-tasks/{task_id}/result-ack`(`<= v0.7.4` 완료 작업은 홍수 노출 없이 `feed`와 연동), 스냅샷 검증 `batch_accept_agent_tasks`, 프런트엔드 스페이스 정책·일괄 검수(50건 자동 분할, 깨끗한 결과물만 기본 선택, 건너뛴 전체 ID·사유 표시) 및 4개 언어 `agent-setup.ts` 가이드를 반영했습니다.
- **WorkBuddy, CodeBuddy 및 DeepSeek Harness(`dsh`) 수령 전용(claim-only) 지정 대상 추가** ([#75](https://github.com/Aenvo/MuseLink/issues/75)): `workbuddy`·`codebuddy`·`dsh`(`deepseek-harness` 별칭 및 실제 MCP 클라이언트명 `dsh-mcp-client` 지원)를 통제된 외부 MCP 지정 대상으로 추가해 기존 타깃 라우팅, 오수령 방지, `connected_mcp_workers` 감지, 스페이스 기본 실행 도구, 원격 승인 콘솔 경로 표시, 공식 브랜드 아이콘 및 데스크톱 전용 수령 프롬프트를 그대로 활용할 수 있습니다(자동 실행은 하지 않음).
  - `core/cli_runner.rs`·`core/mcp_server.rs`·`src/lib/cli-tools.ts`·`src/components/tasks/{brand-logos.tsx,task-meta.ts}`·`src/pages/tasks.tsx`·`core/remote_approval_assets/app.js`에서 `TargetWorker`를 11개 표준 ID로 확장하고 `dsh-mcp-client` / `workbuddy-mcp-client` / `codebuddy-mcp-client` 엄격 매핑과 공식 DeepSeek 고래 SVG, MCP `muselink_list_tasks` / `muselink_claim_task` 스키마 및 도구별 수령 안내를 갱신했습니다.
- **전체 자동 승인(Tier 3) 단일 상한을 72시간으로 신중 확대 및 노출 범위 경고·메시 자가 점검 안내·개별 조정 추가** ([#74](https://github.com/Aenvo/MuseLink/issues/74)): 단일 토큰 배타성, 메모리 전용 유지(재시작·업데이트·일시 중지 시 즉시 삭제), 단조 시계+시스템 시각 이중 감시 및 전체 감사 기록을 유지하면서 전체 자동 승인의 단일 상한을 24시간에서 72시간(3일)으로 확대했습니다. 전체 허용 선택 시 데스크톱과 원격 승인 콘솔 모두 현재 노출 범위(Tailscale Funnel / Cloudflare 공용 / Tailnet 내부망)를 구분해 강조 표시하며, 24시간 초과는 대기 및 일수 재입력 확인을 요구하고 원격 콘솔에서는 데스크톱에 독립 PIN이 설정되어 있어야만 허용합니다. 또한 **연결** 페이지에 접이식 Tailscale 메시 공유·포트 자가 점검 안내(안내 전용·OS 설정 미변경)와 활성 권한 행별 **조정** 버튼을 추가했습니다.
  - `core/exec_runtime.rs`·`core/remote_approval_api.rs`·`service.rs`·`src/pages/roots.tsx`·`src/components/timed-grant-dialog.tsx`·`core/remote_approval_assets/app.js`에서 `MAX_TIMED_GRANT_FULL_SECS`를 72시간으로 확대하고 `requires_configured_pin`, 요청 간 단일 토큰 상호 배제, 단일 락 `exposure_info()`, 4개 언어 노출 범위 경고 카드, 토큰 사전 선택 **조정** 버튼 및 회귀 테스트를 추가했습니다.

### 개선
- **관리형 CLI 정상 종료 시 유계 「검증 중(`verifying`)」 핸드셰이크 추가**: 관리형 CLI가 종료 코드 0으로 끝난 직후 MCP 결과 반영이 진행 중일 때 최대 3초간 「검증 중」 상태를 거쳐 완료 직전의 「실행 중단」 오표시나 소프트 거부 오판정을 방지하며, 검증 중에는 최종 납품 중단을 막기 위해 「실행 중지」 버튼을 숨깁니다.
  - `core/cli_runner.rs`·`core/cli_model.rs`·`core/agent_tasks/runtime.rs`에 락 외부 `verify_zero_exit` 핸드셰이크, 실행 단위 `Execution.delivered` 귀속 관리(재대기열 후 라운드 간 귀속 도용 방지), `active.insert` 직후 `RunSlotGuard` RAII 슬롯 보호를 구현했습니다.

### 수정
- **Tailscale 현장 업데이트 또는 일시 재시작 후 터널 상태 점검이 영구 중단되던 문제 수정** ([#76](https://github.com/Aenvo/MuseLink/issues/76)): 기존에는 Tailscale 업데이트 중 일시적인 미실행이나 재연결이 영구 설정 충돌(`Health::Conflict`)로 오분류되어 MuseLink를 재시작하기 전까지 백그라운드 점검이 재개되지 않았습니다. 일시 장애와 영구 설정 충돌을 명확히 분리해 Tailscale이 온라인으로 복구되면 자동으로 재점검하고 연결을 복원합니다.
  - `tunnel.rs`의 `verify_tailscale_https_ready`를 `TailscaleHttpsReadyError::{Transient, ConfigurationConflict}`로 분리해 노드가 실행 중이고 온라인 상태에서 `CertDomains`가 비어 있을 때만 `configuration_conflict = true`를 설정하도록 수정했으며, CLI 오류·파싱 실패·비-`Running` 상태·오프라인 재연결 중에는 `Health::Degraded`를 유지해 지수 백오프로 자동 복구되도록 하고 `issue76_tailscale_transient_outage_does_not_freeze_conflict_and_recovers` 회귀 테스트를 추가했습니다.
- **원격 승인 콘솔 협업 작업 오류 4개 언어 현지화 및 전체 허용 오류 코드 분리**: `/approval`에서 작업 미발견·상태 변경·삭제 중·보관됨·승인 만료·기능 비활성화 등 협업 오류를 호스트 경로 노출 없이 4개 언어로 안내하며, 「다중 토큰 동시 선택」과 「다른 Muse에 전체 허용 활성 중」을 언어 전환 중에도 안정적으로 구분합니다.
  - `core/remote_approval_api.rs`·`core/exec_runtime.rs`·`core/remote_approval_assets/app.js`에서 정적 허용 목록 `task_approval_error` 코드를 통일하고 `400 full_single_token_only`와 `409 full_grant_conflict`를 `Language::text` 4개 언어 집합 기반의 언어 비의존 매핑으로 분리했으며, Safari 11.1+ 호환 4개 언어 사전과 Rust / Playwright 회귀 테스트를 보강했습니다.
- **대상 미지정 작업의 지연 수령 경합 및 MCP 클라이언트 세션·신원 등록 경계 문제 수정**: 지정 대상이 없는 관리형 CLI 작업에서 프로세스가 먼저 종료된 뒤 오래된 `cli_run_id`로 지연 수령해 실행 중 상태로 멈추던 경합을 차단하고, Streamable HTTP MCP 클라이언트가 핸드셰이크 직후 자동 전송하는 `GET /mcp`(405)로 활성 세션이 잘못 삭제되어 기능 목록에서 사라지던 문제도 수정했습니다. 아울러 MCP `checklist` / `verification_runs` 엄격 검증, 도구별 30분 신뢰 타임스탬프 분리 및 활동 기록 전 `worker_kind` 제어 문자·브랜드 충돌 검사를 강화했습니다.
  - `core/agent_tasks/{model,runtime}.rs`와 `core/mcp_server.rs`에서 `claim_with_run` Phase 1의 `cli_run_id` 검증을 무조건 실행으로 확장하고 Phase 1 바인딩을 유지했으며, `handle_mcp_get`의 `remove_session_from_headers` 오호출을 제거(`DELETE /mcp` 명시 종료만 유지하고 `WorkBuddy Connector`·`codebuddy-code` 등 실제 핸드셰이크 이름 보강), `ConnectedMcpClient` 신선도를 `TargetWorker`별 `trusted_worker_seen_at`으로 분리하고 활동 기록 전 `worker_kind_arg`와 `infer_mcp_client_target_worker`로 검증하도록 수정했으며 `muselink_submit_result` 구조화 배열 파싱을 엄격화했습니다.

## [v0.7.4] - 2026-12-25

### 보안
- **토큰별 협업 작업 격리 및 삭제/취소 동시성 보호 강화**: 권한 밖의 작업에 답장·취소하거나 의존성으로 참조할 때 삭제 예약이나 복사본 정리 상태를 확인하기 전에 먼저 토큰 가시성을 검증하도록 변경해 작업 존재 여부 유출을 차단했습니다. 또한 작업 삭제와 재대기열 등록·외부 병합 동기화·토큰 취소 간 동시성 충돌을 해소하고, Git 파일 이름을 UTF-8로 손실 없이 해석할 수 없을 때 보수적 보호 분기로 안전하게 진입하도록 강화했습니다.
  - `core/agent_tasks/{runtime,collaboration}.rs`의 모든 작업 읽기/쓰기 경로 및 `submit_task` `depends_on` 검증에서 `visible_for`를 `st.deleting`과 워크트리 작업 예약 검사보다 먼저 실행하도록 정렬(비소유자는 `NotFound` / 404, 정당한 소유자 충돌은 `Conflict` / 409 반환)하고, `cancel_task` 등 변경 진입점에 `st.deleting` 및 `TaskWorktreeOpGuard` 보호를 추가했으며, 락 외부 Git 실행 후 상태 락 재획득 시 삭제 예약을 재검증하고 개별 취소 보상 폴백을 강화했습니다. `git_ops.rs`는 `-z` 출력 경로를 UTF-8로 엄격 검증하고 0 commit 빈 Git 저장소의 첫 커밋 증거 수집을 지원하며, 복원 불가나 Git 하위 명령 실패 시 `collection_complete = false` 및 영속화 `evidence_complete = Some(false)`로 기록하고 명시적 `drift_warnings` 수동 확인 경고를 추가합니다.

### 추가됨
- **협업 작업 대상 실행 도구 지정(타깃 라우팅), 기능 조회 및 오수령 방지 지원** ([#70](https://github.com/Aenvo/MuseLink/issues/70), [#71](https://github.com/Aenvo/MuseLink/issues/71)): 이제 Muse는 작업을 등록하기 전에 `GET /agent/v1/agent-tasks/capabilities`로 자동 실행이 허용된 도구와 연결된 로컬 MCP 클라이언트를 조회할 수 있으며(추상 도구 ID만 반환하고 로컬 경로나 설정은 노출하지 않음), 등록 시 `target_worker`(호환 별칭 `target_agent`)로 Claude Code·Codex·Antigravity 또는 Cursor·OMP·OpenCode·Windsurf·Cline 등 외부 MCP 클라이언트를 지정할 수 있습니다. 지정된 작업은 다른 도구의 오수령을 차단하고 도구별 독립 자동 실행 및 독립 쿨다운을 지원하며, 데스크톱 작업 상세 상단 경로 표시줄에서 즉시 재할당·원래 대상 복원·승인 만료 카운트다운·대상 도구별 인계 지침 복사를 제공합니다. 기존 사용자는 **연결** 페이지에서 최신 연결 안내를 다시 복사해 Muse에 전달하면 바로 활용할 수 있습니다.
  - `core/agent_tasks/{model,runtime,handoff}.rs`·`core/api.rs`·`core/mcp_server.rs`·`core/cli_runner.rs`·`profile.rs`·`service.rs`에 `TargetWorker`(관리형 CLI 3종 + 외부 MCP 클라이언트 5종, `target_agent` 별칭 포함), `GET /agent/v1/agent-tasks/capabilities`(`available_workers` 및 활성 `connected_mcp_workers` 반환, 경로 정보 비노출), 도구별 `allowed_auto_tools`(구버전 마이그레이션 시 자동 실행 범위 암묵적 확대 금지), 도구별 독립 쿨다운 및 FIFO 자동 디스패치 순서(인계 후 데스크톱 명시 재할당 시 자동 실행 1회 재활성화 및 고빈도 알림 단일 비행 병합), 연결 식별과 수령 검증의 `worker_kind` 별칭 기준 통일, `/capabilities` 30분 활성 MCP 창, `AgentTasksSnapshot.connected_mcp_workers` 통합 스냅샷, 데스크톱 `override_agent_task_worker`·복원·다른 창 오복사 방지 안내 및 원격 승인 콘솔(`/approval`) 지정 도구 경로 표시를 구현하고 4개 언어 `agent-setup.ts`를 갱신했습니다.
- **Codex Desktop 내장 CLI 자동 감지 지원**: Windows와 macOS에서 전역 `PATH`에 별도 `codex` CLI가 설치되지 않은 경우에도 Codex Desktop 앱에 내장된 CLI를 자동 감지해 **사용 가능 · 데스크톱 앱**으로 표시하므로, 사용자 지정 경로를 따로 설정하지 않고도 원클릭/자동 실행과 모델 조회를 바로 사용할 수 있습니다.
  - `core/cli_adapters.rs`·`core/cli_runner.rs`·`service.rs`에 `DetectedCliSource::DesktopApp` 자동 감지를 추가해 실행 파일 지문과 심볼릭 링크/리파스 실제 대상을 검증하고 프로브 실행 전 `AccessRuntime` 동적 쓰기 보호에 등록(해석 실패 또는 네트워크 공유 경로는 fail-closed 차단)했으며, VS Code / Cursor 플러그인 버전 Claude Code와 일관된 출처 배지 및 상세 툴팁을 제공합니다.
- **스페인어 README 문서 추가** ([#72](https://github.com/Aenvo/MuseLink/pull/72), [@iglm](https://github.com/iglm) 기여): 커뮤니티 기여로 완전한 스페인어 안내 문서 `README.es.md`를 추가하고, 기존 언어별 README 상단 언어 전환 표시줄에 `Español` 링크를 추가했습니다.
  - `README.es.md`를 추가하고 `README.md`·`README.en.md`·`README.ja.md`·`README.ko.md` 상단 내비게이션을 갱신했으며, `scripts/generate-release-notes.ps1 -ValidateSync`를 조정해 공식 4개 앱 언어(`zh-CN`, `en`, `ja`, `ko`)의 엄격한 `README`+`CHANGELOG` 짝 검증은 유지하면서도 커뮤니티의 단일 `README.<locale>.md` 번역 기여가 CI를 차단하지 않도록 개선했습니다.

### 개선
- **유계 타임아웃·프로세스 트리 회수 기반 Git 실행기 및 락 외부 I/O 구조 리팩터링**: 작업 관련 모든 Git 호출에 엄격한 시간 제한과 출력 상한을 적용해 시간 초과나 취소 시 하위 프로세스 트리 전체를 즉시 정리하며, CLI 탐지와 데스크톱 설정 저장을 핵심 상태 락 밖으로 분리해 대형 저장소나 느린 디스크 환경에서의 멈춤 현상을 크게 줄였습니다.
  - `core/agent_tasks/git_ops.rs`·`core/cli_runner.rs`·`clipboard.rs`에 유계 `GitDeadline`, 전체 프로세스 트리 회수(Windows `ChildJob` / Unix 시간 초과 및 정상 종료 시 `setsid`+`killpg` 정리, Linux 클립보드 하위 프로세스 유계 대기 회수) 및 시간 초과 후 부작용 재검증을 구현하고, `core/cli_runner.rs`의 `probe_all_tools`를 `self.inner.lock()` 밖으로 이동, `service.rs`에 직렬 저장용 `desktop_save_lock`(`cli_path_save_lock → desktop_save_lock → desktop` 고정 락 순서)을 도입했으며 `v0.7.3` `DesktopState` / `TaskRecord` / `TaskSpec::compute_hash()` 호환 스냅샷 회귀 테스트와 `TaskEvent.status` 상위 호환 역직렬화를 추가했습니다.
- **모델 검색 짧은 접두어 정확 일치 우선 및 협업 UI/UX 다듬기**: 모델 검색창에 짧은 접두어나 정확한 모델 ID를 입력하면 정확 일치 항목이 최상단에 우선 배치되어 Enter로 바로 선택할 수 있으며, 모델 드롭다운과 추론 강도 표시를 단순화하고 작업 상단 경로 행·더보기 메뉴 계층·사이드바 작업 공간 클릭 영역 및 보관함 대화 상자 시각 완성도를 정돈했습니다.
  - `src/components/tasks/cli-model.tsx`에서 `ModelListPanel` 짧은 접두어 정렬, 키보드 포커스/호버/Enter 동기화 및 IME 조합 입력 처리를 수정하고, 모델 목록을 평탄화해 저장된 기본 모델을 상단에 `기본 ✓`로 고정, 대상 지정 작업의 실행 팝오버에서는 중복 상단 도구 전환 바를 숨기고 추론 강도 첫 항목을 **기본**으로 통일하면서 전체 9단계 동적 추론 강도 지원을 유지했습니다. `task-detail.tsx`·`task-sidebar.tsx`·`archived-collab-dialog.tsx`·`pages/tasks.tsx`·4개 언어 `messages.ts`에서 경로 행 브랜드 아이콘 정렬, 승인 만료 실시간 카운트다운, `⋯` 메뉴의 흰 글씨 복사본 작업 → 구분선 → 보관 + 유일한 빨간 삭제 항목 계층, 보관함 대화 상자 간격·호버 디테일을 다듬었습니다.

### 수정
- **인계 후 중복 자동 실행, 하위 디렉터리 첫 커밋 증거 누락 및 보관함 긴 목록 스크롤 잘림 수정**: 다시 연 작업은 수동 실행·재할당·외부 Agent 수령을 확실히 기다리며, 명시적으로 재할당해도 같은 라우팅 세대당 한 번만 자동 실행됩니다. 빈 Git 저장소의 하위 디렉터리에서 첫 커밋을 생성해도 저장소 전체 기준 상대 경로와 민감 파일 경고를 빠짐없이 수집하며, 긴 보관 목록도 마지막 항목까지 정상적으로 스크롤할 수 있습니다.
  - `core/agent_tasks/{model,runtime}.rs`·`core/cli_runner.rs`·`service.rs`에서 `auto_dispatch_eligible()` 검증을 후보 스캔·작업 공간 준비·승격 가드·프로세스 실행 전 원자적 메타데이터 저장까지 일관되게 적용하고, 자동 인계 시 이전 진행 지침 포함·`SeqCst` 단일 비행 병합 및 실행 전 RAII 리셋 가드·MCP `worker_kind` 제어 문자 사전 검증 통일을 반영했습니다. `git_ops.rs`에서는 첫 커밋 `ls-tree --full-tree`와 기준 커밋 `git diff --no-relative`(`diff.relative=true` 설정 방어)를 적용하고 기존 저장소 유실이나 32개 초과 커밋 시 증거 불완전 경고를 기록합니다. `cli_runner.rs`의 Unix 종료 정리는 `waitid(..., WNOHANG | WNOWAIT)`로 리더 회수 전 프로세스 그룹을 먼저 정리하며, `archived-collab-dialog.tsx` 그룹 컨테이너에 `shrink-0`를 추가하고 4개 언어 재개 안내와 5개 언어 README Stars 링크를 정비했습니다.
- **작업 확인/수령 후 화면 갱신 지연, 긴 로딩 스피너 및 `task is not awaiting approval` 오오류 근본 수정** ([#73](https://github.com/Aenvo/MuseLink/issues/73)): 알림과 빠른 작업 목록의 핫 패스에서 불필요한 디스크 순회와 느린 Git 조회를 분리하고, 승인 응답을 즉시 권위 있게 반영해 늦게 도착한 이전 목록이 상태를 되돌리지 못하도록 차단했으며, 보관된 작업의 이전 알림이 반복 새로 고침을 유발하던 문제도 해결했습니다.
  - `core/agent_tasks/{runtime,collaboration}.rs` 및 `service.rs`에 순수 메모리 `list_tasks_for_notifications()`, 보관 작업과 디스크 용량 순회를 생략하는 빠른 목록 경로, 쓰기 시 무효화되는 15초 `worktree_unmerged_cache`, 단조 증가 `AgentTasksSnapshot.change_seq`(오래된 종료 작업 보충 로드 시 전역 `change_seq` 증가 및 알림 전송)와 `"task is not awaiting approval"` 4개 언어 현지화를 추가했습니다. 프런트엔드 `pages/tasks.tsx`와 `archived-collab-dialog.tsx`는 `change_seq` 기반 단일 비행 병합 새로 고침과 실패 시 후속 재시도, `last_change_seq` 구스냅샷 덮어쓰기 차단, 단일·일괄 승인 공유 진행 잠금, 알림 `nonce`당 1회 누락 보충 조회, 보관 목록 수동 새로 고침, 명시 새로 고침 시 외부 병합 재확인 및 미측정 용량의 `0 B` 오표시 방지를 적용했습니다.
- **휴지통 복사본 삭제 설정 초기화, 격리 복사본 패치 내보내기 누락 및 비-ASCII 별칭 인코딩 회귀 수정** ([#67](https://github.com/Aenvo/MuseLink/issues/67)): 작업을 휴지통으로 옮길 때 복사본 정리를 끄면 늦게 도착한 상세 응답이 이를 다시 체크하지 않도록 보호하고, 상세 로드 실패 시 위험한 확인을 막고 재시도를 지원합니다. 또한 detached HEAD 상태의 격리 복사본 정리 시 미병합 패치 내보내기가 생략되던 위험을 봉쇄하고, 비-ASCII 루트 별칭의 원본 읽기 인코딩 회귀 테스트를 보강했습니다.
  - `pages/tasks.tsx`에서 요청 순번과 사용자 명시 선택 추적으로 휴지통 비동기 상세 로딩을 보호(오류·null·만료 응답 시 fail-closed로 확인 차단 및 취소 항상 허용)하고, `core/agent_tasks/{git_ops,runtime}.rs`에서 detached HEAD 패치 내보내기, `cleaned=true` 영속화 및 미병합 변경 보호를 수정했으며, `core/api.rs`에 비-ASCII 루트 별칭 및 경로의 `/agent/v1/read?raw=1` 종단간 인코딩 회귀 테스트를 추가했습니다.

## [v0.7.3] - 2026-12-23

### 추가됨
- **로컬 CLI 실행 모델 및 추론 강도 기록, 기본 관리 및 즉시 드롭다운 전환 지원**: **Agent 연결 → 모델 관리**에서 Claude Code·Codex·Antigravity별 기본 모델과 추론 강도를 저장하고, 대기 중인 작업 하단의 테두리 없는 스위처에서 바로 드롭다운을 열어 이번 실행의 도구·모델·추론 강도를 전환할 수 있습니다(Codex는 로컬 캐시 모델과 모델별 지원 추론 강도를 자동 표시, Claude는 로컬 설정과 기본 별칭 통합, Antigravity는 필요 시 `agy models`의 표시 라벨 목록 조회). 실행 시 각 CLI의 실제 우선순위로 설정/자체 보고 모델과 추론 강도를 로컬 원장에만 기록하며(외부 전송 안 함), 상세 헤더에 모델과 추론 강도를 간결하게 표시하고 클릭 시 제자리 팝오버로 세부 기록을 확인할 수 있으며 누락되었거나 이전 버전 작업은 **알 수 없음**으로 안내합니다.
  - `core/cli_model.rs`·`DesktopState.agent_task_cli_efforts`·데스크톱 전용 래퍼 `DesktopTask`(`cli_executions` 최대 32건·`cli_interrupted`·`mcp_reported_model`을 포함하며 `AgentTaskStatusView`·`McpClaimPayload`·`TaskResult` 외부 프로토콜에 일절 노출하지 않고, `TaskResult.self_reported_usage` 쓰기·읽기 시 숫자 지표 허용 목록만 남겨 모델·추론 강도 유출을 원천 차단)를 구현했습니다. Claude(프로세스 `ANTHROPIC_MODEL` > `~/.claude/settings.json` 미설정 키만 보완하는 플러그인 허용 env > 각 계층 `settings*.json`의 `env.ANTHROPIC_MODEL`/`model` > `ANTHROPIC_DEFAULT_MODEL`, `CLAUDE_CODE_EFFORT_LEVEL`/`effortLevel` 및 `--effort`), Codex(Windows 경로 정규화 기반 신뢰 프로젝트 최인접 `.codex/config.toml` > 0.134+ 독립 `<profile>.config.toml` > `$CODEX_HOME/config.toml`, `$CODEX_HOME/models_cache.json` 후보 및 모델별 `supported_reasoning_levels`·모델 전환 시 비호환 추론 강도 자동 해제, `-c model_reasoning_effort=`, 시작 헤더 `reasoning effort` 추출), Antigravity(`settings.json` 비어 있지 않은 `model`/`effort` > Enterprise Gateway `models.defaultModelId`, 실행 파일 경로별로 캐시되는 `agy models`의 `id`/`label` 쌍 및 `--effort`) 우선순위 해석과 Claude `--output-format json` `modelUsage`·Codex 프레임 시작 헤더/`model rerouted`·MCP `muselink_submit_result`의 `self_reported_usage.model` 수집 및 `cli_run_id` 수령 바인딩을 연동하고, 프런트엔드에 `LaunchModelPopover`·제자리 팝오버 `TaskModelBar`·`ModelDefaults`를 추가했습니다.
- **Antigravity CLI(`agy`) 헤드리스 자동 실행 및 전용 거버넌스 지원** ([#66](https://github.com/Aenvo/MuseLink/issues/66), [@LeafBanks](https://github.com/LeafBanks) 제안): 이제 **Agent 연결** 페이지에서 Antigravity(`agy`)를 기본 실행 도구로 지정하거나 작업 상세에서 **지금 실행**으로 자동 기동할 수 있으며, 원클릭 `agy mcp add` 등록 명령과 최초 로그인 안내를 제공합니다. 실행은 로컬 CLI의 계정과 할당량을 사용하며 MuseLink는 작업 승인, 독립 복사본 격리, 시간 초과 회수 및 Git 증거 검수를 담당합니다.
  - `core/cli_adapters.rs`와 `core/cli_runner.rs`에 `LocalCliTool::Antigravity`를 추가해 Windows `%LOCALAPPDATA%\agy\bin` 및 Unix `~/.local/bin` 자동 감지, OAuth 브라우저 창을 띄우지 않는 오프라인 `agy --version` 읽기 전용 프로브, `stdin` 파이프 작업 지시 전달, `--mode=accept-edits`·세션 한정 `--settings {"permissions":{"allow":["mcp(muselink/*)"]}}`(사용자 `settings.json`을 수정하지 않으며 `--dangerously-skip-permissions`는 기본 비활성)·명시적 `--print-timeout`을 구현했고, `post_exit_check`에서 미수령 및 수령 후 정체 시의 헤드리스 권한 소프트 거부(종료 코드 `0`)와 미로그인 상태를 정확히 판별합니다.
- **VS Code / Cursor 플러그인 버전 Claude Code 자동 감지 및 허용 목록 환경 변수 안전 상속**: 독립 `claude` CLI 대신 VS Code·VS Code Insiders·Cursor 확장 프로그램으로 Claude Code를 사용하는 환경(DeepSeek 등 사용자 지정 엔드포인트 포함)에서도 내장 `native-binary`를 자동 감지해 플러그인 출처를 표시하고, `~/.claude/settings.json`에 없는 허용 목록 환경 변수와 선택 모델만 프로세스 시작 시 메모리를 통해 안전하게 전달합니다(디스크·로그 저장 금지).
  - `core/cli_adapters.rs`·`core/cli_runner.rs`·`service.rs`에 `DetectedCliSource::EditorPlugin`(VS Code·VS Code Insiders·Cursor 전반에서 설정 존재 여부·시맨틱 버전·수정 시각 기준으로 최적의 `resources/native-binary/claude(.exe)`를 선택하고 `AccessRuntime` 동적 쓰기 보호에 등록), 무의존 JSONC 파서(배열·객체 두 형식의 `claudeCode.environmentVariables`와 `default`/`auto` 자리표시자를 제외한 `claudeCode.selectedModel` 지원), 엄격한 허용 목록(`ANTHROPIC_*`·`CLAUDE_*`·`HTTP_PROXY`·`HTTPS_PROXY`·`NO_PROXY`만 허용하고 `PATH`/`NODE_OPTIONS`/`LD_PRELOAD`/`DYLD_*` 차단, `~/.claude/settings.json` 기존 키는 덮어쓰지 않음), `protect_secret` 및 `output_tail` 마스킹을 구현했습니다. 또한 `agy` 세션 `--settings`에 기존 사용자 `permissions` 규칙을 메모리에서 병합해 덮어쓰기를 방지하고, 소프트 거부·미로그인 판별을 `stderr` 전용으로 좁히며 자동 실행 쿨다운과 `snapshot()` 무-I/O 캐시·시작 백그라운드 사전 감지를 적용했습니다.

### 개선
- **제어된 명령 실행 제한 시간 상한을 20분으로 상향하고 앱 전체 툴팁 스타일을 통일** ([#70](https://github.com/Aenvo/MuseLink/issues/70)): `/agent/v1/exec`의 `timeout_sec` 최대치를 300초에서 1200초로 높이고(기본값은 60초 유지) Muse 연결 안내의 폴링 상한도 함께 갱신해 긴 빌드나 테스트가 5분 시점에 중단되는 문제를 완화했습니다. 또한 앱 전체 툴팁을 검은 배경·흰 글씨·옅은 흰 테두리 컴포넌트로 통일하고(네이티브 `title` 일괄 교체, 「작업 지침 복사」 안내 추가, 「사용자 지정 경로」에서 자동 감지 경로를 자리표시자로 표시) 화면 구성을 정돈했습니다.
  - `core/exec_policy.rs`의 `MAX_TIMEOUT_SEC`를 `1200`으로 변경하고 단위 테스트를 추가했으며 `src/lib/agent-setup.ts` 4개 언어 안내의 `timeout_sec` 상한과 `running` 연속 폴링 상한(`64`회)을 동기화했습니다. `src/index.css`와 `src/components/ui/tooltip.tsx`에 시맨틱 토큰과 `AppTooltip`(`disableHoverableContent`·`pointer-events-none`)을 추가하고 `local-mcp-card.tsx`·`task-detail.tsx`·`cli-model.tsx` 및 전체 화면의 툴팁을 통일했습니다.
- **관리형 CLI 프로세스 하드 타임아웃 회수, 긴급 비활성화 연동 및 다중 CLI UI 정비**: 모든 관리형 로컬 CLI 실행에 수령 전 단기 타임아웃(180초)과 작업 제한 시간 연동 총 실행 하드 타임아웃을 추가해 시간 초과·수동 중지·취소·토큰 긴급 비활성화 시 프로세스 트리 전체를 즉시 정리하며, 프런트엔드의 이분 하드코드를 `cliToolMeta`로 통합했습니다.
  - `core/cli_runner.rs::run_managed_cli`에 독립 `tokio::select!` 타임아웃 분기를 추가하고 `service.rs`에 토큰 긴급 비활성화 시 활성 CLI 프로세스 트리 종료 및 수령 후 `agy` 소프트 거부(종료 코드 `0`) 통합 회귀 테스트를 보강했으며, `src/lib/cli-tools.ts`를 신설해 `local-mcp-card.tsx`·`task-detail.tsx`·`tasks.tsx`·`lib.rs::pick_executable` 및 4개 언어 문구를 동기화했습니다.
- **파일 권한 범위 가시성 강화 및 원격 승인 흐름 문구 정비**: **연결** 페이지 토큰 목록에 실제 전역 범위(폴더 수 또는 `전체 디스크`)를 바로 표시하고, 최초 설정에서 전체 디스크 권한을 저장할 때 확인 대화 상자와 실행 로그 기록을 추가했습니다. 또한 원격 승인 웹 콘솔과 데스크톱 **권한**·**Agent 연결** 페이지에서 명령 자동 실행과 협업 작업 승인의 경계를 명확히 구분하고, 미설정 시 작업 확인 설정에서 모바일 원격 승인 화면으로 바로 이동할 수 있도록 했습니다.
  - `agent-connection.tsx`에서 전역 범위 토큰 표시를 실제 폴더 개수 또는 `전체 디스크`로 교체하고, `file-access-panel.tsx`에 최초 전체 디스크 저장 확인, `service.rs::save_file_access_edit`에 권한 범위 변경 로그(`전체 디스크` 전환·확장 시 `warn`)를 추가했으며, `remote_approval_assets/app.js`·`roots.tsx`·`local-mcp-card.tsx`·`App.tsx` 및 4개 언어 `messages.ts` 문구를 동기화했습니다.
- **파일 접근 403 거부 시 PC 전용 내부 진단 로그 추가** ([#67](https://github.com/Aenvo/MuseLink/issues/67) 조사 지원): 외부 HTTP 응답은 기존과 동일하게 `403 "file access denied"`를 유지해 경로 존재 추측을 방지하면서도, PC 로컬 로그에는 거부 사유 코드·쿼리 문자열 수신 여부·안전하게 절단된 `root`/`path` 요약을 남겨 세션별 편차나 인코딩 이슈로 인한 403 원인을 빠르게 파악할 수 있습니다.
  - `core/api.rs::resolve_file_request`에 `log_file_access_denied`를 연동해 로컬 전용 `RuntimeLogCategory::Internal` 채널로 `endpoint`·`op`·`reason`(`unknown_root` / `not_authorized` / `protected_path` / `reparse_point` / `legacy_policy`)·`has_query`·`token_id` 및 절단된 `root`/`path`를 기록(`/agent/v1/logs`에는 노출되지 않음)하고 회귀 단위 테스트를 추가했습니다.
- **데스크톱 시스템 알림 고도화: 전체 협업 단계 알림, 발신 주체별 브랜드 아이콘 및 클릭 바로가기 지원**: 업데이트와 수신 승인 외에도 창이 백그라운드에 있거나 최소화된 상태에서 실행 계획 승인 대기, 에이전트 질문, 검수 대기 완료, 일시 중지·실패·시간 초과, Muse 역방향 인계 결과 도착 시 시스템 알림을 보냅니다. Windows/Linux 알림 왼쪽에는 발신 주체에 맞는 투명 배경 브랜드 아이콘(업데이트는 MuseLink, Muse 메시지는 Muse, 로컬 Agent는 Claude / Codex / Antigravity / Cursor 등, 단색 로고는 Windows 라이트 테마에서 자동 반전)을 표시하며 클릭 시 해당 작업으로 바로 이동하고, **설정**에서 협업 작업 알림을 켜고 끌 수 있습니다.
  - `src-tauri/icons/notifications/`에 128×128 투명 PNG(단색 로고의 다크/라이트 반전판 포함)를 내장하고 `src-tauri/src/notifications.rs`에서 `SystemUsesLightTheme` 자동 선택, `appLogoOverride`, 운영/개발 분리 HKCU AUMID 등록 및 `on_activated` 클릭 콜백을 갖춘 WinRT Toast를 구현했습니다. 상태 전이 시에만 중복 없이 알림을 보내는 `TaskNotificationTracker`와 전경 포커스 방해 금지 로직을 추가하고 `profile.rs`·`service.rs`·`lib.rs`·`updater.rs`·`App.tsx`(콜드 스타트용 `take_pending_task_focus` 보완 포함)·`settings.tsx`·`use-bridge.ts`·4개 언어 `messages.ts` 및 단위 테스트를 연동했습니다.

### 수정
- **관리형 CLI 비정상 종료 시 「실행 중단」 상태 감지 및 안전한 재개 흐름을 추가하고 모델 비교와 사이드바 줄바꿈을 개선**: 로컬 관리형 CLI가 작업을 수령한 뒤 결과를 제출하지 않고 종료하면 목록·캔버스·상세에서 **실행 중**에 멈추지 않고 **실행 중단**으로 표시되며 확인 후 기존 변경 사항을 유지한 채 작업을 다시 열 수 있습니다. 또한 Antigravity 헤드리스 실행 시 내장 파일 도구 우선 안내를 정비하고 Claude `[1M]`/`[1m]` 대소문자 오탐과 긴 모델명에서 사이드바 병합 대기 표시 줄바꿈을 수정했습니다.
  - `core/cli_model.rs::interrupted`·`core/agent_tasks/model.rs::needs_local_attention`·`task-meta.ts::taskStatusMeta`·`task-detail.tsx`·`pages/tasks.tsx`에 `cli_run_id`·현재 `worker_id`·`handoff_count` 기반 로컬 중단 감지 및 재개 확인 대화 상자를 연동했습니다(종료가 확인된 이전 관리 프로세스에는 불필요한 외부 창 중지 안내 생략). `cli_runner.rs`에서 Claude 오류/초과 JSON의 진단 `output_tail` 유실과 프로세스 `ANTHROPIC_MODEL`의 플러그인 덮어쓰기를 수정하고, `cli-model.tsx`에서 Claude 끝 `[1M]`/`[1m]`만 동등 정규화하며 사이드바 병합 대기 배지에 `shrink-0 whitespace-nowrap`을 적용했습니다.
- **관리형 CLI가 독립 복사본 생성 전에 주 저장소에서 시작되던 격리 결함을 수정하고 주 저장소 의도치 않은 쓰기 감지 및 UI 레이아웃 개선**: 이제 Claude Code·Codex·Antigravity를 실행하기 전에 작업 전용 독립 Git Worktree를 먼저 생성해 자동 편집과 샌드박스 쓰기 경계가 주 저장소가 아닌 독립 복사본에 직접 적용되도록 수정했습니다. 또한 Claude 원클릭 MCP 등록 명령을 사용자 범위(`--scope user`)로 갱신하고, 독립 복사본 외부에서 주 저장소가 변경된 경우 납품 시 드리프트 경고를 표시하도록 보강했으며, 영어/한국어 실행 권한 드롭다운 글자 잘림과 우측 하단 토스트가 고정 작업 버튼을 가리던 문제를 해결했습니다.
  - `core/agent_tasks/{model,git_ops,runtime}.rs`·`core/cli_runner.rs`·`core/cli_adapters.rs`·`service.rs`에 `prepare_managed_worktree_for_cli`(실행 전 멱등 Worktree 사전 생성, `claim_task` 무중단 재사용, 미수령 취소 시 빈 복사본 정리, `check_auto_dispatch_eligible` 사전 필터링 기반 비동기 자동 실행, 유효 Git 저장소에서 Worktree 생성 실패 시 fail-closed 거부하고 비-Git 또는 빈 저장소에서만 제자리 폴백), `GitBaseline::source_preexisting_dirty_files`와 `check_managed_source_repo_drift`(`ManagedWorktree` 납품 시 주 저장소 의도치 않은 변경을 `git_evidence.drift_warnings`에 기록), 그리고 Claude 미수령 시 `--scope user` 안내를 추가했습니다. 프런트엔드는 `local-mcp-card.tsx`(`claude mcp add --scope user` 및 실행 권한 셀렉트 너비 확대), `messages.ts` 영어/한국어 라벨 정비, `App.tsx` `<Toaster>` 하단 오프셋을 적용했습니다.

## [v0.7.2] - 2026-12-22

### 추가됨
- **역방향 인계 전송을 승인하면 Muse에게 보낼 알림을 복사할 수 있습니다** ([#64](https://github.com/Aenvo/MuseLink/pull/64), [@sukesan666](https://github.com/sukesan666) 기여): Muse는 대화에서 알려 주거나 대기 중일 때만 인계를 처리하므로, 전송을 승인하면 데스크톱 작업 상세와 원격 승인 콘솔에 짧은 작업 번호, `task_id`, 본문 읽기·결과 반환 방법을 담은 알림 문구가 표시됩니다. 복사해 Muse와의 대화에 붙여 넣으면 됩니다.
  - 데스크톱은 `awaiting_muse_ack` 안내 아래에 「Muse에게 보낼 알림 복사」 버튼을 추가했습니다(`task-meta.ts`의 `buildMuseHandoffNotice`). 원격 승인 콘솔의 `/approval/api/state`에 `awaiting_muse_handoffs`(전송이 승인되어 Muse 수령을 기다리며 작업·스페이스 모두 보관되지 않은 역방향 인계, `short_code`와 `token_id` 포함, 최신 최대 32건 유지)를 추가했고, 콘솔은 대상 Muse 라벨이 표시된 복사·닫기 가능한 알림 카드를 보여 줍니다. 어디에서 승인해도 카드가 나타나며 같은 페어링 기기·`run_id` 세션에서는 새로고침 후에도 닫힘 상태를 유지하고, Muse가 수령하면 자동으로 사라지며 기록을 정리하고, 로그아웃이나 `run_id` 전환 시 닫힘 상태도 초기화됩니다. MuseDisplay 같은 페어링된 클라이언트도 같은 목록을 읽을 수 있습니다. 문구는 화면 언어(중국어, 영어, 일본어, 한국어)를 따르며 토큰이나 도메인은 포함하지 않습니다.
  - `/approval/api/state`에 `recent_muse_results`도 추가했습니다. 최근 24시간 안에 Muse가 결과를 돌려준, 작업·스페이스 모두 보관되지 않은 역방향 인계(`task_id`, `short_code`, `token_id`, 제목, `completed` / `failed`, UTF-8 경계를 지켜 600바이트로 자른 요약, 반환 시각, 최신 최대 30건을 오름차순 유지)를 제공하여 MuseDisplay 같은 페어링된 클라이언트가 정확히 라우팅하고 결과 도착을 알려 줄 수 있습니다. 전체 결과는 기존처럼 작업 상세에서 읽습니다.
- **2단 분할 변경 로그 대화 상자 및 점진적 스크롤 로딩 개편**: 앱 내 「변경 로그」를 월별 그룹 버전 사이드바와 테두리 없는 시맨틱 분류 배지(보안 / 추가 / 개선 / 수정 / 릴리스)·세로 타임라인 레이아웃으로 개편했습니다. 초기 배치 렌더링과 하단 도달 시 자동 추가 로딩, 이전 버전 클릭 시 자동 확장 이동 및 스크롤 연동 강조를 지원하며 버전별 「세부 정보 펼치기 / 세부 정보 접기」(하위 기술 항목도 보조 타임라인 선 위에 정렬)를 유지합니다. 업데이트 가능한 새 버전이 있으면 초록색 「최신 버전」 배지, 클릭 또는 스크롤 시 사라지는 사이드바 알림 점, 우측 하단 「지금 업데이트」 버튼을 표시하고 최신 상태에서는 불필요한 하단 바를 숨깁니다.
  - `src/index.css`에 보라색 개선 배지 토큰(`--status-improve`, `--improve-surface`, `--improve-foreground`)과 시인성이 높은 스크롤바 토큰(`--scrollbar-thumb-strong`, `--scrollbar-thumb-strong-hover`)을 추가하고, `src/components/changelog-dialog.tsx`에 `IntersectionObserver`+스크롤 임계값 폴백 기반 점진적 렌더링, `localStorage` 기반 읽음 상태 영속화, 좁은 화면용 버전 선택 드롭다운, 단일 버전 `mode="release"` 레이아웃을 구현했으며 `src/lib/messages.ts`의 4개 언어 문구를 동기화했습니다.
- **구조화된 인계 메모, 반복 인계 상한 보호 및 협업 화면 사용성 개선**: 협업 작업에서 검증된 무효 방안, 저장소 외부 작업 기록, 미검증 항목, 다음 단계를 남길 수 있으며 여러 차례 Agent가 바뀌어도 이전 기록이 덮어씌워지지 않습니다. 반복 인계가 상한에 도달하면 자동 인계를 멈추고 데스크톱 수동 확인으로만 재개할 수 있으며(직전 인계 스냅샷과 수동 인계 메모를 모두 보존), 짧은 작업 번호(`#1`), 오래된 전환 대화 상자 충돌 검증, 너비 조절 가능한 작업 스페이스 사이드바, 빈 기본 스페이스 하단 자동 정렬, 선명한 벡터 도트 그리드와 커서/중앙 기준 줌도 함께 개선했습니다.
  - `core/agent_tasks/{model,store,collaboration,runtime,handoff}.rs`에서 작업 단위 유계 누적 기록(`failed_attempts` 최대 10건 중복 병합 및 초과 생략 카운터 `failed_attempts_dropped`, `side_effects` 최대 12건 대소문자 구분 대상 중복 판별·`reversible == false` 우선 보존·생략 경고 카운터, `handoff_count` / `max_handoffs` 기본 4회 도달 시 `EscalatedToUser`로 전환하고 `desktop:local`만 수동 재개 가능·재작업 상한 유지)과 최신 스냅샷 `PreviousAttempt`(`user_note`·`next_step`·`unverified`·`pointers`·`head_commit`·`auto_drafted`, 재개 시 Git 증거 일괄 갱신 및 수동 메모 분리 저장)를 분리하고, 단조 증가 짧은 작업 코드를 `short-code-seq.json`에 원자적으로 영속화(API·MCP·UI 전반을 `#N`으로 통일하고 기존 `T-N` 파싱 호환, `u64::MAX` 중복 방지)했습니다.
  - 기존 `muselink_release_task` 및 `muselink_submit_result` MCP 도구에 선택 필드를 확장(도구 개수를 유지하면서 배열 상한·제어 문자 제거 후 비어 있음 여부·200자 식별자 상한을 사전 검증하고 초과 시 상태를 변경하지 않고 명시적 오류 반환)하고 `claim_task`의 `boundary_notice`에 보고 전 Git 상태 검증과 생략 경고를 추가했습니다. `requeue_agent_task`에 `expected_change_seq` 낙관적 동시성 검증과 검증 후 CLI 중지 순서를 적용했으며, `task-detail.tsx`·`task-sidebar.tsx`·`task-canvas.tsx`·`task-meta.ts`·`pages/tasks.tsx`·`index.css`·`i18n.tsx`와 4개 언어 UI에 기본 접힘 「인계 메모」(Agent 자체 보고 명시 및 비가역 작업만 경고), 전환 대화 상자의 최신 상태 동기화, 감지된 도구명을 포함한 별도 창 중지 안내, `#4D4D52` 리사이즈 테두리, 16px SVG 벡터 도트 그리드와 기준점 줌을 반영했습니다.

### 개선
- **협업 작업 상세 헤더 정리 및 확인 질문 오클릭 방지**: 작업 상세(목록 보기 및 캔버스 서랍)에서 짧은 작업 번호(`#5` 등)를 제목 앞에 인라인으로 배치해 사이드바·캔버스 카드와 통일하고, 부제목 끝에 항상 붙던 「자체 보고·미검증」 접미어를 제거해 툴팁과 API 메타데이터로 정리했습니다. 또한 Agent 확인 질문의 프리셋 옵션을 「단일 선택 강조 + 전송 확인」 2단계로 변경해 실수 클릭으로 즉시 상태가 바뀌는 것을 방지하고, 하단 입력창에서 직접 답변할 수 있음도 안내합니다.
  - `src/components/tasks/task-detail.tsx`에서 목록 `<h2>`와 서랍 `<h3>`의 인라인 코드 접두사 및 긴 제목 줄바꿈을 정비하고 `src/lib/messages.ts`의 미사용 키 정리와 4개 언어 `README*.md` 보안 경계 문구를 동기화했습니다. 확인 옵션을 `role="radiogroup"` / `role="radio"` 선택 흐름으로 전환해 재클릭/`Esc` 해제, 작업·상태·미답변 목록 변경 시 자동 초기화, 하단 직접 입력 시 선택 해제, 전송 실패 시 선택 유지를 지원합니다.

### 수정
- **토큰 취소/비활성화 시 쓰기 충돌로 인한 활성 작업 잔류 및 보관·비활성 상태 작업 승인 문제 수정**: 토큰을 취소·비활성화하거나 협업 권한을 회수할 때 작업 파일이 일시적으로 잠겨 있더라도 취소 저장 실패를 무시하지 않고, 잠기지 않은 다른 작업은 개별 취소한 뒤 잠금 해제 후 재시도·권한 재활성화 전 점검·서비스 재시작 시 남은 활성 작업을 자동 보상 취소합니다(이미 반환된 결과 이력은 유지). 또한 보관된 작업·스페이스 및 협업 기능 꺼짐 상태에서의 승인 요청을 차단합니다.
  - `core/agent_tokens.rs`·`core/access_runtime.rs`·`core/agent_tasks/model.rs`에 영속 교체 세대 `rotation_epoch` / `token_rotation_epoch` 및 `token_task_revocation_reason_for_task`를 추가하고(토큰 교체 시 토큰 저장소와 함께 원자적으로 기록되어 작업 메타데이터와 원장이 동시에 잠긴 뒤 재시작해도 교체 전 잔류 작업만 정확히 보상 취소하고 교체 후 새 작업을 보존), `core/agent_tasks/{store,runtime}.rs`에 영속 보상 원장 `pending-revocations.json`(동기화·기록·정리·재활성화 전 점검마다 디스크 형식을 재검증해 부재·일시 읽기 불가·손상을 엄격히 구분하고 시작 시·실행 중 손상 모두 원본 파일과 메모리 미저장 항목을 보존한 채 복구를 차단하며 정리 저장 실패도 명시 반환), 단일 작업 엄격 재로드 `load_single_task`, 디스크 작업 디렉터리 스캔 `list_disk_task_ids`(시작 시 누락된 작업 감지·보상)를 도입했습니다. `revoke_token_tasks` / `revoke_rotated_token_tasks` / `revoke_all_tasks`가 `Result<usize, TaskError>`를 반환하도록 변경해 일괄 저장 실패 시 의존 전파를 분리한 개별 폴백(잠긴 하위 작업이 쓰기 가능한 상위 작업을 되돌리지 않음)과 전역·토큰별 멱등 정합성 점검 `reconcile_revoked_tokens` / `reconcile_revoked_token` 및 종료 전 플러시 `flush_pending_revocations`를 구현했습니다. `service.rs`의 시작 시 점검·종료/업데이트 전 플러시·재시도 보상·대상 토큰별 재활성화 전 차단·안전 정리 보장·경고 로그 병합과 `collect_pending_approvals` / `decide_approval` 차단 및 Windows 파일 잠금 회귀 테스트를 보강했습니다.
- **작업 저장 롤백, 제자리(In-place) 인계 Diff 기준선 및 보관 스페이스·활성 상한 일관성 강화**: 작업 메타데이터 쓰기가 실패할 때 메모리 상태와 이벤트 순번이 어긋나던 문제를 수정하고, 제자리 모드에서 여러 Agent가 같은 파일을 이어 수정해도 최종 검토 Diff 목록에서 누락되지 않도록 개선했습니다. 또한 보관된 스페이스 가시성과 활성 작업 상한 판정을 등록·보관·복원·재개·자동 실행 전반에 걸쳐 통일했습니다.
  - `core/agent_tasks/{runtime,store}.rs`의 `flush`에 커밋 스냅샷(`committed_*`)과 역순 보상 로그 기반 전체 롤백을 구현해 다중 작업 `meta.json`·`events.jsonl`·`spaces.json`·`idempotency-index.json` 중 어느 하나라도 실패하면 디스크와 메모리를 모두 복원(watch 알림과 콜백은 상태 락 해제 후 실행하고 시작 복구 시 `events.jsonl` 최대 순번과 동기화)했습니다. `claim_task`와 `git_ops.rs::resolve_handoff_baseline`에서 제자리·동일 디렉터리 외부 워크트리 인계 시 초기 Git 기준선을 유지(히스토리 재작성 후에도 초기 기존 변경 필터 보존)하고, `collect_git_evidence`에서 `rev-parse HEAD` 및 `git log` 실패도 불완전 수집으로 표시하도록 보강했습니다.
  - `RuntimeState::is_effectively_archived`와 `ensure_active_capacity_for`를 공통화해 보관된 스페이스를 명시한 작업 등록을 차단하고 자동 실행 후보·트레이 집계에서 제외했으며, 대기 작업이나 스페이스를 보관하면 활성 정원이 즉시 반환되고 에스컬레이션 재개·보관 복원 시에도 `max_active_tasks` / `max_inbox_handoffs` 상한을 일관 적용합니다.

## [v0.7.1] - 2026-12-18

### 보안 수정
- **토큰의 협업 작업 권한을 꺼도 일부 작업 API를 호출할 수 있던 권한 검증 누락 수정**: 로컬 폴더 읽기/쓰기 권한을 유지한 채 특정 Muse 토큰의 「협업 작업」 권한을 명시적으로 끈 경우에도 작업 등록, 상태 조회, 결과 조회, 인계 파일 읽기, 응답, 취소 등 모든 협업 엔드포인트를 일관되게 차단하도록 수정했습니다. 협업 권한만 단독 해제할 때도 해당 토큰의 진행 중인 작업을 즉시 취소하며 롱폴링 반환 전 권한을 재검증합니다.
  - `core/api.rs`에 `ApiState::agent_tasks_for`를 추가해 9개 `/agent/v1/agent-tasks*` 엔드포인트 전체에 일괄 적용하고, `agent_task_status` 롱폴링 대기 종료 후 `access_guard` 하에서 토큰 신원과 `available_for`를 재검증(권한 해제 시 캐시 본문 없이 401 반환)하도록 보강했습니다. `core/agent_tasks/runtime.rs`의 `available_for`를 네트워크 별칭 검사와 정렬하고 `submit_task`에 심층 검사를 추가했으며, `service.rs::update_agent_token`에서 `scopes.agent_tasks` 단독 비활성화 시에도 `revoke_token_tasks`를 호출하도록 수정했습니다.

### 추가 및 개선
- **로컬 CLI 실행 도구의 사용자 지정 실행 파일 경로 지원** ([#61](https://github.com/Aenvo/MuseLink/issues/61), [@AiLee77](https://github.com/AiLee77) 제안): 「Agent 연결」 페이지의 자동 실행 영역에 「사용자 지정 경로」 패널을 추가해 포터블 Codex(예: Codex Desktop 포터블 패키지의 `resources\codex.exe`)나 시스템 `PATH` 밖에 설치된 Claude Code / Codex CLI를 직접 선택·검증하고 언제든 자동 감지로 복원할 수 있습니다.
  - `profile.rs`에 `DesktopState.agent_task_cli_paths`(데스크톱 로컬 설정 전용, `/agent/v1`·`/approval` 쓰기 불가)를 추가하고, `cli_runner.rs`에 정적 경로 검증(절대 경로 필수, 네트워크 공유 경로 및 비실행 파일 차단)과 4초 무창 읽기 전용 프로브(`codex exec --help` / `claude --version`, Windows `ChildJob` / Unix `setsid`+`killpg` 프로세스 트리 회수)를 구현해 데스크톱 GUI 런처 오선택이나 응답 없는 프로그램을 차단하며, 사용자 지정 경로가 유효하지 않을 때 `PATH`로 암묵적 폴백하지 않고 명확히 안내합니다.
  - `access_runtime.rs`의 동적 쓰기 보호를 외부 검색과 사용자 지정 CLI 소스로 분리하고 `service.rs` 저장 흐름을 직렬화했으며, 원본 경로·Windows 긴 경로 표기·심볼릭 링크 실제 대상을 모두 쓰기 보호에 등록했습니다(대상 해석 실패나 네트워크 공유 경로는 fail-closed 차단). Windows 배치 실행은 `cmd.exe /D /S /C` 표준 따옴표 래핑과 메타문자 차단을 적용해 공백 포함 경로와 인자를 안정적으로 전달하며, `pick_executable`의 도구별 대화 상자 제목·Windows 실행 파일 필터 및 4개 언어 UI 문구를 동기화했습니다.
- **macOS 마운트된 네트워크 볼륨 선택 UI·상태 표시·WebDAV 쓰기 및 격리 지원**: macOS에 마운트된 SMB / NFS / AFP / WebDAV 등 원격 볼륨을 「권한」 화면에서 바로 선택하고 마운트 상태와 Finder 재연결 안내를 확인할 수 있습니다. 쓰기 가능한 WebDAV 공유의 파일 생성·덮어쓰기를 지원하며, 기본 명령 실행 차단·상주 스캔 제외·언마운트 및 동명 로컬 디렉터리 출현 시 권한 유지와 격리를 적용했습니다.
  - `core/access.rs`에 macOS용 `libc::statfs` 경계 검사 기반 `f_fstypename` 및 `MNT_LOCAL` 판별을 구현(APFS·HFS+·ExFAT 및 로컬 FUSE 볼륨은 로컬 유지, 언마운트 시 `/Volumes`로 폴백 금지)하고, `core/access_runtime.rs`에서 `network_roots`와 `folder_network_aliases`의 네트워크 출처 바인딩을 지속 유지(언마운트 경로에 동명 로컬 디렉터리가 생겨도 재시작·타 폴더 저장 시 권한을 잃지 않으며 읽기·쓰기·검색·역방향 인계·`exec`를 fail-closed 차단하고 재마운트 시 자동 복구)하며, 락 내부 판별은 비차단 `getfsstat(MNT_NOWAIT)` 최심 마운트 조회로 통일해 UI 멈춤을 방지했습니다.
  - `core/handle/unix.rs`에서 macOS WebDAV 원자적 쓰기를 수정(`fstatfs`로 WebDAV를 확인하고 `F_FULLFSYNC`가 `ENOTTY`를 반환한 경우에만 동일 fd로 `fsync` 후, 쓰기 잠금 해제 뒤 검증된 부모 디렉터리 핸들에서 `O_NOFOLLOW`로 다시 열어 동일성을 검증하고 `renameat` 실행)했으며, `lib.rs`와 `network-folders.tsx`에 `list_network_mounts`·`open_network_finder`·공유 선택 대화 상자를 추가했습니다.
- **수동 병합 충돌 해결 후 관리형 Worktree 상태 자동 동기화 수정**: 관리형 Git Worktree 자동 병합에서 충돌이 발생한 뒤 사용자가 터미널에서 수동으로 충돌을 해결하고 커밋하면, MuseLink가 해당 작업 브랜치가 대상 브랜치에 병합되었음을 자동 감지해 목록과 상세 화면을 모두 동기화하여 보관/정리 시 미병합으로 오판하지 않습니다. 능동 병합 시에도 주 저장소가 기록된 대상 브랜치에 있는지 먼저 검증합니다.
  - `ManagedWorktreeState`에 `target_branch`를 기록하고 `core/agent_tasks/git_ops.rs`의 `is_worktree_branch_merged`와 `merge_managed_worktree_with_title`에서 `MERGE_HEAD`·`REBASE_HEAD`·`CHERRY_PICK_HEAD`·`REVERT_HEAD`·`rebase-merge`·`rebase-apply` 중간 상태(단일 `--git-dir` 조회 + 로컬 존재 확인)와 detached HEAD를 차단하며, 능동 병합 전 현재 브랜치 일치 확인과 병합 후 조상 관계 검증을 수행합니다. 목록/상세 동기화 결과 재사용과 자동 실행의 경량 대기 후보 목록 조회로 중복 Git 호출을 대폭 줄이고 프런트엔드 `pages/tasks.tsx` 선택 동기화에 연동했습니다.
- **진입점 자가 진단 연결 실패(`stage=connect`) 루프백 점검 안내 보강** ([#39](https://github.com/Aenvo/MuseLink/issues/39)): 연결 단계에서 실패할 때 먼저 `ping 127.0.0.1`로 로컬 루프백을 확인하도록 안내하고, Windows에서는 관리자 권한으로 Windows 방화벽을 껐다가 다시 켜 WFP 필터 테이블을 재구성하는 해결 방법도 함께 제시합니다.
  - `lib.rs`에 `stage_connect_error_message`를 분리해 4개 언어 안내 문구와 단위 테스트를 추가했습니다.
- **로컬 Agent 브랜드 아이콘 확장·24px 테두리 없는 표시 및 클라이언트 식별 정확도 개선**: 「Agent 연결」 및 협업 작업 화면에 CodeBuddy, WorkBuddy, CommandCode, Hermes, Ollama, OMP, Pi, Qwen, ZCode, Zhipu, Anthropic 등 11종 브랜드 아이콘을 추가하고, 연결된 Agent 목록 아이콘을 24px 테두리·배경 없는 형태로 확대(사이드바 아이콘도 함께 정리)해 식별 정확도와 다크 테마 시인성을 높였습니다.
  - `core/mcp_server.rs`에서 범용 SDK 이름일 때 `clientInfo.title`로 폴백하도록 보강하고 `User-Agent` 토큰 매핑을 확장했으며, 프런트엔드와 백엔드 모두 구체적 클라이언트/IDE 브랜드를 하위 모델 제공사명보다 우선하면서 토큰 경계 매칭으로 통일(`copilot`·`api`가 `pi`, `ZCode GLM`이 `zhipu`로 오인되는 문제 차단)하고 `antigravity.svg`·`hermes.svg` 등 다색/복합 SVG를 정적 에셋으로 분리해 그라데이션 ID 충돌과 반복 필터 합성 부담을 없앴습니다.
- **로컬 CLI 실행 호환성 강화 및 상태 스냅샷 성능 최적화**: Claude Code와 Codex의 비대화형 권한 호환성, 미수령 종료 검증, 원자적 동시 실행 상한 및 종료 작업 연동 회수를 강화하고, 상태 폴링 중 반복 디스크 스캔과 락 내부 시스템 호출을 제거했습니다.
  - `core/cli_runner.rs`, `service.rs`, `local-mcp-card.tsx`에서 Claude `WorkspaceAuto`에 `--allowedTools mcp__muselink__*`, Codex `WorkspaceAuto` 및 기본 설정 스니펫에 `-c approval_policy=never`와 `muselink` 서버 전용 `default_tools_approval_mode = "approve"`를 적용했습니다. 종료 코드 `0` 이후에도 작업 수령 여부를 재확인(미수령 시 실패로 전환하고 MCP 승인/설정 안내 표시)하고 `NO_COLOR=1`/`FORCE_COLOR=0`·ANSI 제거·`stdin` 취소 지원·파이프 종료 타임아웃을 추가했으며, 자동 실행 동시 상한(`MAX_CONCURRENT_AUTO_RUNS = 2`)을 단일 임계 영역에서 원자적으로 보장하고 일시적 시작 실패에 제한 횟수 재시도를 제공합니다.
  - `core/agent_tasks/runtime.rs`에서 `archived_bytes`를 60초 TTL로 캐싱해 매 스냅샷의 재귀 디스크 집계를 제거하고, `core/access_runtime.rs`에서 `network_root_aliases`를 사전 캐싱해 락 내부 macOS `statfs` 호출 위험을 없앴으며, `service.rs`의 SCM 조회 및 로그 용량 집계에도 세대 번호 기반 15초 캐시(로그 삭제 시 즉시 무효화 및 동시 구버전 스냅샷 덮어쓰기 방지)를 추가했습니다.
- **Muse가 역방향 인계 결과를 로컬 Agent에 돌려줄 수 있도록 개선** ([#63](https://github.com/Aenvo/MuseLink/pull/63), [@sukesan666](https://github.com/sukesan666) 기여): 로컬 Agent가 보낸 역방향 인계를 마치면(또는 완료하지 못하면) Muse가 같은 작업에 결과 요약을 돌려줄 수 있습니다. 로컬 Agent는 결과를 기다릴 수 있고, 데스크톱 작업 상세에도 표시됩니다.
  - `POST /agent/v1/agent-tasks/{task_id}/muse-result`를 추가했습니다(`{"summary","outcome":"completed"|"failed"}`, 요약 최대 16 KiB, 한 번만 제출 가능, 같은 내용 재전송은 멱등, 수령 전이면 수령 확인도 함께 처리). 결과는 `muse_result`로 상태, 상세, MCP `muselink_get_task` / `muselink_poll_reply`에 나타나며, `muselink_poll_reply`는 수령 확인 후에도 결과가 올 때까지 기다립니다. 작업 상태(`muse_acked`), 의존성 판정, 토큰 공개 범위는 바뀌지 않았고, 4개 언어 Muse 연결 안내와 MCP 도구 설명도 갱신했습니다. Muse 처리 대기 중인 역방향 인계에는 목록과 상태에 다음에 호출할 API를 알려 주는 `respond_hint`를 붙여, 연결 안내가 오래된 Muse도 따를 수 있도록 했습니다.

### 개선 및 수정
- **Muse가 작업 목록에서 역방향 인계 본문을 바로 읽을 수 있도록 개선** ([#62](https://github.com/Aenvo/MuseLink/pull/62), [@sukesan666](https://github.com/sukesan666) 기여): 사용자 승인을 거쳐 로컬 Agent가 Muse에 보낸 역방향 인계의 본문과 첨부 파일 목록이 이제 작업 목록, 단일 작업 상태, 수령 확인(ack) 응답에 포함되어, Muse가 본문을 승인 콘솔에서만 볼 수 있다고 오해하지 않습니다. 4개 언어 Muse 연결 안내에도 「본문과 첨부를 읽고, 수령을 확인한 뒤 작업」하는 흐름을 명시했습니다.
  - `agent_to_muse` 방향 작업에만 적용: `GET /agent/v1/agent-tasks` 각 항목에 `summary`(4 KiB 초과 시 잘라 내고 `summary_truncated` 표시)와 `handoff_files`(상대 경로)를 추가하고, `GET /agent/v1/agent-tasks/{task_id}`와 `POST .../ack`에는 전체 `summary`, `summary_truncated`, `handoff_files`(크기와 SHA-256 포함)를 추가했습니다. Muse → Agent 방향의 결과 본문은 기존대로 피드의 `result_summary`(검토 대기 시)와 `/result`로만 제공되며, 공개 범위와 토큰 판정은 바뀌지 않았습니다.

## [v0.7.0] - 2026-12-17

### 신규 기능 및 개편
- **클라우드 Muse × 로컬 코딩 Agent 양방향 협업 워크벤치(Beta)**: 제어된 로컬 대기함과 루프백 전용 로컬 MCP를 통해 Muse가 PC에 설치된 기존 코딩 Agent(Claude Code, Codex, Antigravity, Cursor 등)에 작업을 지시할 수 있습니다. 작업 공간, 연쇄 차단 기능이 포함된 대화형 DAG 의존성 캔버스, 독립 Git Worktree 및 객관적 Diff 검토, 계획 승인·확인 질문 응답, 진행 중 Agent 인계, 최대 10 MiB 이미지/파일 역방향 인계, 로컬 CLI 실행 및 병합 충돌 복구 가이드를 제공합니다.
  - `core/mcp_server.rs`, `core/cli_runner.rs`, `core/agent_tasks/`(`runtime.rs`, `git_ops.rs`, `handoff.rs`, `collaboration.rs`, `inspection.rs`, `store.rs`, `trash.rs`)를 추가했습니다. 로컬 MCP는 `127.0.0.1` 전용 및 독립 `mcp_` 토큰으로 동작하며 일회성 프로브 연결을 제외한 클라이언트 추적·기록 삭제·토큰 교체 시 세션 정리, 토큰별 `scopes.agent_tasks` 제어, Worker 신원의 자가 보고/미검증 명시 및 MuseLink가 독립 수집한 Git 증거 기반 검수를 구현했습니다.
  - 선행 작업 실패 시 연쇄 차단과 개별 해제, 재시작 중단(stale) 감지 및 개요 알림, 인계 시 기존 인계 파일과 이전 요약 자동 묶음, 승인 전 역방향 인계(Agent → Muse) 비공개 격리, 승인 폴더 및 작업 소유 worktree/handoff 읽기 전용 소스 허용(`.git`·자격 증명·`record.json` 차단), 검수 완료 worktree 자동 커밋 후 병합 및 유형별 충돌 안내를 지원합니다.
- **좌측 사이드바 워크벤치 개편 및 Windows 프레임리스 다크 타이틀 바** ([#60](https://github.com/Aenvo/MuseLink/issues/60)): 접이식 좌측 내비게이션 레일과 44px 상단 바로 데스크톱 UI를 개편하고, Windows(설치판·포터블 모두)를 프레임리스 다크 타이틀 바로 전환해 다크 모드에서 밝은 기본 타이틀 바 때문에 창 제어 버튼이 보이지 않던 문제를 해결했습니다. 「개요」에는 중복 없는 3가지 집계(확인 필요 / 로컬 수락 대기 / 실행 중)와 로컬 MCP 상태를 전면 배치했습니다.
  - `App.tsx`, `index.css`, `pages/overview.tsx`, `pages/tasks.tsx`, `components/tasks/*`를 개편하고 `tauri.windows.conf.json`과 사용자 지정 창 제어 바를 추가했습니다. 캔버스 우측 상세 드로어 너비 드래그 조절(`320px–680px` 저장), 같은 공간의 다수 대기 작업 일괄 확인, 추천순·자연 줄바꿈 확인 질문 빠른 응답, 시스템 알림 클릭 시 해당 작업 바로 이동을 구현했습니다.
- **원격 명령 실행과 분리된 협업 작업 원격 승인 지원**: 원격 명령 실행을 끈 상태에서도 「권한」에서 `/approval` 원격 승인 콘솔을 독립 활성화해 휴대폰이나 다른 기기 브라우저에서 Muse 협업 작업과 역방향 인계를 실시간 승인할 수 있습니다.

### 개선 및 수정
- **백그라운드 트레이 갱신 및 숨겨진 창 이벤트 전송 최적화** ([#55](https://github.com/Aenvo/MuseLink/issues/55)): 정기 상태 점검에서 표시 내용에 변화가 없으면 시스템 트레이와 메뉴의 네이티브 갱신을 건너뛰고, 메인 창이 아직 생성되지 않았거나 트레이에 숨겨진 동안에는 WebView로의 `bridge-log`·`bridge-snapshot` 전송을 중단합니다. 메인 창을 다시 열면 최신 스냅샷을 즉시 보강 전송하고 로그도 순번 기준으로 누락분 없이 보완합니다.
  - `tray.rs`에 `TrayRenderState` / `TrayRenderCache` 차분 비교를 도입해 변경이 없는 주기에서는 `run_on_main_thread` 예약과 플랫폼 위젯 호출 자체를 생략하고 갱신에 성공한 항목만 캐시에 반영하도록 했습니다. `lib.rs`에서는 원자적 `MainWindowVisibility`로 메인 창 표시 상태를 추적해 Tokio 워커의 주기적 네이티브 창 상태 조회를 제거하고, `open_main` 또는 숨김 해제 포커스 복원 시 최신 `bridge-snapshot`을 즉시 재전송합니다.
- **Tauri 2.13 런타임 정렬 및 안정성 강화**: 프런트엔드와 Rust 의존성을 Tauri `2.13`으로 통일하고 앱 종료 시 로컬 MCP 서버와 관리 하위 프로세스를 깔끔하게 정리하도록 강화했습니다. 폴더 권한 모드의 역방향 인계 권한 검사, 원격 승인 콘솔 이중 PIN 입력 포커스 유지, 4개 언어 타임라인/상태 문구도 함께 수정했습니다.
  - `service.rs::shutdown()`에서 `stop_local_mcp().await` 완료를 대기하도록 보강하고, `remote_approval_assets/app.js`의 `renderPending()` 변수 참조 오류 수정 및 Playwright 회귀 테스트를 추가했습니다. `cli_runner.rs`의 Codex CLI 인수를 `exec --sandbox workspace-write --skip-git-repo-check -`로 맞추고 `access_runtime.rs`의 역방향 인계 소스 검증을 `Operation::Read`와 작업 소유 worktree 경계로 통일했습니다.

## [v0.6.6] - 2026-12-15

### 신규 기능
- **검색 엔진 선택 및 제어형 외부 검색 명령(JSON v1 프로토콜)** ([#56](https://github.com/Aenvo/MuseLink/issues/56), [@Dusk541](https://github.com/Dusk541) 제안): 「설정 → 데이터」에 검색 엔진 선택기를 추가해 **자동**, **내장 인덱스만 사용**(전환 즉시 관리형 Everything 프로세스를 종료해 상주 메모리 회수), **외부 검색 명령**을 지원합니다. Arke, Listary 등 기존 전체 검색 도구를 사용하는 환경에서 로컬 명령을 연결할 수 있으며 **검색 테스트** 버튼과 실패 시 내장 인덱스 자동 대체 옵션을 제공합니다.
  - 크로스 플랫폼 JSON v1 stdin/stdout 프로토콜(`stdin`: `{"version":1,"query","regex":false,"case_sensitive":false,"extensions":[...],"limit","roots"}`, `stdout`: `{"paths":[...],"complete":true}`·`{"entries":[{"path":...}]}`·경로 배열·구조화 오류 `{"error":{"code","message"}}`)을 `core/external_search.rs`에 구현했습니다. 셸을 거치지 않는 `argv` 배열 실행, `env_scrub` 기반 민감/`MUSE_*` 환경 변수 제거, 2.5초 시간 초과 및 8 MiB 출력 제한, Windows `ChildJob` / Unix `setsid`+`killpg` 프로세스 트리 정리를 강제합니다.
  - 설정 변경은 로컬 데스크톱 IPC로만 제한되며(`/agent/v1`·`/approval` 쓰기 경로 없음), `AccessRuntime`이 지정된 실행 파일과 인수 내 로컬 스크립트를 동적으로 `write_protected`에 추가해 쓰기 권한을 가진 Muse의 변조를 차단하고, 반환된 모든 후보 경로는 `search.rs::external_entry`를 통해 승인 루트·민감 경로 제외·하위 폴더 토큰·심볼릭 링크/리파스 검증을 거칩니다.

### 수정
- **`git -C <dir>` 및 하위 명령 `-c`/`-C` 오분류 수정 및 Git 정책 검증 강화** ([#57](https://github.com/Aenvo/MuseLink/issues/57), [@quinnmacro](https://github.com/quinnmacro) 제보): 직접 실행 모드의 Git 인수 분류가 대소문자와 전역/하위 명령 위치를 엄격히 구분하도록 수정해 작업 공간 내 `git -C <dir> status`, `git switch -c`, `git commit -C`, `git grep -c` 같은 일반 명령이 매번 단일 승인을 요구하던 문제를 해결하고, 공백 없는 `-c<key>=<val>`·`--config-env`·`--upload-pack` 설정 주입 우회도 함께 차단했습니다.
  - `core/exec_policy.rs`에 원본 대소문자를 유지하는 공용 파서 `parse_git_invocation`과 작업 공간 경계 검증 `evaluate_in_workspace`를 추가하고 `core/exec_runtime.rs`에 연결했습니다. 전역 `-C`는 상대 하위 경로와 `canonicalize_direct` + `within`으로 승인 작업 공간 내부임이 확인된 절대 경로만 허용하며 `..`·접두사 충돌·작업 공간 외부·심볼릭 링크/정션 탈출 및 `.git/hooks` 등 민감 디렉터리를 차단합니다. 또한 `-C` 디렉터리 인수를 소비해 하위 명령 위장을 막고 `is_read_only_direct`를 통합해 읽기 전용 `git -C` 명령이 읽기 전용 샌드박스 빠른 경로를 타도록 맞췄으며, `-c<k>=<v>`·`--config-env`·`--upload-pack`·`--receive-pack`·`clone --config`/`-c`·`archive --exec`을 차단합니다.
- **시작 실패 시 비정상 종료 코드 반환 및 Linux 그래픽 환경 사전 검사** ([#55](https://github.com/Aenvo/MuseLink/issues/55), [@julian-lin-labs](https://github.com/julian-lin-labs) 제보): 시작 프로필 탐색 실패, 데스크톱 앱 초기화 실패 또는 Linux에서 사용 가능한 X11/Wayland/GTK 세션이 없을 때 표준 오류(stderr)와 실행 로그에 명확한 오류를 기록하고 0이 아닌 종료 코드로 깔끔하게 종료하도록 수정했습니다. 상태 `0` 종료나 반복적인 `SIGABRT` 코어 덤프를 방지하여 systemd `Restart=on-failure`가 정상 작동합니다.
  - `lib.rs`에서 `RuntimeProfile::discover()`와 `tauri::Builder::build()` 실패 시 실행 로그 및 `stderr` 기록 후 종료 코드 `1`로 종료하도록 변경하고, `RunEvent::ExitRequested`에서 기존 종료 코드를 그대로 전달하도록 수정했습니다. Linux에서는 Tauri 초기화 전 `DISPLAY`/`WAYLAND_DISPLAY` 확인 및 `RTLD_DEFAULT`/`libgtk-3.so.0` 기반 `gtk_init_check` 사전 프로브를 수행합니다(심볼을 찾지 못하면 조용히 건너뛰어 일반 데스크톱 실행을 막지 않습니다).

## [v0.6.5] - 2026-12-14

### 개선
- **네이티브 스트리밍 아카이브 로그 내보내기 및 수집 범위 메타데이터**: 「이전 기록 아카이브 포함」을 켜면 Rust 백엔드에서 보관 로그를 직접 스트리밍 필터링해 파일로 저장하므로 대용량 IPC 메모리 사용을 줄이고, 환경 스냅샷에 수집 범위 메타데이터를 기록합니다. 동기화가 일시 정지된 상태에서도 목록은 고정된 채 최신 일치 로그를 내보낼 수 있습니다.
  - `log_history.rs`와 `open_log_history` / `preview_log_history` / `close_log_history`를 추가했습니다(단일 패스 메타데이터 색인, 15분 세션 만료, 창 닫힘 시 자동 해제). CSV 이스케이프 전 경로/도메인 마스킹과 Windows OneDrive 바탕화면 등 리파스 폴더를 지원하면서도 심볼릭 링크 덮어쓰기를 차단하는 `handle::write_user_export_file`을 적용했습니다.
- **로컬 + 네트워크 혼합 검색 커서 페이지네이션 및 하위 폴더 토큰 격리**: 로컬 디스크와 SMB/UNC 네트워크 공유를 함께 검색할 때 커서 페이지네이션을 지원하며 인덱스나 권한 범위가 바뀌면 재조회를 요구합니다. 또한 하위 폴더로 제한된 Muse 토큰이 같은 루트의 다른 형제 폴더를 검색 결과에서 볼 수 없도록 격리했습니다.
  - `core/search/mixed.rs`와 `SearchIndex` 세대 카운터를 추가해 일회용 커서, 토큰별 커서 할당량, 48 KiB 응답 예산, 미인가 요청의 엄격한 `403 Forbidden` 유지를 구현했습니다. `AgentPrincipal::allows_relative_path`를 추가해 `access_runtime.rs` 검색 필터에서 강제 검증합니다.
- **시간 제한 권한 확인 요약 상단 고정, 호스트 기준 타이머 및 접근성 알림**: 데스크톱과 원격 승인 페이지의 카운트다운을 호스트 서버 시각 기준으로 통일하고, 좁은 창에서도 선택한 Muse·단계·기간을 확인하며 승인할 수 있도록 상단 요약을 배치했습니다(위험 설명과 키보드 포커스 관리 유지). 매초 타이머 갱신과 상태 변화 알림을 분리해 스크린 리더 간섭을 없앴습니다.
  - `src/components/grant-time.tsx`(`useServerTime`, `GrantTime`, `GrantAnnouncements`)를 추가하고 `use-bridge.ts` 및 `remote_approval_assets/app.js`에 `run_id` / `revision` 기반 순서 보장, 탭 복귀 시 최신 상태 재조회, 재페어링·로그아웃 시 이전 응답 무효화를 적용했습니다.

### 수정 및 보안 강화
- **시간 제한 권한 낙관적 동시성 검증 및 토큰 변경 시 원자적 작업 정리**: 권한 승인 제출 시 `run_id`와 대상별 `grant_version` / `grant_id`를 검증해 토큰 교체·권한 변경·덮어쓰기·재시작이 발생하면 `409`를 반환하고 재확인을 요구합니다. 토큰 수정·비활성화·교체·폐기와 관련 실행 작업 중단을 단일 잠금 임계 구역에서 원자적으로 처리합니다.
  - `core/exec_runtime.rs`, `core/access_runtime.rs`, `service.rs`, `core/remote_approval_api.rs`에 `GrantExpectation`, `*_and_reconcile` 메서드 및 단일 임계 구역 `submit()`을 도입하고, 승인·세션·시간 제한 권한의 이중 시계 만료 및 자동 정리를 통합했습니다.
- **3개 플랫폼 샌드박스 런타임 재확인 및 Windows 안전 로그 정리**: Windows에서 삭제된 Muse 로그 정리 직후의 공유 위반과 실패 시 잘못된 세대 증가를 수정했으며, 선택 삭제 전 토큰 저장소 검증을 강제하고 `token_id`가 없는 기록은 「연결되지 않은 Muse」로 분리해 보존합니다. 명령 실행 중 샌드박스 백엔드 오류가 발생하면 동시 실행 슬롯을 즉시 해제한 뒤 타임아웃이 있는 비동기 재확인을 수행합니다.
  - `core/audit.rs`에서 잠금 해제 전 임시 핸들 명시적 해제, Windows 배타적 사전 열기로 `STATUS_DELETE_PENDING` 방지, 초대형 로그 줄 보존 및 빈 아카이브 삭제를 구현했습니다. `core/sandbox/`에서 Windows `WRITE_RESTRICTED` 프로브 추가, Unix 래퍼 실행 권한 검사 및 Linux Landlock `ENOLINK` 오보고를 수정했습니다.
- **macOS 보안 강화 및 구형 Intel Mac·구버전 WebKit 호환성 개선** ([#54](https://github.com/Aenvo/MuseLink/pull/54)): 무음 자동 시작 시 알림 등록 경합을 수정하고, macOS Seatbelt에서 `.git/config`·`.git/config.worktree` 및 `.git` 생성/worktree 덮어쓰기를 차단했으며, ExFAT 쓰기 핸들 검증·`EPERM`/`EACCES` 오류 구분·개인정보 보호 설정 안내와 구형 Intel macOS(10.13+) 및 구버전 WebKit 런타임 호환성을 강화했습니다.
  - `lib.rs`에서 알림 등록 이후 `spawn_supervisor`를 시작하고 대기 중인 연결 전환 요청을 검증했습니다. `core/sandbox/macos.rs`에 `.git/config`·`.git/config.worktree` 및 `.git` 생성/worktree 덮어쓰기 거부 규칙을 추가하고, `core/handle/unix.rs`에 ExFAT 대응 실시간 핸들 검증을 적용했으며, `Cargo.toml`/`Cargo.lock`에서 `security-framework`를 `3.6.0`(`< 3.7`)으로 고정하고 `tests/mac-compat.sh`를 macOS 릴리스 워크플로에 연결했습니다. 프런트엔드에는 `src/lib/webkit.ts` 폴리필·`safari11.1` JS 빌드 타깃·`scrollTo` 안전 폴백을 추가했으며(완전한 데스크톱 UI 표시에는 macOS 13 이상 권장, 10.13–12.2는 구버전 WKWebView CSS 제약으로 스타일이 저하될 수 있음), 파일 권한 패널의 macOS 디스크 모드 안내를 「전체 디스크 접근 권한 설정」 단일 진입점으로 간결화했습니다(10.13에서는 개인정보 보호 기본 화면으로 폴백).

## [v0.6.4] - 2026-12-12

### 개선
- **샌드박스 재확인 및 자연스러운 복구** OS 샌드박스를 바로 다시 확인할 수 있으며 사용 가능해지면 기존 설정에 따라 명령 실행을 재개합니다.
  - 프로브는 타임아웃이 있는 블로킹 풀에서 실행되어 매 명령마다 재프로브하거나 비동기 워커를 막지 않습니다.
- **작은 창 대화상자 스크롤** 기존 컴포넌트 패턴과 라디오/체크박스 의미를 유지하면서 본문 스크롤과 하단 작업 버튼 고정을 지원합니다.
- **삭제된 Muse 로그 구분 및 선택 삭제** 로그 페이지와 내보내기의 Muse 필터에서 활성 Muse와 「삭제됨(기록)」을 분리해 표시하며, 삭제된 Muse를 선택하면 설정의 로그 지우기 대화상자로 바로 이동해 「삭제된 Muse 로그만 지우기」 또는 「모든 로그 지우기」를 선택할 수 있습니다.
  - `audit.rs`·`service.rs`에 `prune_deleted_muse_entries`와 `clear_logs(scope)`를 추가해 심볼릭 링크를 따라가지 않고 삭제된 토큰의 접근 로그와 보관 파일만 안전하게 정리하며, 활성 Muse·시스템 감사·실행 로그는 그대로 유지합니다.

### 수정
- **시간 제한 권한 선택** 선택 해제 후 새로 고치거나 토큰이 비활성화되어도 다른 Muse를 자동 선택하지 않으며, 다중 선택에서 전체 허용으로 전환할 때 Muse 하나를 다시 선택하도록 안내합니다.
- **선택 권한 회수** 권한 ID 단위로 회수 및 건너뛴 건수를 안내하며, 실행 중인 명령 기본 중단과 감사 로그 대상 기록을 유지합니다.
  - 서버가 단일 잠금 안에서 권한 ID를 검증해 신규·갱신·단계 변경·재발급 권한과 관련 작업·세션을 보호하며, 폴링 새로 고침 시 사용자의 중단/세션 체크 상태가 초기화되지 않습니다.
- **기간 입력** 데스크톱과 원격 모두에서 빈칸·소수·범위 밖의 값을 거부하며 대상·단계·기간을 변경하면 다시 확인합니다.
- **로그 일시 정지** 일시 정지 시점으로 시간 범위를 고정하고 새 로그 건수 집계에도 현재 필터를 그대로 적용합니다.
- **파일 권한** 마지막 항목 제거, 전환 미완료 또는 저장 실패 시 통합 알림으로 현재 적용 범위를 안내합니다.
- **명령 실행** 샌드박스 확인에 실패하면 설정을 유지한 채 일시 중지하고 복구 방법을 표시합니다.
- **원격 우선** 마지막 기기 연결이 끊긴 지 6초 후 아직 알리지 않은 유효 승인 대기 요청을 이 컴퓨터에서 한 번 알립니다.
- **로그 내보내기** 「이전 기록 아카이브 포함」을 켜서 이전 아카이브까지 검색할 수 있으며 읽기 오류 시 대화상자 안에서 바로 다시 시도하거나 사용 가능한 로그만 확인 후 내보낼 수 있습니다.
  - 기본 범위는 유형별 최근 1,000건이며, 다시 시도 시 필터를 유지한 채 디스크에서 다시 읽습니다. 아카이브 모드는 현재 파일과 유형별 최대 3개의 이전 파일을 읽고(심볼릭 링크를 따라가지 않으며 메모리 전용 기록을 시간순으로 병합) 한 번에 최대 32 MiB까지 내보낼 수 있습니다.
  - 사라진 Muse 필터가 자동으로 전체 범위로 넓어지지 않으며 CSV 환경 정보 행도 15개 열 제목에 맞춰 정렬됩니다.

## [v0.6.3] - 2026-12-10

### 추가됨
- **다중 Muse 토큰 동시 시간 제한 자동 승인, 다중 선택 부여·회수 및 실행 중 명령 실시간 제어 지원**([#52](https://github.com/Aenvo/MuseLink/issues/52)): 데스크톱 앱과 원격 승인 콘솔(`/approval`) 모두에서 여러 Muse 토큰이 각자 독립적인 시간 제한 자동 승인을 동시에 유지할 수 있습니다(단일 토큰 환경은 기존 간결한 토글을 유지하고, 다중 토큰 환경에서는 2단계 샌드박스 일괄 다중 선택 부여 및 추가 부여를 지원하며 3단계 전체 허용은 토큰별 개별 활성화 유지). 데스크톱 상단 배너는 단계별로 그룹 표시되고 클릭 시 해당 설정으로 바로 이동하며, 활성 항목의 실행 중 표시 위에 마우스를 올리면 팝오버에서 전체 명령 복사·작업 디렉터리·경과 시간 확인 및 개별/토큰 전체 실행 중 명령 중단이 가능하고, 회수 시 통합 다중 선택 모달에서 선택 회수 또는 전체 회수 확인과 함께 실행 중인 작업 중단 및 4시간 세션 초기화를 제어할 수 있습니다.
  - `core/exec_runtime.rs`, `service.rs`, `lib.rs`, `core/remote_approval_api.rs`에 원자적 일괄 부여(`grant_timed_auto_approve_batch`), 선택 회수(`RevokeTimedOutcome`을 반환하는 `revoke_timed_grants`), 실행 중 명령 중단 명령(`abort_exec_job`, `abort_running_exec_jobs`)을 추가하고 `TimedGrantView`에 `running_jobs`·`running_preview`·`running_job_items`·`active_sessions`와 데스크톱 작업 상태 알림을 확장했습니다. 전체 회수 시 자동 승인이 없는 다른 토큰의 수동 실행 작업을 잘못 중단하지 않도록 수정했으며, 갱신(`replaced_grant`)·자연 만료(`timed_grant_expired`)·권한 변경 회수 감사 로그를 보완했습니다.
  - `src/components/revoke-timed-grants-dialog.tsx`, `src/components/running-jobs-popover.tsx`, `src/components/ui/popover.tsx`를 추가하고 `timed-grant-dialog.tsx`, `roots.tsx`, `App.tsx`, `tray.rs`, `remote_approval_assets/{index.html,app.js,app.css}` 및 4개 언어 문구를 동기화했습니다.
- **2단계 샌드박스 시간 제한 자동 승인에 최대 7일 직접 입력 추가 및 메모리 전용 경계 유지**([#52](https://github.com/Aenvo/MuseLink/issues/52)): 「직접 입력(시간)」 뒤에 2단계 전용 「직접 입력(일, 1–7일)」을 추가했으며 24시간 초과 시 5초 카운트다운·일수 숫자 재입력 및 설정된 원격 PIN 검증을 필수로 적용합니다. 3단계 전체 허용은 최대 24시간 상한을 유지하고 모든 권한은 계속 메모리 전용(재시작·업데이트·연결 일시 중지·토큰 비활성화 시 즉시 초기화)으로 유지되며, 단조 시계+시스템 시계 이중 만료 검증과 자동 만료 감시기로 절전 연장 및 `00:00:00` 잔류 현상을 방지합니다.
  - `core/exec_runtime.rs`에서 상한을 `MAX_TIMED_GRANT_SANDBOX_SECS`(7일)와 `MAX_TIMED_GRANT_FULL_SECS`(24시간)로 분리하고 `TimedGrantTier::requires_remote_pin`, 이중 시계 만료 검사 및 비동기 만료 감시기를 추가했으며 데스크톱·웹 다일 카운트다운 표시, `SECURITY.md` 및 4개 언어 `README*.md`를 동기화했습니다.
- **로그 화면 및 내보내기 대화상자에서 단일 Muse별 필터링·개별 내보내기 및 일치 상태 표시 지원**([#52](https://github.com/Aenvo/MuseLink/issues/52)): 「로그」 화면 필터 바와 새로 다듬은 「로그 내보내기」 대화상자 모두에서 특정 Muse의 기록만 골라 개별 내보내기할 수 있습니다(현재 선택한 Muse를 자동 인계해 기본 파일명에 반영하고 CSV에 `token_id` 열을 추가했으며, 형식 선택을 JSONL / CSV 카드와 파일명 미리보기로 개선하고 백그라운드 폴링 깜빡임을 제거해 일치 완료 전 내보내기 버튼을 비활성화). 상세 창에서 Muse와 작업 주체를 분리 표시하며 시간 제한 자동 승인 자연 만료도 읽기 쉽게 표시합니다.
  - `src/pages/logs.tsx`와 `src/components/log-export-dialog.tsx`에서 `buildLogTokenOptions` 및 `token_id`/`token_name` 필터를 공용화하고 `/internal/timed-grant-expired` 요약·승인 분류, 백그라운드 스냅샷 갱신에 따른 재로딩 깜빡임 수정, 디바운스 일치 완료 상태 표시 및 런타임 로그 조합 안내를 추가했습니다.

## [v0.6.2] - 2026-12-10

### 추가됨
- **Windows 전체 디스크 권한에서 SMB/UNC 네트워크 공유 폴더 동시 추가 지원**([#46](https://github.com/Aenvo/MuseLink/issues/46)): 이제 「로컬 디스크 관리」와 SMB 네트워크 공유 중 하나만 택하지 않고, 전체 디스크 모드에서 LAN UNC/매핑 드라이브 공유 폴더를 바로 추가·제거할 수 있습니다(폴더 모드에서 전환 시 기존 네트워크 공유만 이어받으며 과거 로컬 폴더는 재활성화하지 않음). 로컬 디스크의 Everything 고속 인덱싱을 유지하면서 네트워크 폴더의 루트별 오프라인 격리(503)와 명령 실행 차단(403)을 그대로 유지합니다.
  - `core/access.rs`, `core/access_runtime.rs`, `service.rs`의 `AccessPolicy`에 독립 선택 필드 `network_roots`를 추가해 `ScopeMode::Full`에서만 선택한 로컬 디스크와 병합하고, 예약 디스크 별칭(`drive-*`/`root`/`test-disk`) 및 기존 폴더와의 별칭 충돌을 차단했으며, 혼합 전역 검색에서 네트워크 루트를 항상 독립 온디맨드 스캔으로 분리(Everything 가용 시 로컬 가속 유지, 미탑재 시에도 네트워크 검색 기아 방지)하고 `resolve_scoped_subdir`/`list_authorized_subfolders`의 SMB 검사와 공유 루트(`\\server\share`) 검증을 보강했습니다.
  - `src/components/file-access-panel.tsx`, `src/lib/agent-setup.ts`, `src/lib/use-bridge.ts`에 디스크 모드용 「네트워크 경로 추가」 UI·즉시 자동 저장·양방향 모드 전환 시 UNC 승계를 반영하고 4개 언어 문구와 `README*.md`를 동기화했습니다.

### 수정 및 개선
- **원격 승인 콘솔 및 요청 처리 수정**([#50](https://github.com/Aenvo/MuseLink/pull/50), [@KammyAugust11](https://github.com/KammyAugust11) 기여): 로그아웃 시 세션을 삭제하지 못하면 성공으로 처리하지 않고 실패를 표시합니다. 중지 직후 다시 시작할 때 폴링이 이중으로 동작하던 문제를 수정했고, 첫 로드가 네트워크 실패하면 자동으로 다시 시도합니다. 알림음은 하나의 `AudioContext`를 재사용하고, 매우 큰 폴더 목록은 메모리 사용량을 줄였으며, 너무 긴 상대 경로는 거부합니다.
  - `remote_approval_api.rs`에서 `Host: [::1]:포트`를 HTTPS로 잘못 판정하던 문제를 수정하면서 IPv6 대괄호·숫자 포트 및 다중 홉 `X-Forwarded-Proto`를 엄격히 검증하고, 로그아웃 실패 시 `save_failed`를 반환하며 세션 쿠키를 지우지 않습니다. `remote_approval_assets/app.js`에는 `save_failed` 4개 언어 문구, 첫 로드의 지수 백오프 및 `502`/`503`/`504`(및 비 JSON 프록시 오류 페이지) 자동 재시도, 로그아웃 중복 클릭 방지를 추가했습니다. `api.rs`는 목록을 열거하면서 선별하고(메모리는 상한 5000개에 비례), 미인증 속도 제한 테이블의 만료 항목 정리와 `16384`개 fail-closed 상한을 적용하며, 원시 읽기 응답에 `X-Content-Type-Options: nosniff`를 추가했습니다. `path_guard.rs`와 `access_runtime.rs`는 32 KiB를 넘는 상대 경로를 정규화·분할 전에 `invalid path`로 거부합니다.
- **시작 시 만료된 개별 폴더만 격리해 전체 API가 502로 중단되는 문제 완화**([#46](https://github.com/Aenvo/MuseLink/issues/46)): 저장된 설정에 삭제된 로컬 폴더, 분리된 볼륨, 또는 잘못 입력된 드라이브 루트가 포함되어 있어도 시작 시 해당 항목만 격리하고 나머지 유효한 권한으로 서비스를 계속 제공하며 런타임 로그와 「파일 권한」 페이지에 복구 안내와 원클릭 정리 저장 버튼을 표시합니다. 보호된 민감 경로, 개발 모드 이탈, 구조 오류는 계속 엄격하게 fail-closed로 차단합니다.
  - `core/access.rs`에 `AccessPolicy::sanitize_loaded`를 추가하고, `core/access_runtime.rs`와 `service.rs`에서 격리 경고를 런타임 로그와 `Snapshot.file_access_warnings`로 노출(경고 존재 시 동일 정책 저장 단락 해제)하며 `file-access-panel.tsx`에 「유효하지 않은 항목 정리 후 저장」 버튼을 추가했습니다.
- **표시 언어 전환 후 기존 진단 오류 상세 문구가 이전 언어로 남는 문제 수정**: 터널 구성 검증 오류와 파일 권한 격리 경고의 4개 언어 번역 사전 및 양방향 역조회를 보강해 중·영·일·한 전환 시 기존 오류·경고 문구가 즉시 현재 언어로 표시되도록 개선했습니다.
  - `src/lib/i18n.tsx`에 진단 문구 역조회 맵과 4개 언어 복합 진단 패턴(터널 불가 상세, 권한 복구, 만료 폴더 격리 경고)을 추가하고 `src/lib/messages.ts`에 누락된 `validate_provider` 및 `access.rs` 검증 문구를 보충했습니다.
- **드라이브 루트 명령 샌드박스 제한의 프로토콜 안내 및 첫 실행 회피 가이드 개선**: 드라이브 및 `/` 루트 직접 실행을 차단하는 샌드박스 보안 경계는 유지하면서 `GET /agent/v1/roots`에 드라이브 루트와 네트워크 루트 목록을 명시하고, 403 오류 문구와 4개 언어 연결 안내에서 바탕화면이나 구체적 하위 폴더 조회 후 재시도하도록 보강했으며, 전체 디스크 모드의 「명령 권한」 카드에 간결한 안내를 추가했습니다.
  - `core/api.rs`의 `GET /agent/v1/roots`에 하위 호환 필드 `exec_cwd_required_roots`와 `network_roots`를 추가하고, `core/exec_runtime.rs`의 드라이브 루트 403 메시지에 `/agent/v1/locations/desktop` 및 `/agent/v1/list` 안내를 반영했으며 4개 언어 `connectorBrief`와 `src/pages/roots.tsx`를 동기화했습니다.

### 보안
- **승인 PIN·페어링 코드 확인을 직렬화하고 감사 로그 필드와 시작 시 읽기에 상한 추가**([#51](https://github.com/Aenvo/MuseLink/pull/51), [@KammyAugust11](https://github.com/KammyAugust11) 기여): PIN과 일회용 페어링 코드 확인은 잠금 확인 → 검증 → 실패 횟수 갱신 전체를 일관된 잠금으로 직렬화하여 병렬 요청으로 실패 횟수 상한을 넘어 추측할 수 없게 되었습니다. 감사 항목은 요청 제어 필드(경로와 엔드포인트 4,096자, 짧은 필드 256자, 런타임 메시지 8,192자)를 디스크 기록과 메모리 캐시 저장 전에 잘라내고, 시작 시 이력 읽기에도 바이트 상한을 두어 거대한 값이나 기존 대형 로그 줄로 기록이 지워지거나 메모리가 부풀지 않도록 했습니다.
  - `remote_approval.rs`에 `verify_pin_if_configured` / `set_pin` / `clear_pin`을 직렬화하는 `pin_verify` 뮤텍스를 추가하고, `redeem_pairing_code` / `create_pairing_code`도 `pending_pairing -> limits` 일관 잠금 순서로 직렬화했습니다(병렬 오답 PIN·페어링 회귀 테스트 포함). `audit.rs`는 `Audit::record` / `runtime_entry` / `runtime_event`에서 단일 패스로 `...[truncated N chars]` 마커와 함께 자르며 `history_tail` 시작 읽기를 16 MiB로 제한했습니다(단위 테스트 포함).

## [v0.6.1] - 2026-12-09

### 추가됨
- **Windows SMB/UNC 네트워크 공유 폴더 승인 지원(MVP)**([#46](https://github.com/Aenvo/MuseLink/issues/46), [#48](https://github.com/Aenvo/MuseLink/pull/48)): Windows 폴더 모드에서 UNC 경로를 직접 입력하거나 연결된 네트워크 드라이브를 선택(정규 UNC 경로로 자동 변환)해 파일 읽기·쓰기·목록 조회 및 온디맨드 검색을 사용할 수 있습니다. 공유가 오프라인이어도 앱 시작이나 로컬 드라이브에 영향을 주지 않으며, 네트워크 폴더의 명령 실행과 Everything 백그라운드 모니터링은 엄격히 비활성화됩니다.
  - `core/access.rs`, `core/path_guard.rs`, `core/access_runtime.rs`, `core/api.rs`에 UNC 판별·매핑 드라이브 정규화(`is_network_path` / `normalize_network_root`) 및 시작·타 폴더 편집 시 루트별 오프라인 격리를 구현하고, 오프라인 공유 접근 시 HTTP `503`(`network folder is currently offline or unreachable`)을 반환합니다.
  - `core/handle/windows.rs`에 상위 공유 루트 권한이 제한된 기업용 SMB를 위한 안전한 열기 폴백과 대소문자 비구분 UNC 최종 경로 대조를 추가하고, SMB `DirectoryId=(0,0)` 충돌을 피하도록 정규 경로 기반 중복 제거를 적용했습니다. `core/exec_runtime.rs`에서 네트워크 루트의 `exec`을 403으로 차단하고, `core/everything.rs`·`core/search.rs`에서 네트워크 루트를 백그라운드 예열·Everything 모니터링·영구 `FindFirstChangeNotificationW` 감시에서 제외하되 로컬 전용 검색은 Everything 가속을 유지합니다.
  - `lib.rs`에 `resolve_network_folder` 명령을 추가하고 `file-access-panel.tsx`의 Windows 폴더 모드에 **네트워크 경로 추가** 입력과 네트워크 폴더 배지를 반영했으며 4개 언어 문구와 `README*.md` 경계 설명을 동기화했습니다.

### 수정 및 개선
- **파일 권한 변경 사항 즉시 자동 저장**([#48](https://github.com/Aenvo/MuseLink/pull/48)): 초기 설정을 마친 뒤 「파일 권한」 화면에서 로컬·네트워크 폴더를 추가·제거하거나 지정 폴더 모드로 전환하고 디스크 범위를 조정하면 즉시 저장 및 알림이 표시되어 우측 상단 「권한 저장」 버튼을 잊는 문제를 없앴습니다. 전체 디스크 권한으로 전환할 때는 확인 대화상자를 거쳐 즉시 반영됩니다.
  - `src/components/file-access-panel.tsx`와 `src/pages/roots.tsx`에서 초기 설정 이후 일반 화면의 수동 「권한 저장」 버튼을 제거하고(초기 가이드 단계의 「확인 후 계속」은 유지), 폴더 추가·제거 시 즉시 `save_file_access`를 저장하며 실패 시 UI 상태를 롤백합니다. 목록이 비게 되는 경우 안내와 「저장된 설정 복원」 버튼을 제공하고, 디스크 다중 선택 드롭다운은 닫힐 때 한 번만 저장해 불필요한 인덱스 재시작을 방지합니다.
- **Tailscale Funnel 승인 링크 실시간 추출과 시간 초과 진단을 개선하고 설정 단계 2/4에 ACL·연결 방식 전환 바로가기 추가**([#47](https://github.com/Aenvo/MuseLink/issues/47)): `tailscale funnel` 출력을 스트리밍으로 읽어 일회용 브라우저 승인 링크가 나오면 90초 시간 초과를 기다리지 않고 즉시 표시·원클릭으로 열 수 있도록 개선했습니다. 무출력 시간 초과 시 Funnel ACL과 로컬 프록시/VPN 우회 규칙 점검을 안내하며, 설정 단계 2/4에서 바로 연결 방식을 전환할 수 있습니다.
  - `src-tauri/src/tunnel.rs`의 CLI 실행을 비동기 스트리밍 파이프 읽기(`run_cli_with_options` + `drain_cli_pipe`)로 전환해 Funnel 설정 중 `https://login.tailscale.com/f/...` 승인 링크를 즉시 감지·조기 반환하고, 시간 초과 시 정제된 부분 출력을 유지하며 무출력 시 Access controls 및 프록시 우회 점검 안내를 포함했습니다.
  - `src-tauri/src/lib.rs`에 `open_tool_setup("tailscale_acls")`와 엄격한 허용 목록 검증이 적용된 `open_tailscale_auth_url`을 추가하고, `setup-guide.tsx`·`connection.tsx` 및 4개 언어 `README*.md`에 원클릭 승인/ACL 버튼, 단계 2/4 연결 방식 전환 바로가기, `tailscale-ipn` 프로세스 우회 안내를 반영했습니다.
- **샌드박스에서 멀티 프로세스 도구가 차단될 때의 진단 안내와 연결 지침 보강**: 샌드박스 격리 강도를 낮추지 않고, 외부 드라이버나 하위 프로세스 실행 중 접근 거부로 실패한 경우 `"unsandboxed": true` 전환을 안내하는 `sandbox_hint`를 반환하며 4개 언어 연결 안내와 README 자주 묻는 질문에 경계를 명시했습니다.
  - `core/exec_runtime.rs`의 `ExecJobView`에 선택 필드 `sandbox_hint`를 추가해 샌드박스 작업이 0이 아닌 코드로 종료하고 접근 거부 및 하위 프로세스/드라이버 신호(Playwright `WinError 5` / `EACCES` 등)가 모두 감지될 때만 4개 언어 안내를 포함합니다(일반 단일 프로세스 명령에는 영향 없음).
  - `src/lib/agent-setup.ts`와 4개 언어 `README*.md` 자주 묻는 질문에 Playwright·Puppeteer·Electron 등 멀티 프로세스 도구는 샌드박스에서 반복 재시도하지 말고 `"unsandboxed": true`로 승인 후 실행하도록 안내를 보강했습니다.
- **첫 연결 흐름 개선: 진입점 자가 진단 차단 해제, 토큰 연결·이름 동기화 상태 분리, 새 토큰 창 연결 안내 버튼 상시 표시, 첫 설정 완료 시 가이드 자동 숨김 및 Tailscale 동기화 이상 감지 추가**: 로컬 자가 진단의 연결/시간 초과 실패를 비차단 참고 안내로 완화하고 실제 Muse 호출이 확인되면 「도달 확인됨」을 우선 표시합니다. 토큰은 첫 인증 요청 직후 「연결됨 · 이름 미동기화」로 즉시 전환되며, 새 토큰 창에서도 「연결 안내 복사」 버튼을 항상 표시하고 조건 미충족 시 사유를 안내합니다. 첫 설정 완료 후 오른쪽 하단 가이드 버튼이 자동으로 사라지며 「연결」 탭의 버튼 문구도 「가이드 닫기」로 정리했습니다. 또한 Tailscale `Health` 경고를 분석해 조정 서버 동기화 이상을 감지하고 로컬 프록시/VPN 점검 방향을 안내합니다.
  - `src-tauri/src/lib.rs` 및 `service.rs`에서 `.ts.net` 로컬 자가 진단에 `.no_proxy()`를 적용하고 전송/시간 초과 미확인(`agent_probe_inconclusive`)과 확정적 HTTP/프로토콜 오류를 분리했으며, 실제 Muse 토큰 인증 시 `agent_peer_verified_at` 기록(내부 상태 프로브 제외) 및 첫 호출 즉시 `bridge-snapshot` 푸시를 추가하고 `setup-guide.tsx`, `connection-presentation.ts`, `overview.tsx`, `App.tsx`에 비차단 흐름과 실제 연결 우선 표시를 반영했습니다.
  - `src/components/agent-connection.tsx`에서 토큰 연결 여부와 Muse 이름 동기화 상태를 분리하고, 토큰 생성/교체 창에서 「연결 안내 복사」 버튼이 숨겨지지 않고 비활성 상태와 선행 조건 안내를 함께 표시하도록 수정했습니다.
  - `src-tauri/src/tunnel.rs`, `service.rs`, `src/pages/connection.tsx`에서 `tailscale status --json`의 `Health` 경고 배열을 파싱해 조정 서버 동기화 이상(`OutOfSync` / `tailscale_out_of_sync`)을 감지·로깅·안내하고, 4개 언어 `README*.md` 자주 묻는 질문에 로컬 프록시/VPN 점검 항목을 추가했습니다.
- **Tailscale Serve 프록시 라우팅 점검 안내 및 `exec` 매개변수 설명 보강**: 4개 언어 연결 안내와 README 자주 묻는 질문에 Tailscale Serve 프록시 라우팅 점검 순서를 추가해(샌드박스/프록시 라우팅 오류로 인한 무응답 연결 종료를 기기 오프라인으로 오인하는 문제를 예방) `exec`의 `timeout_sec` 및 `direct` 모드 프로그램 이름 규칙을 명시했습니다.
  - `src/lib/agent-setup.ts`의 4개 언어 `tailnetOnly` 안내에 환경 독립적인 점검 순서(`.ts.net`용 Tailnet 프록시 라우팅 우선 확인 → 동일 Tailnet·MagicDNS/HTTPS Certificates → 임시 Funnel 전환)를 추가하고, `POST /agent/v1/exec` 설명에 선택 필드 `timeout_sec`(기본 60초, 최대 300초)과 `direct` 모드 `program`의 경로 구분자(`/`, `\`, `:`) 금지 규칙을 보강했습니다.
  - 4개 언어 `README*.md`의 자주 묻는 질문에 Tailscale Serve 연결 정상 표시 시 무응답 연결 종료 점검 항목을 추가했습니다.

## [v0.6.0] - 2026-12-08

### 추가됨
- **Linux 및 macOS 쓰기 제한 샌드박스 명령 실행과 크로스 디바이스 원격 승인 지원**([#45](https://github.com/Aenvo/MuseLink/pull/45)): Windows에 이어 Linux와 macOS에서도 제어된 명령 실행(Linux: `direct`/`sh`/`bash`, macOS: `direct`/`zsh`/`bash`/`sh`), 로컬 승인 창, 4시간 프로젝트 세션, 단계별 시간 제한 자동 승인 및 `/approval` 크로스 디바이스 원격 승인 콘솔을 완전히 지원합니다.
  - `core/sandbox`를 공용 추상화 계층과 3개 플랫폼 백엔드(`windows.rs`, `unix_process.rs`, `linux.rs`, `macos.rs`)로 분리했습니다. Linux는 `bubblewrap`(읽기 전용 루트 FS, 작업 공간·작업별 임시 디렉터리만 쓰기 허용, `--unshare-pid --die-with-parent`, `.git/hooks` 읽기 전용 잠금, 민감 디렉터리 `--tmpfs` 마스킹)을 우선 사용하고 불가 시 네이티브 커널 Landlock LSM(Kernel ≥ 5.13)으로 자동 폴백합니다. macOS는 내장 `/usr/bin/sandbox-exec`(Seatbelt) 가용성을 경량 프로브로 확인한 뒤 쓰기 제한 프로필을 동적 생성하여 작업 공간·작업별 임시 디렉터리 외 쓰기를 기본 거부하고, `.git/hooks` 쓰기 차단 및 `.git` 이름 변경/삭제 우회 방지, `LaunchAgents`/`LaunchDaemons` 보호, `~/.muse-bridge`·`~/.ssh`·`~/Library/Keychains` 등 읽기/쓰기 차단을 적용하며 `TMPDIR` 중간 상위 디렉터리에는 `file-read-metadata`만 허용합니다. 어떤 플랫폼에서도 샌드박스를 사용할 수 없으면 fail-closed로 거부합니다.
  - `unix_process.rs`에 독립 프로세스 그룹 기반 하위 프로세스 트리 정리(`setsid`/`setpgid` + `killpg` `SIGTERM → SIGKILL` + `RLIMIT_CORE=0`)와 Finder/Dock에서 실행된 macOS 앱용 `PATH` 보완(`/opt/homebrew/bin`, `/usr/local/bin`, `~/.cargo/bin` 등)을 추가했습니다. `exec_policy.rs`에 `sh`/`bash`/`zsh` 모드 및 Unix/macOS 권한 상승·시스템 관리(`launchctl`, `security`, `spctl`, `sandbox-exec`, `osascript` 등)·다운로드 즉시 실행·난독화·강제 삭제·민감 경로(`Library/Keychains`, `LaunchAgents`, `.git/hooks`) 규칙을 확장하고, `lib.rs`에 macOS 승인·연결 전환 창의 전체 Space 임시 표시, 비포커스 상태(전체 화면 앱 포함) 시스템 알림 배너 및 클릭 시 포커스 이동, 자동 숨김 시 이전 앱으로 포커스 반환 및 Dock 클릭 복원을 추가했으며, UI·원격 승인 콘솔·4개 언어 연결 안내 및 문서를 동기화했습니다.

### 수정 및 개선
- **Windows 쓰기 제한 샌드박스 `.git/hooks`·`.git` 보호 강화, 원격 승인 비정상 종료 표시 구분 및 Windows 명령 출력 인코딩 복원**([#45](https://github.com/Aenvo/MuseLink/pull/45)): Windows 샌드박스에서도 Linux·macOS와 동일하게 `.git/hooks`·`.git/config` 쓰기·삭제 및 `.git` 이름 변경 우회를 차단하고, 원격 승인 페이지에서 0이 아닌 종료 코드가 초록색 「성공」으로 표시되던 문제와 비 UTF-8 Windows 출력 깨짐을 수정했습니다.
  - `core/sandbox/windows.rs`에서 `<cwd>/.git/hooks`(상속 및 기존 하위 항목)와 `<cwd>/.git/config`에 작업 공간 전용 합성 SID 대상 `DENY_ACCESS` 쓰기 보호를 적용(ACL 빠른 경로에서도 무조건 검증)하고, 자식 프로세스 실행 중 `.git`·`.git/config`·`.git/hooks` 및 기존 hook 파일에 비상속·`FILE_SHARE_DELETE` 제외 읽기 가드 핸들을 유지해 삭제/이름 변경 우회를 차단합니다(종료 시 자동 해제되어 일반 호스트 프로세스에 영향 없음).
  - `core/remote_approval_assets/app.js`에 4개 언어 비정상 종료 상태(`비정상 종료` / `Exited` / `异常退出` / `異常終了`)와 경고 스타일을 추가하고, `core/exec_runtime.rs`에 UTF-8 우선 디코딩 후 비 UTF-8 바이트를 Windows OEM/ANSI 코드페이지(`MultiByteToWideChar`)로 변환하는 `decode_process_output`을 추가했습니다.
- **macOS에서 아래로 스크롤하거나 입력란에 포커스한 뒤 다시 위로 올릴 때 상단 제목 표시줄과 내비게이션 탭이 가려져 돌아오지 않는 문제 수정**([#45](https://github.com/Aenvo/MuseLink/pull/45)): 루트 문서와 스크롤 컨테이너의 `overflow` 및 `overscroll-behavior` 경계를 고정해 긴 페이지에서도 상단 영역이 항상 유지되도록 했습니다.
  - `src/index.css`, `src/App.tsx`, `src/components/ui/scroll-area.tsx`에서 `html`/`body`/`#root`, `<main>`, `<Tabs>`, `ScrollArea`에 `overflow: hidden`과 `overscroll-behavior`를 적용해 WKWebView 오버스크롤 전파 및 `scrollIntoView`로 인한 외부 문서 스크롤을 차단했습니다.

## [v0.5.6] - 2026-12-07

### 수정 및 개선
- **Windows 명령 실행 시 PyTorch / CUDA / 대형 빌드 등 고메모리 작업의 크래시 및 오류 대화상자 멈춤 현상 수정**([#42](https://github.com/Aenvo/MuseLink/issues/42), [@teddyztd](https://github.com/teddyztd) 제보): Windows 샌드박스 JobObject의 메모리 커밋 및 프로세스 수 상한을 호스트 물리 메모리에 맞춰 동적으로 상향하고, 명시적으로 승인된 `unsandboxed` 명령에서는 인위적 메모리/프로세스 상한을 제거했으며, `SEM_NOGPFAULTERRORBOX` 상속으로 네이티브 크래시 시 시스템 오류 팝업이 작업을 시간 초과까지 막는 현상을 방지했습니다.
  - 하드코딩되어 있던 `2 GiB` `JOB_OBJECT_LIMIT_JOB_MEMORY` 상한을 호스트 물리 메모리의 50%(`4–16 GiB` 범위로 클램핑)로 변경하고 기본 프로세스 상한을 `64`에서 `256`으로 확대했으며, 로컬 `config.json`에 로컬 전용 `exec_memory_limit_mb` 옵션을 추가했습니다(`0`이면 커밋 상한 비활성화, 양수는 `512 MiB–256 GiB`로 클램핑).
  - 명시적으로 승인된 `unsandboxed` 작업은 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`만 유지해 취소·시간 초과·종료 시 하위 프로세스 트리를 깔끔히 정리하면서 메모리/프로세스 상한을 적용하지 않도록 했으며, `core/sandbox.rs`에서 자식 프로세스 실행 전 `SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX`를 활성화했습니다.

## [v0.5.5] - 2026-12-07

### 추가됨
- **Rust 백엔드 전체 4개 언어 현지화 및 회귀 방지 가드 도입**([#35](https://github.com/Aenvo/MuseLink/pull/35), [#36](https://github.com/Aenvo/MuseLink/pull/36), [#37](https://github.com/Aenvo/MuseLink/pull/37), [#38](https://github.com/Aenvo/MuseLink/pull/38), [@andyvandaric](https://github.com/andyvandaric) 기여): 백엔드의 모든 오류 메시지, 상태 안내 및 런타임 로그가 앱 언어 설정(간체 중국어·영어·일본어·한국어)을 완전히 따르도록 전환해 비중국어 환경의 중국어 하드코딩 출력을 해소했습니다.
  - `profile.rs`에 `CURRENT_LANGUAGE`, `msg`/`msgf`/`msg_for`/`msgf_for` 및 두 가지 정적 가드 테스트(예외 목록이 빈 `no_hardcoded_cjk_outside_localization_calls`와 일본어/한국어 슬롯의 영어 자리표시자를 차단하는 `no_english_placeholders_in_ja_ko_slots`)를 추가하고, 테스트 빌드에서는 `#[cfg(test)] thread_local!` 스레드 격리로 병렬 테스트 간 경쟁 상태를 제거했습니다.
  - `v0.5.4`에서 추가된 `core/everything.rs` 저하 진단 로그와 `tunnel.rs` 포트 재배치 오류를 포함해 백엔드 프로덕션 소스 24개 전체의 일본어·한국어 번역을 빠짐없이 완성했습니다.

### 수정 및 개선
- **모든 언어에서 제품명을 MuseLink로 통일**: 간체 중국어 UI 제목, 창 제목, 시스템 트레이, 설정/정보 설명, 업데이트 알림 및 원격 승인 콘솔을 포함해 제품 표시명을 모두 `MuseLink`로 통일했습니다.
- **복사 버튼 피드백 인터랙션 통일**: 「토큰 안전 복사」「토큰 복사」「전용 토큰 복사」「연결 안내 복사」「이름 변경 안내 복사」 및 주소 복사 버튼 클릭 시 아이콘이 체크 표시로 전환되고 2초간 「토큰 복사됨 / 안내 복사됨 / 복사됨」 문구와 성공 토스트를 일관되게 표시합니다.
- **Muse 보안 카드 토큰 등록 시 루트 `GET /`가 404를 반환해 연결에 실패하던 문제 수정**([#41](https://github.com/Aenvo/MuseLink/issues/41), [@KenNakanaka](https://github.com/KenNakanaka) 제보): 공개 주소 루트 경로 `/`에 민감 정보가 없는 최소 상태 응답을 추가해 보안 카드의 사전 연결 확인이 통과하고 `/agent/v1` 토큰 검증으로 정상 진행되도록 했습니다.
  - `core/api.rs` 루트 라우터에 `GET /`(Axum이 `HEAD /`도 함께 처리)을 등록해 레거시 `/api/*` 활성화 여부와 무관하게 `Cache-Control: no-store`와 함께 `200 {"ok":true}`를 반환합니다. 버전·경로·토큰 상태는 노출하지 않으며 `allow_unauth` 속도 제한(초과 시 `429`)을 유지하고 `POST /` 및 미정의 경로는 기존대로 `404`를 반환합니다.
  - 공개 상태 확인은 `Stats::hit_public`으로 별도 집계해 인증 실패 횟수나 파일 활동 통계를 오염시키지 않도록 했으며, `health_probe_audit_states`로 최초 `200`은 기록하되 연속 `200` 중복 기록은 억제(오류 또는 재연결 시 초기화)하고 단위 테스트와 실제 TCP 루프백 계약 테스트(`tests/tcp_contract.rs`)를 추가했습니다.
  - `lib.rs`와 `service.rs`에서 런타임 언어 초기화를 앞당겨(OS 로캘 선반영 후 `AccessRuntime::open` 전에 `desktop-state.json` 언어 적용) 콜드 스타트 초기 구성 오류도 사용자 언어로 표시되도록 했습니다.

## [v0.5.4] - 2026-12-06

### 추가됨
- **Tailscale HTTPS 포트 충돌 시 자동 재배치 지원**([#34](https://github.com/Aenvo/MuseLink/pull/34), [@andyvandaric](https://github.com/andyvandaric) 기여): Tailscale Funnel / Serve 시작 시 설정된 HTTPS 포트가 다른 서비스에 의해 사용 중이면 사용 가능한 후보 포트로 자동 전환해 계속 실행하며, 연결 화면·설정 안내·`/agent/v1/connection`에 실제 바인딩 포트와 기존 포트 안내를 표시하고 저장된 포트 설정은 덮어쓰지 않습니다.
  - Funnel은 설정 포트를 우선 시도한 뒤 `8443` / `443` / `10000` 순으로 폴백하고, Serve는 설정 포트부터 최대 10개 후보를 오름차순 탐색합니다(비어 있는 명시적 `443`은 유지하고 폴백 시 `443` 회피). `POST /agent/v1/connection/switch-request`로 로컬 확인된 전환은 확인 포트를 고정하며 충돌 시 임의 변경 대신 오류를 반환합니다.
  - `TunnelStatus` / `TunnelObservation`에 런타임 전용 `effective_https_port`와 `relocated_from`만 게시하며(`desktop-state.json` 미수정), `reconcile_tunnel` 주기 점검에서도 메타데이터를 유지하고 UI에 4개 언어 배너를 1회만 렌더링합니다.
- **로컬 설정 기반 `exec` 동시 실행 상한 지원**([#30](https://github.com/Aenvo/MuseLink/pull/30), 관련 [#28](https://github.com/Aenvo/MuseLink/issues/28), [@andyvandaric](https://github.com/andyvandaric) 기여): 하드코딩되어 있던 4개 동시 실행 제한을 로컬 `config.json`에서 조정 가능한 유계 설정(기본 8, 유효 범위 1–32)으로 변경하고 단기 대기를 파일 작업 슬롯 밖으로 분리해 다중 에이전트 환경에서도 파일 API 지연을 줄였습니다.
  - `core/config.rs`의 `BridgeConfig`에 `exec_concurrency_limit` 필드를 추가했습니다(로컬 설정 전용으로 `/agent/v1/*`나 원격 승인에서 수정 불가, `1..=32` 클램핑, 무제한 모드 미제공). `core/exec_runtime.rs`는 토큰 전체 전역 집계와 HTTP `429` 응답을 유지합니다.
  - `agent_exec_submit`의 `wait_ms` 단기 대기를 `file_jobs` 세마포어 밖으로 이동하고 `ExecJobStatus::Running && wait_ms != Some(0)`일 때만 수행하도록 제한해 `AwaitingApproval` 요청이 즉시 `202`를 반환하며 `/read`·`/write`·`/list`를 막지 않습니다.

### 수정 및 개선
- **Tailscale 초기 연결 안내·사전 점검 및 상태 분류 개선**: `HTTPS Certificates` 미활성화 또는 Tailscale 미로그인 상태가 「포트 충돌 / 로컬 포트 충돌」로 잘못 표시되던 문제를 수정하고, 연결 페이지와 초기 설정 안내에서 Tailscale 로그인 및 `HTTPS Certificates` 상태를 비동기로 사전 점검해 DNS 설정 바로가기 및 다시 감지 버튼을 제공했습니다. 또한 누락된 도구 이름(`Tailscale` / `cloudflared`)을 명시하고 창으로 돌아올 때 의존성을 자동 재검사하도록 개선했습니다.
  - `src/lib/connection-presentation.ts`와 `src/App.tsx`에서 `!api_up && health === "Conflict"`일 때만 로컬 포트 충돌로 표시하고, 터널 구성·사전 조건 미충족은 「연결 확인 필요」로 분류하며 `HTTPS Certificates` 오류 시 `open_tool_setup("tailscale_dns")` 바로가기 버튼을 함께 표시합니다.
  - `src-tauri/src/tunnel.rs`, `service.rs`, `lib.rs`에 캐시 기반 비동기 명령 `check_tailscale_preflight`(`tailscale status --json`의 `BackendState`·`CertDomains` 분석)를 추가하고 Windows의 `%ProgramFiles%\Tailscale\tailscale.exe` 및 `%ProgramFiles(x86)%` 탐색 경로를 보강했으며, `src/lib/use-bridge.ts`가 도구 미감지 또는 사전 점검 미충족 상태에서 창이 다시 보일 때 자동 재검사하도록 수정했습니다.
  - `src/pages/connection.tsx`, `src/components/setup-guide.tsx`, `src/components/connection-switch-dialog.tsx` 및 4개 언어 `README*.md`에서 `MagicDNS` / `HTTPS Certificates` 안내 카드와 DNS 바로가기 링크를 기본 Tailscale Funnel 및 초기 안내 2단계까지 확장하고, Muse 클라우드 PC 기준으로 Tailscale Serve와 Funnel 선택 조건을 명확히 정리했습니다.
- **로그 및 진단 P2 업그레이드: 감사 오류 사유 노출, 위험도별 배지, 환경 스냅샷 포함 내보내기 및 Everything 저하 진단 로그**: 실패한 감사 기록과 `GET /agent/v1/logs`에 마스킹된 구체적 오류 요약을 추가하고, 로그 화면에 빨강/노랑 위험 배지 및 런타임 분류 태그를 적용했으며, 내보내기 파일에 환경 스냅샷 헤더와 기본 활성화된 로컬 경로·도메인 마스킹 스위치를 추가하고 Windows Everything 시작/NTFS 실패를 더 이상 묵음 처리하지 않고 기록합니다.
  - `core/audit.rs`와 `core/api.rs`의 `AuditEntry`에 선택적 `error` 필드를 추가했습니다(`code >= 400`일 때 마스킹·최대 160자로 저장하며 `GET /agent/v1/logs`, 테이블 요약 및 상세 모달에 노출).
  - `src/pages/logs.tsx`에서 `Badge`의 `danger`(`error` / `5xx` / `401` / `403`) 및 `warning`(`warning` / 기타 `4xx`) 변형을 적용하고 `info`와 HTTP `2xx`를 차분한 「정상」 결과로 통일했으며, 단일 분류 태그와 독립된 「작업 → 상세」 열, 상세 모달 상단의 구조화된 요약(유형·결과·출처·엔드포인트·경로·크기·실패 사유) 및 펼쳐진 JSON 보기로 정리했습니다. `src/components/log-export-dialog.tsx`와 `src-tauri/src/lib.rs`에서 JSONL/CSV 내보내기 첫 부분에 환경 스냅샷(버전/OS/아키텍처/설치 형태/터널/포트/의존성/인덱스 상태)을 포함하며 로컬 경로·URL·`*.ts.net`·사용자 지정 도메인·터널 ID 마스킹 옵션을 지원합니다.
  - `core/everything.rs`에 `RuntimeLogCategory::Index` 경고(60초 중복 억제)를 연동해 디렉터리 준비 실패, 관리형/NTFS 인스턴스 시작 실패 및 비정상 종료, 볼륨 인덱스 검증 미완료 시 마스킹된 OS 오류 코드를 기록합니다.
- **사용자 홈 디렉터리가 Junction/심볼릭 링크일 때 Agent 토큰 저장이 차단되던 문제 및 첫 실행 로그 쓰기 오류 수정**([#40](https://github.com/Aenvo/MuseLink/issues/40), [@applemoremore](https://github.com/applemoremore) 제보): Windows 디렉터리 Junction으로 이전된 사용자 프로필이나 Unix 심볼릭 링크 홈 환경에서도 Agent 토큰 생성·저장, 원격 승인 저장소, 인덱스 캐시 정리 및 홈 하위 일반 허용 폴더·바탕 화면 경로 인식이 오탐 차단되지 않도록 수정하고, 첫 실행 시 데이터 폴더 미생성으로 `entity not found`가 발생하던 문제도 함께 해결했습니다.
  - `core/config.rs`, `profile.rs`, `service.rs`, `core/access_runtime.rs`에서 OS가 반환한 기준 디렉터리(`dirs::home_dir()`, `dirs::data_local_dir()`)만 정규화(일반 Windows 드라이브의 `\\?\` 접두사 제거)하고 허용 폴더 저장·로드 및 바탕 화면 경로 탐색에서도 선두 홈 접두사만 실제 경로로 치환합니다. `.muse-bridge` 자체, 자격 증명 파일 및 홈 하위 폴더의 Junction/심볼릭 링크는 기존과 같이 `reject_reparse_ancestors`와 핸들 검증으로 엄격히 차단합니다.
  - `core/audit.rs`의 `Audit::append`에서 로그 파일을 열기 전 누락된 상위 디렉터리를 자동 생성하도록 보완(`storage::atomic_write`와 일관)해 Windows 첫 설치 실행 시 `server.log`의 `entity not found` 오류를 제거하고, Junction/심볼릭 링크 및 상위 디렉터리 생성 단위 테스트를 추가했습니다.

## [v0.5.3] - 2026-12-06

### 추가됨
- **격리된 Muse 진단 로그 API(`GET /agent/v1/logs`)**: `~/.muse-bridge` 원본 로그 파일 보호를 유지한 채 유효한 인증 Muse가 별도 설정 없이 자신의 마스킹된 감사 로그와 터널·인덱스·상태 런타임 이벤트만 안전하게 조회하여 원격 장애를 빠르게 진단할 수 있습니다.
  - `GET /agent/v1/logs`는 활성화된 인증 Agent 토큰만 허용합니다(미인증·레거시 토큰·헬스 프로브 자격 증명 거부). 감사 로그는 호출 `token_id`로 엄격 격리해 다른 토큰·`/approval/*`·레거시 `/api/*`·`/internal/timed-grant`를 제외하고 `actor`의 원격 승인 기기 ID와 이름을 제거합니다.
  - `Audit`에 화이트리스트 기반 `RuntimeLogCategory`(`tunnel` / `index` / `health` / `service`)를 도입해 미분류·내부 관리 이벤트를 차단하고, URL·로컬 포트·호스트 절대 경로·토큰을 마스킹하며 기본 30건(최대 50건)·32 KiB 이하 하드 상한(`truncated` 플래그 포함)으로 반환합니다.
- **Muse 요청·로컬 확인 기반 터널 전환 및 Cloudflare 단계별 안내**: 인증된 Muse가 `GET /agent/v1/connection`으로 `tailscale_cli_ready` / `cloudflare_configured` 준비 플래그(도메인·자격 증명 비노출)를 확인하고 `POST /agent/v1/connection/switch-request`로 Serve / Funnel / Cloudflare 전환을 요청할 수 있습니다. AI 임의 전환은 금지되며 모든 방향(Funnel → Serve 포함)이 PC 전용 확인 창에서 승인된 뒤 약 500ms 지연 후 전환을 실행합니다.
  - 유효한 `POST /agent/v1/connection/switch-request`는 현재 터널을 끊지 않고 `202 Accepted`를 반환하며 동일 토큰에서 `GET /agent/v1/connection/switch-request/{id}`로 결과를 조회할 수 있습니다. 로컬 확인 모달은 요청 Muse(이전 이름·로컬 메모 포함), 현재→대상 방식, 노출 범위 변화, 기존 URL 만료 경고를 표시하며 원격 `/approval` 대리 승인은 차단됩니다.
  - Cloudflare 미구성 상태에서는 즉시 `409 cloudflare_not_configured`와 구조화된 단계별 안내를 반환해 사용자가 로컬 **연결** 탭의 네임드 터널 마법사로 설정하도록 안내합니다(자격 증명을 AI로 전달 금지). 또한 `DesktopState`에 `saved_cloudflare`를 보존해 Tailscale 전환 후에도 설정이 유지됩니다.

### 수정 및 개선
- **내장 API 시작 상태 프로브 강화 및 상세 실패 진단 로그 기록**([#39](https://github.com/Aenvo/MuseLink/issues/39), [@zzahng87-cell](https://github.com/zzahng87-cell) 제보): 시작 및 주기 점검 상태 확인이 TCP FIN 종료를 기다리지 않고 `Content-Length` / `chunked` 본문 수신 완료 즉시 반환하도록 개선(`HTTP/1.0` 및 투명 루프백 프록시 대응)하고, 실패 시 정확한 단계·OS 오류 코드·마스킹된 상태 줄을 `server.log`에 기록합니다.
  - `service.rs`의 `probe_owned_api` / `probe_owned_agent_api`를 `probe_local_http_health`로 통합하고 `Host: 127.0.0.1:<port>` 및 5초 제한 시간을 적용했습니다. 실패 시 `RuntimeLogCategory::Health`로 `stage`(`connect` / `write` / `read` / `status` / `body`), `ErrorKind`, OS 오류 코드, 수신 바이트 수, 축약 상태 줄만 기록(토큰 및 타 서비스 본문 비노출)하며 6개 시나리오의 크로스 플랫폼 단위 테스트를 추가했습니다.
- **연결 테스트·Cloudflare 터널 종료·시작 오류의 실패 진단 로그 보강 및 업데이트 경고 필터 누락 수정**: 연결 테스트 실패, `cloudflared` 비정상 종료, 내장 API 작업 중단, 포트 바인딩 및 시작 구성 오류 시 마스킹된 실패 단계와 오류 코드를 `server.log`에 기록하도록 보강하고, 업데이트 경고가 **오류 및 경고** 필터에서 누락되던 문제를 수정했습니다.
  - `lib.rs` / `service.rs`에서 `test_public_connection` 실패 시 실패 단계·HTTP 상태 코드·하위 IO 오류 코드를 `RuntimeLogCategory::Health`로 기록(URL 및 응답 본문 비노출)하고, `service.rs`에 `api_task` 종료 사유·`TcpListener::bind` OS 오류 코드·시작 구성 오류 기록 및 `Health` 상태별 `publish()` 로그 레벨 매핑(`Down`/`Conflict`는 `error`, `Degraded`는 `warning`)을 반영했습니다.
  - `tunnel.rs`에서 `cloudflared` 종료 코드와 마스킹된 오류 출력(URL·호스트 경로·토큰 차단)을 수집하고 `edge_ready`를 `Host: 127.0.0.1:<port>` 및 HTTP 응답 경계 읽기 방식으로 강화했으며, `updater.rs`의 9곳 `"warn"`을 `"warning"`으로 통일하고 `audit.rs`의 잠금 `.unwrap()` 제거 및 기존 `"warn"` 로그 필터 호환성을 추가했습니다.

### 엔지니어링 및 테스트 개선
- **명령 승인 대기열 플러딩 방지 상한 강화**: `POST /agent/v1/exec` 승인 대기열에 토큰별·전역 하드 상한을 추가하여 폭주하거나 재시도 루프에 빠진 에이전트가 데스크톱 승인 창을 도배하거나 다른 Muse의 승인 흐름을 막는 상황을 방지했습니다.
  - `core/exec_runtime.rs`에 토큰당 최대 8건(`MAX_PENDING_APPROVALS_PER_TOKEN`)·전역 최대 24건(`MAX_PENDING_APPROVALS`) 상한을 적용해 초과 시 HTTP `429`(`too many pending approvals; wait for approval or expiry`)를 반환하도록 하고 단위 테스트를 추가했습니다.
- **Agent 토큰 저장소 직접 단위 테스트 추가**([#31](https://github.com/Aenvo/MuseLink/pull/31), [@andyvandaric](https://github.com/andyvandaric) 기여): `core/agent_tokens.rs`에 해시 저장, 인증 조회, 레거시 마이그레이션 멱등성 및 저장소 로드 가드(버전·32개 상한·중복 ID·크기 상한) 직접 단위 테스트를 추가했습니다.
- **프런트엔드 다국어 테이블 순도 빌드 가드 추가**([#27](https://github.com/Aenvo/MuseLink/pull/27), [@andyvandaric](https://github.com/andyvandaric) 기여): `pnpm build` 전에 `messages.ts`의 영어·일본어·한국어 테이블에 타 언어 문자가 잘못 붙여넣기 되었는지 자동 검사하고 CI 단위 테스트에 연동했습니다.
  - `muse-connector/scripts/check-en-purity.mjs` 및 `check-en-purity.test.mjs`를 병합하고 `japanese`의 한글 혼입·`korean`의 가나 혼입·0건 파싱 방지로 확장했으며 `.github/workflows/windows.yml`에 `node --test` 단계를 추가했습니다.
- **Tailscale Serve/Funnel 시간 초과 및 대여 매핑 회귀 테스트 보강**([#25](https://github.com/Aenvo/MuseLink/pull/25), 관련 [#24](https://github.com/Aenvo/MuseLink/issues/24), [@KammyAugust11](https://github.com/KammyAugust11) 기여): 대여 매핑의 HTTPS 사전 검사 생략, 빈 `CertDomains`, 나머지 시간 초과 문구 회귀 테스트를 고정했습니다.
- **GitHub Actions Node.js 20 지원 중단 경고 제거**: 지원 중단 예정인 Node.js 20 대상 액션을 네이티브 Node.js 24 지원 메이저 버전으로 업그레이드했습니다.
  - `.github/workflows/windows.yml`, `release.yml`, `signpath-test.yml`을 `actions/checkout@v6`, `actions/setup-node@v6`, `pnpm/action-setup@v6`, `actions/upload-artifact@v7`, `actions/download-artifact@v8`로 업데이트했습니다.

## [v0.5.2] - 2026-12-05

### 추가됨
- **백그라운드 자동 업데이트 확인, 3대 OS 네이티브 데스크톱 알림 및 트레이 새 버전 바로가기**: 메인 창이 시스템 트레이에 숨겨져 있어도 백그라운드에서 주기적으로 업데이트를 확인하며, 새 버전이 감지되면 Windows / macOS / Linux 네이티브 알림으로 알려 드립니다(단일 실행 세션 내 중복 알림은 억제하되, 앱 종료·재부팅 후 다음 실행 시 다시 알림. **설정 → 일반**에서 켜기/끄기 가능). 트레이 메뉴의 **새 버전 vX.Y.Z 사용 가능** 항목으로 업데이트 상세 모달을 바로 열 수 있습니다.
  - Rust 백엔드 `updater.rs`에 백그라운드 확인 스케줄러(시작 15초 후 첫 확인, 성공 후 8시간 주기, 실패 시 30분 후 재시도)를 추가하고 `tauri-plugin-notification` 및 `tray.rs` 동적 트레이 메뉴 항목(Linux AppIndicator 스레드 안전을 위해 표시 상태 변경 시에만 메인 스레드에서 메뉴 재구성)을 연동했습니다.
  - `DesktopState`에 `update_notifications_enabled`(기본 켜짐)를 추가해 설정 화면 및 4개 언어 UI에 반영했으며, `use-updater.ts`를 백엔드 이벤트 구독 구조로 전환해 알림 또는 트레이 항목 클릭 시 창을 앞으로 가져오고 **정보 → 업데이트 상세**로 바로 이동하도록 했습니다.
- **읽기 전용 연결 상태 엔드포인트 `/agent/v1/connection`**: 인증된 Muse가 현재 터널 방식, 노출 범위(`tailnet` / `public`), HTTPS 포트, 원격 승인 및 PIN 설정 상태를 읽기 전용으로 조회해 보안 설정 점검 안내에 활용할 수 있습니다.
  - `core/api.rs` 및 `service.rs`에 `GET /agent/v1/connection`을 추가했습니다(인증된 Agent 토큰만 허용하며 미인증·레거시 토큰·헬스 프로브 자격 증명은 거부). 호스트명·터널 ID·로컬 경로를 노출하지 않고 `version`, `provider`, `exposure`, `tailnet_only`, `https_port`, `tunnel_enabled`, `desired_enabled`, `remote_approval`(`enabled` / `mode` / `pin_configured`)만 반환하며 4개 언어 연결 안내(`agent-setup.ts`)에도 반영했습니다.

### 수정 및 개선
- **Tailscale 1.106.4 이상에서 「Tailscale 구성 구조를 알 수 없어 전달 설정을 변경하지 않았습니다」 오류가 발생하던 문제 수정**([#23](https://github.com/Aenvo/MuseLink/issues/23), [@pansy023](https://github.com/pansy023) 제보): 최신 Tailscale의 `ServeConfig` 최상위 키를 모두 인식해 연결 시작·전환 시 오탐 차단을 해소하고, 향후 알 수 없는 키가 등장해도 최상위 키 이름만 안전하게 표시합니다.
  - `tunnel.rs`에서 공식 `ServeConfig` 최상위 6개 키(`Web`, `TCP`, `AllowFunnel`, `Services`, `Foreground`, `ETag`)를 모두 인식해 `ETag`와 `Services`를 안전하게 허용하고 `Foreground` 중첩 구성을 재귀 검사하여 `https_port` 충돌을 확인합니다. 알 수 없는 키 발생 시 도메인이나 경로를 노출하지 않고 정렬된 최상위 키 목록만 표시하며 `i18n.tsx` / `messages.ts` 4개 언어 진단 및 단위 테스트를 보완했습니다.
- **Tailscale Serve/Funnel 최초 활성화 시 명령 시간 초과 수정 및 HTTPS Certificates 사전 확인 추가**([#24](https://github.com/Aenvo/MuseLink/issues/24), [@duyulo](https://github.com/duyulo) 제보): 새 Serve/Funnel 매핑을 만들기 전에 Tailnet의 HTTPS Certificates 활성화 여부를 먼저 확인해 명확한 해결 안내를 표시하고, 최초 TLS 인증서 발급에 맞춰 쓰기 명령 제한 시간을 90초로 늘리며 시간 초과 시 해당 하위 명령을 함께 표시합니다.
  - `tunnel.rs`에서 새 매핑 생성 전 `tailscale status --json`의 `BackendState == "Running"` 및 비어 있지 않은 `CertDomains`를 검사(미설정 시 `configuration_conflict`로 불필요한 재시도 중지). `run_cli` 제한 시간을 조회 15초 / Cloudflare 쓰기 30초 / Tailscale `serve`·`funnel` 쓰기 90초로 분리하고 터널 ID·호스트명·로컬 포트를 노출하지 않는 하위 명령 포함 오류 메시지, 4개 언어 진단 및 단위 테스트를 추가했습니다.
- **로그 페이지 전면 개선, 앱 전체 복사 알림 통일 및 개요 페이지 중복 카드 정리**: 로그 페이지의 기본 보기를 **모든 유형** 통합 타임라인으로 구성하고 검색창 오른쪽의 툴팁 지원 상태 확인 접기 아이콘, 장애 분석용 시간 프리셋(전체 기간 / 5분 / 15분 / 1시간 / 6시간 / 오늘 / 24시간 / 7일) 및 이전 날짜의 월/일 표시, 페이지당 20/50/100건 페이지네이션, **명령 실행**·**승인 기록**의 승인/만료 통합 표시, 상세 모달 우측 상단 복사 아이콘(자동 툴팁 방지) 및 GUI 전체 복사 성공 토스트 통일, 그리고 토큰 생성 및 연결 완료 후 개요 상단에 남아 있던 중복 안내 카드 제거를 반영했습니다.
  - 백엔드 `core/api.rs`에서 `/agent/v1/health`와 `/api/health?compact=1`의 정상 연속 200 중복 디스크 기록을 억제(상태 전환·실패·복구는 항상 기록)하고, 프런트엔드 `logs.tsx` 및 `log-export-dialog.tsx`에 `all` / `approvals` 범위, `접근` / `런타임` / `승인` 출처 배지, 연속 `health 200` 접기 카운트(`×N`), `/internal/approval-expired`(408)·시간 제한 자동 승인·로컬/원격 승인 결정 통합 표시를 추가했습니다.
- **SignPath Windows 코드 서명 릴리스 CI 게이트 및 독립 테스트 워크플로 추가**: `.github/workflows/release.yml`에 저장소 변수로 제어되는 SignPath Authenticode 서명 및 Tauri `.sig` 재서명 단계를 연동하고(정식 인증서 발급 전까지 기본 비활성화로 릴리스를 막지 않으며 프로덕션 릴리스에서 `test-signing` 사용 차단), 릴리스를 생성하지 않고 `test-signing`을 단독 검증할 수 있는 수동 실행 워크플로 `.github/workflows/signpath-test.yml`을 추가했습니다.
  - SignPath가 활성화되면 미서명 `MuseLink-<version>-windows-x64-setup.exe`만 업로드해 서명 요청을 보내고, `Get-AuthenticodeSignature` 및 SHA256 변경을 검증한 뒤 `tauri signer sign --app-version`으로 Minisign `.sig`를 재생성한 다음 최종 `windows-assets` 업로드 및 빌드 출처 증명(Attestation)을 수행합니다.

## [v0.5.1] - 2026-12-04

### 보안 강화
- **미인증 승인 상태 응답 최소화, 「원격 웹 페이지만」 로컬 승인 차단 및 공개 터널 PIN 미설정 경고 추가**: 미인증 `GET /approval/api/state`가 이제 `{"authenticated": false}`만 반환해 페어링 전 호스트명과 모드를 노출하지 않습니다. **원격 웹 페이지만** 모드에서는 대상 PC에서의 명령 승인을 실제로 차단(조회·거부만 허용)하여 오클릭을 방지합니다. 공개 HTTPS 터널에서 원격 승인이 켜져 있으나 고위험 확인 PIN이 미설정된 경우 **연결**과 **파일 권한 → 원격 승인**에 경고 배너와 **PIN 설정** / **Serve로 전환** 바로가기 버튼을 표시합니다.
  - 페어링 잠금 시 HTTP 429 응답에 `retry_after_sec`를 포함해 웹 콘솔에서 남은 잠금 초를 표시하며, 거부된 `decide` 시도(404)와 만료된 승인 카드를 감사 로그에 기록(`actor = "expired"` 및 생성·만료 시각 포함)하되 외부 응답은 일관되게 404를 유지합니다.
  - 3단계(전체 허용) 사용자 지정 시간이 4시간을 초과할 경우 데스크톱과 웹 모두에서 시간 숫자 재입력 확인을 요구하며, 4개 언어 README에 **Tailscale Serve(Tailnet 전용) + PIN** 권장 조합을 명시했습니다. `service.rs`와 `approval-dialog.tsx`에서 `remote_only` 활성 시 로컬 `allow_once`/`allow_session`을 차단(긴급 거부는 유지)합니다.
- **전이 의존성 `cookie`를 `0.18.3`으로 업데이트해 보안 권고 해결**([#22](https://github.com/Aenvo/MuseLink/issues/22), [@ujjwalD16](https://github.com/ujjwalD16) 제보): `Cargo.lock`의 Tauri 전이 의존성 `cookie`를 `0.18.2`에서 `0.18.3`으로 올려 GHSA-8wcq-xq25-7fhm / RUSTSEC-2026-0594를 해결했습니다.
  - 함께 제보된 Linux GTK3 전이 의존성 `glib 0.18.5`(RUSTSEC-2024-0429)도 검토했습니다. Tauri 2.x 상위 GTK3 바인딩(`gtk 0.18` / `webkit2gtk 2.0`) 제약으로 현재 `0.20` 단독 업그레이드는 불가하나, Windows·macOS 빌드에는 포함되지 않으며 MuseLink는 영향을 받는 `glib::VariantStrIter` API를 호출하지 않습니다.
- **오픈소스 코드 서명 정책 문서 추가**([#21](https://github.com/Aenvo/MuseLink/pull/21)): `CODE_SIGNING_POLICY.md`를 추가하고 4개 언어 README에 링크를 동기화했습니다.

### 수정 및 개선
- **새 토큰 대화상자 버튼·복사 피드백, 기기 목록 간격 수정 및 만료 세션 페이지네이션·연결 안내 개선**: 새 토큰 대화상자에서 **연결 안내 복사**를 주 버튼, **토큰 안전 복사**를 보조 버튼으로 교체하고, 복사 피드백 누락 및 토큰 복사 후에도 「안내 복사됨」이 남던 문제를 수정했습니다. 원격 기기 목록 상단 여백 누락을 수정하고, 원격 승인 웹 콘솔의 브라우저 언어 자동 감지(그 외 영어), 4시간 폴더 권한 **만료됨** 표시와 페이지네이션, 다중 토큰 이름 충돌 방지 및 Tailscale Serve 최초 연결 가이드를 보완했습니다.
  - `agent-connection.tsx`에 연결 안내 복사 토스트, 대화상자 포커스 트랩 대응 클립보드 폴백, 2초 자동 복원, 토큰 복사·대화상자 닫기 시 복사 상태 즉시 초기화를 추가했습니다. `agent-setup.ts`의 4개 언어 연결 안내에 다른 토큰의 동일 이름 커넥터 덮어쓰기 방지 규칙과 Tailscale Serve 최초 검증 가이드를 추가했습니다.
  - `remote-approval-panel.tsx` 구분선과 `py-4` 여백을 통일하고 `remote_approval_api.rs`에서 `400 {"error":"invalid_decision","allowed":["deny","allow_once","allow_session"]}`을 반환합니다. R7(비활성 시 404 및 `remote_only` 로컬 승인 차단), R8(크로스 토큰 긴급 비활성화 격리), 원격 승인 경로 민감 환경 변수 제거 회귀 테스트를 추가했습니다.

## [v0.5.0] - 2026-12-03

### 추가됨
- **크로스 디바이스 원격 명령 승인 콘솔**: Windows의 **파일 권한**에서 선택적으로 활성화하면 다른 PC나 모바일 브라우저의 독립된 `/approval` 콘솔에서 명령을 승인할 수 있으며, **원격 우선 / 원격 전용 / 양쪽 동시 알림** 팝업 라우팅, 3분 일회용 페어링 코드, 선택적 독립 승인 PIN을 지원합니다.
  - 기존 HTTPS 터널(Tailscale Serve 사설망 전용, Tailscale Funnel, Cloudflare 네임드 터널 호환)에 `/approval`을 마운트하며 기본값은 비활성화(404)입니다. `Authorization` 헤더를 거부해 Muse `agent-token`과 완전히 격리하고, `HttpOnly; SameSite=Strict` 세션 쿠키(`mas_`)와 `X-MuseLink-CSRF` 검증을 적용하며, `remote-approval.json`에는 솔트 해시와 10만 회 반복 PIN 해시만 저장합니다(민감 경로 보호 및 `mas_` 로그 마스킹 적용).
  - 실시간 롱 폴링(`/approval/api/poll`, 6초 재연결 유예)으로 승인 대기 목록, 최근 30건 실행 기록(웹 콘솔은 페이지당 5건 페이지네이션), 4시간 세션, 시간 제한 자동 승인을 동기화하고 개별 Muse 토큰 L1 긴급 비활성화를 제공합니다(원격으로 대상 PC의 `AccessPolicy` 허용 폴더를 확장하는 것은 금지). 데스크톱과 웹 콘솔 모두 승인 타임아웃을 3분(180초)으로 통일하고 4개 언어 연결 안내를 갱신했습니다.
- **단계별 시간 제한 자동 승인 및 읽기 전용 시스템 진단 완화**: **2단계 · 샌드박스 전용**과 **3단계 · 고위험 전체 자동 승인**(15/30/60분 프리셋 및 최대 24시간 사용자 지정)을 추가하고, 구조화된 위험 경고·면책 확인 모달, 양쪽 상시 카운트다운 경고 배너, 원클릭 **회수 및 중단**을 제공하며, 순수 읽기 전용 Windows 진단 명령을 세션 확인 단계로 완화했습니다.
  - `exec_policy.rs`에서 읽기 전용 `sc query`/`qc`, `reg query`, `wevtutil qe`/`gl`/`el`, `driverquery`, `systeminfo` 및 읽기 전용 PowerShell 레지스트리 조회를 `RiskTier::Session`(`system_diag_readonly` 태그)으로 조정했으며, 변경·내보내기·명령 체인은 계속 `Always`를 유지합니다.
  - 시간 제한 자동 승인은 Muse 토큰별로 격리된 메모리 전용 권한이며(재시작·일시 중지·명령 실행 끄기·토큰 비활성화 시 즉시 초기화), 2단계에서는 고위험·비샌드박스·난독화·다운로드 즉시 실행 명령에 계속 수동 확인을 요구하고 3단계는 기간 내 해당 토큰의 모든 명령을 자동 승인하면서 감사 로그를 완전히 남깁니다. 데스크톱·원격 콘솔 4개 언어 지원 및 트레이 툴팁 연동을 포함합니다.

### 수정 및 개선
- **업데이트 후 초기 설정 가이드가 다시 나타나고 연결 페이지에서 숨겨도 우측 하단이 사라지지 않던 문제 수정**: **연결** 페이지에서 **가이드 숨기기**를 누르면 우측 하단 플로팅 가이드가 완전히 숨겨지고 복원 플래그도 초기화됩니다. 설정이 미완료 상태면 버튼이 **가이드 계속하기**로 전환되며, 이미 연결된 기기에서는 재시작·업데이트 후 초기 설정 가이드가 다시 표시되지 않습니다.
  - `App.tsx`에 `"hidden"` 상태와 `dismissGuide()`를 추가하고, Muse 연결 이력이 있는 기기에서는 남아 있던 `localStorage` 복원 플래그를 자동 정리하도록 개선했습니다. `connection.tsx`, `overview.tsx`, `messages.ts`(4개 언어)에 **가이드 계속하기** 상태를 반영했습니다.
- **일본어 로컬라이제이션 품질 개선** ([#20](https://github.com/Aenvo/MuseLink/pull/20), [@ozekimasaki](https://github.com/ozekimasaki) 기여): 일본어 UI의 글꼴 스택을 로케일별로 수정하고, 중국어에서 유래한 「本機」 표현과 커넥터 이름 「Muse 本機ファイル」을 자연스러운 일본어로 고쳤으며, README.ja.md의 기술 설명을 영어판·구현과 일치시켰습니다.
  - `index.css`에 `:lang(ja)` / `:lang(ko)` 글꼴 스택을 추가해 Windows에서 일본어·한국어가 Microsoft YaHei의 중국어 자형으로 표시되던 문제를 수정했습니다.
  - `agent-setup.ts`의 커넥터 표시 이름을 「Muse ローカルファイル」(영어: Muse Local Files)로 통일하고, `messages.ts` 일본어 카탈로그의 「本機」 7건을 「このコンピューター」로 수정했으며 번역투 표현을 다듬고 Tailscale 용어를 「サインイン」으로 통일했습니다.
  - `README.ja.md`에 SHA-256 파생 워크스페이스 SID, Windows JobObject 기반 자식 프로세스 정리, 4 MiB 청크 권장 이유(터널 안정성)를 보완했습니다.

## [v0.4.1] - 2026-12-01

### 추가됨
- **한국어 인터페이스 및 문서 지원**([#19](https://github.com/Aenvo/MuseLink/pull/19), 원어민 검수 [@mingyu_wtf](https://x.com/mingyu_wtf)): **설정 → 일반 → 표시 언어**에서 한국어를 선택할 수 있으며, 시스템 언어가 한국어이면 자동으로 적용됩니다. 한국어 README와 변경 로그도 함께 추가했습니다.
  - 프런트엔드(`i18n.tsx`, `messages.ts`, `agent-setup.ts`, `settings.tsx`, `logs.tsx`, `changelog-dialog.tsx`)와 Rust 백엔드(`profile.rs`, `tray.rs`, `lib.rs`, `updater.rs`)에 `ko`를 연결하고, `README.ko.md`와 `CHANGELOG.ko.md`를 추가했으며, `generate-release-notes.ps1`에 한국어 우선순위와 macOS 첫 실행 안내를 설정했습니다.
  - 원어민 검수로 UI 문자열 911개와 주요 화면 7개를 모두 확인하고 266개를 다듬었습니다. 설명과 알림은 `~합니다`, 요청은 `~해 주세요`, 확인은 `~하시겠습니까?`로 어조를 통일하고, 딱딱한 `~하십시오` 91곳을 바꿨으며, "선택한 폴더를 열 수 없습니다", "Cloudflare 에지에 연결되었습니다" 등의 오역을 바로잡고 `메인 창`, `일시 중지`, `데스크톱`, `인덱스` 등 용어를 통일했습니다.

### 수정 및 개선
- **Linux AppImage 파일명 표준화 및 AppImageUpdate(`.zsync`) 지원**: Linux AppImage 배포 파일명을 `MuseLink-<version>-x86_64.AppImage`로 변경하고 표준 `gh-releases-zsync` 업데이트 정보를 내장했으며 `.zsync` 파일을 함께 배포합니다.
  - `.github/workflows/release.yml`, `generate-updater-manifest.ps1`, `generate-release-notes.ps1` 및 모든 언어의 `README*.md`를 업데이트하여 `.upd_info` 섹션을 검증·내장하고 필요 시 Minisign `.sig`를 재서명한 뒤 `MuseLink-<version>-x86_64.AppImage.zsync`를 생성해 `SHA256SUMS.txt`와 릴리스 파일에 포함했습니다.

## [v0.4.0] - 2026-11-30

### 추가됨
- **다중 Muse 전용 토큰, 세밀한 권한 범위 지정 및 Muse 이름 자동 동기화**([#5](https://github.com/Aenvo/MuseLink/issues/5) 해결): 단일 호스트에서 여러 Muse에 각각 독립된 토큰을 발급하고 토큰별 작업/폴더 범위를 제한할 수 있으며, 다른 Muse에 영향을 주지 않고 개별 활성화/교체/폐기가 가능합니다. 또한 `POST /agent/v1/client/identity`를 통한 Muse 이름 자동 동기화와 AI가 수정할 수 없는 로컬 메모를 함께 제공하여 승인 및 감사 확인을 지원합니다.
  - **해시 전용 저장 및 초기 연결 전 메모리 임시 복사**: `core/agent_tokens.rs`와 `agent-tokens.json`(에이전트 접근 차단 및 Unix `0600` 권한 보호 적용)을 추가하여 디스크에는 SHA-256 해시와 마스킹된 힌트(`mfa_ab12…xy89`)만 저장합니다. 새로 생성하거나 교체한 시크릿은 디스크에 기록되지 않고 프로세스 메모리에만 임시 유지되며, Muse가 처음 연결하거나 앱을 재시작할 때까지 목록 행의 **토큰 복사** 버튼으로 개인정보 보호 클립보드에 복사할 수 있습니다. 기존 평문 `agent-token` 파일은 시작 시 자동으로 마이그레이션된 뒤 삭제되어 기존 연결이 끊어지지 않으며, 로컬 및 공개 상태 확인에는 `GET /agent/v1/health`만 허용하는 30초 메모리 전용 논스를 사용합니다.
  - **권한 교집합, 폴더 트리 부분 선택 및 토큰별 격리**: 각 토큰은 전역 파일 권한 범위 내에서 `search` / `read` / `write` / `exec` 스위치를 개별 구성하고(전역에서 비활성화된 항목은 비활성 상태로 표시되며 마우스 오버 툴팁 제공) 승인된 폴더 및 하위 폴더의 트리 부분 집합을 선택할 수 있습니다(경로를 클릭하여 탐색기/Finder/파일 관리자에서 바로 열기 지원). `/agent/v1/roots`, `locations/desktop`, 파일 읽기/쓰기 및 검색(격리된 범위별 검색 캐시 사용)은 호출 토큰의 권한과 교집합으로 적용됩니다. 명령 작업, 승인 대화상자(동기화된 Muse 이름, 로컬 메모, 이전 이름 알림, 클릭 가능한 작업 공간 경로, 원클릭 명령 복사 및 **이 프로젝트 임시 허용** 툴팁 표시), 세션 허용은 모두 `token_id`별로 격리되어 하나의 토큰을 비활성화·교체·폐기해도 해당 토큰의 작업과 세션만 취소됩니다.
  - **Muse 이름 동기화 및 호출 주체 감사**: 제어 문자 및 BiDi 스푸핑 문자를 정제하고 분당 5회 속도 제한을 적용한 `POST /agent/v1/client/identity`를 추가했으며, 각 토큰의 실제 권한에 맞춘 연결 안내를 통해 Muse가 첫 연결 시 이름을 등록하고 이름 변경 전 확인을 요청하도록 안내합니다. 감사 로그와 CSV 내보내기에 `token_name` / `token_id` 및 승인 주체 예약 필드가 추가되었으며, **연결** 페이지의 전체 토큰 목록 관리 UI와 **설정 → 데이터**의 바로가기를 모든 지원 언어에 반영했습니다.

## [v0.3.4] - 2026-11-29

### 추가됨
- **macOS Spotlight 고속 파일 검색 및 자동 폴백**([#17](https://github.com/Aenvo/MuseLink/pull/17), [@Acrabxie](https://github.com/Acrabxie) 기여): macOS에서 승인된 폴더로 제한된 시스템 Spotlight(`/usr/bin/mdfind`) 검색을 우선 사용하고, 인덱스되지 않은 디렉터리나 후보 상한 초과 시 내장 디렉터리 순회 인덱스으로 자동 폴백합니다.
  - `core/spotlight.rs`를 추가하여 `search.rs` 및 `access_runtime.rs`(`search_spotlight`, `sp-` 커서)에 통합했습니다. 동시 stdout 비우기(파이프 교착 상태 방지), 취소 및 타임아웃 처리, 따옴표/와일드카드 이스케이프, 무손실 `OsStr` 경로 디코딩, 대소문자 구분 볼륨에서의 대소문자 보존 중복 제거, 루트별 캐시된 샘플 커버리지 프로브를 구현하여 미인덱스 폴더가 잘못된 빈 결과를 반환하지 않도록 했습니다.
  - macOS의 **설정 → 데이터**에서 **Spotlight 인덱스 준비 완료** 상태를 표시하도록 모든 지원 언어를 업데이트하고, Windows 외 환경에서 `open_tool_setup("everything")` 호출 시 플랫폼별 안내를 반환하도록 개선했습니다.
- **Agent 쓰기용 콘텐츠 버전 사전 조건 추가**: 전체 파일 JSON 읽기 및 쓰기 응답에 콘텐츠 해시 `edit_version`을 반환하며, 쓰기 요청 시 `if_version`을 전달하여 동일한 MuseLink 인스턴스 내 동시 편집으로 인한 무단 덮어쓰기를 방지합니다.
  - `/agent/v1/read`(전체 파일 JSON) 및 `/agent/v1/write` 모두 `edit_version`(`sha256-...`)을 반환합니다. 조건부 쓰기는 독점 `file_commits` 잠금을 획득하여 실제 파일 해시(16진수 대소문자 무관)를 검증하고, 불일치하거나 파일이 없으면 HTTP 412를 반환하여 호출자가 다시 읽고 병합할 수 있게 합니다(`null`은 무조건 쓰기, 잘못된 형식은 HTTP 400). 모든 지원 언어의 Muse 연결 안내도 함께 업데이트했습니다.

### 수정 및 개선
- **Tailscale 진단 정보 강화, Unix 파일명 규칙 정비 및 macOS CI 커버리지 확대**([#17](https://github.com/Aenvo/MuseLink/pull/17), [@Acrabxie](https://github.com/Acrabxie) 기여): Tailscale CLI 및 JSON 파싱 오류 시 바이너리 경로, 출력 발췌, 여러 줄 메시지(Funnel 일회성 인증 링크 포함)를 함께 표시하며, Unix 호스트에서 정상 파일명을 허용하고 심볼릭 링크 탈출 테스트를 실행하며 CI에서 macOS Universal 양쪽 아키텍처를 모두 검증합니다.
  - `tunnel.rs`에서 stderr의 비어 있지 않은 오류 줄을 최대 3줄까지 보존(비어 있으면 stdout 사용)하고 JSON 파싱 실패 시 실행 파일 경로와 잘린 출력을 포함하도록 개선했으며, 공식 `Tailscale.app` 및 Homebrew CLI 탐색을 유지하면서 Unix 폴백 경로로 `~/.local/bin`을 추가했습니다.
  - `path_guard.rs`의 Windows 전용 경로 규칙(백슬래시 구분자, 드라이브/UNC 접두사, ADS 콜론, 끝 점/공백, 예약된 장치 이름)을 Windows로 한정하고, `api.rs`에서 Unix `symlink_escape` 테스트를 무조건 활성화했으며, `build.rs`에서 `icons/icon.icns`를 감시하고 macOS CI 작업에 `aarch64-apple-darwin` 및 `x86_64-apple-darwin` `cargo check` 단계를 추가했습니다.
- **지속적 연결 복구 및 Cloudflare 엣지 준비 상태 진단**: 일시적 장애 시 5회 시도 후 포기하지 않고 상한이 있는 백오프로 계속 재시도하며, 포트/매핑 충돌 시 원클릭 **지금 다시 시도** 버튼을 제공합니다. Cloudflare 지정 터널은 정제된 오류 분류와 함께 실제 엣지 준비 상태를 확인합니다.
  - 슈퍼바이저의 5회 재시도 하드 상한을 제거하고 `15s → 30s → 60s → 120s` 상한 백오프로 전환했으며, 구성/포트 충돌(`Health::Conflict`는 자동 재시도 일시 중지)과 일시적 장애를 분리하고 유지 관리 또는 종료 중 `toggle(true)` 호출을 거부하도록 했습니다.
  - 관리형 `cloudflared`가 명시적 `--loglevel info --metrics 127.0.0.1:0`으로 실행되며, 시작 후 잠시 대기한 뒤 로컬 `/ready`(`readyConnections > 0`)를 확인합니다. 원시 도구 출력을 로그에 남기지 않고 타임스탬프가 포함된 분류별 DNS/엣지/오리진 진단 정보만 유지하며, 자동 재시작 중에도 엣지 준비가 복구될 때까지 마지막 충돌 진단을 보존하고 **연결** 페이지에 프로세스 상태, 엣지 준비 상태, 로컬 엔드포인트 확인 시각 및 **지금 다시 시도** 버튼을 깔끔하게 표시합니다.
- **경량 인증 상태 확인 엔드포인트**: 로컬 소유권 확인과 엔드포인트 테스트가 고정 크기의 인증 상태 확인 엔드포인트를 사용하도록 변경하여, 수백 개의 폴더를 승인하더라도 상태 응답 크기 제한을 초과하지 않습니다.
  - `GET /agent/v1/health`(`{"ok": true, "version": "1"}`) 및 레거시 `GET /api/health?compact=1`을 추가하여 `probe_owned_agent_api`, `probe_owned_api`, `test_public_connection`에 연결했으며, 상태 확인 요청은 감사 로그에 기록되되 파일 활동 카운터에서는 제외됩니다.
- **크로스 플랫폼 설정 안내, 호스트명 자동 제안 및 명령 실행 가용성 제어**: macOS와 Linux에서도 호스트 이름을 자동으로 제안하고 OS별 Tailscale 도움말 링크를 열며, 명령 실행은 Windows에서 활성화되고 읽기/쓰기 가능한 범위가 있을 때만 안내합니다.
  - `libc::gethostname`을 통해 Unix `suggested_device_name`을 구현하고 `open_tool_setup`에 Linux용 Tailscale 다운로드/설치 링크를 추가했으며, Windows 전용 설정 문구를 Funnel, Serve, Cloudflare 공급자별 안내로 교체했습니다.
  - `ExecRuntime::available`과 별도의 `exec_supported` / `exec_available` 스냅샷 필드(사용자 토글 `exec_enabled`와 구분)를 추가하고, `GET /agent/v1/roots`에 `exec` 필드를 포함했으며, 비 Windows 호스트에서는 오래된 설정을 정리하고 `set_exec_enabled(true)`를 거부합니다.
- **대소문자 구분 볼륨의 파일시스템 ID 기반 폴더 중복 제거**: 폴더 선택 시 소문자 경로 문자열 대신 실제 디렉터리 식별자를 기준으로 중복을 판별하여, 대소문자 구분 볼륨에서 `Project`와 `project`를 각각 독립적으로 승인할 수 있습니다.
  - `core/handle`에 임시 `(volume, object)` 디렉터리 식별자 검사를 추가하여 `pick_directory`가 재선택 시 기존 표기를 유지하고 `AccessRuntime::validate`가 설정 스키마 버전 변경 없이 중복 디렉터리 별칭을 거부하도록 했습니다.
- **시작 시 자동 업데이트 확인이 실행 전에 취소되던 문제 수정**: macOS, Windows, Linux에서 MuseLink를 열면 새 릴리스를 안정적으로 확인하여 업데이트 알림을 자동 표시하며, 장시간 실행되는 트레이 세션에서도 절전 해제 또는 온라인 복귀 후 쿨다운 주기에 따라 다시 확인합니다.
  - `useUpdater`가 전체 `snapshot` 객체에 의존하면서 4초 타이머 실행 전에 `autoChecked`를 설정하던 경쟁 상태를 수정했습니다(초기 `bridge-snapshot` 푸시 또는 1.5초 인덱스 폴링이 클린업을 실행해 타이머를 해제하고 시작 확인을 영구적으로 건너뛰던 문제).
  - 순수 스케줄링 헬퍼(`updater-schedule.ts`)를 분리하여 창 표시 여부, 쿨다운(성공 후 6시간, 백그라운드 실패 후 10분), `online` 재시도 및 포커스 복귀 확인을 연결했습니다. 트레이에 숨겨진 동안에는 타이머가 실행되지 않고, 백그라운드 실패가 이미 감지된 업데이트를 지우지 않으며, 백그라운드 확인 진행 중 **업데이트 확인**을 클릭하면 진행 중인 요청을 재사용하고 승격합니다.
  - 플로팅 알림과 함께 **정보** 탭에 은은한 업데이트 알림 점을 추가했고, `updater.rs`에 비 200 HTTP 상태, 읽기 중단 및 매니페스트 파싱 오류 로그를 남기며, 크로스 플랫폼 루프백 모의 QA용 디버그 전용 `auto_update_check_enabled` 플래그(릴리스 빌드에서는 제외)를 추가했습니다.

### 보안 및 안정성
- **권한 변경 및 프로세스 실행 시 명령 실행 허용 재검증**([#18](https://github.com/Aenvo/MuseLink/pull/18)): 파일 권한을 더 엄격하게 저장하면 접근 권한을 잃은 프로젝트의 실행 중인 명령(자식 프로세스 트리 포함)을 즉시 중지하고 승인 및 세션 허용을 취소하며, 다른 승인된 프로젝트는 계속 실행됩니다.
  - `AccessRuntime::save_and_reconcile`이 정책 쓰기 잠금 내에서 `ExecRuntime::reconcile_access`를 호출하도록 연결하고, `run_process`에서 네이티브 프로세스 생성까지 `legacy_requests` 읽기 잠금을 유지하여 승인-실행 간 경쟁 구간을 차단했으며, 쓰기 보호된 민감 작업 공간에 대한 `Operation::Write` 검사도 강화했습니다.
- **Unix 자격 증명 디렉터리 및 토큰 파일 권한 강화**([#18](https://github.com/Aenvo/MuseLink/pull/18)): Linux 및 macOS에서 개인 `~/.muse-bridge` 디렉터리(`0700`)와 토큰 파일(`0600`)에 소유자 전용 권한을 강제하며, 기존 설치 환경도 로드 시 토큰 값을 변경하지 않고 권한을 강화합니다.
  - `O_DIRECTORY | O_NOFOLLOW`, fd 상대 `openat`/`renameat`, UID 및 `nlink == 1` 검사를 사용하는 `core/token/private.rs`를 추가하여 심볼릭 링크, 하드 링크 및 타 사용자 소유 자격 증명을 거부합니다. macOS에서는 확장 ACL이 있을 경우 제거(ACL 미지원 볼륨은 안전하게 무시)하며, 읽을 수 없는 `agent-token` 파일이 있을 때 조용히 레거시 마이그레이션으로 넘어가지 않고 안전하게 차단합니다.
- **수동 및 외부에서 수정된 Tailscale Serve / Funnel 매핑 보존**([#18](https://github.com/Aenvo/MuseLink/pull/18)): 기존 수동 Tailscale 매핑을 빌려 사용하는 경우, 일시 중지하거나 종료할 때 로컬 API만 중지하고 수동 또는 외부에서 변경된 전달 규칙을 그대로 보존합니다.
  - `Borrowed`와 `Created(mapping)` 터널 소유권을 분리하여 `tunnel-owner-v2.json`에 저장(자동 정리 시 레거시 `tunnel-owner.json` 무시)하고, `stop()`은 현재 포트 매핑이 MuseLink가 생성한 정확한 스냅샷과 일치할 때만 `off`를 실행하며 매핑이 보존된 경우 명확한 상태 메시지를 표시합니다.
- **레거시 `/api/write`에서 문자열 `content` 명시 필수화**([#18](https://github.com/Aenvo/MuseLink/pull/18)): `content`가 누락된 레거시 쓰기 요청은 기존 파일을 조용히 0바이트로 잘라내는 대신 HTTP 400을 반환하고 파일을 그대로 유지합니다(빈 파일을 쓰려면 `"content": ""`를 전달하세요).
- **릴리스 빌드 및 초안 메타데이터를 검증된 태그 커밋에 고정**([#18](https://github.com/Aenvo/MuseLink/pull/18)): 태그 푸시와 수동 Release 워크플로 실행 모두 태그, 3개의 패키지 매니페스트 및 다국어 변경 로그를 사전 검증한 뒤 해당 정확한 커밋에서 모든 플랫폼 자산, 업데이터 매니페스트 및 릴리스 노트를 빌드합니다.
  - `muse-connector/scripts/resolve-release-source.ps1` 및 회귀 테스트 `muse-connector/tests/release_source.py`를 추가하고, `generate-release-notes.ps1`의 릴리스 노트 링크를 검증된 커밋 SHA에 고정했으며, CI(`.github/workflows/windows.yml`)에 Linux / macOS Rust 테스트 작업과 릴리스 리졸버 테스트를 확장했습니다.

## [v0.3.3] - 2026-11-28

### 개선 및 추가됨
- **Tailscale Serve(Tailnet 전용) 연결 공급자 및 사용자 지정 HTTPS 포트 추가**: Muse와 대상 장치가 동일한 Tailnet을 공유하는 경우 **연결**에서 Tailscale Serve로 전환하여 경고 없이 관리형 비공개 HTTPS 전달을 사용할 수 있으며, 443 포트가 다른 서비스에서 사용 중일 때 대체 HTTPS 포트를 선택할 수 있습니다.
  - `tailscale_serve` 공급자 및 `https_port` 설정(`tunnel.rs`, `profile.rs`, `service.rs`)을 추가했습니다. Tailscale Funnel은 `443`(기본값), `8443`, `10000` 포트를 지원하고, Tailscale Serve는 `443`, `8443`, `10000` 또는 임의의 사용자 지정 포트(`1–65535`)를 지원합니다. 다른 포트에 영향을 주지 않고 `--https=<port>` 시작/중지 및 포트별 배타성 검사를 관리하며, 기존에 일치하는 `tailscale serve` 매핑을 재사용합니다(`:443` 생략, 사용자 지정 포트는 `:port` 유지).
  - **양방향 노출 방지 가드**: `Tailscale Funnel` 모드에서는 선택한 포트에 일치하는 기존 `tailscale serve` 규칙이 있더라도 공개 Funnel로 자동 승격하지 않고 공급자 전환을 안내합니다. 반대로 `Tailscale Serve` 모드에서도 공개 Funnel이 활성화된 포트는 인수하지 않습니다.
  - **연결** 페이지에 HTTPS 포트 선택기, 상시 표시 공급자 설명, Tailnet 전용 연결 안내 카드(MagicDNS / HTTPS Certificates 툴팁 및 Tailscale DNS 콘솔 바로가기 포함)를 추가하고, 개요·설정 안내·상태 확인 전반에 Tailnet 현지화 문구를 반영했습니다(`zh-CN` / `en` / `ja`).

### 보안 및 안정성
- **난독화 플래그 및 다운로드 크래들에 대한 명령 승인 강화**([#15](https://github.com/Aenvo/MuseLink/pull/15), [@KammyAugust11](https://github.com/KammyAugust11) 기여): 명령 승인이 PowerShell `-EncodedCommand` 접두사 축약형과 인라인 다운로드-실행(download cradle) 패턴을 탐지하여 세션 허용 대신 항상 일회성 확인을 요구합니다.
  - `-ec` 및 더 긴 `-EncodedCommand` 접두사(`-enc`, `-enco` 등)는 전역적으로 일치시키고, 짧은 접두사(`-e`, `-en`)는 `powershell` / `pwsh` 호출로 한정하여 `pip install -e .`, `rg -e`, `node -e` 같은 일반 개발자 명령이 오탐되지 않도록 했습니다.
  - 현지화된 승인 대화상자 라벨(`zh-CN` / `en` / `ja`)과 함께 `download_cradle` 위험 태그를 추가하여 `Net.WebClient`(`DownloadString` / `DownloadData` / `DownloadFile`) 및 `Invoke-WebRequest` / `iwr` / `Invoke-RestMethod` / `irm` / `curl` / `wget`이 `iex`와 결합되거나 인터프리터로 파이프되는 패턴을 탐지하되 단순 파일 다운로드는 기존대로 유지합니다.
- **명령 실행 자식 프로세스에서 자격 증명 유사 환경 변수 제거**([#14](https://github.com/Aenvo/MuseLink/pull/14), [@KammyAugust11](https://github.com/KammyAugust11) 기여): 샌드박스 자식 프로세스 환경 블록을 구성할 때 주요 서드파티 토큰 및 비밀 환경 변수를 자동으로 제거하여 에이전트가 실행한 명령이 호스트 자격 증명을 읽지 못하도록 합니다.
  - 플랫폼 독립적인 `core/env_scrub.rs`를 추가하여 `sandbox.rs`의 `build_clean_env`에 연결했으며, 값을 읽거나 기록하지 않고 대소문자를 구분하지 않는 정확한 변수 목록(`GITHUB_TOKEN`, `AWS_SECRET_ACCESS_KEY`, `OPENAI_API_KEY` 등)과 민감 부분 문자열(`TOKEN`, `SECRET`, `PASSWORD`, `PASSWD`, `API_KEY`, `APIKEY`, `PRIVATE_KEY`, `ACCESS_KEY`, `CREDENTIAL`)을 필터링합니다. `PATH`, `SystemRoot`, `TEMP` 등 필수 변수는 그대로 유지됩니다.
- **릴리스 아티팩트 빌드 출처 증명(Build provenance attestation)**([#16](https://github.com/Aenvo/MuseLink/pull/16), [@KammyAugust11](https://github.com/KammyAugust11) 기여): 릴리스 워크플로가 Windows / Linux / macOS 릴리스 자산에 대해 GitHub 빌드 출처 증명을 생성하므로, 사용자가 `gh attestation verify`로 다운로드한 바이너리가 이 저장소의 소스에서 GitHub Actions로 빌드되었으며 변조되지 않았음을 검증할 수 있습니다.

## [v0.3.2] - 2026-11-28

### 개선 및 추가됨
- **첫 실행 시 시스템 언어 자동 감지(기본값 영어)**: MuseLink를 처음 실행하면 OS 언어를 자동으로 감지하며(중국어 로캘은 간체 중국어, 일본어는 일본어, 그 외 로캘은 영어 기본값), **설정 → 일반**에서 언어를 수동 변경하면 해당 선택이 고정됩니다.
  - **네이티브 크로스 플랫폼 로캘 감지**: Windows에서는 `GetUserPreferredUILanguages` / `GetUserDefaultLocaleName`, macOS에서는 `NSLocale.preferredLanguages`(셸 `LANG` 없이 Finder/Dock에서 실행할 때도 안정 동작), Linux에서는 POSIX / GNU gettext 우선순위(`LC_ALL` → `LC_MESSAGES` → `LANG`, `C`/`POSIX`가 아닐 때 `LANGUAGE` 포함)를 사용합니다.
  - **깔끔한 초기 실행 상태 및 영어 기본값**: 환경설정이 저장되기 전까지 자동 감지된 언어를 메모리에만 유지하여 `fresh_setup` 온보딩 흐름을 보존하며, 메인 창 제목, HTML `lang`, 스냅샷 이전 프런트엔드 폴백 및 Windows NSIS 설치 프로그램 폴백 언어를 영어로 통일했습니다.
- **앱 내 계층형 변경 로그 보기 및 네이티브 일본어 변경 로그**: 앱 내 **정보 → 변경 로그 / 릴리스 노트** 대화상자가 기본적으로 간결한 핵심 요약을 표시하고 버전별 상세 토글로 기술 세부 사항을 펼칠 수 있게 되었으며, 일본어 UI에서 네이티브 일본어 변경 로그를 바로 표시합니다.
  - `CHANGELOG.ja.md`를 추가하여 일본어 앱 내 대화상자와 GitHub 링크가 영어로 폴백되지 않도록 했습니다.
  - CI 및 릴리스 워크플로를 개선하여 모든 `CHANGELOG*.md`와 `README*.md` 로캘을 자동 탐색하고, 언어 간 버전 동기화를 검증하며, 새 언어가 추가될 때 다국어 GitHub Release 노트를 자동으로 조립하도록 했습니다.

### 보안 및 안정성
- **레거시 `/api` 호환성을 설정 → 호환성의 선택적 활성화(opt-in)로 전환**([#10](https://github.com/Aenvo/MuseLink/pull/10), [@KammyAugust11](https://github.com/KammyAugust11) 기여): 신규 설치 및 이미 `/agent/v1`을 사용하는 환경에서는 공개 토큰 노출을 줄이기 위해 레거시 `/api/*` 라우트를 기본적으로 비활성화(404)하며, 순수 레거시 File Bridge 사용자는 업그레이드 시 호환성이 자동 유지됩니다.
  - **대상별 업그레이드 마이그레이션 및 깔끔한 신규 설치**: `desktop-state.json`에 `legacy_api_enabled`가 설정되지 않은 경우, `desktop-state.json`을 미리 생성하지 않고 순수 레거시 구성(`agent-token` 없이 기존 `config.json` + `token` 존재)만 자동으로 활성 상태를 유지합니다. 신규 폴더 모드 설치는 더 이상 레거시 `config.json`이나 `token` 파일을 생성하지 않습니다.
  - **설정 → 호환성 제어 및 수명 주기**: **설정 → 호환성**에 선택적 토글(기존 레거시 구성 또는 저장된 폴더 모드 권한으로 제한되며 전체 드라이브 모드로 확장되지 않음)과 레거시 파일 토큰 교체 및 폴더 열기 기능을 추가했습니다. 비활성화해도 로컬 토큰 파일은 유지되며, 활성화된 인터페이스가 남지 않으면 연결이 자동으로 일시 중지됩니다.
  - **인터페이스별 프로브, 속도 제한 및 통계**: 비활성화된 `/api/*` 라우트는 미인증 속도 제한을 유지하면서 인증 전에 404를 반환하여 파일 활동 통계를 오염시키지 않습니다. 내장 소유권 프로브는 에이전트 토큰이 존재할 때 `/agent/v1/roots` JSON을 검증하며, 레거시 작업 인수 시 레거시 `/api`를 자동 활성화(롤백 시 복원)합니다.
- **기본 자격 증명 보호 범위 확대**([#9](https://github.com/Aenvo/MuseLink/pull/9), [@KammyAugust11](https://github.com/KammyAugust11) 기여): 전체 디스크 또는 홈 폴더 권한을 부여한 경우에도 주요 클라우드/컨테이너 자격 증명 폴더와 브라우저 로그인 저장소에 대한 기본 읽기·검색·쓰기 보호를 추가했습니다.
  - `.npmrc` 및 `.pypirc`를 쓰기 전용 보호에서 전체 보호로 상향하고, `.docker`, `.kube`, `.azure`, gcloud 자격 증명 디렉터리를 추가했습니다.
  - 플랫폼별 브라우저 자격 증명 저장소 보호를 추가했습니다: Windows(Chrome / Edge `User Data`, Firefox `Profiles`), macOS(기존 `~/Library/Keychains`와 함께 Application Support 하위 Chrome / Edge / Firefox), Linux(`google-chrome` / `chromium` / `microsoft-edge`, `.mozilla/firefox`).

## [v0.3.1] - 2026-11-27

### 수정 및 크로스 플랫폼 대응
- **모든 플랫폼에서 "전용 토큰 복사" 실패 문제 수정**([#12](https://github.com/Aenvo/MuseLink/pull/12)): macOS 네이티브 시크릿 클립보드 지원, Linux 시스템 클립보드 도구 연동, Windows 경합 재시도 및 실행 가능한 실패 진단 안내를 구현했습니다.
  - **네이티브 macOS 시크릿 페이스트보드**: AppKit `NSPasteboard`에 `org.nspasteboard.ConcealedType`, `org.nspasteboard.TransientType`, `CurrentHostOnly`를 설정하여 자격 증명이 클립보드 관리자나 Universal Clipboard 동기화에 노출되지 않도록 했습니다.
  - **Linux 클립보드 지원**: 명령줄에 토큰을 노출하지 않고 `wl-copy`, `xclip` 또는 `xsel`의 stdin으로 전달하며, stdio를 분리하여 백그라운드 클립보드 데몬이 멈추지 않도록 했습니다.
  - **Windows 클립보드 재시도 및 개인정보 보호 플래그**: 일시적 경합을 완화하기 위해 `OpenClipboard` 주변에 짧은 백오프 재시도를 추가하고 4바이트 `DWORD(0)` 마커(`ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory`, `CanUploadClipboardData`)를 표준화했습니다.
  - **실행 가능한 실패 진단**: **토큰 파일 위치 열기** 폴백을 유지하면서 설정 안내와 연결 카드에 현지화된 실패 원인(ZH/EN/JA)을 표시하도록 했습니다.
- **macOS / Linux "로컬 드라이브 관리(전체 접근)"에서 Desktop 및 모든 요청이 HTTP 403을 반환하던 문제 수정**([#12](https://github.com/Aenvo/MuseLink/pull/12)): 시스템 루트(`/`) 탐색, Unix 민감 경로 보호 및 macOS 개인정보 보호 안내를 추가했습니다.
  - **Unix 로컬 루트 탐색 및 검증**: macOS와 Linux에서 `root` -> `/`를 노출하는 `fixed_local_roots()`를 구현하고, 디스크 별칭 검증 및 디스크 선택 UI(`System root (/)`)를 업데이트했으며, 빈 루트 맵에서 안전하게 실패하도록 하여 빈 `/agent/v1/roots`와 `/agent/v1/locations/desktop` HTTP 403 문제를 해결했습니다.
  - **macOS / Linux 민감 경로 보호 및 안전한 검색 제외**: macOS `~/Library/Keychains` 전체 보호와 시스템 디렉터리, 자동 시작 경로(`~/Library/LaunchAgents`, `~/.config/autostart`), 로그인 셸 프로필(`.zprofile`, `.zshenv`, `.bash_profile`), `.app` 번들의 기본 쓰기 보호를 추가했습니다. 직접 읽기는 차단하지 않으면서 macOS `/System`, `/Library`, `/Applications`, `/usr`, `/bin`, `/sbin`, `/private`, `~/Library`(지연된 iCloud / 앱 컨테이너 TCC 프롬프트 폭주 방지), 사진 보관함, `/dev`, 비로컬 `/Volumes/*` 마운트(및 Linux `/proc`, `/sys`, `/dev`, `/run`)를 백그라운드 스캔에서 제외했습니다.
  - **macOS 개인정보 보호 권한(TCC) UX 및 API 오류 명확화**: 재귀 인덱스 전에 데스크톱, 문서, 다운로드 폴더 권한을 사전 요청하고, macOS용 원클릭 **전체 디스크 접근 권한 설정 열기** 버튼을 추가했으며, 3개 언어의 데스크톱 문구를 플랫폼 중립적으로 정비하고 OS `PermissionDenied` 오류를 명확한 HTTP 403 응답으로 매핑했습니다.
- **README의 Windows 샌드박스 경계 문구 수정 및 3개 언어 메타데이터 동기화**([#11](https://github.com/Aenvo/MuseLink/pull/11), [@KammyAugust11](https://github.com/KammyAugust11) 기여): README 전반의 샌드박스 타임아웃 적용과 `Everyone` / `RESTRICTED` SID 쓰기 범위 설명을 명확히 하고, 3개 언어 헤더, 플랫폼 배지 및 패키지 메타데이터를 일치시켰습니다.

## [v0.3.0] - 2026-11-27

### 추가됨
- **앱 내 자동 업데이터 및 동기화 변경 로그 대화상자**: 시작 시 백그라운드 확인, 서명된 원클릭 업데이트(Windows 설치 프로그램 및 Linux AppImage) 및 앱 내 동기화 릴리스 노트를 지원합니다.
  - **확인 및 재시작 업데이트**: 정적 GitHub Releases `latest.json` 매니페스트와 컴파일 시점 고정 Minisign 공개 키(속도 제한이 있는 REST API 미사용)를 사용합니다. 연결을 유지한 채 오른쪽 하단에 닫을 수 있는 업데이트 카드와 실시간 녹색 진행률 표시줄을 보여 주며, 재시작 전 서비스(Windows `Everything.exe` 포함)를 깔끔하게 중지합니다. 포터블 Windows, Linux `.deb`, macOS/소스 빌드도 동일한 매니페스트를 통해 알림, 릴리스 노트 및 직접 다운로드 링크를 제공합니다.
  - **앱 내 변경 로그 모달**: **정보** 탭 작업을 **변경 로그**, **GitHub**, **업데이트 확인**으로 개편했으며, 내장 노트를 즉시 렌더링하고 GitHub에서 백그라운드로 동기화하며 UI 언어를 따르고 GitHub으로 바로 연결됩니다.
  - **크로스 플랫폼 자동 릴리스 워크플로**: `v*` 태그 시 3개 플랫폼을 병렬로 빌드·검증하고 `latest.json`과 `SHA256SUMS.txt`를 게시하는 `.github/workflows/release.yml`과 `generate-updater-manifest.ps1`을 추가했습니다.
- **Linux 및 macOS(Apple Silicon 및 Intel) 지원**([#3](https://github.com/Aenvo/MuseLink/pull/3), [#7](https://github.com/Aenvo/MuseLink/pull/7), [@eightman999](https://github.com/eightman999) 기여; [#6](https://github.com/Aenvo/MuseLink/issues/6) 해결): 전체 파일 API와 Tailscale / Cloudflare 터널 구성을 3대 데스크톱 플랫폼 모두에서 사전 빌드 패키지로 실행할 수 있습니다.
  - **Linux 지원**: 파일 API(`search` / `list` / `read` / `write` / `mkdir`)와 터널 구성을 서명된 AppImage 및 `.deb` 패키지로 제공합니다. 샌드박스 명령 실행은 Windows 전용으로 유지됩니다.
  - **macOS 지원**: Universal `.dmg` 및 `.app.zip` 패키지를 제공하며 `Tailscale.app` 및 Homebrew 설치 경로를 자동 탐색합니다. 패키지는 ad-hoc 서명되며 공증되지 않았으므로 첫 실행 시 **시스템 설정 → 개인정보 보호 및 보안**에서 허용해야 하며, 명령 실행은 Windows 전용으로 유지됩니다.
- **일본어(`ja`) 현지화**([#8](https://github.com/Aenvo/MuseLink/pull/8), [@eightman999](https://github.com/eightman999) 기여): 완전한 일본어 UI, 시스템 트레이, Muse 연결 안내 및 일본어 README를 추가했으며 **설정 → 일반**에서 선택할 수 있습니다.

## [v0.2.2] - 2026-11-27

### 개선 및 추가됨
- **파일 읽기 한도 상향, 청크 읽기 및 원시 바이너리 스트리밍**([#4](https://github.com/Aenvo/MuseLink/issues/4) 해결): 전체 파일 읽기 한도를 10 MiB로 상향하고, 대용량 파일 및 고해상도 이미지를 위한 청크 다운로드와 무오버헤드 바이너리 다운로드를 추가했습니다.
  - **10 MiB 전체 파일 JSON 한도**: 쓰기 한도와 일치시켜 기존 커넥터가 프롬프트 변경 없이 큰 사진을 읽을 수 있으며, 한도 초과 파일은 청크 및 `raw` 힌트와 함께 HTTP `413`을 반환합니다(레거시 `/api/read`는 2 MiB 호환성 유지).
  - **`offset` / `limit` 기반 청크 읽기(전체 크기 상한 없음)**: 검증된 OS 핸들에서 직접 탐색·읽기(JSON 기본 2 MiB, 최대 4 MiB)를 수행하고 `etag`를 반환하며 `if_match` / `If-Match`를 검증합니다(동시 편집 시 HTTP `409` 반환).
  - **원시 바이너리 스트리밍(`raw=1`)**: 33% Base64 오버헤드 없이 감지된 `Content-Type`으로 원시 바이트를 스트리밍하며(터널 환경에서 약 40% 더 빠름, 요청당 최대 32 MiB, `offset`/`limit` 조합 가능), `ETag` 및 `X-File-*` 헤더를 노출합니다.
  - **Muse 연결 안내 업데이트**: 바이너리/이미지 파일에 `raw=1`을 우선 사용하고 일시적 끊김 시 개별 청크를 재시도하도록 안내를 갱신했습니다.

## [v0.2.1] - 2026-11-25

### 개선 및 추가됨
- **전체 UI/UX 개편 및 정보 구조 재정비**: 시각적 완성도를 통일하고 연결, 파일 접근, 로그 및 설정 페이지를 간소화했습니다.
  - **컴포넌트 다듬기**: 활성 `Switch` 트랙을 `#48C52C` 녹색과 흰색 썸으로 업데이트하고, `Input`, `Select`, 엔드포인트 박스를 투명 외곽선 스타일로 통일했으며, 로그 인라인 검색 아이콘과 위험 작업용 시맨틱 레드 색상을 적용했습니다.
  - **연결 및 설정 안내 개편**: 상단 전용 **설정 안내** 카드, 인라인 **장치** 행, 연결 페이지로 이동한 **Muse 연결 안내**, 온보딩 3단계의 나란히 배치된 복사 작업을 추가했습니다.
  - **집중형 파일 접근 및 로그**: **권한 저장** 버튼을 카드 헤더로 이동하고, 시간 범위 필터를 단일 기본 필터 바로 통합했으며, 단일 **동기화 일시 중지 / 동기화 재개** 토글을 제공합니다.
  - **설정을 일반과 데이터로 재구성**: 로컬 데이터, 파일 인덱스, 로그 및 토큰 유지 관리 기능을 **데이터** 하위로 통합했습니다.
  - **시작 및 트레이 동작 개선**: 자동 시작은 기본 비활성화이며 `--autostart` 시 트레이로 최소화되어 시작합니다. 수동 실행 시 항상 메인 창을 열며, 설정 가능한 **닫을 때 트레이로 최소화**(기본 활성화) 옵션을 추가했습니다.
- **명령 승인 및 실행을 위한 실시간 롱 폴링**: 승인, 거부 및 완료 시 채팅에서 수동으로 답장하지 않아도 즉시 깨어나 결과를 전달합니다.
  - `GET /agent/v1/exec/{job_id}`에 `?wait_ms=`(기본 `0`, 상한 `25000` ms, 권장 `20000` ms)를 추가하여 요청 슬롯이나 잠금을 점유하지 않고 비동기 대기하도록 했습니다.
  - `expired`/`denied` 처리 및 폴링 상한을 포함한 지속 폴링 안내로 Muse 연결 지침을 갱신하고, 카운트다운이 0에 도달하면 승인 버튼을 비활성화합니다.
- **필터링 가능한 로그 내보내기 및 로그 폴더 바로가기**: 범위, 결과, 시간 범위 및 키워드로 마스킹된 로그를 `JSONL` 또는 `CSV`로 내보내거나 순환 로그 디렉터리를 바로 열 수 있습니다.
  - **설정 → 데이터 → 로그 데이터**에서 **로그 지우기**, **로그 내보내기**(UTF-8 BOM + 중복 토큰 마스킹), **폴더 열기**(10 MiB 순환 로그)를 제공합니다.
- **Cloudflare 퀵 터널 제거 및 MIT 라이선스 추가**: 터널 지원을 Tailscale Funnel과 Cloudflare 지정 터널에 집중했습니다.
  - 레거시 `cloudflare_quick` 설정은 자동으로 Tailscale Funnel로 폴백되며, 저장소 루트 [LICENSE](LICENSE)(MIT)를 추가하여 매니페스트, README 및 릴리스 패키지에 동기화했습니다.

### 수정됨
- **분리된 손자 프로세스가 stdio 파이프를 점유할 때 작업이 `running` 상태로 멈추는 문제 수정**: 주 명령이 종료된 직후 작업별 Windows `JobObject`를 종료하여 상속된 파이프 핸들이 EOF를 무기한 차단하지 않도록 했습니다.

## [v0.2.0] - 2026-11-25

### 추가됨
- **제어된 로컬 명령 실행(Windows, 기본 비활성화)**: 쓰기 제한 샌드박스와 로컬 승인 대화상자 아래에서 Muse가 승인된 프로젝트 하위 폴더 내에서 개발자 도구와 제어된 셸을 실행할 수 있습니다.
  - **파일 접근 → Muse 파일 도구**에 위험 확인 절차가 포함된 토글을 추가하여 `/agent/v1/exec`, 상태 폴링 및 취소를 제공합니다(드라이브 루트 단독 지정은 거부).
  - **작업 공간별 Windows 쓰기 제한 샌드박스**: `CreateRestrictedToken(WRITE_RESTRICTED)`과 정규화된 작업 공간별 SHA-256 파생 SID를 결합하여 쓰기가 프로젝트 하위 폴더와 격리된 작업 임시 디렉터리 안에 머물도록 하며, `JobObject` 메모리/프로세스/타임아웃 제한 및 fail-closed 보장과 함께 적용합니다.
  - **3단계 위험 모델 및 자동 승격 승인 대화상자**: 읽기 전용 및 표준 빌드/테스트 명령은 자동 실행되며, 최초 셸 사용, 의존성 변경 또는 `git push`는 120초 승인 대화상자(**한 번 허용** 또는 프로젝트당 4시간 세션 허용)를 표시합니다. 민감 경로, `..`, 강제 푸시, 재귀 삭제, 관리자 도구, 난독화 스크립트 및 `unsandboxed` 요청은 항상 단일 확인을 요구합니다.
- **장치 이름 지정 및 이름 변경 수신 확인**([#1](https://github.com/Aenvo/MuseLink/pull/1)): **연결**에서 고유한 장치 이름을 설정하고 복사 가능한 이름 변경 안내와 Muse 확인 영수증을 받을 수 있습니다.
- **실행 로그 필터 및 앱 내 변경 로그 버튼**: **명령 실행** 로그 필터와 **정보** 탭의 **변경 로그** 버튼을 추가했습니다.

### 보안 및 안정성
- **핸들 검증 파일 작업 및 다층 민감 경로 보호**([#2](https://github.com/Aenvo/MuseLink/pull/2)): 읽기와 원자적 쓰기가 열린 OS 핸들을 통해 실제 객체 경로를 검증하여 심볼릭 링크/정션 탈출 및 TOCTOU 교체를 차단하며, 자격 증명과 시스템 경로를 기본적으로 보호합니다.
  - `~/.muse-bridge`, `~/.ssh`, `~/.aws`, `~/.gnupg`를 기본 제외하고 시스템 폴더, 시작 프로그램, 셸 프로필, `.gitconfig` 및 앱 디렉터리를 쓰기 보호합니다.
  - 관리형 `Everything.exe`, `cloudflared` 및 명령 자식 프로세스를 Windows `JobObject`에 연결하여 프로세스 트리를 깔끔하게 정리합니다.
  - 로그에서 `mfa_` 토큰을 마스킹하고, 폴더/드라이브 모드 전환 시 권한을 유지하며, 10 MiB Base64 쓰기 상한을 적용하고, CSP를 강화하며, `RUSTSEC-2026-0592` 대응을 위해 `url`을 업데이트하고, 실행이 꺼져 있을 때 HTTP 403 `exec_disabled`를 반환합니다.

### 엔지니어링 및 CI
- **Windows GitHub Actions CI 추가**: 포맷 검사, 프런트엔드 빌드, Rust 단위 테스트, 심볼릭 링크/정션 탈출 검사 및 실제 Windows 커널 샌드박스 테스트를 포함합니다.

## [v0.1.0] - 2026-11-24

### 최초 릴리스
- **안내형 설정 및 파일 권한**: 특정 폴더 또는 로컬 고정 드라이브를 승인하고 백그라운드 Everything 파일명 인덱스 및 수동 재구축을 지원합니다.
- **전용 Muse 토큰 및 파일 API**: 검색, 목록 조회, 읽기, 쓰기, 폴더 생성을 포괄하는 별도의 `/agent/v1` 엔드포인트와 `agent-token` 수명 주기(발급, 복사, 위치 열기, 교체, 폐기)를 제공합니다.
- **공개 터널, 트레이 제어 및 Windows 패키지**: 기본 Tailscale Funnel(및 Cloudflare 터널), 트레이 제어, 접근 로그, 영어/간체 중국어 UI 및 포터블 ZIP / NSIS 패키지를 제공합니다.
