<p align="center">
  <img src="assets/muselink-logo.png" alt="MuseLink 앱 아이콘" width="128">
</p>

<h1 align="center">MuseLink — 내 컴퓨터에서 Muse의 능력을 확장하는 협업 워크벤치</h1>

<p align="center">
  MuseLink는 Windows, Linux, macOS에서 Muse의 능력을 확장하는 데스크톱 워크벤치입니다. Muse가 내 PC에 설치된 기존 코딩 Agent(Claude Code, Codex, Antigravity, Cursor 등)에 작업을 지시할 수 있으며——사용자가 승인하고, 격리된 Git Worktree에서 실행한 뒤, 객관적인 Git 증거로 검수합니다——승인된 범위의 파일 읽기·쓰기와 쓰기 제한 샌드박스 내 실제 명령 실행까지 여러 컴퓨터에 걸쳐 통합 관리합니다. Muse 공식 커스텀 커넥터와 루프백 전용 로컬 MCP로 연결하며 Muse 계정, 비밀번호, 로그인 세션을 저장하지 않고 로그인 모방이나 비공식 API 호출도 하지 않습니다.
</p>

<p align="center">
  <a href="README.md">简体中文</a> · <a href="README.en.md">English</a> · <a href="README.ja.md">日本語</a> · <strong>한국어</strong> · <a href="README.es.md">Español</a>
  <br>
  <a href="https://github.com/Aenvo/MuseLink/releases/latest">최신 버전 다운로드</a> ·
  <a href="#빠른-시작">빠른 시작</a> · <a href="#자주-묻는-질문">자주 묻는 질문</a> · <a href="#소스에서-빌드">소스에서 빌드</a> ·
  <a href="CHANGELOG.ko.md">변경 로그</a>
</p>

<p align="center">
  <img alt="Windows x64" src="https://img.shields.io/badge/Windows-x64-0078D4">
  <img alt="Linux x64" src="https://img.shields.io/badge/Linux-x64-FCC624?logo=linux&amp;logoColor=black">
  <img alt="macOS Universal" src="https://img.shields.io/badge/macOS-Universal-181717?logo=apple&amp;logoColor=white">
  <img alt="Tauri 2" src="https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&amp;logoColor=white">
  <a href="./LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/License-MIT-green"></a>
  <br>
  <a href="https://github.com/Aenvo/MuseLink/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Aenvo/MuseLink"></a>
  <a href="https://github.com/Aenvo/MuseLink"><img alt="GitHub stars" src="https://img.shields.io/github/stars/Aenvo/MuseLink"></a>
  <a href="https://github.com/Aenvo/MuseLink/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/Aenvo/MuseLink/total"></a>
</p>

![MuseLink 배너: Muse, extended. Your account, untouched. 간체 중국어·영어·일본어·한국어(스페인어 문서 포함) 지원, Windows·macOS·Linux](assets/muselink-banner.jpg)

![로컬 Agent 협업 집계, 연결 상태, 연결 엔드포인트, 파일 활동을 보여주는 MuseLink 개요 화면](assets/readme/ko/overview.png)

## 보안 경계

MuseLink는 계정 안전을 희생하지 않고 Muse의 능력을 확장합니다. 모든 요청은 공식 커넥터 경로를 거치며, 사용자가 승인해야만 실행됩니다.

- **계정에 손대지 않음**: Muse 공식 커스텀 커넥터를 통해 연결합니다. Muse 계정, 비밀번호, 로그인 세션을 저장하지 않으며 로그인을 모방하거나 비공식 API를 호출하지 않습니다.
- **중계 서버 없음**: 전적으로 사용자 컴퓨터에서 실행되며 제작자가 운영하는 클라우드 중계 서버나 텔레메트리가 없습니다. 파일과 명령 트래픽은 사용자가 선택한 Tailscale 또는 Cloudflare 암호화 경로를 통해서만 컴퓨터와 Muse 사이에서 오가며, 로컬 Agent 협업 MCP도 `127.0.0.1`에만 바인딩됩니다.
- **명확한 권한 범위**: 각 Muse마다 독립 전용 토큰을 발급하며(디스크에는 해시만 저장) 선택한 폴더와 기능 스위치로 범위를 제한합니다. 명령 실행은 기본 비활성화이며 활성화 시 쓰기 제한 샌드박스에서 실행되고, 고위험 작업은 확인이 필요하며, 시간 제한 자동 승인도 메모리에만 존재하다가 만료 시 자동 해제됩니다.
- **오픈소스로 검증 가능**: MIT 라이선스로 공개되어 위의 모든 경계를 소스 코드에서 직접 확인할 수 있습니다. 엔지니어링 세부 사항은 [권한 및 연결 경계](#권한-및-연결-경계), 자주 묻는 질문은 [자주 묻는 질문](#자주-묻는-질문)을 참고하세요.

## 주요 특징

- **로컬 Agent 협업(Beta)**: Muse가 제어된 로컬 대기함과 루프백 전용 MCP를 통해 PC에 이미 설치된 코딩 Agent(Claude Code, Codex, Antigravity, Cursor, WorkBuddy, CodeBuddy, DeepSeek Harness 등)에 작업을 전달하며, 작업/스페이스별 도구 지정, 외부 수령 전용 풀, 오수령 방지를 지원합니다. 데스크톱/IDE Agent가 능동적으로 수락(또는 통제된 대기열 알림 Hook으로 호출, 관리형 CLI는 정상 종료 「검증 중」 핸드셰이크와 함께 실행)해 격리된 Git Worktree에서 작업하며, 읽기 전용 사전검토 토큰 및 새 토큰 기본 수동 승인 잠금, 비차단 구조화 사전 의견(`advise`), 하위 작업 권한 상한, 관리형 CLI 최대 10회 유계 자동 이어받기, 자동 인계 초안 및 작업 트리/참조 드리프트 감지, 스페이스별 협업 정책(이상 없을 때 자동 검수 fail-closed 게이트), 일괄 검수, 재시작 복구형 `pending-results` / `result-ack` 수령 확인, DAG 의존성 캔버스와 연쇄 차단, 계획 검토·확인 질문, 진행 중 Agent 인계, 최대 10 MiB 이미지/파일 양방향 인계를 지원합니다. 알 수 없는 로컬 MCP 클라이언트는 명시적으로 공개할 때까지 숨겨지며, 검수는 독립 수집한 Git 증거를 기준으로 합니다.

- **어디서나 원격 연결, 노출 범위로 선택**: 고정 공인 IP나 포트 포워딩 없이 세 가지 암호화 HTTPS 엔드포인트를 제공합니다——Tailscale Funnel(기본값, 공개 인터넷에서 접근 가능, 토큰 인증), Tailscale Serve(Tailnet 전용, 엔드포인트가 공개망에 노출되지 않음), 본인 도메인 기반 Cloudflare 네임드 터널(공개 인터넷에서 접근 가능, 토큰 인증). 엔드포인트를 공개 인터넷에 노출하고 싶지 않다면 Serve를 선택하세요. 두 Tailscale 방식은 실수로 서로 전환되지 않습니다: Serve 모드는 이미 켜진 공개 Funnel을 인수하지 않고, Funnel 모드는 기존 Serve 설정을 자동으로 공개로 승격하지 않습니다.
- **멀티 디바이스 협업**: 집 데스크톱, 업무용 노트북, Mac, Linux 호스트에 동시에 배포할 수 있습니다. 각 컴퓨터는 고유한 기기 이름과 커넥터를 가지므로 기기 이름으로 대상을 정확히 지정해 기기 간 혼동을 방지할 수 있으며, 이름 변경 시 동기화 확인도 지원합니다.
- **멀티 Muse 전용 토큰 및 폴더 트리 권한 범위**: 한 대의 호스트에서 여러 Muse를 위해 개별 토큰을 발급할 수 있으며(디스크에는 SHA-256 해시만 저장), 토큰별로 허용 작업과 승인된 폴더/하위 폴더 트리를 지정할 수 있습니다. 개별 활성화/교체/폐기, Muse 이름 자동 동기화, 그리고 로그 및 승인 대화상자에서 호출자 신원을 검증할 수 있는 AI 수정 불가 Muse 메모를 지원합니다.
- **세밀한 파일 권한 제어 및 고속 전송**: 선택한 폴더 또는 로컬 고정 드라이브 단위로 권한을 부여하며, 자격 증명 및 시스템 경로 기본 보호, OS 핸들 검증, 고속 인덱스 검색, 대용량 파일 청크 읽기, `raw=1` 원본 바이너리 스트리밍, 그리고 대칭적인 청크 `raw` 바이너리 업로드(기본 파일당 `1 GiB`, `offset` 이어받기, 선택적 SHA-256 검증 및 원자적 저장)를 제공합니다.
- **샌드박스 명령 실행·예약 자동 승인·크로스 디바이스 원격 승인(Windows / Linux / macOS)**: 기본값은 비활성화이며, 활성화하면 쓰기 제한 샌드박스(Windows 작업 공간별 SID, Linux `bubblewrap` 우선 및 커널 Landlock LSM 자동 폴백, macOS 내장 Seatbelt / `sandbox-exec`)에서 프로젝트 명령을 실행하고 알람형 예약 자동 승인 창(OS 자격 증명 보호 HMAC 서명 규칙, 실행 중 창 메모리 전용·재시작 후 미소급·시작 5분 전 조용한 알림)을 지원합니다. 대역 외 격리된 `/approval`(기본 404)에서 휴대폰이나 다른 PC로 계획 검토·최종 검수 승인, 독립 PIN 명령 승인, 예약 PIN 없는 건너뛰기/일시 중지, L1 긴급 토큰 비활성화를 수행할 수 있으며 **연결** 페이지에서 Tailscale 읽기 전용 메시 자가 점검도 제공합니다.
- **4개 언어 네이티브 지원 (简体中文 · English · 日本語 · 한국어)**: 데스크톱 앱, 크로스 디바이스 원격 승인 콘솔, 트레이·시스템 알림, 문서 모두 4개 언어를 기본 지원합니다. 첫 실행 시 시스템 언어를 자동 감지하며(그 외 환경은 영어 기본), 설정에서 언제든 전환할 수 있으며 커뮤니티가 유지 관리하는 스페인어 README도 함께 제공합니다.

## 화면 미리보기

새롭게 개편된 좌측 사이드바 워크벤치는 **개요**, **협업**, **연결**, **권한**, **크로스 디바이스**, **로그**를 깔끔하게 통합하며 Windows에서는 프레임리스 다크 타이틀 바를 제공합니다. 좌측 하단 **Agent 연결**에서 Claude Code, Codex, Antigravity, Cursor 등을 루프백 로컬 MCP에 연결하고 **협업** 캔버스에서 Diff 검토와 안전한 병합을 진행할 수 있습니다.

<table>
  <tr>
    <td width="33%" align="center">
      <a href="assets/readme/ko/collab-canvas.png"><img src="assets/readme/ko/collab-canvas.png" alt="협업 페이지의 DAG 의존성 캔버스와 상세 드로어. 의존 관계, 라운드 인식 사전검토 의견 카드 및 객관적 Git Diff 검토 표시"></a><br>
      <sub>협업 캔버스 · DAG 의존성, 사전 의견 및 Diff</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/ko/connect-agent.png"><img src="assets/readme/ko/connect-agent.png" alt="Agent 연결 페이지. 루프백 전용 MCP, 연결된 Agent, 선택 공개 및 통제된 대기열 알림 Hook 표시"></a><br>
      <sub>Agent 연결 · MCP, 선택 공개 및 대기열 알림</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/ko/setup-guide.png"><img src="assets/readme/ko/setup-guide.png" alt="연결 페이지. 노출 범위별 엔드포인트, Tailscale 읽기 전용 메시 점검 및 멀티 Muse 토큰 관리 표시"></a><br>
      <sub>연결 방식 · 노출 범위, 읽기 전용 점검 및 토큰</sub>
    </td>
  </tr>
  <tr>
    <td width="33%" align="center">
      <a href="assets/readme/ko/token-editor.png"><img src="assets/readme/ko/token-editor.png" alt="Muse 토큰 편집 모달. 2×3 권한 그리드, 승인 및 검수 확인 잠금 및 폴더 트리 범위 표시"></a><br>
      <sub>권한 범위 지정 · 2×3 그리드, 확인 잠금 및 트리</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/ko/file-access.png"><img src="assets/readme/ko/file-access.png" alt="권한 페이지. 폴더 권한, 쓰기 제한 명령 샌드박스 및 예약 자동 승인 규칙 목록 표시"></a><br>
      <sub>권한 및 예약 · 샌드박스와 반복 예약 규칙</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/ko/timed-grant-dialog.png"><img src="assets/readme/ko/timed-grant-dialog.png" alt="새 예약 자동 승인 모달. 빠른 템플릿, 여러 Muse 샌드박스 선택, 단계별 전환 및 시작/종료 시간 창 표시"></a><br>
      <sub>예약 자동 승인 · 템플릿 및 단계별 시간 창</sub>
    </td>
  </tr>
</table>

### 크로스 디바이스 원격 승인 콘솔(독립 웹 페이지)

휴대폰이나 다른 PC에 별도 앱을 설치할 필요 없이 브라우저로 대상 PC의 `/approval` 주소를 열고 3분 일회용 페어링 코드로 연결하면 협업 작업, **계획 검토 및 최종 검수**, 명령의 실시간 승인, **예약 PIN 없는 건너뛰기/일시 중지**, L1 긴급 비활성화를 바로 사용할 수 있습니다(원격 명령 실행이 꺼져 있어도 단독 활성화 가능).

<table>
  <tr>
    <td width="50%" align="center">
      <a href="assets/readme/ko/web-approval-login.png"><img src="assets/readme/ko/web-approval-login.png" alt="3분 일회용 페어링 코드 입력, 기기 이름 및 대역 외 격리 보안 안내가 표시된 원격 승인 콘솔 페어링 화면"></a><br>
      <sub>페어링 로그인 · 3분 일회용 코드 및 대역 외 격리 안내</sub>
    </td>
    <td width="50%" align="center">
      <a href="assets/readme/ko/web-approval-console.png"><img src="assets/readme/ko/web-approval-console.png" alt="계획/검수 검토 카드, 고위험 명령 PIN 확인, 예약 PIN 없는 건너뛰기·일시 중지 및 L1 긴급 중지가 표시된 원격 승인 콘솔"></a><br>
      <sub>실시간 승인 콘솔 · 계획/검수, PIN 및 예약 중지</sub>
    </td>
  </tr>
</table>

위 스크린샷은 모두 MuseLink `v0.8.0` 화면에서 가상의 기기 이름, 폴더, 주소, 토큰, 작업 및 활동 통계를 사용해 촬영했으며 실제 환경 정보는 포함되지 않았습니다.

## 주요 기능

| 기능 | 설명 |
| --- | --- |
| 로컬 Agent 협업(Beta) | `127.0.0.1` 전용 로컬 MCP와 제어된 대기함을 통해 Muse가 로컬 Claude Code, Codex, Antigravity, Cursor, WorkBuddy, CodeBuddy, DeepSeek Harness 등에 비동기 작업을 전달합니다(도구/스페이스 지정, 외부 수령 전용 풀, 통제된 대기열 알림 Hook 및 오수령 방지 지원). 읽기 전용 사전 의견(`advise`), 하위 작업 권한 상한, 스페이스별 협업 정책(이상 없을 때 자동 검수·일괄 검수 포함), 재시작 복구형 결과 수령 확인, 자동 인계 초안 및 드리프트 감지, DAG 의존성 캔버스와 연쇄 차단, 관리형 Git Worktree 격리 및 객관적 Diff 검토, 계획 승인·확인 질문, 진행 중 Agent 인계, ≤10 MiB 이미지/파일 양방향 인계, 관리형 CLI 유계 자동 이어받기(정상 종료 검증 핸드셰이크 포함) 및 병합 충돌 가이드를 제공합니다. |
| 원격 보안 연결 | 고정 공인 IP나 포트 포워딩 없이 기본 Tailscale Funnel을 사용하며, Tailscale Serve(Tailnet 전용, 외부 비공개), 본인 도메인의 Cloudflare 네임드 터널 및 읽기 전용 Tailscale 메시 자가 점검 대화 상자를 지원합니다. |
| 멀티 디바이스 협업 | 여러 대의 Windows, Linux, macOS 컴퓨터를 동시에 연결할 수 있습니다. 각 기기마다 고유한 이름, 커넥터, 전용 토큰을 부여해 Muse에서 기기 이름으로 정확히 지정할 수 있으며, 온라인 이름 변경 및 확인 동기화를 지원합니다. |
| 파일 권한 | 선택한 폴더와 그 하위 폴더 또는 로컬 고정 드라이브를 승인 범위로 지정할 수 있으며, 자격 증명과 민감한 시스템 경로를 기본으로 보호합니다. |
| 원격 파일 도구 | Muse가 파일 이름으로 빠르게 검색하고 폴더 목록 조회, 파일 읽기·쓰기, 폴더 생성을 수행할 수 있으며, 대용량 파일 청크 읽기·`raw=1` 원본 바이너리 스트리밍 읽기와 대칭되는 청크 `raw` 바이너리 업로드(`offset` 이어받기 및 선택적 전체 파일 SHA-256 검증과 원자적 저장)를 지원합니다. |
| 제어된 명령 실행 | 기본값은 비활성화입니다. 활성화하면 Windows / Linux / macOS 쓰기 제한 샌드박스와 3단계 승인 아래에서 개발 도구 및 제어된 셸(Windows: PowerShell/cmd, Linux: sh/bash, macOS: zsh/bash/sh)을 원격 실행할 수 있으며, 알람형 예약 자동 승인, 단계별 시간 제한 자동 승인 및 계획/검수 승인과 예약 PIN 없는 중지를 지원하는 원격 승인 콘솔을 제공합니다. |
| 전용 토큰 | **연결**에서 여러 Muse를 위한 개별 토큰을 발급할 수 있으며(SHA-256 해시만 저장, 평문은 1회만 표시), 토큰별 작업과 폴더 범위를 제한(읽기 전용 협업 모드 및 새 토큰 기본 수동 승인 잠금 포함), 맞춤형 설정 안내 복사, 개별 활성화/교체/폐기, Muse 이름 자동 동기화, 토큰 자동 마스킹 기반 호출자 감사를 지원합니다. |
| 데스크톱 제어 | 접근 로그와 런타임 로그를 합친 기본 **모든 유형** 타임라인에서 시간 범위, 결과, 유형(모든 유형 / 파일 작업 / 명령 실행 / 승인 기록 / 접근 로그 / 런타임 로그), 키워드로 필터링하고 연속 상태 확인 로그를 기본 접기할 수 있으며, **설정 → 데이터**에서 디스크 사용량 확인, 로그 삭제·내보내기(`JSONL`/`CSV`), 로컬 파일 인덱스 관리를 수행할 수 있습니다. 백그라운드 자동 업데이트 확인, Windows / macOS / Linux 네이티브 데스크톱 새 버전 알림(설정에서 전환 가능), 트레이 메뉴의 새 버전 바로가기, 동기화된 앱 내 변경 로그/릴리스 노트 모달, 시작 시 백그라운드 자동 실행, 닫기 시 시스템 트레이로 최소화 설정, 종료 시 하위 프로세스 깔끔한 정리, 그리고 简体中文 / English / 日本語 / 한국어 UI를 지원합니다. |

## 다운로드 및 설치

[GitHub Releases](https://github.com/Aenvo/MuseLink/releases/latest)에서 Windows x64, Linux x64, 또는 macOS Universal(Apple Silicon 및 Intel) 빌드를 선택해 다운로드하세요(Windows 빌드는 WebView2가 필요합니다).

| 배포 형식 | 다운로드 및 실행 |
| --- | --- |
| Windows 포터블 | `MuseLink-<version>-windows-x64-portable.zip`을 다운로드해 압축을 모두 푼 뒤 `muse-connector.exe`를 실행합니다(업데이트 알림 및 직접 다운로드 링크 지원). |
| Windows 설치 프로그램 | `MuseLink-<version>-windows-x64-setup.exe`를 다운로드해 설치 프로그램을 실행합니다(**정보 → 업데이트 확인**에서 Minisign 서명 검증 기반 앱 내 업데이트 및 자동 재시작 지원). |
| Linux AppImage | `MuseLink-<version>-x86_64.AppImage`를 다운로드해 실행 권한을 부여한 뒤 바로 실행합니다(Minisign 서명 검증 기반 앱 내 업데이트 및 자동 재시작과 함께 AppImageUpdate용 업데이트 정보 및 `.zsync` 지원). |
| Linux deb | `MuseLink-<version>-linux-x64.deb`를 다운로드해 패키지 관리자로 설치합니다(업데이트 알림, 릴리스 노트, 직접 다운로드 링크 지원). |
| macOS 설치 이미지(Universal) | `MuseLink-<version>-macos-universal.dmg`를 열고 `MuseLink.app`을 `Applications` 폴더로 드래그합니다(Apple Silicon 및 Intel 지원, 완전한 UI 표시에는 macOS 13 이상 권장, 네이티브 바이너리는 Apple Silicon 11.0+ / Intel 10.13+ 호환, 업데이트 알림 및 직접 다운로드 링크 지원). |
| macOS 포터블(Universal) | `MuseLink-<version>-macos-universal.app.zip`의 압축을 풀어 `MuseLink.app`을 바로 사용합니다. |

같은 릴리스의 `SHA256SUMS.txt`를 사용해 다운로드한 파일의 무결성을 검증할 수 있습니다. MuseLink 실행 파일과 설치 프로그램은 코드 서명이 되어 있지 않으므로 Windows에서 알 수 없는 게시자 경고가 표시될 수 있습니다. Windows 릴리스용 무료 코드 서명을 [SignPath Foundation](https://signpath.org)에 신청했으며, 서명 정책은 [CODE_SIGNING_POLICY.md](./CODE_SIGNING_POLICY.md)에서 확인할 수 있습니다.

> **macOS 첫 실행 시 중요 안내:** 현재 macOS 빌드는 임시(ad-hoc) 서명만 되어 있으며 Apple Developer ID로 공증(Notarization)되지 않았기 때문에, 브라우저에서 다운로드한 빌드를 처음 실행할 때 Gatekeeper가 실행을 차단합니다.
> 1. `MuseLink.app`을 한 번 실행해 본 뒤, **시스템 설정 → 개인정보 보호 및 보안**에서 **보안** 섹션으로 스크롤하여 **확인 없이 열기**를 클릭합니다.
> 2. macOS Sequoia(15 이상)에서 앱이 "손상되었기 때문에 열 수 없습니다"라고 계속 표시되는 경우, 터미널에서 다운로드 격리 속성을 한 번 제거합니다.
>    ```bash
>    xattr -dr com.apple.quarantine /Applications/MuseLink.app
>    ```
> (아래의 [소스에서 빌드 → Linux](#linux) / [macOS](#macos) 안내를 따라 로컬에서 직접 빌드할 수도 있습니다.)

## 빠른 시작

기본 연결 방식을 사용하려면 [Tailscale](https://tailscale.com/download)을 설치하고 로그인하세요.

1. **개요** 또는 **연결**에서 **설정 가이드 시작**을 선택합니다.
2. 승인할 폴더 또는 드라이브를 선택합니다. 드라이브 모드에서는 사용 가능한 모든 로컬 고정 드라이브가 기본으로 선택되며, 메뉴를 열어 범위를 좁힐 수 있습니다.
3. Muse 토큰을 생성하고 선택한 연결 방식을 준비합니다(Funnel은 공개 접근 승인, Serve는 Muse를 실행하는 클라우드 PC가 같은 Tailnet에 연결되어 있는지 확인, Cloudflare는 **연결**에서 도메인 및 네임드 터널 구성). 그다음 연결을 시작하고 엔드포인트를 확인합니다.
4. 이 컴퓨터의 기기 이름을 저장하고 연결 안내를 Muse에 전송합니다. Muse가 해당 이름으로 커넥터를 생성하거나 업데이트했는지 확인한 뒤, Muse가 회신한 보안 카드에 토큰을 붙여넣습니다.
5. 승인된 범위 내의 민감하지 않은 파일을 선택해 Muse가 반환하는 내용을 확인합니다.
6. **(선택) 로컬 코딩 Agent 협업 연결**: 좌측 사이드바 하단의 **Agent 연결**을 클릭해 설정이나 CLI 명령을 복사하고 Claude Code, Codex, Antigravity, Cursor 등 MCP 지원 로컬 Agent를 `127.0.0.1` 로컬 MCP에 연결합니다(Claude Code·Codex·Antigravity `agy`는 도구별 자동 실행 및 **사용자 지정 경로** 검증을 지원하며 VS Code / Cursor 플러그인 버전 Claude Code와 Codex Desktop 내장 CLI도 자동 감지). 이후 Muse에서 작업을 전달하면(특정 실행 도구를 지정해 오수령을 차단할 수 있으며 외부에는 추상 도구 ID만 공개하고 로컬 경로는 노출하지 않음) **협업** 페이지에서 승인, 필요 시 재할당, Git Diff 검토 및 안전한 병합을 진행할 수 있습니다.

   **Agent 연결 → 모델 관리**에서 Claude Code·Codex·Antigravity별 기본 모델을 저장할 수 있으며(CLI 자체 설정은 변경하지 않음), 대기 중인 작업 하단의 **바로 실행** 옆 드롭다운에서 이번 실행의 도구와 모델을 바로 전환할 수도 있습니다(Codex는 로컬 캐시 모델 자동 표시, Claude는 로컬 설정과 기본 별칭 통합, Antigravity는 필요 시 `agy models` 조회). 설정값과 CLI 자체 보고 모델은 로컬 원장에만 기록되어 **실행 기록 및 경로**에서 확인할 수 있으며(외부 전송 없음, 제공업체 최종 라우팅 검증 아님), 관리형 프로세스가 결과를 제출하지 않고 종료되면 **실행 중단**이 표시되어 확인 후 기존 변경 사항을 유지한 채 **작업 다시 열기**를 진행할 수 있습니다.

여러 대의 컴퓨터를 연결할 때는 각 컴퓨터에 고유한 기기 이름, 개별 커넥터, 개별 토큰을 부여하세요. Muse에 요청할 때는 예를 들어 "노트북에서 `hello.txt` 찾아줘"처럼 기기 이름을 지정할 수 있습니다. 연결된 기기의 이름을 바꾸려면 **연결**에서 새 이름을 저장한 뒤 이름 변경 안내를 복사해 Muse에 붙여넣으세요. Muse가 확인을 보내면 대기 상태가 자동으로 해제되며, Muse에서 새 이름을 직접 확인한 뒤 **연결**에서 수동으로 확인 처리할 수도 있습니다.

처음 파일 권한을 저장하면 백그라운드에서 파일 인덱스가 시작됩니다(기본 **자동** 모드에서는 Windows는 내장 Everything을 우선 사용하고, macOS는 시스템 Spotlight를 우선 사용하며 미지원 경로는 내장 인덱스로 자동 전환하고, Linux는 내장 폴더 인덱스를 사용합니다. **설정 → 데이터 → 검색 엔진**에서 언제든지 **내장 인덱스만 사용**(관리형 Everything 프로세스 즉시 종료) 또는 **외부 검색 명령(JSON v1 프로토콜: `query`는 파일/폴더 이름 키워드이며 `regex=false`·`case_sensitive=false`일 때 대소문자 구분 없는 리터럴 부분 문자열 일치, 빈 문자열은 전체 일치)**으로 전환할 수 있으며, 외부 명령은 로컬 데스크톱에서만 설정 가능하고 셸 없는 `argv` 배열 호출·민감 환경 변수 제거·시간 초과/프로세스 트리 정리·지정된 실행 파일 및 로컬 스크립트 자동 쓰기 보호가 적용되며 반환 경로는 승인 범위·민감 경로·하위 폴더 토큰으로 엄격히 필터링됩니다). 개별 Muse 토큰의 생성, 교체, 활성화/비활성화, 폐기 및 권한 범위 지정은 **연결**에서 수행하고, 로컬 데이터, 파일 인덱스 사용량/재구축, 검색 엔진 선택 및 테스트, 로그 정리/내보내기, 전체 토큰 일괄 폐기는 **설정 → 데이터**에서 관리합니다. 표시 언어(첫 실행 시 시스템 로캘을 자동 감지하며, 중국어·일본어·한국어 외의 로캘에서는 영어를 기본으로 사용), 시작 시 백그라운드 자동 실행, 닫기 시 시스템 트레이로 최소화, 그리고 새 버전 시스템 데스크톱 알림 설정은 **설정 → 일반**에서 변경할 수 있습니다. 초기 File Bridge(`/api/*`) 호환성이 필요한 경우 **설정 → 호환성**에서 레거시 `/api` 인터페이스를 켜고 별도 토큰을 관리할 수 있습니다(MuseLink v0.1.0 이상 사용자는 필요하지 않습니다).

**공유 폴더를 교체할 때**는 새 폴더를 추가하고 저장된 것을 확인한 다음 기존 폴더를 제거하세요. 디스크 목록을 닫기 전에 하나 이상 선택하세요. 폴더 목록이 비어 있거나 선택을 취소하거나 저장에 실패하면 기존 권한이 유지됩니다. 저장된 설정으로 돌아갈 수 있습니다.

**로그 내보내기**는 기본적으로 유형별 최근 1,000건까지 포함합니다. 「이전 기록 아카이브 포함」을 켜면 현재 필터로 기기에 보관된 이전 아카이브를 네이티브 스트리밍으로 필터링하며 환경 스냅샷에 수집 범위 메타데이터를 기록합니다. 동기화를 일시 정지한 상태에서도 목록은 고정된 채 최신 일치 로그를 내보낼 수 있으며, 읽기 오류 시 다시 시도하거나 메모리 전용 기록을 포함한 사용 가능 항목만 32 MiB 한도 내에서 내보낼 수 있습니다. Muse별 선택 삭제는 토큰 저장소가 검증된 경우에만 `token_id`가 일치하는 항목을 제거하며 소유자 불명 기록과 모든 실행 로그는 유지합니다.

## 권한 및 연결 경계

- **로컬 Agent 협업 및 루프백 MCP 격리(Beta)**: 로컬 MCP 서버는 `127.0.0.1`에만 바인딩되고 독립 `mcp_` 토큰을 사용하며 공개 터널로 노출되지 않습니다. `agent_tasks` 권한과 읽기·쓰기 가능한 로컬 루트를 가진 Muse 토큰만 작업을 전달할 수 있으며, 기능 조회(`GET /agent/v1/agent-tasks/capabilities`)는 추상 도구 ID만 반환하고 로컬 경로나 설정을 노출하지 않습니다. 코드 수정은 기본으로 작업별 관리형 Git Worktree 복사본에 격리되며, 병합 전 민감 경로를 검사하고 메인 작업 디렉터리의 커밋되지 않은 변경 사항을 보호합니다. Worker 신원은 로컬 클라이언트가 자가 보고하며 미검증 상태(API 메타데이터 및 툴팁에 명시)이고, 검수는 MuseLink가 독립 수집한 Git 증거를 기준으로 이루어집니다(증거 수집이 불완전할 경우 명시적 드리프트 경고 표시). 역방향 인계(`agent_to_muse`)는 로컬 또는 원격 승인 전까지 Muse에 절대 보이지 않으며, 읽기 전용 소스 검증은 승인 폴더 및 작업 소유 worktree/handoff 디렉터리만 허용하고(`.git`, 자격 증명, `record.json` 차단) 경로 탐색 우회와 범위 밖 경로를 거부합니다. 크로스 디바이스 원격 승인 콘솔(`/approval`)은 원격 명령 실행 스위치와 분리되어 명령 실행을 끈 상태에서도 협업 작업과 역방향 인계 승인에 사용할 수 있습니다.

- **파일 및 민감 경로 보호**: Muse의 파일 작업은 저장된 접근 범위와 현재 OS 계정의 권한을 따릅니다. 폴더 선택 시 파일 시스템의 디렉터리 식별자를 기준으로 중복을 제거하므로 대소문자를 구분하는 볼륨에서는 대소문자만 다른 폴더를 개별적으로 승인할 수 있습니다. 자격 증명 디렉터리, 토큰이 포함된 설정 파일, 브라우저 자격 증명 저장소(`~/.muse-bridge`, `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.docker`, `~/.kube`, `~/.azure`, gcloud, `~/.npmrc`, `~/.pypirc`, macOS `~/Library/Keychains`, Chrome / Edge / Firefox 자격 증명 컨테이너 등)는 기본으로 제외되며, 시스템 폴더, 시작 프로그램/자동 실행 폴더, 셸 프로필, `.gitconfig`, 앱 디렉터리(macOS `.app` 번들 포함)는 기본으로 쓰기 보호됩니다. 읽기 및 원자적 쓰기는 열린 OS 핸들을 통해 검증됩니다. Windows 폴더 모드와 로컬 디스크 관리 모드 모두 LAN SMB/UNC 네트워크 공유 폴더 추가를 지원합니다(연결된 네트워크 드라이브는 정규 UNC 경로로 자동 변환되며 파일 읽기/쓰기 및 온디맨드 검색만 허용(로컬과 네트워크를 함께 조회하는 혼합 검색은 커서 페이지네이션을 지원하고 인덱스나 범위가 바뀌면 재조회를 요구하며 하위 폴더 제한 토큰 격리를 엄격히 적용)하고 명령 실행은 비활성화, Everything 백그라운드 모니터링 제외, 루트별 오프라인 격리로 공유가 오프라인이어도 앱 시작이나 로컬 드라이브에 영향을 주지 않고 해당 요청에만 HTTP 503 반환; 단 SMB 클라이언트는 서버 측 심볼릭 링크를 감지하거나 공유 호스트의 동시 수정을 막을 수 없습니다).
- **macOS 네트워크 볼륨**: 폴더 모드와 로컬 디스크 모드 모두 마운트된 SMB, NFS, WebDAV 등 원격 공유를 지원합니다. 네트워크 폴더에서는 허용된 읽기·쓰기와 온디맨드 검색만 가능하며 명령 실행은 차단됩니다. 마운트를 해제해도 권한은 유지되고, 같은 경로에 생긴 로컬 폴더는 권한을 상속하거나 역방향 인계 원본으로 사용할 수 없으며, 원래 경로에 다시 마운트하면 접근이 자동 복구됩니다. 「권한」→「네트워크 폴더 추가」에서 공유 폴더를 선택하거나 마운트 경로(예: `/Volumes/Share/Design`)를 입력할 수 있으며, 목록이 비어 있으면 「Finder 열기」를 눌러 ⌘K로 서버에 연결한 뒤 돌아와 확인하고 저장하세요. 마운트 상태는 시스템 마운트 테이블을 반영하며 현재 서버 읽기·쓰기 가능 여부를 보장하지 않습니다.
- **작업 공간별 쓰기 제한 샌드박스**: 로컬 명령 실행은 Windows, Linux, macOS 3개 플랫폼 모두에서 지원되며 기본값은 비활성화입니다. **파일 권한**에서 활성화하고 읽기/쓰기가 가능한 승인 범위를 하나 이상 설정해야 Muse 설정 안내에 명령 도구가 포함됩니다(활성화 후 설정 안내를 다시 복사하세요). Windows는 `CreateRestrictedToken(WRITE_RESTRICTED)` + 작업 공간별 고유 SID + `JobObject` 제한을 사용하며, 작업 공간 내 `.git/hooks`와 `.git/config` 쓰기를 차단하고 실행 중 비상속 삭제 방지 핸들로 `.git` 및 hooks 이름 변경·삭제 우회를 막습니다(`Everyone`/`RESTRICTED` SID에 쓰기가 허용된 위치는 쓰기 가능), Linux는 `bubblewrap`을 우선 사용해(읽기 전용 루트 FS, 작업 공간·작업별 임시 디렉터리만 쓰기 허용, `--unshare-pid --die-with-parent`, `.git/hooks` 읽기 전용 잠금, `~/.muse-bridge`·`~/.ssh` 등 민감 디렉터리 `--tmpfs` 마스킹) `bwrap`이나 비특권 userns를 쓸 수 없는 환경에서는 네이티브 커널 Landlock LSM(Kernel ≥ 5.13)으로 자동 폴백합니다. macOS는 내장 `/usr/bin/sandbox-exec`(Seatbelt)로 쓰기 제한 프로필을 동적 생성해 작업 공간과 작업별 임시 디렉터리 외 쓰기를 기본 거부하고 `.git/hooks`·`.git/config` 쓰기 차단 및 `.git` 이름 변경/삭제/덮어쓰기 우회 방지, `LaunchAgents`/`LaunchDaemons` 쓰기 차단, `~/.muse-bridge`·`~/.ssh`·`~/Library/Keychains` 등 민감 디렉터리 차단을 적용합니다. Linux와 macOS 모두 독립 프로세스 그룹(`setsid`/`killpg`)으로 하위 프로세스 트리를 정리하며, 모든 플랫폼에서 드라이브/`/` 루트 직접 실행을 거부하고 내부·자격 증명 환경 변수를 제거하며 샌드박스를 초기화할 수 없으면 fail-closed로 거부합니다.
  - 샌드박스 확인에 실패하면 명령 실행이 일시 정지됩니다. 파일 권한에서 다시 확인하거나 MuseLink를 재시작하세요. 확인에 성공하면 이전에 켜 두었던 경우에만 명령 실행이 재개됩니다.
- **3단계 위험 모델, 크로스 디바이스 원격 승인 및 시간 제한 자동 승인**:
  - **자동 허용**: 일반적인 읽기 전용 명령 및 프로젝트 빌드/테스트 명령(`git status`/`diff`/`log`, `cargo test`/`check`, `pnpm build`, `pytest` 등)은 사용자를 방해하지 않고 실행되며, 빠르게 완료되면 HTTP 200을 즉시 반환합니다. 순수 읽기 전용 직접 명령은 작업 공간 쓰기 ACL을 전혀 건드리지 않습니다.
  - **프로젝트별 세션 승인 및 읽기 전용 진단**: 프로젝트에서 처음 제어된 셸(Windows `powershell`/`cmd`, Linux `sh`/`bash`, macOS `zsh`/`bash`/`sh`)을 사용하거나 순수 읽기 전용 진단(Windows `sc query`/`reg query`/`wevtutil qe`, Linux `systemctl status`/`journalctl`, macOS `launchctl list`/`sw_vers`), 패키지 설치/업데이트, `git push`를 실행할 때는 로컬 승인 창 또는 페어링된 원격 승인 콘솔로 알림을 보냅니다(데스크톱·웹 콘솔 모두 3분 / 180초 시간 초과 시 기본 거부). `GET /agent/v1/exec/<job_id>?wait_ms=20000` 롱 폴링으로 결과를 즉시 전달받으며 **한 번만 허용** 또는 **이번 세션에서 이 프로젝트 허용**(4시간 유효, 폴더별 격리)을 선택할 수 있습니다.
  - **항상 단일 확인**: 민감 경로(`.git/hooks`, `~/.ssh`, `~/.muse-bridge`, `~/Library/Keychains`, `LaunchAgents` 등), 상위 디렉터리 탐색(`..`), 강제 푸시, 재귀/강제 삭제, 시스템 변경·권한 상승 도구(`sudo`, `systemctl restart`, `launchctl unload`, `security`, `osascript` 등), 난독화된 스크립트, 다운로드 후 즉시 실행(download cradle), 또는 `unsandboxed` 요청은 세션 허용이 비활성화되며 항상 1회성 승인이 필요합니다.
  - **크로스 디바이스 원격 승인 콘솔 및 대역 외 제로 트러스트 격리(`/approval`, 기본 꺼짐)**: Windows / Linux / macOS의 **파일 권한**에서 필요 시 켤 수 있습니다(꺼져 있으면 모든 `/approval/*` 요청이 404 반환). 대역 외 자격 증명 격리와 최소 권한 원칙으로 설계되었습니다:
    - **양방향 자격 증명 격리**: `/approval/*`는 `Authorization` 헤더가 포함된 모든 요청을 엄격히 거부하므로 Muse의 `mfa_` 토큰으로는 **승인 콘솔 접근·자가 승인·자동 승인 활성화가 절대 불가능**합니다. 반대로 페어링된 브라우저는 `HttpOnly; SameSite=Strict`(HTTPS에서 `Secure` 적용) `mas_` 세션 쿠키만 사용하며 어떤 `/agent/v1/*` 파일/명령 엔드포인트도 호출할 수 없습니다.
    - **무차별 대입·CSRF·XSS·클릭재킹 방어**: 3분간 1회만 유효한 고엔트로피 메모리 전용 페어링 코드(사용 즉시 폐기·실패 잠금 적용)로 연결하며, 모든 쓰기 요청에서 `X-MuseLink-CSRF`와 `Sec-Fetch-Site` / `Origin`을 검증하고 엄격한 CSP, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`를 적용합니다. 디스크의 `remote-approval.json`에는 솔트 해시와 100,000회 반복 솔트 SHA-256 독립 PIN 해시만 저장되며 민감 경로 보호(AI 접근 불가) 및 감사 로그 `mas_` 마스킹이 적용됩니다.
    - **L1 축소 전용 경계 및 권장 조합**: **공식 권장 조합은 「Tailscale Serve(Tailnet 전용) + 독립 고위험 확인 PIN」**입니다. 공개 터널(Funnel / Cloudflare) 사용 시 `/approval` 페어링 페이지에 외부에서 접근할 수 있으므로 반드시 독립 PIN을 설정하세요(미설정 시 연결 및 원격 승인 설정 화면에 경고 배너 표시). **원격 우선 / 원격 전용 / 양쪽 동시 알림** 라우팅(원격 우선은 창 숨김 시 로컬 포커스를 빼앗지 않으며 오프라인일 때만 로컬 팝업으로 전환, 원격 전용은 로컬로 전환되지 않고 만료), 고위험 확인 PIN(거부 및 긴급 중지에는 불필요), 개별 Muse 토큰 L1 긴급 비활성화를 지원하며, **원격으로 대상 PC의 `AccessPolicy` 허용 폴더를 추가·확장하는 것은 금지됩니다**.
    - **Tailscale 메시 자가 점검 안내(안내 전용·OS 설정 미변경)**: Tailscale Serve 또는 Funnel 사용 시 Tailscale은 기본적으로 같은 계정의 기기끼리 공유 서비스에 접근할 수 있게 허용합니다. 파일 공유나 원격 데스크톱이 꺼져 있다면 안심해도 되며, 켜 두었다면 공유 설정을 점검하세요(Windows: 파일 공유 `135/139/445`·원격 데스크톱 `3389`, macOS / Linux: SMB `445`·SSH `22`·화면 공유 `5900`). 고급 사용자는 Tailscale Access Controls(ACL)로 기기 간 트래픽을 제한할 수 있습니다(연결 화면에 접이식 점검 목록과 읽기 전용 「읽기 전용 점검」 대화 상자를 제공하며 MuseLink는 방화벽이나 공유 설정을 변경하지 않습니다. Cloudflare 네임드 터널은 Tailscale 메시를 사용하지 않습니다).
    - 원격 우선 모드에서 마지막 원격 기기가 끊긴 후 6초 동안 재연결되지 않으면, 아직 알리지 않은 유효한 승인 대기 요청을 이 컴퓨터에서 한 번 알립니다. 원격 전용 모드에서는 로컬 알림을 보내지 않습니다.
  - **시간 제한 자동 승인 및 예약 창**: 수동 부여는 창을 열 때만 Muse를 미리 선택하며 새로 고침 시 추가되지 않습니다. 샌드박스는 다중 선택과 1–7일(24시간 초과는 5초 대기 후 일수 재입력), 전체 허용은 전역 단일 토큰 배타·최대 72시간(4시간 초과 시간 수 재입력, 24시간 초과 대기 및 일수 재입력, 원격은 데스크톱 PIN 필수). 또한 데스크톱에서 일회성·반복 예약 자동 승인 규칙을 설정할 수 있습니다(무작위 생성된 전용 키를 OS 자격 증명 보호[Windows DPAPI / macOS Keychain / Linux `secret-tool`, 키링 불가 시 Unix는 `0700`/`0600` 개인 키 파일 폴백]로 보관해 HMAC-SHA256 서명과 롤백 방지 앵커로 보호하고 결정론적 권한 지문에 바인딩; Tier 2는 최대 24시간 반복, Tier 3는 단일 12시간 이하·서머타임 전환을 포함한 실측 24시간 내 12시간 이상 공백·장기 미사용 자동 일시 중지; 실행 중 창은 메모리에만 존재하며 재시작·일시 중지 중 놓친 창은 소급 적용하지 않으며 `/approval`에서는 조회, PIN 없는 건너뛰기/일시 중지/긴급 중지, 권한 미변경 시 원격에서 개별 일시 중지한 규칙의 재개(전체 허용은 데스크톱 PIN 필수·로컬 감사 기록)를 지원하며 긴급 중지·PC 중지 복구 및 생성·편집·삭제는 데스크톱 전용).
  - **통제된 대기열 알림(Hook), 수령 전용 스페이스 및 알 수 없는 MCP 클라이언트 선택 공개**: 작업 스페이스를 「외부 수령만 대기(CLI 자동 실행 안 함)」로 설정할 수 있습니다. 기본 꺼짐·데스크톱 전용 대기열 알림을 켜면 승인된 작업이 대기열에 들어갈 때 엄격한 루프백 리터럴 Webhook(`http://127.0.0.1:<port>` / `http://[::1]:<port>`, 리다이렉트·프록시 비활성화) 또는 셸 미사용·고정 인수 로컬 프로그램(환경을 비운 뒤 허용 목록으로 재구성하고 인증 정보가 없는 프록시 주소만 전달하며 개별 쓰기 보호 및 프로세스 트리 정리 지원)으로 마스킹된 메타데이터만 전송하며 고위험 승인 단계에서는 실행되지 않습니다. 알 수 없는 로컬 MCP 클라이언트는 기본으로 로컬에만 표시되고 「Muse에 공개」를 켜야 클라우드 기능 목록에 노출됩니다(30분 유휴 시 자동 숨김).
    - 데스크톱과 웹의 전체 선택은 선택한 권한만 회수합니다. 새로 추가하거나 갱신한 권한, 단계가 바뀌거나 만료 후 다시 부여한 권한과 관련 작업은 유지됩니다. 회수 시 선택한 권한의 실행 중 명령 중단은 기본으로 선택되어 있으며(필요 시 해제 가능), 4시간 프로젝트 세션 권한 삭제는 필요에 따라 선택할 수 있습니다.
    - 권한은 메모리에만 저장되고 두 화면에 남은 시간이 표시됩니다. 단조 시계와 시스템 시간으로 만료를 판단하고 감사 로그에 기록합니다. 재시작, 업데이트, 연결 일시 중지, 명령 실행 끄기 또는 토큰 비활성화 시 해당 권한이 해제됩니다.
- **긴급 중단, 마스킹 및 깔끔한 종료**: 명령 실행을 비활성화하거나 연결을 일시 중지하면 실행 중인 모든 명령과 대기 중인 승인이 즉시 취소되고 하위 프로세스 트리가 종료됩니다. 개별 Muse 토큰을 비활성화·교체·폐기하면 다른 연결된 Muse에 영향을 주지 않고 해당 토큰의 작업과 세션 허용만 취소됩니다. 저장된 파일 권한 범위를 축소할 때도 접근 권한을 잃은 프로젝트의 실행 중인 명령(하위 프로세스 포함)을 중지하고 관련 승인과 세션을 취소합니다(이미 기록된 파일은 디스크에 유지되며 다른 승인 프로젝트는 계속 실행됩니다). 감사 및 런타임 로그는 `mfa_` 토큰을 자동으로 마스킹하고 호출 토큰 출처를 기록하며, 기본 통합 타임라인에서 연속 성공 상태 확인을 접고 **Muse별 필터** 및 **파일 작업**, **명령 실행**, **승인 기록**(만료된 승인 및 시간 제한 자동 승인 기록 포함), **접근 로그**, **런타임 로그**별로 필터링하고 `JSONL`/`CSV`로 내보낼 수 있습니다. MuseLink를 종료하면 Windows JobObject를 통해 관리 중인 `Everything.exe`, `cloudflared`, 명령 하위 프로세스를 깔끔하게 정리합니다.
- **권한 변경 및 레거시 `/api` 호환성**: 처음 파일 권한을 승인하면 해당 범위에서 검색·읽기·쓰기가 허용됩니다. 선택한 폴더 모드로 전환하면 이전 권한에 포함되었던 작업만 유지되며, 폴더 모드에서 드라이브 모드로 전환할 때는 선택한 드라이브의 모든 작업 허용을 다시 확인해야 합니다. 초기 File Bridge 레거시 `/api` 인터페이스는 기본값으로 꺼져 있어(모든 `/api/*` 경로가 404를 반환하고 레거시 토큰을 자동 생성하지 않으며 `/agent/v1`만 유일한 공개 인터페이스로 유지됨, 순수 레거시 File Bridge 업그레이드 환경은 자동으로 활성화 유지) 필요 시 **설정 → 호환성**에서 켤 수 있습니다. 레거시 API는 선택한 폴더 또는 기존 레거시 설정 범위로만 제한되어 현재 Muse 드라이브 권한에 영향을 주지 않으며, 기존 레거시 읽기 전용 설정을 유지하고 레거시 `/api/write` 요청 시 명시적인 문자열 `content`를 필수로 요구합니다(빈 파일은 `"content": ""` 전송).
- **멀티 Muse 토큰, 진단 및 터널**: 단일 호스트에서 여러 Muse용 개별 토큰을 발급할 수 있습니다(디스크에는 SHA-256 해시만 저장하며, 생성 또는 개별 교체 시 개인정보 보호 클립보드 복사와 함께 평문을 1회만 표시, 기존 `agent-token` 파일은 업그레이드 시 자동 마이그레이션). 각 토큰은 작업 및 폴더 하위 집합 범위를 지정하고 개별 활성화/교체/폐기할 수 있으며, `POST /agent/v1/client/identity`를 통해 Muse 이름을 자동 동기화하고 승인 대화상자 및 감사 로그에 표시되는 AI 수정 불가 로컬 메모와 함께 사용할 수 있습니다. 또한 유효한 모든 인증 Muse 토큰은 별도 설정 없이 격리된 진단 로그 `GET /agent/v1/logs`를 기본 이용할 수 있습니다(`~/.muse-bridge` 원본 로그 파일 보호는 유지하며 호출 `token_id` 기준으로 감사 로그를 엄격 격리해 `/approval/*`·다른 토큰·원격 기기 ID를 제외하고, 런타임 로그도 화이트리스트 분류의 마스킹된 터널/인덱스/상태 이벤트만 30–50건·32 KiB 이하로 반환). Linux와 macOS에서는 개인 자격 증명 디렉터리(`0700`)와 토큰 파일(`0600`)에 소유자 전용 권한을 강제합니다. 로컬 및 엔드포인트 상태 확인은 승인된 폴더 수와 무관하게 `GET /agent/v1/health`로만 엄격히 제한된 단기 메모리 전용 프로브 자격 증명을 사용합니다. 또한 인증된 Muse는 읽기 전용 `GET /agent/v1/connection`으로 현재 터널 방식, 노출 범위(`tailnet` / `public`), HTTPS 포트, `tailscale_cli_ready` / `cloudflare_configured` 준비 플래그, 원격 승인 및 PIN 설정 상태(호스트명·터널 ID·로컬 경로 제외)를 조회할 수 있으며, `POST /agent/v1/connection/switch-request`로 로컬 확인 기반의 터널 전환을 요청할 수 있습니다(AI 임의 전환 금지: 항상 `202 Accepted` 반환 후 PC에 전용 확인 창 표시, 사용자 확인 후 약 500ms 뒤 전환 실행; Cloudflare 미구성 시 `409`로 자격 증명을 AI에 전달하지 않는 로컬 설정 단계를 안내하며 Tailscale 전환 시 기존 Cloudflare 설정 유지). 일시적 장애는 최대 2분 간격의 제한된 백오프로 계속 재시도하며, 포트 또는 매핑 충돌 시 자동 재시도를 일시 중지하고 충돌 해결 후 **지금 다시 시도**로 복구할 수 있습니다. 관리형 Cloudflare 네임드 터널은 로컬 `/ready`를 통해 에지 준비 상태를 확인하고 프로세스 상태, 에지 연결, 엔드포인트 확인 시각, 분류된 진단 정보(원본 도구 출력은 기록하지 않음)를 표시합니다. Muse 클라우드 PC가 이 컴퓨터와 같은 Tailscale 네트워크에 연결되어 있고 외부 공개를 원하지 않는 경우 **연결**에서 **Tailscale Serve(Tailnet 전용)**로 전환할 수 있으며, 그렇지 않으면 Tailscale Funnel 또는 Cloudflare 네임드 터널을 사용하세요. Tailscale Funnel은 `443`(기본), `8443`, `10000` 포트를 지원하고, Tailscale Serve는 사용자 지정 HTTPS 포트(`1–65535`)를 지원해 `443` 포트를 사용하는 다른 서비스와 공존할 수 있습니다(선택한 포트에 이미 일치하는 `tailscale serve` 규칙이 있는 경우 Funnel 모드는 이를 공개 Funnel로 자동 승격하지 않고 전환을 안내하며, Serve 모드 역시 활성화된 공개 Funnel 엔드포인트를 임의로 인수하지 않습니다. 기존에 일치하는 수동 매핑은 대여 방식으로 동작하여 일시 중지나 종료 시 로컬 API만 중지하고 수동 규칙이나 외부에서 수정된 규칙을 보존합니다). Cloudflare 네임드 터널을 사용하려면 계정에 사용 가능한 도메인이 필요하며, 공급자나 포트를 변경해 엔드포인트 URL이 바뀐 경우 Muse 측 URL도 업데이트해야 합니다. 초기 설정이나 연결 화면에서 만든 쓰기 가능한 협업 토큰은 기본적으로 사람의 승인이 필요합니다. 쓰기 또는 협업 권한을 복원한 뒤 Muse에 계획 승인과 결과 검수를 맡기려면 별도로 켜세요.
- **파일 크기 제한, 대용량 스트리밍 읽기·쓰기 및 조건부 쓰기**: `/agent/v1/read`는 최대 **10 MiB**까지의 전체 파일 JSON 읽기를 지원하며, 전체 파일 읽기와 쓰기 응답 모두에서 콘텐츠 해시 `edit_version`을 반환합니다. 기존 파일을 업데이트할 때 `if_version`을 전달하면 동일 MuseLink 인스턴스 내 동시 쓰기를 HTTP 412로 거부하여 호출자가 다시 읽고 병합할 수 있도록 합니다(외부 로컬 편집기는 이 커밋 잠금에 참여하지 않습니다). 읽기 측은 총 파일 크기 제한 없이 `offset`/`limit` 기반 청크 읽기(JSON 청크당 기본 2 MiB / 최대 4 MiB, `if_match` / `ETag` 일관성 검사 지원)와 `raw=1` 원본 바이너리 스트리밍(Base64 오버헤드 없음, 요청당 최대 32 MiB, 터널 안정성을 위해 4 MiB 초과는 4 MiB 청크 권장)을 지원합니다. 쓰기 측은 인라인 JSON(`/agent/v1/write`) 상한이 **10 MiB**이며, 10 MiB를 초과하는 대용량 파일이나 바이너리 설치 패키지는 청크 `raw` 바이너리 업로드 세션(`/agent/v1/write/uploads`, 기본 청크당 **16 MiB**·파일당 **1 GiB**·전체 임시 스테이징 한도 **2 GiB**)을 통해 `application/octet-stream`으로 전송할 수 있고 `offset` 이어받기, OS 핸들을 통한 원자적 교체와 전체 파일 SHA-256 반환(생성 또는 커밋 시 `expected_sha256`을 제공한 경우에만 비교하며 불일치하면 HTTP 422로 세션 중단), 유휴 만료·토큰/폴더 쓰기 권한 회수·일시 중지·업데이트/종료 시 임시 파일 자동 정리를 지원합니다. 레거시 `/api/read`는 v0.3 호환성을 위해 **2 MiB**를 유지합니다.

## 자주 묻는 질문

### 공식 Muse 데스크톱 앱이 있는데도 왜 MuseLink가 필요한가요?

공식 앱은 단일 Windows PC에서 파일 접근과 창 조작을 지원하지만 터미널/셸이 없어 명령이나 스크립트를 실행할 수 없으며, Linux 버전이나 멀티 디바이스 토큰 거버넌스, 로컬 코딩 Agent 오케스트레이션 기능도 없습니다. MuseLink는 공식 앱과 상호 보완적입니다: **공식 앱이 PC 조작을 담당한다면, MuseLink는 로컬 코딩 Agent(Claude Code, Codex, Antigravity, Cursor 등) 지시, 쓰기 제한 샌드박스 내 실제 명령 실행, Windows·Linux·macOS 여러 컴퓨터의 권한 통제를 담당합니다** — 모두 공식 커스텀 커넥터를 거치며 계정에는 전혀 손대지 않습니다(자세한 내용은 [보안 경계](#보안-경계) 및 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### 로컬 파일에 MCP 서버를 바로 터널링해서 연결하면 안 되나요?

가능하며 순수 파일 접근만 필요하다면 그 방식으로도 동작합니다. 대신 컴퓨터 전체의 열쇠를 그대로 넘기게 되므로 승인 절차도, 감사 기록도, 작업을 누가 맡아 결과를 검수했는지 남는 흔적도 없습니다. MuseLink의 중간 계층은 의도된 설계입니다——각 토큰은 선택한 폴더와 기능 스위치 안으로 엄격히 제한되고, 명령 실행은 기본 비활성화 상태로 쓰기 제한 샌드박스와 승인을 거쳐 실행되며, 작업은 지정한 Agent에게 전달되어 Git 증거와 감사 기록을 함께 돌려줍니다. 단순 직접 접근만 필요하다면 터널로 충분하지만, Muse가 로컬 Agent를 지휘하면서도 검증 가능한 통제를 유지하고 싶다면 MuseLink가 그 역할을 합니다(자세한 내용은 [보안 경계](#보안-경계) 및 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### 로컬 Agent 협업이 현재 작업 중인 Git 브랜치를 망가뜨리지 않나요?

기본값에서는 그렇지 않습니다. Git 저장소의 경우 MuseLink가 작업마다 독립된 관리형 Git Worktree 복사본을 만들어 로컬 Agent가 작업하게 하므로 현재 작업 디렉터리를 건드리지 않습니다. 객관적 Diff를 검토하고 검수 통과 후 직접 **메인 디렉터리로 병합**을 누를 때만 반영되며, 병합 전에도 메인 작업 트리의 커밋되지 않은 수정을 보호합니다(자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### 원격 명령 실행을 끈 상태에서도 휴대폰으로 협업 작업만 원격 승인할 수 있나요?

네. 크로스 디바이스 원격 승인 콘솔(`/approval`)은 원격 명령 실행 스위치와 분리되어 있습니다. 원격 셸 명령은 완전히 꺼 둔 채 **권한**에서 `/approval`만 켜고 휴대폰이나 다른 PC 브라우저에서 Muse 협업 작업, 계획 검토, 최종 검수 및 역방향 인계를 실시간으로 승인할 수 있습니다(자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### 다른 Muse가 계획과 Diff를 사전 검토만 하고 승인이나 파일 수정은 못 하게 할 수 있나요?

네. **연결**에서 해당 Muse의 **쓰기 및 폴더 생성**을 끄고 **Agent 협업**만 켜면 쓰기 권한이 없는 읽기 전용 사전검토 모드가 되며, 승인된 범위의 작업에 대해 `advise`로 구조화된 참고 의견만 남길 수 있습니다(작업 상태 변경 불가). 또한 새로 만든 쓰기 가능 협업 토큰도 기본적으로 계획 승인과 최종 검수를 데스크톱이나 `/approval`에서 사람이 직접 확인합니다(자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### 새벽 배치 명령을 예약 실행하면서 자동 승인을 계속 켜 두지 않으려면 어떻게 하나요?

**권한 → 예약 자동 승인**에서 시작·종료 시각이 지정된 알람형 창을 만들 수 있습니다. 샌드박스 단계는 다중 토큰과 최대 24시간 반복 창을 지원하며, 전체 허용 단계는 단일 창 ≤12시간, 임의의 24시간 내 ≥12시간 공백 및 장기 미사용 자동 일시 중지가 적용됩니다. 활성 창은 메모리에만 존재하며 재시작·일시 중지 중 놓친 창은 소급 실행되지 않고, 시작 5분 전 조용한 알림을 표시하며 `/approval`에서 PIN 없이 건너뛰기/일시 중지/중지할 수 있고 권한이 바뀌지 않았다면 원격에서 개별 일시 중지한 규칙만 다시 켤 수 있습니다(전체 허용은 데스크톱 PIN 필수·긴급 중지 및 PC 중지는 데스크톱 전용·로컬 감사 기록 포함, 자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### Cursor, DeepSeek Harness, WorkBuddy 같은 외부 IDE/데스크톱 Agent가 작업을 자동 수령하게 하려면?

작업 스페이스의 실행 정책을 **외부 수령만 대기(CLI 자동 실행 안 함)**로 설정하고, 필요 시 **Agent 연결**에서 기본 꺼짐·데스크톱 전용 **대기열 알림(Hook)**을 켜세요. 승인된 작업이 대기열에 들어가면 엄격한 루프백 Webhook(`http://127.0.0.1:<port>` / `http://[::1]:<port>`) 또는 셸 없는 고정 인수 로컬 프로그램으로 마스킹된 메타데이터만 전송해 외부 도구를 깨울 수 있으며, 고위험 승인 단계에서는 실행되지 않습니다(자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### 고정 공인 IP나 공유기 포트 포워딩이 필요한가요?

필요하지 않습니다. Tailscale Funnel, Tailscale Serve 또는 본인 도메인 기반 Cloudflare 네임드 터널로 연결됩니다. 엔드포인트를 공개 인터넷에 노출하고 싶지 않다면 Muse 클라우드 PC가 같은 Tailnet에 참여해 있는 경우 Tailscale Serve를 선택해 사설 Tailnet 내부에서만 열 수 있습니다(자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### 제3자 중계 서버를 거치거나 내 데이터를 수집하나요?

아니요. MuseLink는 MIT 라이선스 오픈소스이며 전적으로 사용자 컴퓨터에서 실행됩니다. 자체 클라우드 중계나 원격 측정 백엔드가 없으며, 파일과 명령 트래픽은 사용자가 직접 선택한 Tailscale 또는 Cloudflare 암호화 경로를 통해서만 사용자 컴퓨터와 Muse 사이에서 오갑니다.

### MuseLink를 사용하면 Muse 계정에 영향이 있나요?

MuseLink는 사용자의 Muse 계정에 접근하지 않습니다. Muse 공식 커스텀 커넥터를 통해 연결하며 로컬에는 각 Muse용으로 발급한 전용 액세스 토큰의 해시만 저장합니다. 계정 정보나 비밀번호를 저장하지 않고 로그인을 모방하거나 비공식 API를 호출하지 않으므로 계정 차원의 위험은 이 경로에 포함되지 않습니다. 사용자가 관리해야 할 부분은 로컬 측입니다: 토큰이 유출되지 않도록 보관하고, 공개 엔드포인트(Funnel / Cloudflare 터널)는 필요할 때만 열며, 같은 Tailnet에서 연결할 수 있다면 Tailscale Serve를 우선 사용하세요(자세한 내용은 [보안 경계](#보안-경계) 및 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### 토큰은 어떻게 저장되며 유출되면 어떻게 대응하나요?

디스크에는 SHA-256 해시만 저장되고 평문은 생성 또는 개별 교체 시 1회만 표시되며, 로그에서도 자동으로 마스킹됩니다. 각 Muse마다 독립 토큰을 발급해 허용 작업과 폴더 트리를 개별 제한할 수 있으므로, 유출이 의심되면 다른 Muse에 영향을 주지 않고 해당 토큰만 즉시 비활성화·교체·폐기할 수 있습니다(자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### 샌드박스를 시작할 수 없을 때 샌드박스 없이 실행되나요?

절대 그렇지 않습니다. Linux에서는 `bubblewrap`이나 비특권 사용자 네임스페이스를 쓸 수 없을 때 네이티브 커널 Landlock LSM(Kernel ≥ 5.13)으로 자동 폴백하지만, Windows·Linux·macOS 어느 플랫폼에서도 사용 가능한 샌드박스가 없으면 명령 실행을 fail-closed로 즉시 거부하며 비샌드박스로 조용히 내려가지 않습니다(자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### Muse가 자신의 명령을 스스로 승인하거나 허용 폴더를 넓힐 수 있나요?

불가능합니다. 크로스 디바이스 원격 승인 콘솔(`/approval`)은 기본적으로 꺼져 있으며(404 반환), 켜져 있더라도 완전히 분리된 대역 외 브라우저 세션을 사용해 Muse 토큰이 포함된 요청을 엄격히 거부합니다. 반대로 승인 브라우저 세션 역시 어떤 파일·명령 API도 호출할 수 없으며, 원격에서 호스트의 허용 폴더를 추가하거나 확장하는 것도 금지됩니다(자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### 여러 대의 컴퓨터를 동시에 연결할 수 있나요?

네. Windows, Linux, macOS 컴퓨터에 동시에 MuseLink를 실행할 수 있으며, 각 기기마다 고유한 이름·커넥터·전용 토큰이 부여되어 Muse에서 기기 이름으로 정확히 지정해 혼선 없이 사용할 수 있습니다(자세한 내용은 [빠른 시작](#빠른-시작) 참고).

### 명령 실행 기능은 기본적으로 켜져 있나요?

아니요. Windows, Linux, macOS 3개 플랫폼 모두에서 지원되지만 기본값은 비활성화입니다. 본체 PC의 **파일 권한**에서 직접 켜고 읽기/쓰기가 가능한 프로젝트 폴더를 하나 이상 승인해야 Muse에 명령 기능이 안내됩니다(자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### 샌드박스에서 Playwright·Puppeteer 같은 멀티 프로세스 도구가 "접근 거부"로 실패하면 어떻게 하나요?

쓰기 제한 샌드박스는 일반 단일 프로세스 및 작업 공간 내 명령을 위한 격리 계층이며, Playwright·Puppeteer·Electron처럼 외부 드라이버나 하위 프로세스를 띄우는 멀티 프로세스 런타임이 차단되는 것은 정상적인 보안 경계입니다. `POST /agent/v1/exec`에 `"unsandboxed": true`를 명시해 승인 후 비샌드박스 모드로 실행하세요. 해당 실패 패턴이 감지되면 응답의 `sandbox_hint` 필드로도 전환 안내가 제공됩니다(자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### Tailscale Serve에서 PC는 정상 연결로 표시되는데 Muse가 연결하지 못하거나 빈 응답으로 끊기면 어떻게 하나요?

다음 순서로 점검해 주세요. (1) **Muse 측 프록시 라우팅(최우선)**—Muse가 HTTP 프록시가 있는 샌드박스나 클라우드 환경에서 실행 중인 경우 `*.ts.net` 주소는 기본 외부 출구가 아니라 해당 환경이 Tailnet용으로 예약한 전용 프록시 경로 또는 포트를 거쳐야 할 수 있습니다. 기본 출구를 타면 응답 없이 연결이 끊기는 오류(`RemoteDisconnected` / `Empty reply` 등)가 발생해 기기 오프라인이나 앱 미실행처럼 보이기 쉬우므로 기기 상태를 의심하기 전에 프록시 라우팅부터 확인하세요. (2) **Tailnet 및 인증서 설정**—Muse와 이 컴퓨터가 같은 Tailnet에 참여해 있고 Tailscale 관리 콘솔에서 MagicDNS와 HTTPS Certificates가 활성화되어 있는지 확인합니다. (3) **로컬 서비스 상태**—MuseLink **연결** 탭에서 연결 상태와 HTTPS 포트가 Muse에 등록된 URL과 일치하는지 확인합니다(자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### 로컬 자가 진단이 실패하거나 Tailscale이 Out of sync 상태로 연결 후 끊기면 어떻게 하나요?

두 가지 원인을 구분해 확인하세요. (1) **로컬 자가 진단 미확인은 원격 접속 불가를 뜻하지 않음**—PC가 자기 자신의 `*.ts.net` 호스트로 요청하는 자가 진단은 로컬 프록시/VPN 라우팅이나 라우터의 NAT 헤어핀 미지원으로 실패하기 쉽지만, Muse에서는 정상 연결될 수 있습니다. 자가 진단을 건너뛰고 Muse에서 직접 연결해 확인하면 실제 호출이 들어오는 즉시 「도달 확인됨」으로 자동 전환됩니다. (2) **로컬 프록시/VPN으로 인한 Tailscale 동기화 장애**—Tailscale이 `Out of sync` 또는 조정 서버 연결 불가 상태를 보이거나 잠시 연결된 뒤 시간 초과로 끊긴다면 본체 PC의 프록시/VPN 환경(TUN 모드, 노드 도달성, 분기/우회 규칙 등)을 점검하세요. 필요 시 `tailscaled` / `tailscale` / `tailscale-ipn` 프로세스, `100.64.0.0/10` 대역, `tailscale.com` / `tailscale.io` 도메인에 직접 연결(DIRECT) 우회 규칙을 추가하면 안정화됩니다(자세한 내용은 [권한 및 연결 경계](#권한-및-연결-경계) 참고).

### macOS에서 "손상되었기 때문에 열 수 없습니다" 또는 Gatekeeper 차단이 뜨면 어떻게 하나요?

사전 빌드된 macOS 패키지는 아직 Apple Developer ID 공증을 받지 않아 브라우저에서 내려받은 뒤 처음 실행할 때 Gatekeeper가 차단합니다. 한 번 실행을 시도한 뒤 **시스템 설정 → 개인정보 보호 및 보안**에서 **확인 없이 열기**를 클릭하고, macOS Sequoia(15 이상)에서 계속 손상 경고가 표시되면 터미널에서 `xattr -dr com.apple.quarantine /Applications/MuseLink.app`을 한 번 실행하세요(자세한 내용은 [다운로드 및 설치](#다운로드-및-설치) 참고).

## 소스에서 빌드

프런트엔드 의존성을 설치한 뒤 Chrome에서 `pnpm -C muse-connector test:reliability`로 테스트할 수 있습니다. `CHROME_PATH`로 Chromium 실행 파일을 지정할 수도 있습니다. 데스크톱과 원격 화면 테스트는 모의 데이터를 사용하며 Tauri를 실행할 필요가 없습니다.

### Windows

Windows, WebView2, Node.js 22.12 이상, pnpm, Rust MSVC 도구 체인, Visual Studio C++ Build Tools가 필요합니다. 저장소 루트에서 다음 명령을 실행하여 개발 환경을 시작하세요.

```powershell
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector tauri dev
```

개발 모드에서는 분리된 로컬 설정과 시뮬레이션 연결을 사용합니다. 다음 명령으로 프론트엔드를 빌드하고 테스트를 실행한 뒤 NSIS 설치 프로그램을 생성할 수 있습니다.

```powershell
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --bundles nsis
```

설치 프로그램은 `muse-connector/src-tauri/target/release/bundle/nsis/`에 생성됩니다. `TAURI_SIGNING_PRIVATE_KEY` 없이 서명되지 않은 로컬 설치 프로그램을 빌드하려면 `--config '{\"bundle\":{\"createUpdaterArtifacts\":false}}'`를 추가하세요. 실행 파일 `muse-connector/src-tauri/target/release/muse-connector.exe`만 생성하려면 `pnpm -C muse-connector tauri build --no-bundle`을 실행하면 됩니다.

### Linux

Rust 도구 체인, Node.js 22.12 이상, pnpm 및 다음 시스템 패키지가 필요합니다: `build-essential`, `pkg-config`, `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `libsoup-3.0-dev`, `libxdo-dev`, `libssl-dev`. Debian/Ubuntu에서는 다음 명령으로 설치합니다.

```bash
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev \
  libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev libxdo-dev libssl-dev
```

저장소 루트에서 다음을 실행하세요.

```bash
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --no-bundle
```

릴리스 바이너리는 `muse-connector/src-tauri/target/release/muse-connector`에 생성됩니다. 로컬 UI 개발에는 Windows와 동일한 격리 구성을 사용하는 `pnpm -C muse-connector tauri dev`를 실행하세요.

**설정 안내:** Linux용 Tailscale을 설치한 뒤 `sudo tailscale set --operator=$USER`를 한 번 실행해야 합니다. 그렇지 않으면 앱에서 Funnel을 구성할 수 없습니다(serve 설정 거부).

**샌드박스 명령 실행:** Linux에서도 제어된 명령 실행과 크로스 디바이스 원격 승인을 지원합니다(기본 꺼짐). 전체 읽기 전용 루트 FS·PID 격리·`.git/hooks` 잠금·민감 경로 마스킹을 위해 `bubblewrap`(`sudo apt install bubblewrap`) 설치를 권장하며, `bubblewrap`이나 비특권 userns가 불가한 경우 커널 Landlock LSM(Kernel ≥ 5.13)으로 자동 폴백하고 둘 다 불가하면 fail-closed로 거부합니다.

### macOS

Rust 도구 체인, Node.js 22.12 이상, pnpm, Xcode Command Line Tools(`xcode-select --install`)가 필요합니다. 저장소 루트에서 다음을 실행하세요.

```bash
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --bundles app --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

앱 번들은 `muse-connector/src-tauri/target/release/bundle/macos/`에 생성됩니다. 바이너리만 생성하려면 `pnpm -C muse-connector tauri build --no-bundle`을 실행해 `muse-connector/src-tauri/target/release/muse-connector`를 얻을 수 있습니다. 로컬 UI 개발에는 Windows와 동일한 격리 구성을 사용하는 `pnpm -C muse-connector tauri dev`를 사용하세요.

**설정 안내:** 공식 웹사이트 또는 Mac App Store에서 Tailscale 앱을 설치하고 로그인하세요. 앱은 번들 내부 CLI(`/Applications/Tailscale.app/Contents/MacOS/Tailscale`)와 Homebrew로 설치된 (`tailscale` / `cloudflared`, `/opt/homebrew/bin`)를 자동으로 탐지합니다. **로컬 드라이브 관리(전체 접근)**로 데스크톱, 문서, 다운로드 등 보호된 폴더에 접근할 때는 macOS 시스템 프롬프트를 허용하거나 **시스템 설정 → 개인정보 보호 및 보안**에서 `MuseLink`에 해당 권한(또는 **전체 디스크 접근 권한**)을 부여하세요.

**샌드박스 명령 실행:** macOS에서도 제어된 명령 실행과 크로스 디바이스 원격 승인을 지원합니다(기본 꺼짐). 별도 의존성 없이 시스템 내장 `/usr/bin/sandbox-exec`(Seatbelt) 쓰기 제한 샌드박스를 사용해 승인된 작업 공간과 작업별 임시 디렉터리로 쓰기를 제한하고 `.git/hooks`와 `.git/config`를 잠그며 `~/.muse-bridge`·`~/.ssh`·`~/Library/Keychains` 등 민감 디렉터리를 차단합니다. Finder나 Dock에서 실행할 때도 Homebrew(`/opt/homebrew/bin`), `/usr/local/bin`, `~/.cargo/bin` 등 표준 개발 도구 `PATH`를 자동으로 보완합니다.

**참고:** 사전 빌드된 macOS 번들은 현재 임시(ad-hoc) 서명만 되어 있고 공증되지 않았으므로 브라우저에서 다운로드한 빌드를 처음 실행할 때 Gatekeeper 경고가 표시됩니다(위의 **다운로드 및 설치** 섹션에 안내된 2단계 절차를 따르거나 이 섹션의 명령으로 로컬에서 직접 빌드하세요).

## 커뮤니티

이 프로젝트는 공유 및 논의가 이루어지는 [LINUX DO](https://linux.do/) 커뮤니티와 연결되어 있습니다. 사용 문의, 일반 토론, 기능 아이디어는 [GitHub Discussions](https://github.com/Aenvo/MuseLink/discussions)를 이용해 주시고, 확인된 버그 제보와 호환성 피드백은 [GitHub Issues](https://github.com/Aenvo/MuseLink/issues)로 남겨 주세요.

## 라이선스 및 감사

MuseLink는 [MIT License](./LICENSE)에 따라 오픈 소스로 공개됩니다. 레거시 파일 API는 [muse-file-bridge](https://github.com/TTNAN/muse-file-bridge) v0.3 프로토콜을 기반으로 합니다. 서드파티 라이선스 및 내장 바이너리 고지는 [THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md)를 참고하세요.
