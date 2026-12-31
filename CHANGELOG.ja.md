# 変更履歴

[简体中文](CHANGELOG.md) · [English](CHANGELOG.en.md) · [日本語](CHANGELOG.ja.md) · [한국어](CHANGELOG.ko.md) · [README に戻る](README.ja.md)

このファイルは MuseLink の機能追加、セキュリティ強化、不具合修正を記録し、リポジトリのプッシュおよびリリースと同期して更新されます。

## [Unreleased]

## [v0.8.0] - 2026-12-31

### 新機能
- **大容量ファイルのチャンク `raw` バイナリ送信・中断位置からの再開・任意の SHA-256 検証に対応したアトミック保存を追加**（[#85](https://github.com/Aenvo/MuseLink/issues/85)）：読み取り側の `raw=1` と対称的に、`/agent/v1` で `/agent/v1/write/uploads` によるチャンク生バイナリアップロードセッションに対応しました（既定で 1 チャンク最大 `16 MiB`・1 ファイル最大 `1 GiB`）。`application/octet-stream` の生バイト転送により Base64 膨張と一括メモリ保持を解消し、書込済み `offset` の照会と断点再開、ファイル全体の SHA-256 を返すアトミック置換（作成時または確定時に `expected_sha256` を指定した場合のみ照合）をサポートします（中断やハッシュ不一致時は既存ファイルを一切変更しません）。
  - OS ハンドル一時保存とライフサイクル回収：`core/handle/{mod,windows,unix}.rs`・`core/raw_uploads.rs`・`core/api.rs`・`service.rs` でクロスプラットフォーム `StagedWrite` を実装（検証済みディレクトリハンドルを保持して排他一時ファイルへ書き込み、アトミック置換前後にディレクトリと対象ファイルの同一性を再検証、`if_version` 条件付き書込に対応、Linux `renameat2(RENAME_NOREPLACE)` / macOS `renameatx_np(RENAME_EXCL)` と非対応マウント時の検証付きフォールバックを併用）。同時 4 セッション・ステージング総枠 `2 GiB`・30 分アイドル自動回収で制限し、トークンのローテーション／無効化／取り消し、フォルダー書込権限の縮小、接続一時停止、自動更新待機や終了時に未確定一時ファイルを即時回収するとともに、`GET /agent/v1/roots` の `write_capabilities` と 4 言語 `agent-setup.ts` 接続案内を更新しました。
- **読み取り専用協業トークン・手動承認ロック・異常フォーカス型のタスク詳細レイアウトを追加**：ファイル書き込み権限をオフにしたまま協業を有効にした Muse トークンは自動的に書き込み不要の「閲覧・助言協業」モードとなり（閲覧と助言のみ許可、依頼・承認・検収・キャンセルは遮断）、書き込み権限付き協業トークンでは正方向の「タスクの承認と検収」スイッチで Muse による計画承認と検収の可否を制御できます（新規作成トークンは既定でオフ＝デスクトップまたはペアリング済みリモート承認画面での手動確認に限定、既存トークンは後方互換を維持）。スペース編集は 3 タブ構成に整理し、タスク詳細はラウンド対応の事前レビュー意見カードと異常優先レイアウトへ刷新しました。
  - トークンロールとサーバー強制：`core/agent_tokens.rs`・`core/access_runtime.rs`・`core/agent_tasks/runtime.rs`・`core/api.rs` に `AgentTaskRole`（`assistant_only` / `dispatch_only` / `full_collab`、既存トークンは後方互換で `full_collab`）および `require_task_approval`（全体設定の直接受信とスペース自動検収の双方を引き締め）を追加。サーバー側で `assistant_only` の書き込み・コマンド権限および `comment` 指示送信を拒否し、`dispatch_only` の確認ロック維持を強制、トークン格下げ時は進行中タスクを遡及引き締め（自動検収時も現行トークン権限を再検証）しサブタスクへ確認ロックを継承、非 Worker の `comment`/`advise` で実行・待機タイムアウトが延びないよう制御し、`/agent/v1/roots` に `agent_task_role` を公開、`/agent/v1/agent-tasks*` 全体で権限外操作を HTTP 403 で遮断；`agent-setup.ts` の 4 言語接続案内もロールと確認ロック別に最適化。
  - デスクトップ UI：`agent-connection.tsx` の 2×3 権限グリッド内に連動型の「タスクの承認と検収」スイッチを統合（初期設定および接続画面で新規作成する書き込み可能トークンは既定オフ、書き込み・協業権限を再度有効にしても明示的にオンにするまでオフを維持）；`space-edit-dialog.tsx` を「基本情報／連携フロー／規約と上限」の 3 タブへ再構成；`task-detail.tsx`・`task-sidebar.tsx`・`diff-viewer.tsx` で現ラウンドの事前レビュー意見を `concern > caution > support` 順で集約（再提出後は旧ラウンド意見を自動アーカイブし、ワンクリック「差し戻しメモへ入力」と低トークン「Muse 用にコピー」を追加）、機密／範囲外バッジの分離と過去の差し戻し履歴表示を追加；`approval-dialog.tsx` の高リスクバッジを `danger` バリアントへ統一。
- **アシスタント連携の最小ループを整備：サブタスク権限上限、非拒否型アシスタント助言、構造化選択肢回答、管理 CLI の有界自動続行**：サブタスクは親タスクのスペース・ディレクトリ・範囲・計画レビュー・各種上限を厳格に継承／縮小するようになり、デスクトップ画面で親子タスク間を相互移動できます。Muse アシスタントはタスク状態を変更せず構造化助言（`advise`）と参照ガードレールを記録でき（発言権のみ・拒否権なし、最終判断はユーザー）、確認質問への回答では選択肢インデックスも保持します。ローカル管理 CLI が承認・回答・差し戻し待ちで正常終了した後にユーザーが再開操作すると、1 タスク最大 10 回の有界自動続行に対応し、詳細画面では前回引き継ぎ時のドリフト／陳腐化参照警告とスペースのガードレールも確認できます。
  - サブタスク権限上限と親子ナビゲーション：`core/agent_tasks/{model,collaboration,runtime}.rs` で `parent_task_id` 指定タスクに対し同一スペース・サブディレクトリ内限定・`scope_paths` の継承または縮小・親 `out_of_scope` 結合・`require_plan_review` 維持・タイムアウト／手戻り／引き継ぎ上限のクランプ、およびネスト深さ最大 3・親あたりアクティブ子タスク最大 4 を強制し、`claim_task` へ `SUBTASK PRIVILEGE CAP` を注入；`task-detail.tsx` に親タスク／子タスク移動セクションを追加。
  - 非拒否型アシスタント助言と構造化回答：`model.rs`・`runtime.rs`・`inspection.rs`・`task-detail.tsx`・`task-meta.ts`・`pages/tasks.tsx` に `POST /agent/v1/agent-tasks/{task_id}/reply` の `action: "advise"`（リクエストは `message`・`stance`・任意 `referenced_guardrails`、最新 8 件保持、`assistant_advised` 意思決定イベント発行、状態非変更、カードは「実行 Agent に確認を依頼」単一ボタンで直接の承認・検収を妨げない）と `action: "answer"` の `selected_option_index` 検証・永続化を追加。
  - 管理 CLI 有界自動続行・デスクトップ可視性・接続手順：`core/cli_runner.rs`・`runtime.rs`・`service.rs` で管理 CLI セッション向けの `MAX_AUTO_CONTINUES = 10` 自動続行を実装（`managed_cli_session` かつ同世代で終了コード 0 の正常終了証跡があり、`plan_approved`／`plan_rejected`／`clarification_answered`／`revision_requested`／`advice_forwarded` を受けた場合のみ引き継ぎ回数を増やさず再待機させ、異常終了・タイムアウト・未検証再起動・エスカレーションや外部 IDE MCP セッションには介入しない）；`TaskDetailView` で `last_claim_drift_notices`・`last_claim_stale_context_refs`・スペースの `guardrails` を表示；4 言語の `agent-setup.ts` に `decisions_only`・スペース制約・`advise`・`selected_option_index`・`parent_task_id` を追記。
- **自動引き継ぎ下書き、参照陳腐化検知、決定論的トークン予算とスペース制約基盤を整備（v0.8.0 第 2 段階）**：要約なしで再キューされた場合や管理 CLI が異常終了した場合に、ロック外で Git 差分・直近メッセージ・計画要約から構造化引き継ぎ下書きを自動生成し、前任 Agent 未確認である旨を明示するようになりました。タスク取得時に `HEAD` ドリフトと `context_refs` の内容変化を検証し、肥大化しやすい履歴項目へ決定論的な上限予算を適用（必須契約と累積記録は切り詰めず、セクション別オンデマンド取得と意思決定イベント限定フィードに対応）、レビュー画面で「MuseLink による独立検証」と「Agent 自己申告」を分離表示し、タスクスペースにデフォルト境界とガードレール（`guardrails`）を追加しました。
  - 自動下書き・起動時自己修復：`core/agent_tasks/collaboration.rs`・`core/cli_runner.rs`・`service.rs` で `progress_summary` 未指定の `requeue`（タイムアウト／失敗／再起動復旧を含む）および `Planning`／`Running` 中の管理 CLI 異常終了時にロック外で Git 証跡・直近 3 件の `messages`・`plan.summary` から `PreviousAttempt`（`auto_drafted: true`）を自動生成し、`claim_task` の `boundary_notice` とデスクトップ UI に未確認警告を表示；`store.rs::load_all()` で起動時に `idempotency-index.json` の欠損エントリを補完。
  - 鮮度検証と決定論的トークン制御：`runtime.rs`・`git_ops.rs` で `claim_task` のロック外にて `previous_attempt.head_commit` および同一リポジトリ／継承元の `upstream_contexts[].head_commit` を照合（`drift_notices`）し、`core/handle/` 経由で認可済み通常ファイル（2 MiB 以下）の `spec.context_refs` SHA-256 を検証（機密・保護・リパース・超過パスは `spec_hash` を変えず静かにスキップし `stale_context_refs` を返却）；`McpClaimPayload` で `upstream_contexts[].summary`（1 件 1.5 KiB／合計 8 KiB）、`messages`（最新 8 件）、`clarifications`（未回答全件＋最新回答 3 件）、`previous_result_summary`（2 KiB）を上限化；`muselink_get_task` に任意 `sections` を追加（MCP ツール総数 11 を維持）；`/agent/v1/agent-tasks/feed` に `last_decision_seq` ベースの `decisions_only=true` を追加。
  - 証跡区分とスペース制約：`model.rs`・`mcp_server.rs`・`inspection.rs`・`lib.rs`・`task-detail.tsx`・`pages/tasks.tsx` で `VerificationRun` / `ChecklistItem` に `source`（`self_reported` / `system_verified` / `peer_reviewed`、MCP Worker 提出はサーバー側で `self_reported` に強制）を追加しレビュー画面を階層分離；`TaskSpace` へ `default_out_of_scope`・`default_max_handoffs`・`default_max_revisions`・`default_timeout_sec`・`guardrails`（上限 8 件・各 120 文字）を追加し、`claim_task` 注入・越境検知・`/agent-tasks/spaces` 公開に対応（Loop トリガー UI は未公開）。
- **アラーム式スケジュール自動承認とリモート承認画面での協業判断に対応**（[#68](https://github.com/Aenvo/MuseLink/issues/68)・[#74](https://github.com/Aenvo/MuseLink/issues/74)・[#77](https://github.com/Aenvo/MuseLink/issues/77)・[#80](https://github.com/Aenvo/MuseLink/issues/80)）：デスクトップから単発または定期の期限付き自動承認ルールを作成でき（Tier 2 サンドボックス：最大 24 時間繰り返し、Tier 3 完全許可：単回 12 時間以下・予約合計 24 時間内 12 時間以上の空き枠・長期未使用自動一時停止＆ワンクリック再開）、開始 5 分前に控えめなカウントダウンを表示します。リモート承認コンソール（`/approval`）でも予約の閲覧、PIN 不要のスキップ／一時停止／緊急停止、リモート側で個別一時停止し権限未変更のルール再開（完全許可はデスクトップ PIN 必須・緊急停止やデスクトップ一時停止は PC 側のみ再開、全操作をローカル監査記録）、計画承認・検収が可能です。
  - 署名とロールバック防止：`core/scheduled_grants.rs` は追加依存なしの RFC 2104 HMAC-SHA256 と乱数生成鍵で予定表に署名し単調改訂アンカーを併用（鍵は Windows DPAPI / macOS Keychain / Linux `secret-tool` で保護保管、キーリング不可時の Unix は `core/token/private.rs` の保護ファイルへフォールバック）、決定論的 `exec_scope_fingerprint` に紐づけて再起動やメモ変更で誤失効しないよう設計（編集時は一時停止・スキップ・未使用状態を保持し競合検証を実施、消費済み枠と Tier 3 利用履歴を許可有効化前に永続化して時計巻き戻し再起動による重複起動を防ぎ、夏時間切替を含む実時間 24 時間上限を再検証）。実行中ウィンドウはメモリ限定で、再起動／一時停止中の見逃し枠は補填しません。
  - デスクトップ・リモート UI：`scheduled-grants-section.tsx`・`scheduled-grant-dialog.tsx`（開始／終了時刻入力とサンドボックス枠の複数トークン一括作成に対応）・`App.tsx` 予告バー（`expected_start_at_ms` 付きで誤スキップ防止）を追加し、稼働中またはオフラインの OS タイムゾーン変更時にもローカル日付アンカーで「次回をスキップ」と次回時刻を正確に再計算（日付アンカーがなくタイムゾーンや日付変更線跨ぎでスキップ日が曖昧な完全許可ルールは確認まで一時停止）；`remote_approval_api.rs`・`remote_approval_assets/*` に PIN 不要の停止 API、`POST /api/scheduled-grants/{id}/resume`（リモート側で個別一時停止 `paused_remotely` かつ権限フィンガープリント未変更のルールに限定し、Tier 3 はデスクトップ PIN 設定必須・Tier 2 は設定済み PIN 検証とローカル監査記録を実施。緊急停止・PC 側一時停止・権限変更／未使用による一時停止の復帰や作成・編集・削除はデスクトップ専用）、異なるタイムゾーンから閲覧した際の PC タイムゾーン補足表示、および `POST /api/task-reviews/{id}/decide`（`expected_review_seq` 検証・全操作 PIN 検証・絶対パス伏せ字・`token_id = None` を遵守）を追加。
- **制御されたローカルキュー通知（Hook）と受注専用スペースに対応**（[#79](https://github.com/Aenvo/MuseLink/issues/79)）：タスクスペースを「外部受注のみ（CLI 自動起動なし）」に設定でき、承認済みタスクが待機キューに入った際に最小限のメタデータのみを送信するオプトイン・デスクトップ専用キュー通知（ループバック HTTP Webhook または固定引数・シェル非経由のローカルプログラム）を追加しました。高リスク承認ゲートでは発火しません。
  - 安全境界：スペース方針に `disable_auto_cli` を追加。`core/enqueue_hooks.rs` は `http://127.0.0.1:<port>` / `http://[::1]:<port>` リテラルのみ許可（リダイレクト・プロキシ無効）し、書き込み許可フォルダー内のプログラム（保存時・実行前ともに遮断）およびネットワーク／リパース／シェル実行ファイルを拒否、`env_clear()`（プロキシ環境変数は資格情報なしの正規化エンドポイントのみ転送）と独立書き込み保護バケット（`DynamicWriteProtected.enqueue_hooks`）、専用スロットでの待機キュー制御（テスト終了や設定切替時に無関係な通知を再発火しない）、実受注時刻ベースの適応タイムアウト延長、直近実行履歴へのマスク済み失敗要因表示、プロセスツリー回収（Windows `ChildJob` / Unix `killpg`）、`suspend_for_update` / `shutdown` / オフ切替時の即時キャンセル・待機を実装。
- **Tailscale 読み取り専用メッシュ点検・状態チェック間隔・未知 MCP クライアントの任意公開を追加**（[#75](https://github.com/Aenvo/MuseLink/issues/75)・[#76](https://github.com/Aenvo/MuseLink/issues/76)）：「接続」に完全読み取り専用の「読み取り専用点検」ダイアログを追加し、非ループバックで待受中の共有・リモートポートやコピー可能な確認コマンドを提示します（OS 設定は変更しません）。「設定 → 一般」に安定時の状態チェック間隔（`15 / 30 / 60 / 120` 秒）を追加し、未知のローカル MCP クライアントは既定でローカル表示のみとし「Agent を接続」から「Muse に公開」を切り替えられます（30 分非アクティブで自動非表示）。
  - `tunnel.rs::run_tailscale_mesh_audit`・`tailscale-mesh-audit-dialog.tsx`・`service.rs::set_health_poll_interval`・`local-mcp-card.tsx`・`discovered_mcp_clients` を追加。

### 改善
- **呼び出し元の観測性を強化：待機超過アラート・フィールド単位 400 エラー・`/roots` 機能要約**（[#80](https://github.com/Aenvo/MuseLink/issues/80)・[#86](https://github.com/Aenvo/MuseLink/pull/86) · [@yuxino](https://github.com/yuxino)）：3 分以上未受注のまま待機しているタスクに `needs_attention`（理由 `queued_unclaimed_timeout`）を付与してデスクトップの一覧と詳細に警告表示し、協業エンドポイントではトークン権限確認後にデシリアライズして有界かつマスク済みの `field_errors`（`field`・`code`・`message`、元の値や機密キー名は非エコー）と `hint` を返却、`GET /agent/v1/roots` に読み取り専用の `exec_capabilities` と `search_index_status` 要約を追加しました。
  - `core/api.rs` の起票・返信デシリアライズを権限検証の後ろへ移し、上限 16 件のマスク済み診断（欠落・型／配列添字・列挙値・重複エイリアス・`<redacted>` 未知キー）とコンパイル時スキーマ同期ガードを実装；4 言語の `agent-setup.ts` に `/roots` 要約項目と `POST /agent/v1/agent-tasks`・`/reply` の最小 JSON 例を追記。
- **アシスタント助言フローの整理と Windows 管理下 Worktree 未コミット成果の反映改善**（[#78](https://github.com/Aenvo/MuseLink/issues/78)）：助言カードの誤解を招く選択肢ボタンを廃し「実行 Agent に確認を依頼」（`MAX_ADVICE_EVALS = 6`、差し戻し回数を消費しない）へ統一し、直接の承認・検収を妨げないようにしました。管理下 Worktree で完全性・機密／範囲外・ドリフト検査を通過した未コミット変更は、タスクブランチ限定でサーバー側ローカルコミット（自動 merge/push なし）を行いコミット／未コミット状態を表示します。
  - ユーザー確認駆動の管理下 CLI 自動続行上限を `MAX_AUTO_CONTINUES = 10` へ引き上げ、`dispatch_only` / `require_task_approval` がデスクトップとペアリング済み `/approval` の双方を許可することを明確化。
- **`/agent/v1/exec` の承認待ち連携を改善：1 回の呼び出し待機、ポーリング指針の明示、承認待ち重複抑止を追加**：非終端の HTTP `202` 応答に `poll_url` と `next_action: "poll_until_terminal"` を含めて途中終了を防ぎ、1 回のリクエスト内で承認と実行完了を待てる任意の `wait_for_approval: true`（既定 `false` で後方互換を維持）を追加しました。同一トークンで承認待ち中の同一コマンドを再送した場合も既存の `job_id` と承認要求を自動再利用し、重複ポップアップを抑止します。
  - `core/exec_policy.rs`・`core/exec_runtime.rs`・`core/api.rs`・`service.rs` に `ExecRequest.wait_for_approval`、`ExecJobView.{poll_url,next_action}`、トークン単位の `AwaitingApproval` 重複抑止（`awaiting_approval_dedup` 監査・TTL 非延長）、共通のロック外待機 `wait_exec_job_view` を実装し、4 言語の `agent-setup.ts` ポーリング・ラッパー案内を更新しました。

### 修正
- **協業トークンに書き込み可能ディレクトリがない場合の HTTP 403 エラーコードを分離**（[#75](https://github.com/Aenvo/MuseLink/issues/75)）：協業権限は有効でも読み書き両方を備えたローカルルートがない場合に `agent_tasks_disabled` と誤報告せず、`token_missing_writable_root` を返すよう修正しました。
- **Windows サンドボックス初期化失敗と Worktree Git メタデータ書込拒否の診断案内を区別**（[#78](https://github.com/Aenvo/MuseLink/issues/78)）：リンクされた Worktree 内で `git commit` が拒否された際に、誤ってタスクを解放せず未コミット成果を提出できるよう案内を改善しました。
- **リモート承認コンソールの長文折り返し、ペアリングコード案内、および全トークン無効時の権限ページ案内を修正**：モバイル・Safari `/approval` の方針レビューカードにおける長いリスクタグのはみ出しと英単語途中の改行を修正し、ペアリングコード桁数の誤表記、全 Muse トークン無効時の「権限」ページ案内、および開発隔離モードでの `/approval` ローカル公開バッジ表示を整合させました。
  - `core/remote_approval_assets/app.css`・`service.rs::exposure_info`・`remote-approval-panel.tsx`・`pages/roots.tsx` および 4 言語 `messages.ts` を更新しました。

## [v0.7.5] - 2026-12-27

### 新機能
- **スペース単位の連携ガバナンス、クリーン時自動検収、一括検収、および再起動耐性のある結果受領確認に対応**：タスクスペースごとに既定の実行ツール、受信確認方式、既定ワークスペース、検収方式（既定 / デスクトップ手動検収のみ / クリーン時に自動検収）、および「方針レビューを必須化」を個別に設定できるようになりました。「クリーン時に自動検収」は Git 証跡が完全かつドリフト・機密／範囲外パス・失敗チェック・不可逆な副作用がゼロの場合のみ自動で完了し、条件を 1 つでも満たさない場合は手動検収へ戻します。あわせてデスクトップ一括検収（高コントラストスクロール、クリーン項目のみ／全選択クイックバー、スキップ全件の ID・理由明細と自動分割送信に対応）と、再起動後も未読が消えない `pending-results`／冪等な `result-ack` を追加しました。既存ユーザーは「接続」画面から最新の接続案内を再コピーして Muse に送付してください。
  - `core/agent_tasks/{model,runtime,inspection}.rs`・`core/api.rs`・`core/mcp_server.rs`・`service.rs` に `SpacePolicy`・`EffectivePolicy`・`AcceptanceMode`（`user` / `muse` / `auto_when_clean`）・アトミック保存 `update_space_with_policy` を追加。5 層ルーティング優先順位（`routing_override > spec.target_worker > space_default_worker`（作成時スナップショット）`> global.auto_run_tool`（ディスパッチ時に動的読み取り）`> None`。未指定時は自動起動せず、受領専用ターゲットはグローバル CLI にフォールバックしません）を実装し、グローバル `auto_run_enabled` / `allowed_auto_tools` 許可リストを絶対に迂回しないよう制限しました。`evaluate_auto_accept_gate` で `git_available`・`evidence_complete == Some(true)`・クリーンベースライン（管理下独立コピーはメイン作業ツリーの `HEAD`・ブランチ参照・index/作業ツリー diff・ハンドル検証済みの許可範囲内未追跡ファイルを収集前後で安定性再検証し、既存の未変更下書きは誤遮断せず、上書き・戻し・新規汚れ・`HEAD`/ブランチ移動・汚れたサブモジュール・範囲外未追跡ファイル・不完全/不安定な収集時は fail-closed で手動検収へ戻し、原地／外部コピーの汚れは厳格遮断）・ゼロドリフト／機密／範囲外パス・未検証ゼロ・チェックリストの `Failed`/`Blocked` ゼロ・過去および今回の不可逆副作用ゼロを検証し、`TaskRecord.result_ack_required`・`result_acked_at` の永続化とトークン隔離された `GET /agent/v1/agent-tasks/pending-results`・冪等 `POST /agent/v1/agent-tasks/{task_id}/result-ack`（`<= v0.7.4` の完了済みタスクは洪泛させず `feed` と連携）、スナップショット検証付き `batch_accept_agent_tasks`、フロントエンドのスペース方針設定・一括検収（50 件単位の自動分割、クリーン交付のみ既定選択、全スキップ ID／理由一覧）および 4 言語 `agent-setup.ts` 案内を整備しました。
- **WorkBuddy・CodeBuddy・DeepSeek Harness（`dsh`）を受領専用（claim-only）の指定ツール対象に追加**（[#75](https://github.com/Aenvo/MuseLink/issues/75)）：`workbuddy`・`codebuddy`・`dsh`（`deepseek-harness` エイリアスおよび実 MCP クライアント名 `dsh-mcp-client` に対応）を管理対象外の外部 MCP 指定先として追加し、既存の定向ルーティング・誤受領防止・`connected_mcp_workers` 検出・スペース既定ツール・リモート承認コンソール表示・公式ブランドアイコン・デスクトップ専用引き継ぎプロンプトをそのまま利用できるようにしました（自動起動は行いません）。
  - `core/cli_runner.rs`・`core/mcp_server.rs`・`src/lib/cli-tools.ts`・`src/components/tasks/{brand-logos.tsx,task-meta.ts}`・`src/pages/tasks.tsx`・`core/remote_approval_assets/app.js` で `TargetWorker` を 11 種の標準 ID へ拡張し、`dsh-mcp-client` / `workbuddy-mcp-client` / `codebuddy-mcp-client` 厳格マッピングと DeepSeek 公式 SVG を追加、MCP `muselink_list_tasks` / `muselink_claim_task` スキーマおよびツール別引き継ぎ案内を更新しました。
- **完全自動承認（Tier 3）の単回上限を 72 時間へ慎重に拡大し公開範囲警告・メッシュ自己点検メモ・個別調整を追加**（[#74](https://github.com/Aenvo/MuseLink/issues/74)）：単一トークン排他、メモリ限定保持（再起動・更新・一時停止で即消去）、単調時計＋システム時刻の二重監視、完全監査を維持したまま、完全自動承認の単回上限を 24 時間から 72 時間（3 日間）へ引き上げました。完全自動承認の選択時はデスクトップ・リモート承認画面の双方で現在の公開範囲（Tailscale Funnel / Cloudflare 公開 / Tailnet 内のみ）を区別して明示し、24 時間超は待機と日数の再入力確認を必須化、リモート側ではデスクトップで独立 PIN が設定済みの場合のみ許可します。あわせて「接続」画面に折りたたみ式の Tailscale メッシュ共有・ポート確認メモ（案内のみ・OS 設定は変更しません）と、有効な各許可行の「調整」ボタンを追加しました。
  - `core/exec_runtime.rs`・`core/remote_approval_api.rs`・`service.rs`・`src/pages/roots.tsx`・`src/components/timed-grant-dialog.tsx`・`core/remote_approval_assets/app.js` で `MAX_TIMED_GRANT_FULL_SECS` を 72 時間へ拡張し、`requires_configured_pin`・リクエスト跨ぎの単一トークン排他・単一ロック `exposure_info()`・4 言語の公開範囲コールアウト・事前選択付き「調整」ボタンおよび回帰テストを追加しました。

### 改善
- **管理下 CLI 正常終了時の有界「確認中（`verifying`）」ハンドシェイクを追加**：管理下 CLI が終了コード 0 で終了した直後に MCP 経由の結果反映が進行中でも、最大 3 秒の「確認中」状態を挟むことで完了直前の「実行中断」誤表示やソフト拒否誤判定を防ぎ、確認中は誤中断を避けるため「実行を停止」ボタンを非表示にしました。
  - `core/cli_runner.rs`・`core/cli_model.rs`・`core/agent_tasks/runtime.rs` にロック外 `verify_zero_exit` ハンドシェイク、実行単位の `Execution.delivered` 帰属管理（再キュー後の別ラウンド誤帰属防止）、および `active.insert` 直後の `RunSlotGuard` RAII スロット保護を実装しました。

### 修正
- **Tailscale のインプレース更新や一時再起動後にトンネル監視が永久停止する不具合を修正**（[#76](https://github.com/Aenvo/MuseLink/issues/76)）：従来は Tailscale 更新中の一時的な未稼働や再接続が永続的な設定競合（`Health::Conflict`）と誤判定され、MuseLink を再起動するまで監視が再開しませんでした。一時障害と永続的な設定競合を明確に分離し、Tailscale 復帰後に自動で再確認・復旧するようにしました。
  - `tunnel.rs` の `verify_tailscale_https_ready` を `TailscaleHttpsReadyError::{Transient, ConfigurationConflict}` に分離し、ノード稼働かつオンライン状態で `CertDomains` が欠落している場合のみ `configuration_conflict = true` とするよう修正。CLI エラー・解析失敗・非 `Running` 状態・オフライン再接続中は `Health::Degraded` のまま指数バックオフで自動復旧し、`issue76_tailscale_transient_outage_does_not_freeze_conflict_and_recovers` 回帰テストを追加しました。
- **リモート承認コンソールの連携タスクエラーを 4 言語対応し、完全自動承認のエラーコードを分離**：`/approval` でタスク未検出・状態変化・削除中・アーカイブ済み・確認期限切れ・機能無効などの連携エラーをホストパス非露出のまま 4 言語で正しく案内し、「複数トークン同時選択」と「他トークンで完全自動承認が有効」を言語切替中も安定して区別できるようにしました。
  - `core/remote_approval_api.rs`・`core/exec_runtime.rs`・`core/remote_approval_assets/app.js` で静的許可リストの `task_approval_error` コードを統一し、`400 full_single_token_only` と `409 full_grant_conflict` を `Language::text` 4 言語集合による言語非依存判定へ分離、Safari 11.1+ 互換の 4 言語辞書および Rust / Playwright 回帰テストを追加しました。
- **ツール未指定タスクの遅延受領競合および MCP クライアントセッション／身元登録の境界不具合を修正**：対象ツール未指定の管理下 CLI タスクでプロセス終了後に古い `cli_run_id` で遅延受領して実行中のまま滞留する競合を解消し、Streamable HTTP MCP クライアントがハンドシェイク直後に自動送信する `GET /mcp`（405）で有効セッションが誤削除され能力一覧から消える不具合も修正しました。あわせて MCP の `checklist` / `verification_runs` 厳格検証、ツール別の 30 分信頼タイムスタンプ分離、および活動記録前の `worker_kind` 制御文字・ブランド競合チェックを強化しました。
  - `core/agent_tasks/{model,runtime}.rs` と `core/mcp_server.rs` で `claim_with_run` Phase 1 の `cli_run_id` 検証を無条件実行へ広げ Phase 1 紐付けを保持、`handle_mcp_get` から `remove_session_from_headers` の誤呼び出しを除去（明示終了は `DELETE /mcp` のみとし `WorkBuddy Connector`・`codebuddy-code` 等の実握手名も補完）、`ConnectedMcpClient` の有効期限管理を `TargetWorker` 別の `trusted_worker_seen_at` へ分離、活動記録前に `worker_kind_arg` と `infer_mcp_client_target_worker` で検証するよう改め、`muselink_submit_result` の構造化配列検証を厳格化しました。

## [v0.7.4] - 2026-12-25

### セキュリティ
- **トークンごとのタスク分離と削除・取り消し競合の防御を強化**：権限外のタスクに対する返信・キャンセル・依存先参照で、削除予約やコピー整理の有無を確認する前にトークン可視性を検証するよう改め、タスクの存在有無が漏れないようにしました。あわせて削除と再キュー・外部マージ同期・トークン失効の競合不整合を解消し、Git ファイル名が UTF-8 で無損失復元できない場合も安全側の保護分岐へ入るようにしています。
  - `core/agent_tasks/{runtime,collaboration}.rs` の全タスク操作および `submit_task` の `depends_on` 検証で `visible_for` を `st.deleting`・ワークツリー操作予約より前に統一配置し（非所有者には `NotFound` / 404、正当な所有者の競合には `Conflict` / 409 を返却）、`cancel_task` 等にも `st.deleting` と `TaskWorktreeOpGuard` を追加、ロック外の Git 実行後に状態ロック再取得時へ削除予約を再検証して失効補償フォールバックを強化しました。`git_ops.rs` では `-z` 出力のパスを UTF-8 として厳密検証し、0 commit の新規空 Git リポジトリにおける初回コミット証跡収集に対応、復元不能や Git サブコマンド失敗時は `collection_complete = false`・永続化 `evidence_complete = Some(false)` とマークして明示的な `drift_warnings` 手動確認警告を追加します。

### 新機能
- **連携タスクの実行ツール指定（定向ルーティング）、機能照会、および誤受領防止に対応**（[#70](https://github.com/Aenvo/MuseLink/issues/70)・[#71](https://github.com/Aenvo/MuseLink/issues/71)）：Muse は起票前に `GET /agent/v1/agent-tasks/capabilities` で自動実行許可ツールと接続中ローカル MCP クライアントを照会でき（抽象ツール ID のみ返却しローカルパスや設定は非公開）、起票時に `target_worker`（互換エイリアス `target_agent`）で Claude Code・Codex・Antigravity または Cursor・OMP・OpenCode・Windsurf・Cline 等の外部 MCP クライアントを指定できるようになりました。指定済みタスクは他ツールによる誤受領を防止し、ツールごとの自動実行設定と独立クールダウンに対応、デスクトップ詳細ヘッダーではワンクリックの再割り当て・元の指定への復元・承認期限カウントダウン・対象ツール別の引き継ぎ指示コピーを利用できます。既存ユーザーは「接続」画面から最新の接続案内を再コピーして Muse へ送付してください。
  - `core/agent_tasks/{model,runtime,handoff}.rs`・`core/api.rs`・`core/mcp_server.rs`・`core/cli_runner.rs`・`profile.rs`・`service.rs` に `TargetWorker`（管理下 CLI 3 種＋外部 MCP クライアント 5 種、`target_agent` エイリアス対応）、`GET /agent/v1/agent-tasks/capabilities`（`available_workers` とアクティブな `connected_mcp_workers` を返しパス情報は一切露出しない）、ツール単位の `allowed_auto_tools`（旧設定移行時に自動実行対象を暗黙拡大しない）、ツール別クールダウンと FIFO 自動ディスパッチ順序（引き継ぎ後の明示的なデスクトップ再割り当てで 1 回自動起動を再有効化し、高頻度通知を単一フライト結合）、接続識別と受領検証で統一した `worker_kind` エイリアス判定、`/capabilities` の 30 分アクティブ MCP ウィンドウ、`AgentTasksSnapshot.connected_mcp_workers` の共通スナップショット、デスクトップ `override_agent_task_worker`・復元・別ウィンドウ誤貼り付け防止案内およびリモート承認コンソール（`/approval`）の指定ツール表示を実装し、4 言語の `agent-setup.ts` を更新しました。
- **Codex Desktop 同梱 CLI の自動検出に対応**：Windows / macOS でグローバル `PATH` 上に独立版 `codex` CLI が入っていない場合でも、Codex Desktop デスクトップアプリに同梱された CLI を自動検出して「利用可能 · デスクトップ版」と表示し、カスタムパス未設定のままワンクリック／自動実行とモデル取得を利用できるようにしました。
  - `core/cli_adapters.rs`・`core/cli_runner.rs`・`service.rs` に `DetectedCliSource::DesktopApp` 自動検出を追加し、実行ファイル指紋とシンボリックリンク／リパース実体を検証したうえでプローブ実行前に `AccessRuntime` の動的書き込み保護へ登録（解決不能またはネットワーク共有上なら fail-closed で拒否）。UI では VS Code / Cursor プラグイン版 Claude Code と統一した出典バッジおよび詳細ツールチップを表示します。
- **スペイン語 README ドキュメントを追加**（[#72](https://github.com/Aenvo/MuseLink/pull/72) · [@iglm](https://github.com/iglm)）：コミュニティ貢献による完全なスペイン語版ドキュメント `README.es.md` を追加し、各言語 README 上部の言語切替バーへ `Español` リンクを追加しました。
  - `README.es.md` を追加し、`README.md`・`README.en.md`・`README.ja.md`・`README.ko.md` の上部ナビゲーションを更新。`scripts/generate-release-notes.ps1 -ValidateSync` を調整し、公式 4 言語（`zh-CN` / `en` / `ja` / `ko`）の厳格な `README`＋`CHANGELOG` ペア検証を維持したまま、コミュニティ提供の README 単体翻訳を受け入れられるようにしました。

### 改善
- **有界タイムアウト・プロセスツリー回収付き Git 実行基盤とロック外 I/O リファクタリング**：タスク関連の全 Git コマンドに厳格なタイムアウトと出力上限を適用し、タイムアウトやキャンセル時に子プロセスツリー全体を確実に回収するようにしました。あわせて CLI 検出プローブとデスクトップ設定保存を主要状態ロック外へ分離し、大規模リポジトリや低速ディスクでの引っかかりを軽減しています。
  - `core/agent_tasks/git_ops.rs`・`core/cli_runner.rs`・`clipboard.rs` に有界 `GitDeadline`・完全なプロセスツリー回収（Windows `ChildJob` / Unix のタイムアウトおよび正常終了時の `setsid`+`killpg` 回収・Linux クリップボード子プロセスのタイムアウト付き回収）・タイムアウト後副作用チェックを実装し、`core/cli_runner.rs` の `probe_all_tools` を `self.inner.lock()` 外へ分離、`service.rs` に直列保存用 `desktop_save_lock`（`cli_path_save_lock → desktop_save_lock → desktop` の固定ロック順）を追加するとともに、`v0.7.3` の `DesktopState` / `TaskRecord` / `TaskSpec::compute_hash()` 互換スナップショット回帰テストおよび `TaskEvent.status` の前方互換フォールバック逆シリアライズを整備しました。
- **モデル検索の短いプレフィックス完全一致優先と連携ワークベンチの操作性向上**：モデル検索で短いプレフィックスや完全なモデル ID を入力した際、完全一致候補を先頭へ昇格させて Enter ですぐ確定できるよう改善しました。あわせてモデル一覧・推論レベル表記の整理、タスク詳細ヘッダーと「⋯」メニューの階層整理、サイドバーのタスク空間クリック領域拡大、アーカイブ済み連携ダイアログの視認性調整を行っています。
  - `src/components/tasks/cli-model.tsx` で `ModelListPanel` の短いプレフィックス優先順位・キーボード／ホバー／Enter 同期・IME 変換中制御を修正し、モデル一覧をフラット化して保存済み既定を先頭表示（`既定 ✓`）、ツール指定済みタスクの起動ポップオーバーでは重複する上部ツール切替バーを非表示化、推論レベルの先頭枠を「既定」に統一しつつ全 9 段階の動的推論レベルを維持しました。`task-detail.tsx`・`task-sidebar.tsx`・`archived-collab-dialog.tsx`・`pages/tasks.tsx`・4 言語 `messages.ts` でルート行のブランドアイコン揃え、承認期限リアルタイムカウントダウン、「⋯」メニューの白字コピー操作 → 区切り線 → アーカイブ＋単一赤字削除階層、アーカイブダイアログの余白・ホバー調整を反映しました。

### 修正
- **引き継ぎ後の重複自動起動、サブディレクトリ初回コミットの証跡漏れ、およびアーカイブ長一覧のスクロール切れを修正**：引き受けを再開したタスクは手動実行・再割り当て・外部 Agent による受領を確実に待機し、明示的な再割り当て後も同一世代につき 1 回のみ自動起動するよう修正しました。空の Git リポジトリでサブディレクトリから初回コミットを行った場合もリポジトリ全体の相対パスと機密ファイル警告を漏れなく収集し、長いアーカイブ一覧も最終行までスクロールできます。
  - `core/agent_tasks/{model,runtime}.rs`・`core/cli_runner.rs`・`service.rs` で `auto_dispatch_eligible()` 検証を候補走査・作業コピー準備・昇格ガード・起動前アトミック保存まで貫通させ、自動引き継ぎ時の前回進捗プロンプト、`SeqCst` 単一フライト結合と起動前 RAII リセットガード、MCP `worker_kind` 制御文字の事前検証統一を実装しました。`git_ops.rs` で初回コミットに `ls-tree --full-tree`、既存ベースラインの `git diff` に `--no-relative`（`diff.relative=true` 設定への耐性）を追加し、既存リポジトリ喪失や 32 件超のコミット時に証跡不完全警告を付与します。`cli_runner.rs` の Unix 終了処理は `waitid(..., WNOHANG | WNOWAIT)` でリーダー回収前にプロセスグループを終了し、`archived-collab-dialog.tsx` のグループコンテナへ `shrink-0` を追加、4 言語の再開案内と 5 言語 README の Stars リンクも同期しました。
- **タスク確認／受領後の画面反映遅延・長時間スピナー・`task is not awaiting approval` 誤エラーを根本修正**（[#73](https://github.com/Aenvo/MuseLink/issues/73)）：通知と高速タスク一覧の熱経路から重複ディスク走査と低速 Git 呼び出しを分離し、承認操作の確定結果を即時反映して遅延応答による状態巻き戻しを遮断しました。連打や大量タスク時でも長時間読み込みにならず、アーカイブ済みタスクの古い通知による反復リフレッシュも解消しています。
  - `core/agent_tasks/{runtime,collaboration}.rs`・`service.rs` に純メモリ `list_tasks_for_notifications()`、アーカイブおよび容量計測を省く高速一覧取得、書き込み時失効付き 15 秒 `worktree_unmerged_cache`、単調増加の `AgentTasksSnapshot.change_seq`（過去終了タスクの補完読み込み時も全体 `change_seq` を進めて通知）と `"task is not awaiting approval"` の 4 言語ローカライズを追加。フロントエンド `pages/tasks.tsx`・`archived-collab-dialog.tsx` を `change_seq` 駆動の単一フライト結合リフレッシュ＋失敗時末尾再試行、`last_change_seq` による古い応答の上書き防止、単体／一括承認の共通処理中ロック、通知 `nonce` 単位の 1 回限定欠落補完、アーカイブ手動更新、明示更新時の外部マージ再検証、および未計測容量の `0 B` 誤表示抑止へ刷新しました。
- **ゴミ箱移動時の削除設定リセット、独立コピーのパッチ出力漏れ、および非 ASCII エイリアスのエンコード回帰を修正**（[#67](https://github.com/Aenvo/MuseLink/issues/67)）：タスクをゴミ箱へ移す際に独立コピー削除をオフにしても遅延した詳細応答で再チェックされないようにし、詳細取得失敗時は危険な確定を禁止して再試行可能にしました。あわせて detached HEAD を含む独立コピー整理時のパッチ出力漏れを防ぎ、非 ASCII ルートエイリアスの生読み取りエンコード回帰テストを追加しています。
  - `pages/tasks.tsx` でリクエスト連番とユーザー明示選択によりゴミ箱詳細の非同期取得を保護（失敗・null・古い応答では fail-closed で確定を無効化しキャンセルは常時有効）。`core/agent_tasks/{git_ops,runtime}.rs` で detached HEAD のパッチ出力、`cleaned=true` 永続化および未マージ変更保護を修正し、`core/api.rs` に非 ASCII ルートエイリアスと多バイトパスの `/agent/v1/read?raw=1` 回帰テストを追加しました。

## [v0.7.3] - 2026-12-23

### 新機能
- **ローカル CLI の実行モデル・推論レベル記録、既定管理、およびワンクリック切替ドロップダウンに対応**：「Agent に接続 → モデルを管理」で Claude Code・Codex・Antigravity ごとに既定モデルと推論レベルを保存でき、受注待ちタスク下部の枠線なしスイッチャーから直接ドロップダウンを開いて今回のツール・モデル・推論レベルを切り替えられるようになりました（Codex はローカルキャッシュ一覧とモデル別の対応推論レベルを自動表示、Claude はローカル設定と主要エイリアスを集約、Antigravity は `agy models` の表示ラベル付き一覧を必要に応じて取得）。起動時に各 CLI の実優先順位で設定／自己申告モデルと推論レベルをローカル台帳にのみ記録し（外部送信なし）、詳細ヘッダーにモデルと推論レベルを整理表示してクリック時にその場で詳細ポップオーバーを開き、未設定や旧データでは「不明」と明示します。
  - `core/cli_model.rs`・`DesktopState.agent_task_cli_efforts`・デスクトップ専用ラッパー `DesktopTask`（`cli_executions` 最大 32 件・`cli_interrupted`・`mcp_reported_model` を追加し、`AgentTaskStatusView`・`McpClaimPayload`・`TaskResult` へ一切露出しない設計とし、`TaskResult.self_reported_usage` の保存・読取時に数値指標のみ許可してモデル名・推論レベルを確実に除外）を実装。Claude（プロセス `ANTHROPIC_MODEL` > `~/.claude/settings.json` 未設定キーのみ補完するプラグイン許可 env > 各層 `settings*.json` の `env.ANTHROPIC_MODEL`/`model` > `ANTHROPIC_DEFAULT_MODEL`、`CLAUDE_CODE_EFFORT_LEVEL`/`effortLevel`・`--effort`）、Codex（Windows パス正規化付きの信頼済みプロジェクト最近 `.codex/config.toml` > 0.134+ 独立 `<profile>.config.toml` > `$CODEX_HOME/config.toml`、`$CODEX_HOME/models_cache.json` の候補・モデル別 `supported_reasoning_levels`・モデル切替時の非互換推論レベル自動クリア・`-c model_reasoning_effort=`・起動ヘッダー `reasoning effort` 抽出）、Antigravity（`settings.json` 非空 `model`/`effort` > Enterprise Gateway `models.defaultModelId`、実行パス単位でキャッシュする `agy models` の `id`/`label`・`--effort`）の解析と、Claude `--output-format json` `modelUsage`・Codex 起動ヘッダー／`model rerouted`・MCP `muselink_submit_result` の `self_reported_usage.model` 収集および `cli_run_id` 受領紐付けを整備し、フロントエンドへ `LaunchModelPopover`・その場表示の `TaskModelBar`・`ModelDefaults` を組み込みました。
- **Antigravity CLI（`agy`）のヘッドレス自動実行と専用ガバナンスに対応**（[#66](https://github.com/Aenvo/MuseLink/issues/66) · [@LeafBanks](https://github.com/LeafBanks) 提案）：「Agent に接続」画面で Antigravity（`agy`）を既定の実行ツールに設定したり、タスク詳細から「今すぐ実行」で自動起動したりできるようになりました。ワンクリックの `agy mcp add` 登録コマンドと初回ログイン案内も備え、実行はローカル CLI 側のアカウントと利用枠を使用しつつ、MuseLink がタスク承認・独立コピー隔離・タイムアウト回収・Git 証跡検収を担います。
  - `core/cli_adapters.rs` と `core/cli_runner.rs` に `LocalCliTool::Antigravity` を追加。Windows の `%LOCALAPPDATA%\agy\bin` や Unix の `~/.local/bin` からの自動検出、OAuth ブラウザ起動を誘発しないオフライン `agy --version` 読み取り専用プローブ、`stdin` パイプ経由の引き継ぎ指示、`--mode=accept-edits`・セッション限定の `--settings {"permissions":{"allow":["mcp(muselink/*)"]}}`（ユーザー設定を書き換えず `--dangerously-skip-permissions` も既定無効）・明示的 `--print-timeout` を実装し、`post_exit_check` で未受領および受領済み滞留時のヘッドレス権限ソフト拒否（終了コード `0`）と未ログイン状態を正確に検知します。
- **VS Code / Cursor プラグイン版 Claude Code の自動検出と許可リスト環境変数の安全な引き継ぎ**：スタンドアロン CLI ではなく VS Code・VS Code Insiders・Cursor の拡張機能として Claude Code を利用している環境（DeepSeek 等の独自エンドポイント構成を含む）でも、同梱の `native-binary` を自動検出してプラグイン元を表示し、`~/.claude/settings.json` に未設定の許可済み環境変数と選択モデルのみ起動時にメモリ経由で引き継ぎます（ディスクやログへの保存は一切なし）。
  - `core/cli_adapters.rs`・`core/cli_runner.rs`・`service.rs` に `DetectedCliSource::EditorPlugin`（VS Code / VS Code Insiders / Cursor を横断し設定有無・セマンティックバージョン・更新日時で最適な `resources/native-binary/claude(.exe)` を選定し `AccessRuntime` の動的書き込み保護へ登録）、ゼロ依存 JSONC パーサー（配列／オブジェクト両形式の `claudeCode.environmentVariables` と `default`/`auto` 除外後の `claudeCode.selectedModel` に対応）、厳格な許可リスト（`ANTHROPIC_*`・`CLAUDE_*`・`HTTP_PROXY`・`HTTPS_PROXY`・`NO_PROXY` のみ許可し `PATH`/`NODE_OPTIONS`/`LD_PRELOAD`/`DYLD_*` を遮断、`~/.claude/settings.json` 既存キーは上書きしない）、および `protect_secret`・`output_tail` マスキングを追加。あわせて `agy` の `--settings` にユーザー既存の `permissions` をメモリ統合し、ソフト拒否／未ログイン検知を `stderr` 限定化・自動起動クールダウン化するとともに、CLI 検出を `snapshot()` 熱経路から起動時バックグラウンド事前検出へ分離しました。

### 改善
- **制御付きコマンド実行のタイムアウト上限を 20 分へ引き上げ、アプリ全体のツールチップを統一**（[#70](https://github.com/Aenvo/MuseLink/issues/70)）：`/agent/v1/exec` の `timeout_sec` 上限を 300 秒から 1200 秒へ拡大し（既定は 60 秒のまま）、Muse 接続ガイドのポーリング上限も同期して、時間のかかるビルドやテストが 5 分で中断されにくくしました。あわせてアプリ全体のツールチップを黒背景・白文字・薄い白枠の統一コンポーネントへ刷新し（ネイティブ `title` を一括置換、「タスク指示をコピー」の説明追加、「カスタムパス」で自動検出パスをプレースホルダー表示）、操作性を整理しました。
  - `core/exec_policy.rs` の `MAX_TIMEOUT_SEC` を `1200` に更新して単体テストを追加し、`src/lib/agent-setup.ts` の 4 言語案内で `timeout_sec` 上限と `running` 連続ポーリング上限（`64` 回）を同期。`src/index.css` と `src/components/ui/tooltip.tsx` にセマンティックトークンと `AppTooltip`（`disableHoverableContent`・`pointer-events-none`）を追加し、`local-mcp-card.tsx`・`task-detail.tsx`・`cli-model.tsx` および各画面のツールチップを統一しました。
- **管理下 CLI のハードタイムアウト回収、緊急無効化連動、およびマルチ CLI 表示を整理**：すべての管理下ローカル CLI 実行に受領前タイムアウト（180 秒）とタスク上限連動の総実行ハードタイムアウトを導入し、タイムアウト・手動停止・キャンセル・トークン緊急無効化時にプロセスツリー全体を確実に回収するようにしました。あわせてフロントエンドの 2 択ハードコードを `cliToolMeta` へ集約しています。
  - `core/cli_runner.rs::run_managed_cli` に独立した `tokio::select!` タイムアウト分岐を追加し、`service.rs` へトークン緊急無効化によるプロセスツリー停止および受領済み `agy` ソフト拒否（終了コード `0`）の結合テストを拡充。`src/lib/cli-tools.ts` を新設し、`local-mcp-card.tsx`・`task-detail.tsx`・`tasks.tsx`・`lib.rs::pick_executable` と 4 言語 UI 文言を同期しました。
- **ファイルアクセス範囲の可視性向上と遠隔承認フローの表記統一**：「接続」画面のトークン一覧で実際の全体範囲（フォルダー数またはディスク全体）をそのまま表示し、初回セットアップでディスク全体アクセスを保存する際の確認ダイアログと実行ログ記録を追加しました。あわせて遠隔承認コンソールとデスクトップの「権限」「Agent に接続」画面でコマンド自動実行と連携タスク承認の境界を明確化し、未設定時はタスク確認設定からワンクリックで遠隔承認画面へ移動できるようにしています。
  - `agent-connection.tsx` で全体範囲トークンの表記を実フォルダー数または `ディスク全体` に置き換え、`file-access-panel.tsx` に初回ディスク全体保存時の `confirm` 確認、`service.rs::save_file_access_edit` に範囲変更ログ記録（ディスク全体化・拡張時は `warn`）を追加。`remote_approval_assets/app.js`・`roots.tsx`・`local-mcp-card.tsx`・`App.tsx`・4 言語 `messages.ts` の表記を統一しました。
- **ファイルアクセス 403 拒否時の PC 側内部診断ログを追加**（[#67](https://github.com/Aenvo/MuseLink/issues/67) の調査支援）：外部への HTTP レスポンスは従来どおり統一の `403 "file access denied"` を維持しつつ（パス存在推測を防止）、PC ローカルのログに拒否理由コード・クエリ文字列の有無・安全に切り詰めた `root`/`path` 概要を記録し、セッション間差異やエンコード起因の 403 を即座に特定できるようにしました。
  - `core/api.rs::resolve_file_request` に `log_file_access_denied` を組み込み、ローカル専用の `RuntimeLogCategory::Internal` チャンネルへ `endpoint`・`op`・`reason`（`unknown_root` / `not_authorized` / `protected_path` / `reparse_point` / `legacy_policy`）・`has_query`・`token_id` および切り詰め済み `root`/`path` を記録（`/agent/v1/logs` には非公開）し、回帰単体テストを追加しました。
- **デスクトップ通知を全面強化：全連携ライフサイクル通知、送信元別ブランドアイコン、クリック直達に対応**：更新や承認待ちに加え、ウィンドウがバックグラウンドまたは最小化状態のとき、実行プラン承認待ち・エージェントの質問・検収待ち完了・一時停止／失敗／タイムアウト・Muse からの逆引き継ぎ結果到着でもシステム通知を送信します。Windows / Linux では送信元に応じた透過ブランドアイコン（更新は MuseLink、Muse 発は Muse、ローカル Agent 発は Claude / Codex / Antigravity / Cursor 等。単色ロゴは Windows のライトテーマ時に自動反転）を左側に表示し、クリックで対象タスクへ直接移動でき、「設定」に連携通知のオン／オフ切替も追加しました。
  - `src-tauri/icons/notifications/` に 128×128 透過 PNG（単色ロゴのダーク／ライト反転版を含む）を同梱し、`src-tauri/src/notifications.rs` で `SystemUsesLightTheme` 判定付きの `appLogoOverride`・本番／開発別の HKCU AUMID 登録・`on_activated` コールバック付き WinRT Toast を実装。状態遷移時のみ重複なく通知する `TaskNotificationTracker` と前面フォーカス時サイレント制御を追加し、`profile.rs`・`service.rs`・`lib.rs`・`updater.rs`・`App.tsx`（コールドスタート向け `take_pending_task_focus` 補完含む）・`settings.tsx`・`use-bridge.ts`・4 言語 `messages.ts` と単体テストを整備しました。

### 修正
- **管理下 CLI の途中終了を検知する「実行中断」状態と安全な再開フローを追加し、モデル比較とサイドバー表示崩れを修正**：管理下ローカル CLI がタスクを受領したまま結果を提出せずに終了した場合、一覧・キャンバス・詳細で「実行中」のまま滞留せず「実行中断」と表示され、変更を保持したまま確認後に引き受けを再開できるようになりました。あわせて Antigravity のヘッドレス実行で内蔵ファイルツール優先の案内を整え、Claude 末尾 `[1M]`/`[1m]` の誤警告と長いモデル名によるサイドバー「マージ待ち」折り返しを解消しました。
  - `core/cli_model.rs::interrupted`・`core/agent_tasks/model.rs::needs_local_attention`・`task-meta.ts::taskStatusMeta`・`task-detail.tsx`・`pages/tasks.tsx` に `cli_run_id`・現在 `worker_id`・`handoff_count` ベースのローカル中断判定と再開確認を追加（終了確認済み前任プロセスの不要な外部停止案内を抑止）。`cli_runner.rs` で Claude 異常／超過 JSON の診断 `output_tail` 消失とプロセス `ANTHROPIC_MODEL` のプラグイン上書きを修正し、`cli-model.tsx` で Claude 末尾 `[1M]`/`[1m]` のみ等価正規化、サイドバーのマージ待ちラベルへ `shrink-0 whitespace-nowrap` を適用しました。
- **管理下 CLI が独立コピー作成前に主リポジトリで起動していた隔離漏れを修正し、主リポジトリへの意図しない書き込み検知と UI 表示崩れを解消**：Claude Code・Codex・Antigravity を起動する前にタスク専用の独立 Git Worktree を事前作成するよう改め、自動編集やサンドボックスの書き込み境界が主リポジトリではなく独立コピーへ直接適用されるようにしました。あわせて Claude のワンクリック MCP 登録コマンドを `--scope user` に更新し、独立コピー外で主リポジトリが変更された場合の納品時ドリフト警告を追加するとともに、英語／韓国語の実行権限ドロップダウン文字切れおよび右下トーストによる固定アクションボタンの重なりを修正しました。
  - `core/agent_tasks/{model,git_ops,runtime}.rs`・`core/cli_runner.rs`・`core/cli_adapters.rs`・`service.rs` に `prepare_managed_worktree_for_cli`（起動前のべき等 Worktree 作成・`claim_task` でのシームレス再利用・未受領キャンセル時の空コピー回収・`check_auto_dispatch_eligible` 事前判定付き非同期自動起動、有効な Git リポジトリで Worktree 作成に失敗した場合は fail-closed 拒否し非 Git または空リポジトリ時のみインプレースへフォールバック）、`GitBaseline::source_preexisting_dirty_files` と `check_managed_source_repo_drift`（`ManagedWorktree` 納品時に主リポジトリへの意図しない変更を `git_evidence.drift_warnings` へ報告）、および Claude 未受領時の `--scope user` 案内を追加。フロントエンドは `local-mcp-card.tsx`（`claude mcp add --scope user` と実行権限セレクト幅拡大）・`messages.ts`（英語／韓国語ラベル調整）・`App.tsx` の `<Toaster>` 下部オフセットを更新しました。

## [v0.7.2] - 2026-12-22

### 新機能
- **逆引き継ぎの送信を承認したら Muse への一言をコピーできるように**（[#64](https://github.com/Aenvo/MuseLink/pull/64) · [@sukesan666](https://github.com/sukesan666)）：Muse は会話で声をかけられたときか待ち受け中にしか処理しないため、送信を承認すると、デスクトップのタスク詳細とリモート承認コンソールに、短いタスク番号・`task_id`・本文の読み方と結果の返し方を書いた一言が出るようになりました。コピーして Muse との会話に貼り付けるだけで伝わります。
  - デスクトップは `awaiting_muse_ack` の案内の下に「Muse への一言をコピー」ボタンを追加（`task-meta.ts` の `buildMuseHandoffNotice`）。リモート承認コンソールの `/approval/api/state` に `awaiting_muse_handoffs`（送信を承認済みで Muse の受領待ち、かつタスク／スペースともアーカイブされていない逆引き継ぎ、`short_code` と `token_id` 付き・最新最大 32 件）を追加し、コンソールは宛先 Muse ラベル付きのコピー・閉じる対応カードを表示します。どこで承認してもカードが出て、同じペアリング端末・`run_id` セッション内では再読み込み後も閉じた状態を維持し、Muse が受領すると自動で消えて記録を整理し、ログアウトや `run_id` 切替時に閉じた状態もリセットされます。MuseDisplay などのペアリング済みクライアントも同じ一覧を読めます。文面は画面の言語（中・英・日・韓）に合わせ、トークンやドメインは含みません。
  - `/approval/api/state` には `recent_muse_results` も追加しました。直近 24 時間に Muse が結果を返した、タスク／スペースともアーカイブされていない逆引き継ぎ（`task_id`、`short_code`、`token_id`、題名、`completed` / `failed`、UTF-8 境界を守って 600 バイトまでに切った要約、返した時刻、最新最大 30 件を昇順返却）を返し、MuseDisplay などのペアリング済みクライアントが正確に振り分けて結果到着を知らせられます。結果の全文はこれまでどおりタスク詳細で読めます。
- **2 カラム構成の変更履歴ダイアログと段階的スクロール読み込み**：アプリ内の「変更履歴」を月別グループ分けされた左側のバージョン一覧と、枠線なしのセマンティック分類バッジ（セキュリティ / 追加 / 改善 / 修正 / リリース）・縦タイムライン表示へ刷新しました。初期表示の段階的レンダリングと最下部到達時の自動追加、過去バージョン選択時の自動展開ジャンプおよびスクロール連動ハイライトに対応し、バージョンごとの「詳細を表示 / 詳細を折りたたむ」（2 段目の技術詳細も縦線上に整列）を維持しています。更新がある場合は緑の「最新バージョン」バッジ、クリックまたはスクロールで消える側欄ドット、右下の「今すぐ更新」ボタンを表示し、最新状態では不要なフッターを非表示にします。
  - `src/index.css` に紫色の改善バッジ用セマンティックトークン（`--status-improve`・`--improve-surface`・`--improve-foreground`）と視認性を高めたスクロールバートークン（`--scrollbar-thumb-strong`・`--scrollbar-thumb-strong-hover`）を追加し、`src/components/changelog-dialog.tsx` で `IntersectionObserver`＋スクロールしきい値フォールバックによる段階的描画、`localStorage` による未読ドット消去の永続化、狭幅時のバージョン選択ドロップダウン、単一バージョン `mode="release"` のコンパクト表示を実装して `src/lib/messages.ts` の 4 言語文言を同期しました。
- **構造化引き継ぎメモ・反復引き継ぎ上限ガードと連携画面の操作性改善**：連携タスクで検証済みの無効な方針、リポジトリ外の操作記録、未検証項目、次の手順を残せるようになり、複数回の Agent 引き継ぎを経ても過去の記録が上書きされなくなりました。引き継ぎ回数が上限に達すると自動で一時停止してデスクトップからの手動確認のみ再開でき（直前の引き継ぎ内容と手動メモの双方を保持）、短いタスク番号（`#1`）、古い切り替えダイアログの競合検知、幅変更できるタスクスペース欄、空のデフォルトスペース末尾配置、鮮明なベクタードット背景とカーソル基準ズームも整備しました。
  - `core/agent_tasks/{model,store,collaboration,runtime,handoff}.rs` でタスク単位の有界累積記録（`failed_attempts` 上限 10 件・重複統合および超過省略カウント `failed_attempts_dropped`、`side_effects` 上限 12 件・大文字小文字を区別した対象重複判定と `reversible == false` 優先保持・省略件数警告、`handoff_count` / `max_handoffs` 既定 4 回で `EscalatedToUser` へ移行し `desktop:local` のみ再開可・手戻り上限を変更しない）と最新スナップショット `PreviousAttempt`（`user_note`・`next_step`・`unverified`・`pointers`・`head_commit`・`auto_drafted`、再開時は Git 証跡を一括同期し手動メモを独立保持）を分離し、単調増加の短いタスクコードを `short-code-seq.json` に原子永続化（API・MCP・UI 全体で `#N` に統一し旧 `T-N` 解析互換、`u64::MAX` 重複防止）しました。
  - 既存の `muselink_release_task` と `muselink_submit_result` MCP ツールへ任意フィールドを追加（ツール総数は増やさず配列上限・制御文字除去後の非空・200 文字識別子上限を事前検証し、不正時は状態を変更せず明示エラーを返却）し、`claim_task` の `boundary_notice` へ報告前の Git 実態確認と省略警告を追加。`requeue_agent_task` に `expected_change_seq` 検証と検証後 CLI 停止順を導入し、`task-detail.tsx`・`task-sidebar.tsx`・`task-canvas.tsx`・`task-meta.ts`・`pages/tasks.tsx`・`index.css`・`i18n.tsx` および 4 言語 UI に既定折りたたみの「引き継ぎメモ」（自己申告明示と不可逆操作のみの警告）、切り替えダイアログの最新状態同期、ツール名付きの外部ウィンドウ停止案内、`#4D4D52` リサイズ境界線、16px SVG ベクタードット背景と基準点ズームを反映済みです。

### 改善
- **連携タスク詳細ヘッダーの表示整理と確認質問の誤操作防止**：タスク詳細（一覧ビューおよびキャンバスドロワー）で短いタスク番号（`#5` など）をタイトル先頭へインライン配置してサイドバー・キャンバスカードと統一し、サブタイトル末尾に常時表示していた「自己申告・未検証」を外してツールチップと API メタデータへ集約しました。あわせて Agent からの確認質問の選択肢を「単一選択ハイライト＋送信を確定」の 2 段階操作に変更し、ワンクリック誤送信を防ぎつつ下部入力欄からの自由返信も案内します。
  - `src/components/tasks/task-detail.tsx` で一覧 `<h2>` とドロワー `<h3>` の先頭コード表記・長文折り返しを整え、`src/lib/messages.ts` の不要文言整理と 4 言語 `README*.md` の境界説明を同期。確認選択肢を `role="radiogroup"` / `role="radio"` の選択フローへ改め、再クリック・`Esc` 解除、タスク／状態／未回答一覧変化時の自動リセット、下部入力開始時の選択解除、送信失敗時の選択保持に対応しました。

### 修正
- **トークン取り消し／無効化時の書き込み競合によるアクティブタスク残留と、アーカイブ済み／無効化済みタスクの誤承認を修正**：トークンの取り消し・無効化・連携権限回収時にタスクファイルが一時的にロックされていても、キャンセル保存失敗を黙殺せず、影響を受けない他タスクを個別キャンセルしたうえで、ロック解除後の再試行・権限再有効化前チェック・サービス再起動時に残留アクティブタスクを自動補償キャンセルします（返却済みの履歴結果は保持）。あわせてアーカイブ済みタスク／スペースおよび連携機能オフ時の承認操作を拒否します。
  - `core/agent_tokens.rs`・`core/access_runtime.rs`・`core/agent_tasks/model.rs` に永続ローテーション世代 `rotation_epoch` / `token_rotation_epoch` と `token_task_revocation_reason_for_task` を追加し（ローテーション時にトークン保存と一体で原子永続化するため、タスクメタデータと台帳が同時にロックされた後の再起動でも旧世代タスクだけを確実に補償キャンセルし新タスクを保護）、`core/agent_tasks/{store,runtime}.rs` に永続補償台帳 `pending-revocations.json`（同期・追記・整理・再有効化前のたびにディスク形式を再検証し、不在・一時読取不可・破損を厳格区別、起動時・実行中どちらの破損でも元ファイルとメモリ未保存項目を保持して回復を遮断し整理保存失敗も明示返却）、単体タスク厳格再読込 `load_single_task`、およびディスク走査 `list_disk_task_ids`（起動時の読込漏れタスクを検出・補償）を導入しました。`revoke_token_tasks` / `revoke_rotated_token_tasks` / `revoke_all_tasks` を `Result<usize, TaskError>` 返却へ改め、一括保存失敗時は依存伝播を切り離した個別フォールバック（ロックされた子孫が書き込み可能な祖先を巻き戻さない）と、全体／トークン単位のべき等整合 `reconcile_revoked_tokens` / `reconcile_revoked_token` および終了前同期 `flush_pending_revocations` を実装しました。`service.rs` の起動時整合・終了／更新前フラッシュ・再試行補償・対象トークン単位の再有効化前ガード・安全後処理・警告ログ統合、および `collect_pending_approvals` / `decide_approval` のアーカイブ・無効化承認遮断と Windows ファイルロック回帰テストも整備済みです。
- **タスク永続化のロールバック、インプレース引き継ぎの差分ベースライン、アーカイブ済みスペースと稼働上限の一貫性を強化**：タスクメタデータの書き込み失敗時にメモリ状態とイベント連番がずれる問題を解消し、インプレース実行で複数 Agent が同一ファイルを編集して引き継いでも最終レビューの差分一覧から漏れないようにしました。あわせてアーカイブ済みスペースの可視性とアクティブタスク上限を、起票・アーカイブ・復元・上限再開・自動起動全体で統一しています。
  - `core/agent_tasks/{runtime,store}.rs` の `flush` に確定スナップショット（`committed_*`）と逆順補償ログによる全件ロールバックを導入し、複数タスクの `meta.json`・`events.jsonl`・`spaces.json`・`idempotency-index.json` のいずれかが失敗した場合にディスクとメモリを完全復元（watch 通知とコールバックはロック解放後へ移動し、起動復元時も `events.jsonl` 最大連番と整合）。`claim_task` と `git_ops.rs::resolve_handoff_baseline` でインプレース／同一ディレクトリ外部ワークツリーの引き継ぎ時に初期 Git ベースラインを引き継ぎ（履歴書き換え後も初期の既存差分除外を保持）、`collect_git_evidence` で `rev-parse HEAD` や `git log` 失敗時にも不完全フラグを立てるようにしました。
  - `RuntimeState::is_effectively_archived` と `ensure_active_capacity_for` を共通化し、アーカイブ済みスペースへの明示起票を拒否するとともに自動起動候補・トレイ件数から除外。待機タスクやスペースのアーカイブ時に稼働枠を解放し、エスカレーション再開や復元時にも `max_active_tasks` / `max_inbox_handoffs` を一貫適用しました。

## [v0.7.1] - 2026-12-18

### セキュリティ修正
- **トークンの連携タスク権限をオフにしても一部タスク API を呼び出せた認可漏れを修正**：フォルダーの読み書き権限を残したまま特定トークンの「連携タスク」権限を明示的にオフにした場合でも、タスク起票・状態取得・結果取得・引き継ぎファイル読取・返信・キャンセルの全エンドポイントを一貫して拒否するよう修正しました。連携タスク権限のみを取り消した際にも該当トークンの進行中タスクを即時キャンセルし、ロングポーリング復帰前に権限を再検証します。
  - `core/api.rs` に `ApiState::agent_tasks_for` を追加して全 9 個の `/agent/v1/agent-tasks*` エンドポイントへ統一適用し、`agent_task_status` の待機復帰後に `access_guard` 下でトークンと `available_for` を再検証（失効時はキャッシュ内容を返さず 401 を返却）。`core/agent_tasks/runtime.rs` の `available_for` をネットワークエイリアス判定へ揃え `submit_task` に多層チェックを追加、`service.rs::update_agent_token` で `scopes.agent_tasks` 単独無効化時にも `revoke_token_tasks` を実行するよう修正しました。

### 追加・改善
- **ローカル CLI 実行ツールのカスタム実行ファイルパス指定に対応**（[#61](https://github.com/Aenvo/MuseLink/issues/61) · [@AiLee77](https://github.com/AiLee77) 提案）：「Agent 接続」ページの自動実行エリアに「カスタムパス」パネルを追加し、ポータブル版 Codex（Codex Desktop ポータブル版の `resources\codex.exe` 等）や `PATH` 外に配置された Claude Code / Codex CLI を直接選択・検証して利用できるようになりました。いつでもワンクリックで自動検出へ戻せます。
  - `profile.rs` に `DesktopState.agent_task_cli_paths`（デスクトップ設定専用で `/agent/v1`・`/approval` からは変更不可）を追加。`cli_runner.rs` に静的パス検証（絶対パス必須、ネットワーク共有パスおよび非実行ファイルを拒否）と 4 秒上限のウィンドウ非表示・読み取り専用プローブ（`codex exec --help` / `claude --version`、Windows `ChildJob` / Unix `setsid`+`killpg` 回収）を実装し、デスクトップ GUI ランチャーの誤選択や応答停止を防止するとともに、カスタムパス無効時は `PATH` へ暗黙フォールバックせず明示エラーを通知します。
  - `access_runtime.rs` の動的書き込み保護を外部検索用とカスタム CLI 用に分離しつつ `service.rs` の保存処理を直列化し、元パス・Windows 長パス表記・シンボリックリンクの実体先をすべて保護対象へ自動登録（実体解決不可やネットワーク共有先は fail-closed 拒否）。Windows バッチ起動は `cmd.exe /D /S /C` の正規クォートとメタ文字遮断へ刷新し、空白含むパスと引用符付き引数を安全に透過させました。`pick_executable` のツール別タイトル・Windows フィルター・4 言語文言も整備済みです。
- **macOS マウント済みネットワークボリュームの選択 UI・状態表示・WebDAV 書き込みと隔離に対応**：macOS でマウントされた SMB / NFS / AFP / WebDAV 等のリモートボリュームを「権限」画面から選択し、マウント状態と Finder 再接続案内を確認できるようになりました。書き込み可能な WebDAV 共有での新規作成・上書きに対応しつつ、コマンド実行の既定禁止・常駐スキャン抑止・アンマウントや同名ローカルディレクトリ出現時の許可保持と隔離を徹底しています。
  - `core/access.rs` に macOS 向け `libc::statfs` の境界付き `f_fstypename` と `MNT_LOCAL` 判定を実装（APFS・HFS+・ExFAT やローカル FUSE ボリュームはローカル維持、アンマウント時も `/Volumes` へフォールバックしない）。`core/access_runtime.rs` で `network_roots` と `folder_network_aliases` のネットワーク出自を永続保持（アンマウント先に同名ローカルディレクトリが現れても再起動や他フォルダー保存で許可を失わず、読取・書込・検索・逆引き継ぎ・`exec` を fail-closed 拒否し、再マウントで自動復帰）、ロック内判定は非ブロッキングの `getfsstat(MNT_NOWAIT)` 最深マウント照合へ統一して応答停止を防止しました。
  - `core/handle/unix.rs` で macOS WebDAV のアトミック書き込みを修正（`fstatfs` で WebDAV を確認し `F_FULLFSYNC` が `ENOTTY` を返した場合のみ同 fd で `fsync` し、書込ロック解除後に検証済み親ディレクトリから `O_NOFOLLOW` で開き直し同一性を再検証してから `renameat`）。`lib.rs` と `network-folders.tsx` に `list_network_mounts`・`open_network_finder`・共有選択ダイアログを追加しました。
- **手動でマージ競合を解消した後の管理 Worktree 状態自動同期を修正**：管理下の Git Worktree マージで競合が発生し、ターミナル側で手動解消・コミットした場合に、MuseLink がタスクブランチの対象ブランチ取り込み済みを自動検出して一覧と詳細の双方へ同期するよう改善し、アーカイブや削除時に未マージと誤判定されないようにしました。あわせて能動マージ前にも主リポジトリが対象ブランチ上であることを検証します。
  - `ManagedWorktreeState` に `target_branch` を記録し、`core/agent_tasks/git_ops.rs` の `is_worktree_branch_merged` と `merge_managed_worktree_with_title` で `MERGE_HEAD`・`REBASE_HEAD`・`CHERRY_PICK_HEAD`・`REVERT_HEAD`・`rebase-merge`・`rebase-apply` 進行中（単一 `--git-dir` 取得＋ローカル存在確認）および detached HEAD を遮断、能動マージ前に現在ブランチと `target_branch` の一致とマージ後の祖先関係を検証。一覧／詳細での同期結果再利用と自動起動の軽量キュー抽出で不要な Git 起動を削減し、`pages/tasks.tsx` の選択同期へ組み込みました。
- **エントリ自己チェック接続失敗（`stage=connect`）時のループバック切り分けヒントを補強**（[#39](https://github.com/Aenvo/MuseLink/issues/39)）：接続段階で失敗した際に、まず `ping 127.0.0.1` でローカルループバックを確認するよう案内し、Windows 環境では管理者権限で Windows ファイアウォールをオフ→オンにして WFP フィルターテーブルを再構築する対処手順もあわせて表示します。
  - `lib.rs` に `stage_connect_error_message` を切り出し、4 言語メッセージとユニットテストを追加しました。
- **ローカル Agent ブランドアイコン拡充・24px 枠なし表示とクライアント識別精度の向上**：「Agent 接続」および連携タスク画面に CodeBuddy・WorkBuddy・CommandCode・Hermes・Ollama・OMP・Pi・Qwen・ZCode・Zhipu・Anthropic の 11 ブランドアイコンを追加し、接続済み一覧のアイコンを 24px の枠なし表示へ拡大（サイドバーも枠・背景色を撤去）して識別精度とダークテーマ視認性を高めました。
  - `core/mcp_server.rs` で汎用 SDK 名の場合に `clientInfo.title` へフォールバックするよう対応し、`User-Agent` のトークン識別表を拡張。フロントエンドとバックエンド双方でクライアント／IDE 名を下位モデル提供元名より優先しつつトークン境界一致へ統一（`copilot` や `api` が `pi`、`ZCode GLM` が `zhipu` に誤一致するのを防止）し、`antigravity.svg`・`hermes.svg` を含む複雑な多色 SVG を静的アセット化して ID 競合とフィルター再合成負荷を解消しました。
- **ローカル CLI 自動実行の互換性強化とスナップショット性能最適化**：Claude Code・Codex のヘッドレス権限互換、未受領終了の検知、原子的な同時実行上限と終了タスク連動回収を強化しつつ、状態ポーリング時の重複ディスク走査とロック内システムコールを解消しました。
  - `core/cli_runner.rs`・`service.rs`・`local-mcp-card.tsx` で Claude `WorkspaceAuto` に `--allowedTools mcp__muselink__*`、Codex `WorkspaceAuto` および既定設定スニペットに `-c approval_policy=never` と `muselink` 限定の `default_tools_approval_mode = "approve"` を付与。終了コード `0` 後も受領状態を再検証（未受領なら失敗扱いで承認・設定ガイドを表示）し、`NO_COLOR=1`/`FORCE_COLOR=0`・ANSI 除去・`stdin` キャンセル対応・パイプ読取タイムアウトを追加、自動起動の同時上限（`MAX_CONCURRENT_AUTO_RUNS = 2`）を単一クリティカルセクションで原子的に保証し一時失敗時は上限付きで再試行します。
  - `core/agent_tasks/runtime.rs` で `archived_bytes` を 60 秒キャッシュして毎回のスナップショットでの再帰走査を排除し、`core/access_runtime.rs` で `network_root_aliases` を事前キャッシュしてロック内での macOS `statfs` 呼び出しを除去、`service.rs` の SCM 確認・ログ容量計算にも世代番号付き 15 秒キャッシュ（ログ消去時は即時失効し並行旧結果の書き戻しを防止）を導入しました。
- **逆引き継ぎの結果を Muse がローカル Agent に返せるように**（[#63](https://github.com/Aenvo/MuseLink/pull/63) · [@sukesan666](https://github.com/sukesan666)）：ローカル Agent から届いた逆引き継ぎを終えたら（または完了できなかったら）、Muse が同じタスクに結果の要約を返せます。ローカル Agent は結果を待つことができ、デスクトップのタスク詳細にも表示されます。
  - `POST /agent/v1/agent-tasks/{task_id}/muse-result` を追加（`{"summary","outcome":"completed"|"failed"}`。要約は最大 16 KiB、提出は 1 回のみ、同じ内容の再送は冪等、未受領なら受領も同時に実施）。結果は `muse_result` として状態・詳細・MCP の `muselink_get_task` / `muselink_poll_reply` に現れ、`muselink_poll_reply` は受領後も結果が届くまで待機します。タスクの状態（`muse_acked`）と依存関係の判定、トークンの公開範囲は変更なし。四言語の Muse 接続案内と MCP ツール説明も更新。Muse の対応待ちの逆引き継ぎには、一覧と状態に次に呼ぶ API を示す `respond_hint` を付け、接続案内が古い Muse でも従えるようにしました。

### 改善・修正
- **逆引き継ぎの本文を Muse がタスク一覧から直接読めるように**（[#62](https://github.com/Aenvo/MuseLink/pull/62) · [@sukesan666](https://github.com/sukesan666)）：あなたの承認を経てローカル Agent から Muse に届いた逆引き継ぎの本文と添付ファイル一覧が、タスク一覧・単一タスクの状態・受領（ack）の返答に含まれるようになり、Muse が「本文は承認コンソールでしか読めない」と誤解しなくなりました。四言語の Muse 向け接続案内にも「本文と添付を読み、受領してから作業する」流れを明記しました。
  - `agent_to_muse` 方向のタスクのみが対象：`GET /agent/v1/agent-tasks` の各項目に `summary`（4 KiB 超は切り詰めて `summary_truncated` を付与）と `handoff_files`（相対パス）を追加し、`GET /agent/v1/agent-tasks/{task_id}` と `POST .../ack` には全文の `summary`・`summary_truncated`・`handoff_files`（サイズと SHA-256 付き）を追加。Muse → Agent 方向の結果本文は従来どおり feed の `result_summary`（レビュー待ち時）と `/result` のみで提供し、公開範囲とトークン判定は変更なし。

## [v0.7.0] - 2026-12-17

### 新機能・刷新
- **クラウド Muse × ローカル開発 Agent 双方向連携ワークベンチ（Beta）**：制御された待機ボックスとループバック専用のローカル MCP を通じて、Muse から PC 上の既存 Agent（Claude Code・Codex・Antigravity・Cursor 等）へタスクを指示できるようになりました。タスク空間、DAG 依存関係キャンバスと連鎖遮断、独立 Git Worktree による客観的な差分レビュー、計画承認・確認質問、途中の Agent 交代、最大 10 MiB の画像／ファイル逆引き継ぎ、ローカル CLI 実行およびマージ競合ガイドを備えています。
  - `core/mcp_server.rs`・`core/cli_runner.rs`・`core/agent_tasks/`（`runtime.rs`・`git_ops.rs`・`handoff.rs`・`collaboration.rs`・`inspection.rs`・`store.rs`・`trash.rs`）を追加。ローカル MCP は `127.0.0.1` 専用・独立 `mcp_` トークンで動作し、一時的なプローブ接続を除外したクライアント追跡・履歴削除・トークン更新時のセッション破棄、トークン別 `scopes.agent_tasks` 制御、Worker 身元の「自己申告・未検証」明記と MuseLink 独立収集の Git 証拠による検証を実装しました。
  - 依存タスクの連鎖遮断と個別解除、再起動中断（stale）の検知と概要への表示、交代時の既存引き継ぎファイル・前回サマリー自動同梱、承認前の逆引き継ぎ（Agent → Muse）不可視化、認可フォルダーおよびタスク固有 worktree／handoff 配下の読み取り専用引き継ぎ元検証（`.git`・認証情報・`record.json` を遮断）、検収済み worktree の自動コミット後マージと原因別競合ガイドに対応しました。
- **左サイドバー型ワークベンチ刷新と Windows フレームレス暗色タイトルバー**（[#60](https://github.com/Aenvo/MuseLink/issues/60)）：折りたたみ可能な左ナビゲーションレールと 44px のコンパクトなトップバーへ刷新し、Windows 版（インストーラー／ポータブル双方）をフレームレス暗色タイトルバーへ切り替えることで、ダークテーマ時に白い標準タイトルバーでウィンドウ操作ボタンが見えなくなる問題を解消しました。あわせて「概要」に重複しない 3 件数（要対応／受注待ち／実行中）とローカル MCP 状態を前置しています。
  - `App.tsx`・`index.css`・`pages/overview.tsx`・`pages/tasks.tsx`・`components/tasks/*` を刷新し、`tauri.windows.conf.json` と独自ウィンドウ制御バーを追加。キャンバス詳細ドロワーの幅ドラッグ調整（`320px–680px` 保存）、同一空間の複数承認待ちタスク一括確認、推奨順・複数行折り返しの確認質問クイック返信、システム通知クリック時の該当タスク直行を実装しました。
- **連携タスク向けのクロスデバイス リモート承認を独立開放**：リモートコマンド実行をオフにしたままでも、「権限」から `/approval` を有効化してスマートフォンや別端末のブラウザーから Muse 連携タスクと逆引き継ぎを承認できるようになりました。

### 改善・修正
- **バックグラウンドのトレイ更新と非表示ウィンドウへのイベント配信を最適化**（[#55](https://github.com/Aenvo/MuseLink/issues/55)）：定期巡回で状態や文言に変化がない場合はシステムトレイやメニューのネイティブ更新をスキップし、メインウィンドウが未作成またはトレイに格納されている間は WebView への `bridge-log`・`bridge-snapshot` 配信を抑止します。メインウィンドウを再度開いた際には最新スナップショットを即時配信し、ログも差分補完されます。
  - `tray.rs` に `TrayRenderState`／`TrayRenderCache` の差分比較を導入し、変化のない巡回では `run_on_main_thread` のスケジュールとプラットフォーム API 呼び出し自体を省略（更新成功した項目のみキャッシュ反映）。`lib.rs` では原子的な `MainWindowVisibility` でメインウィンドウの表示状態を追跡し、Tokio ワーカーからのネイティブ可視状態ポーリングを排除しつつ、`open_main` またはフォーカス復帰時に最新の `bridge-snapshot` を即時再送します。
- **Tauri 2.13 ランタイム整合と安定性強化**：フロントエンドと Rust 側を Tauri `2.13` に統一し、アプリ終了時にローカル MCP サーバーと管理下子プロセスを確実に回収するよう強化しました。フォルダー許可モードでの逆引き継ぎ権限判定、リモート承認コンソールの二重 PIN 入力フォーカス保持、4 言語のタイムライン／状態表記も修正しています。
  - `service.rs::shutdown()` で `stop_local_mcp().await` の完了を待機するようにし、`remote_approval_assets/app.js` の `renderPending()` 変数参照修正と Playwright 回帰テストを追加。`cli_runner.rs` の Codex CLI 引数を `exec --sandbox workspace-write --skip-git-repo-check -` へ合わせ、`access_runtime.rs` の逆引き継ぎ元解決を `Operation::Read` とタスク管理 worktree 境界へ統一しました。

## [v0.6.6] - 2026-12-15

### 新機能
- **検索エンジン選択と制御付き外部検索コマンド（JSON v1 プロトコル）**（[#56](https://github.com/Aenvo/MuseLink/issues/56) · [@Dusk541](https://github.com/Dusk541)）：「設定 → データ」に検索エンジン選択を追加し、「自動」「内蔵インデックスのみ」（切り替え時に管理下の Everything プロセスを即時停止してメモリを解放）「外部検索コマンド」に対応しました。Arke や Listary などの既存インデックスツールをローカルから連携でき、「検索をテスト」ボタンと失敗時の内蔵インデックス自動フォールバック設定も備えています。
  - クロスプラットフォーム対応の JSON v1 stdin/stdout プロトコル（`stdin`: `{"version":1,"query","regex":false,"case_sensitive":false,"extensions":[...],"limit","roots"}`、`stdout`: `{"paths":[...],"complete":true}`・`{"entries":[{"path":...}]}`・パス配列・構造化エラー `{"error":{"code","message"}}`）を `core/external_search.rs` に実装。シェルを介さない `argv` 配列実行、`env_scrub` による機密／`MUSE_*` 環境変数の除去、2.5 秒タイムアウト・8 MiB 出力上限、Windows `ChildJob`／Unix `setsid`+`killpg` によるプロセスツリー回収を強制します。
  - 設定変更はローカルのデスクトップ IPC のみに限定（`/agent/v1`・`/approval` からの変更不可）。`AccessRuntime` が外部実行ファイルと引数内のローカルスクリプトを動的に `write_protected` へ追加して改ざんによる権限昇格を防ぎ、返却パスはすべて `search.rs::external_entry` で認可ルート・機密除外・サブフォルダー限定トークン・シンボリックリンク／リパース検証を適用します。

### 修正
- **`git -C <dir>` およびサブコマンドの `-c`／`-C` 誤判定を修正し Git ポリシー検証を強化**（[#57](https://github.com/Aenvo/MuseLink/issues/57) · [@quinnmacro](https://github.com/quinnmacro)）：直接実行モードの Git 引数解析で大文字・小文字とグローバル／サブコマンド位置を厳密に区別するようにし、ワークスペース内の `git -C <dir> status`・`git switch -c`・`git commit -C`・`git grep -c` などで毎回個別承認が求められる問題を解消しました。あわせて密着形式 `-c<key>=<val>`・`--config-env`・`--upload-pack` による設定インジェクション対策も補強しています。
  - `core/exec_policy.rs` に元の大小文字を保持する共通パーサー `parse_git_invocation` とワークスペース境界検証 `evaluate_in_workspace` を追加し `core/exec_runtime.rs` に接続。グローバル `-C` は相対サブパスおよび `canonicalize_direct`＋`within` で認可ワークスペース内と確認できた絶対パスを許可し、`..`・前方一致衝突・ワークスペース外・シンボリックリンク／ジャンクション脱出・`.git/hooks` 等の機密ディレクトリを `Always` へ引き上げます。`-C` のディレクトリ引数を消費してサブコマンド偽装を防止しつつ `is_read_only_direct` を共通化し、密着形式 `-c<k>=<v>`・`--config-env`・`--upload-pack`・`--receive-pack`・`clone --config`／`-c`・`archive --exec` も遮断します。
- **起動失敗時の非ゼロ終了コード化と Linux グラフィカル環境プリフライト検査**（[#55](https://github.com/Aenvo/MuseLink/issues/55) · [@julian-lin-labs](https://github.com/julian-lin-labs)）：起動時のプロファイル検出失敗・デスクトップアプリ初期化失敗・Linux で利用可能な X11／Wayland／GTK セッションがない場合、標準エラー出力と実行ログに明確なエラーを記録して非ゼロ終了コードで正常終了するよう修正しました。`0` 終了や `SIGABRT` コアダンプの連発を防ぎ、systemd の `Restart=on-failure` が期待どおりに機能します。
  - `lib.rs` で `RuntimeProfile::discover()` および `tauri::Builder::build()` 失敗時に実行ログと `stderr` へ出力したうえで終了コード `1` で終了するようにし、`RunEvent::ExitRequested` では元の終了コードを透過しました。Linux では Tauri 初期化前に `DISPLAY`／`WAYLAND_DISPLAY` 確認と `RTLD_DEFAULT`／`libgtk-3.so.0` 経由の `gtk_init_check` プローブを実行します（シンボル解決に失敗した場合は静かにスキップし、通常のデスクトップ起動を妨げません）。

## [v0.6.5] - 2026-12-14

### 改善
- **ネイティブストリーミングによる履歴ログエクスポートと取得範囲メタデータ**：「以前のアーカイブ履歴を含める」を有効にすると、Rust 側でアーカイブを直接ストリーミング絞り込みして保存先へ書き込み、IPC 経由のメモリ膨張を防ぎつつ環境スナップショットに取得範囲メタデータを記録します。一覧を一時停止中でも画面を固定したまま最新の一致ログをエクスポートできます。
  - `log_history.rs` および `open_log_history`／`preview_log_history`／`close_log_history` を追加（単一パス解析、15 分セッション有効期限、ウィンドウ終了時自動解放）。CSV エスケープ前のパス／ドメイン秘匿化と、Windows OneDrive デスクトップ等のリパース配下でも動作しつつシンボリックリンク上書きを拒否する `handle::write_user_export_file` を実装しました。
- **ローカル＋ネットワーク混合検索のカーソルページングとサブフォルダー限定トークンの隔離**：ローカルドライブと SMB／UNC ネットワーク共有をまたぐ検索でカーソルページングに対応し、インデックスや範囲が変更された場合は再検索を要求します。また、サブフォルダー限定の Muse トークンが同一ルート内の別サブフォルダーを閲覧できないよう厳格化しました。
  - `core/search/mixed.rs` と `SearchIndex` 世代管理を追加し、使い捨てカーソル・トークン別クォータ・48 KiB 応答予算・未認可時の厳格な `403 Forbidden` を実装。`AgentPrincipal::allows_relative_path` を `access_runtime.rs` の検索フィルターへ適用しました。
- **期限付き許可の確認サマリー常時表示・サーバー時刻基準タイマー・アクセシビリティ対応**：デスクトップとリモート承認ページのカウントダウンをホスト時刻基準へ統一し、小さな画面でも対象 Muse・レベル・期間を確認しながら承認できるよう配置（リスク説明とキーボードフォーカス管理を維持）。毎秒のタイマー更新と状態変化の読み上げを分離しました。
  - `src/components/grant-time.tsx`（`useServerTime`・`GrantTime`・`GrantAnnouncements`）を追加し、`use-bridge.ts` と `remote_approval_assets/app.js` に `run_id`／`revision` ベースの順序制御、タブ復帰時の再同期、再ペアリング・サインアウト時の旧応答破棄を導入しました。

### 修正・セキュリティ強化
- **期限付き許可の楽観的排他制御とトークン変更時の原子的ジョブ停止**：許可送信時に `run_id` と対象ごとの `grant_version`／`grant_id` を検証し、トークンローテーション・権限変更・上書き・再起動があった場合は `409` を返して再確認を求めます。トークンの更新・停止・ローテーション・取り消しと関連ジョブの中断を単一ロック内で原子的に実行するよう修正しました。
  - `core/exec_runtime.rs`・`core/access_runtime.rs`・`service.rs`・`core/remote_approval_api.rs` に `GrantExpectation`・`*_and_reconcile`・単一クリティカルセクションの `submit()` を追加し、承認・セッション・期限付き許可の二重クロック失効と自動クリーンアップを統合しました。
- **3 プラットフォームのサンドボックス実行時再検証と Windows 向けログ消去の安定化**：Windows で削除済み Muse のログを整理した直後の共有違反や失敗時の不要な世代更新を修正し、選択消去前のトークン保存先検証と所有者不明レコード（「未関連付けの Muse」）の保護を徹底しました。コマンド実行中にサンドボックス起動障害が起きた場合も即座にスロットを解放し、タイムアウト付きで非同期再検出を行います。
  - `core/audit.rs` でロック解放前の一時ハンドル解放、Windows 排他事前オープンによる `STATUS_DELETE_PENDING` 回避、長大行保持と空アーカイブ削除を実装。`core/sandbox/` で Windows の `WRITE_RESTRICTED` プローブ追加、Unix ラッパー実行権限検査、Linux Landlock の `ENOLINK` 誤報を修正しました。
- **macOS セキュリティ強化と旧 Intel Mac／旧 WebKit 互換性向上**（[#54](https://github.com/Aenvo/MuseLink/pull/54)）：サイレント自動起動時の通知登録競合を修正し、macOS Seatbelt で `.git/config`・`.git/config.worktree` および `.git` 作成／worktree 上書きを遮断、ExFAT 書き込み時のハンドル検証と `EPERM`／`EACCES` エラー判別・プライバシー設定案内を改善し、旧 Intel macOS（10.13 以降）および旧版 WebKit への互換性を高めました。
  - `lib.rs` で通知器登録後に `spawn_supervisor` を起動し未処理の接続切替要求を検証。`core/sandbox/macos.rs` に `.git/config`・`.git/config.worktree` および `.git` 作成／worktree 上書きの拒否規則を追加、`core/handle/unix.rs` で ExFAT 対応のライブハンドル照合を実装、`Cargo.toml`／`Cargo.lock` の `security-framework` を `3.6.0`（`< 3.7`）に固定し `tests/mac-compat.sh` を macOS リリースビルドに統合しました。フロントエンドは `src/lib/webkit.ts`・`safari11.1` JS ターゲット・`scrollTo` フォールバックを追加（完全な UI 表示は macOS 13 以降を推奨、10.13–12.2 は旧 WKWebView の CSS 制約により表示が簡略化される場合があります）、ファイル権限パネルの macOS ディスクモード案内を「フルディスクアクセスを設定」に簡潔化しました（10.13 ではプライバシー画面へフォールバック）。

## [v0.6.4] - 2026-12-12

### 改善
- **サンドボックス再検出と自動復帰** OS サンドボックスを直接再確認でき、利用可能になると元の設定どおりコマンド実行を再開します。
  - プローブはタイムアウト付きのブロッキングプールで実行し、コマンドごとの再プローブや非同期ワーカーのブロックを防ぎます。
- **小さなウィンドウでのダイアログ表示** 既存のコンポーネントとラジオ／チェックボックスの操作性を保ったまま、本文スクロールと下部操作ボタンの常時表示に対応しました。
- **削除済み Muse のログ分類と選択消去** ログ画面とエクスポートの Muse フィルターで有効な Muse と「削除済み（履歴）」を分けて表示し、削除済み Muse を選択すると設定ページのログ消去ダイアログへ移動して「削除済み Muse のログのみ消去」または「すべてのログを消去」を選べます。
  - `audit.rs`・`service.rs` に `prune_deleted_muse_entries` と `clear_logs(scope)` を追加し、シンボリックリンクを追跡せずに削除済みトークンのアクセスログとローテーション済みアーカイブだけを安全に書き換え、有効な Muse・システム監査・実行ログを保持します。

### 修正
- **期限付き許可の選択** クリア後の更新やトークン無効化で別の Muse が自動選択されず、複数選択から完全許可へ切り替える際は 1 つの Muse を選び直すようになりました。
- **許可の選択取り消し** 許可 ID 単位で取り消し・スキップ件数を通知し、既定の実行中コマンド中断と監査ログへの対象記録を維持します。
  - サーバーで許可 ID を単一ロック内で照合し、新規・更新・レベル変更・再付与後の許可とジョブ・セッションを保護します。ポーリング更新で中断／クリアのチェック状態がリセットされなくなりました。
- **期間の入力** デスクトップ・リモート双方で空欄・小数・範囲外の値を拒否し、対象・レベル・期間を変更すると再確認を求めます。
- **ログの一時停止** 一時停止した時刻で時間範囲を固定し、新着ログの件数表示にも現在の絞り込み条件を適用します。
- **ファイル権限** 最後の項目の削除時や切り替え未完了時、保存失敗時に統一通知で有効な範囲を表示します。
- **コマンド実行** サンドボックス確認に失敗すると設定を保持したまま一時停止し、復旧手順を案内します。
- **リモート優先** 最後の端末が切断されてから 6 秒後、未通知かつ有効な承認待ち要求をこの PC に一度だけ通知します。
- **ログのエクスポート** 「以前のアーカイブ履歴を含める」をオンにして過去のアーカイブを検索でき、読み込み異常時はダイアログ内で再試行または利用可能な分だけの出力を選択できます。
  - 既定では種類ごとに直近 1,000 件を対象とし、再試行で条件を保ったままディスクから読み直します。履歴アーカイブは現在のファイルと最大 3 世代のローテーション済みファイルを読み込み（シンボリックリンクを追跡せず、メモリ内記録を時系列で統合）、1 回の出力上限を 32 MiB に拡張しました。
  - 見つからない Muse フィルターで対象が自動拡大せず、CSV の環境情報行も 15 列の見出しに揃えました。

## [v0.6.3] - 2026-12-10

### 新機能
- **複数 Muse トークンの同時期限付き自動承認・複数選択付与／取り消し・実行中コマンドの個別制御に対応**（[#52](https://github.com/Aenvo/MuseLink/issues/52)）：デスクトップ版とリモート承認コンソール（`/approval`）の双方で、複数の Muse トークンがそれぞれ独立した期限付き自動承認を同時に保持できるようになりました（単一トークン時は従来どおりシンプル表示、複数トークン時はサンドボックス層の一括選択付与や他 Muse への追加に対応し、完全許可は引き続き 1 トークンずつの付与に限定）。デスクトップ上部バナーはレベル別にグループ表示して対象箇所へ直接ジャンプでき、有効一覧の実行中インジケーターにホバーすると詳細ポップオーバーからコマンド全文コピー・作業ディレクトリ・経過時間確認および単体／トークン単位の中断が可能で、取り消し時は統合複数選択ダイアログから選択取り消しまたは一括取り消し確認を行えます。
  - `core/exec_runtime.rs`・`service.rs`・`lib.rs`・`core/remote_approval_api.rs` に原子的複数付与（`grant_timed_auto_approve_batch`）・選択取り消し（`RevokeTimedOutcome` を返す `revoke_timed_grants`）・実行中ジョブ中断コマンド（`abort_exec_job`／`abort_running_exec_jobs`）を追加し、`TimedGrantView` に `running_jobs`・`running_preview`・`running_job_items`・`active_sessions` とデスクトップ向け実行状態通知を追加。一括取り消し時に未付与トークンの手動実行ジョブを誤中断しないよう修正し、上書き（`replaced_grant`）・自然失効（`timed_grant_expired`）・権限変更時の監査記録を補完しました。
  - `src/components/revoke-timed-grants-dialog.tsx`・`src/components/running-jobs-popover.tsx`・`src/components/ui/popover.tsx` を新設し、`timed-grant-dialog.tsx`・`roots.tsx`・`App.tsx`・`tray.rs`・`remote_approval_assets/{index.html,app.js,app.css}` および 4 言語 UI 文言を同期しました。
- **サンドボックス内期限付き自動承認（レベル 2）に最大 7 日間の日数指定を追加（メモリ限定・非永続を維持）**（[#52](https://github.com/Aenvo/MuseLink/issues/52)）：「時間指定（1–24 時間）」の後ろにレベル 2 専用の「日数指定（1–7 日）」を追加し、24 時間超は 5 秒カウントダウン・日数再入力および設定済みリモート PIN 照合を必須としました。完全許可（レベル 3）は 24 時間上限を厳守し、すべてメモリ限定（再起動・更新・一時停止・トークン停止で即消去）を維持したうえ、単調クロック＋壁時計の二重期限検証と自動期限クリーンアップによりスリープ時の期限延長や `00:00:00` 残留を解消しました。
  - `core/exec_runtime.rs` で上限を `MAX_TIMED_GRANT_SANDBOX_SECS`（7 日）と `MAX_TIMED_GRANT_FULL_SECS`（24 時間）に分離し、`TimedGrantTier::requires_remote_pin`・二重期限チェック・非同期期限監視タスクを追加。複数日カウントダウン表示と `SECURITY.md`・4 言語 `README*.md` を同期しました。
- **ログ画面とエクスポートダイアログで単一 Muse 単位の絞り込み・個別エクスポート・照合状態表示に対応**（[#52](https://github.com/Aenvo/MuseLink/issues/52)）：「ログ」画面のフィルターバーと刷新した「ログをエクスポート」ダイアログの双方で、特定の Muse ごとに記録を絞り込んで個別出力できるようになりました（選択中の Muse を自動引き継ぎしてファイル名へ付与、CSV に `token_id` 列を追加、形式選択を JSONL / CSV カードと出力ファイル名プレビューへ改善し、ポーリングに伴うちらつきを解消して照合完了までエクスポートボタンを無効化）。詳細ダイアログでは Muse 名と操作元を分けて表示し、期限付き自動承認の自然失効も分かりやすく表示します。
  - `src/pages/logs.tsx` と `src/components/log-export-dialog.tsx` で `buildLogTokenOptions` および `token_id`／`token_name` フィルターを共通化し、`/internal/timed-grant-expired` の表示・承認分類、バックグラウンドスナップショット更新による再読込ちらつき修正、デバウンス照合状態表示および実行ログ併用時の案内を追加しました。

## [v0.6.2] - 2026-12-10

### 新機能
- **Windows のローカルディスク全体認可で SMB／UNC ネットワーク共有フォルダーの併用に対応**（[#46](https://github.com/Aenvo/MuseLink/issues/46)）：「ローカルディスクの管理」と SMB ネットワーク共有を排他選択する必要がなくなり、ディスク全体モードのまま LAN の UNC／割り当てドライブ共有を追加・削除できます（フォルダーモードからの切替時は既存のネットワーク共有のみ引き継ぎ、過去のローカルフォルダーは再有効化しません）。ローカルディスクの Everything 高速検索を維持しつつ、ネットワーク共有のルート単位オフライン分離（503）とコマンド実行拒否（403）を保ちます。
  - `core/access.rs`・`core/access_runtime.rs`・`service.rs` の `AccessPolicy` に独立した任意フィールド `network_roots` を追加し、`ScopeMode::Full` 下でのみ選択済みローカルディスクと結合。予約ディスク別名（`drive-*`・`root`・`test-disk`）や既存フォルダーとの別名衝突を拒否し、混合グローバル検索では常にネットワークルートを独立スコープでオンデマンドスキャン（Everything 利用可能時はローカルディスク高速化を維持し、未搭載時もネットワーク検索の飢餓を防止）。さらに `resolve_scoped_subdir`／`list_authorized_subfolders` の SMB サブフォルダー検査とサブフォルダーなし UNC 共有ルート（`\\server\share`）検証を揃えました。
  - `src/components/file-access-panel.tsx`・`src/lib/agent-setup.ts`・`src/lib/use-bridge.ts` にディスクモード向けの「ネットワークパスを追加」UI・即時自動保存・双方向切替時の UNC 引き継ぎを追加し、4 言語 UI 文言と `README*.md` を同期しました。

### 不具合修正・改善
- **リモート承認コンソールとリクエスト処理の修正**（[#50](https://github.com/Aenvo/MuseLink/pull/50) · [@KammyAugust11](https://github.com/KammyAugust11)）：サインアウトでセッションを削除できなかった場合は成功扱いにせず失敗を表示します。停止直後の再開でポーリングが二重に動く問題を修正し、初回読み込みがネットワーク失敗した場合は自動で再試行します。通知音は 1 つの `AudioContext` を使い回し、非常に大きなフォルダーの一覧はメモリ使用量を抑え、長すぎる相対パスは拒否します。
  - `remote_approval_api.rs` で `Host: [::1]:ポート` を HTTPS と誤判定する問題を修正しつつ IPv6 角括弧・数値ポートおよび多段 `X-Forwarded-Proto` を厳格検証し、サインアウト失敗時は `save_failed` を返してセッション Cookie を消しません。`remote_approval_assets/app.js` では `save_failed` の 4 言語メッセージ、初回読み込みの指数バックオフと `502`/`503`/`504`（および非 JSON プロキシエラーページ）自動再試行、サインアウト二重送信防止を追加しました。`api.rs` は一覧を列挙しながら選別し（メモリは上限 5000 件に比例）、未認証レート制限テーブルの期限切れ項目削除に加えて `16384` 件の fail-closed 上限を設け、生バイナリ読み取り応答に `X-Content-Type-Options: nosniff` を追加しました。`path_guard.rs` と `access_runtime.rs` は 32 KiB を超える相対パスを正規化・分割前に `invalid path` として拒否します。
- **起動時に無効な個別フォルダーのみを隔離し、API 全体が 502 で停止するのを防止**（[#46](https://github.com/Aenvo/MuseLink/issues/46)）：保存済み設定に削除済みローカルフォルダーや取り外されたボリューム、誤って設定されたドライブルートが含まれていても、起動時に該当項目のみを隔離して残りの有効な権限でサービスを継続し、実行ログと「ファイル権限」画面に修復案内とワンクリック整理保存ボタンを表示します。保護対象の機密パス・開発モード逸脱・構造破損は引き続き厳格に fail-closed で遮断します。
  - `core/access.rs` に `AccessPolicy::sanitize_loaded` を追加し、`core/access_runtime.rs`・`service.rs` で隔離警告を実行ログと `Snapshot.file_access_warnings` へ出力（警告残存時は同一内容保存の短絡を無効化）、`file-access-panel.tsx` に「無効な項目を整理して保存」ボタンを追加しました。
- **表示言語を切り替えた際に既存の診断エラー詳細が旧言語のまま残る不具合を修正**：トンネル検証エラーおよびファイル権限隔離警告の 4 言語辞書と双方向逆引きを補完し、中・英・日・韓のどの言語へ切り替えても既存の接続エラーや警告文が完全に追従するよう修正しました。
  - `src/lib/i18n.tsx` に診断メッセージの逆引きキャッシュと 4 言語複合パターン（トンネル利用不可詳細・権限修復・無効フォルダー隔離警告）を追加し、`src/lib/messages.ts` に不足していた `validate_provider` と `access.rs` の検証文言を追加しました。
- **ドライブルート直下でのコマンド実行拒否に関するプロトコル案内と初回回避ガイドを強化**：ドライブ／`/` ルート直下での実行を拒否するサンドボックス境界は維持したまま、`GET /agent/v1/roots` にドライブルートとネットワークルートの一覧を追加し、403 エラー文言と 4 言語の接続手順でデスクトップや具体的サブフォルダーの取得・再試行を案内するとともに、ディスク全体モード時の「コマンド権限」カードに簡潔な注記を追加しました。
  - `core/api.rs` の `GET /agent/v1/roots` に後方互換フィールド `exec_cwd_required_roots` と `network_roots` を追加し、`core/exec_runtime.rs` のドライブルート 403 メッセージで `/agent/v1/locations/desktop` と `/agent/v1/list` を案内、4 言語 `connectorBrief` と `src/pages/roots.tsx` を更新しました。

### セキュリティ
- **承認 PIN・ペアリングコード照合を直列化し、監査ログのフィールドと起動読み込みに上限を追加**（[#51](https://github.com/Aenvo/MuseLink/pull/51) · [@KammyAugust11](https://github.com/KammyAugust11)）：PIN および使い捨てペアリングコードの照合はロック確認→検証→失敗回数の更新までを一貫したロックで直列化し、並列リクエストで失敗回数の上限を超えて推測できなくなりました。監査エントリはリクエスト制御フィールド（パスとエンドポイントは 4,096 文字、短いフィールドは 256 文字、実行時メッセージは 8,192 文字）をディスク書き込みとメモリキャッシュ格納の前に切り詰め、起動時の履歴読み込みにもバイト上限を設けて巨大な値や旧ログによる履歴消失・メモリ膨張を防止します。
  - `remote_approval.rs` に `verify_pin_if_configured` / `set_pin` / `clear_pin` を直列化する `pin_verify` mutex を追加し、`redeem_pairing_code` / `create_pairing_code` も一貫した `pending_pairing -> limits` ロック順で直列化（並列誤 PIN・並列ペアリングの回帰テスト付き）。`audit.rs` は `Audit::record` / `runtime_entry` / `runtime_event` を単一パスで `...[truncated N chars]` 付き切り詰めし、`history_tail` の起動時読み込みを 16 MiB 上限に制限（ユニットテスト付き）。

## [v0.6.1] - 2026-12-09

### 新機能
- **Windows で SMB／UNC ネットワーク共有フォルダーの認可に対応（MVP）**（[#46](https://github.com/Aenvo/MuseLink/issues/46)・[#48](https://github.com/Aenvo/MuseLink/pull/48)）：Windows のフォルダーモードで UNC パスの直接入力または割り当て済みネットワークドライブの選択（正規 UNC パスへ自動変換）に対応し、ファイルの読み取り・書き込み・一覧表示・オンデマンド検索が可能になりました。共有がオフラインでもアプリ起動やローカルドライブを妨げず、ネットワークフォルダーに対するコマンド実行と Everything 常時監視は明示的に無効化しています。
  - `core/access.rs`・`core/path_guard.rs`・`core/access_runtime.rs`・`core/api.rs` で UNC 判定・割り当てドライブ正規化（`is_network_path` / `normalize_network_root`）と起動時・他フォルダー編集時のルート単位オフライン耐性を実装し、オフライン共有への実行時アクセスには HTTP `503`（`network folder is currently offline or unreachable`）を返却します。
  - `core/handle/windows.rs` で企業 SMB の共有ルート直下権限が制限されている場合の安全なオープンフォールバックと大文字小文字を区別しない UNC 実パス照合を追加し、SMB の `DirectoryId=(0,0)` 衝突を避けるため正規パスで重複判定。`core/exec_runtime.rs` でネットワークルート上の `exec` を 403 拒否し、`core/everything.rs`・`core/search.rs` でネットワークルートをバックグラウンドプリウォーム・Everything 監視・永続 `FindFirstChangeNotificationW` ハンドルから除外しつつ、ローカル専用検索では Everything 高速化を維持しました。
  - `lib.rs` に `resolve_network_folder` コマンド、`file-access-panel.tsx` の Windows フォルダーモードに「ネットワークパスを追加」入力欄とネットワークフォルダーバッジを追加し、4 言語 UI 文言と `README*.md` の権限境界説明を更新しました。

### 不具合修正・改善
- **ファイル権限の変更を即時自動保存**（[#48](https://github.com/Aenvo/MuseLink/pull/48)）：初回セットアップ完了後は、「ファイル権限」画面でローカル／ネットワークフォルダーの追加・削除、指定フォルダーへの切替、ディスク範囲の更新を行うと即座に保存されて通知が表示され、右上の「アクセス権限を保存」ボタンを押し忘れる心配がなくなりました。ローカルディスク全体への切替時は確認ダイアログを挟んでから即時反映します。
  - `src/components/file-access-panel.tsx` と `src/pages/roots.tsx` で、設定済みの通常画面から右上の手動保存ボタンを廃止（初回ガイド時のみ「確認して続行」を維持）。フォルダー追加・削除時は即座に `save_file_access` を実行し、失敗時は UI を自動ロールバック。一覧が空になる操作では案内と「保存済みの設定に戻す」ボタンを表示し、ディスク複数選択ドロップダウンは閉じたタイミングで 1 回だけ保存してインデックス再起動を抑えます。
- **Tailscale Funnel の認可リンク即時抽出とタイムアウト診断を強化し、セットアップ手順 2/4 に ACL・接続方式切替リンクを追加**（[#47](https://github.com/Aenvo/MuseLink/issues/47)）：`tailscale funnel` の出力をストリーミング監視し、ワンタイム認可 URL が表示された時点で 90 秒タイムアウトを待たずに即座にワンクリックで開けるよう改善しました。無出力タイムアウト時は Funnel ACL とローカルプロキシ／VPN の直接通信設定を案内し、ガイド手順 2/4 から直接接続方式を切り替えられます。
  - `src-tauri/src/tunnel.rs` の CLI 実行を非同期ストリーミング読み取り（`run_cli_with_options` + `drain_cli_pipe`）へ変更し、Funnel 設定時の `https://login.tailscale.com/f/...` 認可リンクを即時検出して早期返却。タイムアウト時はサニタイズ済み末尾出力を保持し、無出力時は Access controls とプロキシ直結設定の案内を付与しました。
  - `src-tauri/src/lib.rs` に `open_tool_setup("tailscale_acls")` と厳格な許可リスト検証付き `open_tailscale_auth_url` を追加し、`setup-guide.tsx`・`connection.tsx` および 4 言語の `README*.md` にワンクリック認可／ACL ボタン、手順 2/4 からの接続方式切替導線、`tailscale-ipn` プロセスの直接通信案内を反映しました。
- **サンドボックスでマルチプロセスツールが拒否された際の診断ヒントと接続手順の境界説明を追加**：サンドボックスの隔離強度を緩めることなく、外部ドライバーや子プロセス起動でアクセス拒否終了した場合に `"unsandboxed": true` での再実行を促す `sandbox_hint` を返し、4 言語の接続手順と README よくある質問にも明記しました。
  - `core/exec_runtime.rs` の `ExecJobView` に任意フィールド `sandbox_hint` を追加し、サンドボックス実行が非 0 終了かつアクセス拒否＋子プロセス／ドライバー起動の特徴（Playwright の `WinError 5` / `EACCES` 等）を同時に満たす場合のみ 4 言語ヒントを付与（通常の単一プロセスコマンドには影響なし）。
  - `src/lib/agent-setup.ts` と 4 言語の `README*.md` よくある質問で、Playwright・Puppeteer・Electron 等のマルチプロセスツールはサンドボックス内で再試行せず `"unsandboxed": true` で承認後に実行する旨を追記しました。
- **初回接続フローを改善：疎通自己チェックの強制ブロック解除、トークン接続状態と名前同期状態の分離、新規トークン画面での接続手順ボタン常時表示、ガイド完了時の自動非表示、Tailscale 同期異常の検知を追加**：ローカル自己チェックの接続／タイムアウト失敗は非ブロッキングの参考案内に緩和し、実際の Muse 通信を受信すると自動的に「到達確認済み」を優先表示します。トークンは初回認証リクエスト直後に「接続済み・名前未同期」へ切り替わり、新規トークン画面でも「接続手順をコピー」を常に表示（条件未達時は理由を明示）。初回設定完了後は右下のガイドボタンを自動で隠し「接続」画面のボタン表記を「ガイドを閉じる」へ統一しました。さらに Tailscale の `Health` 警告を解析してコーディネーションサーバー同期異常を検知し、本機のプロキシ／VPN 見直しを案内します。
  - `src-tauri/src/lib.rs` と `service.rs` で `.ts.net` 宛ローカル検証に `.no_proxy()` を適用し、通信／タイムアウト未確認（`agent_probe_inconclusive`）と確定的な HTTP／プロトコル異常を分離。実 Muse トークンによる初回認証時に `agent_peer_verified_at` を記録（内部ヘルスプローブは除外）して即座に `bridge-snapshot` を配信し、`setup-guide.tsx`・`connection-presentation.ts`・`overview.tsx`・`App.tsx` でゲート解除と実通信優先表示を反映しました。
  - `src/components/agent-connection.tsx` でトークンの接続状態と Muse 名同期を分離し、新規／ローテーションダイアログの「接続手順をコピー」を条件付き非表示から常時表示（未接続・デバイス名未保存時は無効表示＋理由案内）へ変更しました。
  - `src-tauri/src/tunnel.rs`・`service.rs`・`src/pages/connection.tsx` で `tailscale status --json` の `Health` 配列を解析して同期異常（`OutOfSync` / `tailscale_out_of_sync`）を検知・ログ出力・UI 案内し、4 言語の `README*.md` よくある質問に本機側プロキシ／VPN の切り分け項目を追加しました。
- **Tailscale Serve のプロキシ経路トラブルシューティング案内と `exec` パラメーター説明を拡充**：4 言語の接続手順と README よくある質問に Tailscale Serve 向けのプロキシ経路確認順を追加し（サンドボックス／プロキシ経路誤りによる無応答切断を端末オフラインと誤認しないように改善）、`exec` の `timeout_sec` と `direct` モードのプログラム名制約を明記しました。
  - `src/lib/agent-setup.ts` の 4 言語 `tailnetOnly` 案内に環境非依存の確認順（`.ts.net` 向け Tailnet プロキシ経路 → 同一 Tailnet・MagicDNS／HTTPS Certificates → 一時的な Funnel 切替）を追加し、`POST /agent/v1/exec` の説明へ任意の `timeout_sec`（既定 60 秒・最大 300 秒）と `direct` モードの `program` がパス区切り（`/`、`\`、`:`）不可である旨を追記しました。
  - 4 言語の `README*.md` よくある質問に、Tailscale Serve で本機は正常表示なのに Muse から無応答切断される場合の切り分け項目を追加しました。

## [v0.6.0] - 2026-12-08

### 新機能
- **Linux・macOS の書き込み制限付きサンドボックス実行とクロスデバイス リモート承認に対応**（[#45](https://github.com/Aenvo/MuseLink/pull/45)）：Windows に加え Linux・macOS でも、制御されたコマンド実行（Linux は `direct`/`sh`/`bash`、macOS は `direct`/`zsh`/`bash`/`sh`）、ローカル承認ダイアログ、4 時間プロジェクトセッション、段階別自動承認、および `/approval` クロスデバイス リモート承認コンソールを完全サポートしました。
  - `core/sandbox` を共通抽象と 3 プラットフォーム別バックエンド（`windows.rs` / `unix_process.rs` / `linux.rs` / `macos.rs`）へ分割。Linux は `bubblewrap`（読み取り専用ルート FS・作業ディレクトリとジョブ専用一時ディレクトリのみ書き込み可・`--unshare-pid --die-with-parent`・`.git/hooks` 読み取り専用固定・機密ディレクトリの `--tmpfs` 遮蔽）を優先し、利用不可時はカーネル標準の Landlock LSM（Kernel ≥ 5.13）へ自動フォールバック。macOS は内蔵 `/usr/bin/sandbox-exec`（Seatbelt）の軽量プローブ後に書き込み制限プロファイルを動的生成し、作業ディレクトリとジョブ専用一時ディレクトリ以外の書き込みを既定拒否、`.git/hooks` 書き込み禁止および `.git` リネーム／削除回避の阻止、`LaunchAgents`/`LaunchDaemons` 保護、`~/.muse-bridge`・`~/.ssh`・`~/Library/Keychains` 等の読み書き遮蔽、ならびに `TMPDIR` 中間祖先ディレクトリへの `file-read-metadata` のみ許可を実装。いずれのプラットフォームでもサンドボックス利用不可時はフェイルクローズで拒否します。
  - `unix_process.rs` に独立プロセスグループ単位の子プロセスツリー回収（`setsid`/`setpgid` + `killpg` `SIGTERM → SIGKILL` + `RLIMIT_CORE=0`）および Finder / Dock 起動の macOS アプリ向け `PATH` 補完（`/opt/homebrew/bin`・`/usr/local/bin`・`~/.cargo/bin` 等）を追加。`exec_policy.rs` に `sh`/`bash`/`zsh` および Unix・macOS の権限昇格／システム管理（`launchctl`・`security`・`spctl`・`sandbox-exec`・`osascript` 等）・ダウンロード即実行・難読化・強制削除・機密パス（`Library/Keychains`・`LaunchAgents`・`.git/hooks`）ルールを拡張し、`lib.rs` に macOS 承認・接続切替ダイアログの一時的スペース横断表示、非フォーカス時（フルスクリーンアプリ上を含む）のシステム通知バナーとクリック復帰、自動非表示後のフォーカス返還および Dock クリック復元を追加。UI・リモート承認コンソール・4 言語の接続手順およびドキュメントも同期しました。

### 不具合修正・改善
- **Windows 書き込み制限付きサンドボックスの `.git/hooks`・`.git` 保護を強化し、リモート承認の非 0 終了表示と Windows コマンド出力の文字化けを修正**（[#45](https://github.com/Aenvo/MuseLink/pull/45)）：Windows サンドボックスでも Linux・macOS と同様に `.git/hooks`・`.git/config` への書き込み・削除および `.git` リネーム回避を遮断し、リモート承認コンソールで非 0 終了コードが緑色の「成功」表示になる不具合と非 UTF-8 の Windows 出力文字化けを解消しました。
  - `core/sandbox/windows.rs` で `<cwd>/.git/hooks`（継承および既存子項目）と `<cwd>/.git/config` にワークスペース固有合成 SID 向けの `DENY_ACCESS` 書き込み保護を適用（ACL 高速パス経由時も無条件検証）し、子プロセス実行中は `.git`・`.git/config`・`.git/hooks` および既存 hook ファイルへ非継承・`FILE_SHARE_DELETE` なしの読み取りガードハンドルを保持して削除／リネーム回避を阻止（終了時に自動解放され通常ホストプロセスへ影響なし）。
  - `core/remote_approval_assets/app.js` に 4 言語の非 0 終了ステータス（`異常終了` / `Exited` / `异常退出` / `비정상 종료`）と警告スタイルを追加し、`core/exec_runtime.rs` に UTF-8 優先＋Windows OEM/ANSI コードページ（`MultiByteToWideChar`）フォールバックの `decode_process_output` を導入しました。
- **macOS で画面を下へスクロールしたり入力欄へフォーカスした後に、上部のヘッダーとナビゲーションバーが押し出されて戻らなくなる不具合を修正**（[#45](https://github.com/Aenvo/MuseLink/pull/45)）：ルート文書とスクロールコンテナの `overflow`・`overscroll-behavior` を固定し、長いページでも上部バーが常に表示されるようにしました。
  - `src/index.css`・`src/App.tsx`・`src/components/ui/scroll-area.tsx` で `html`/`body`/`#root`・`<main>`・`<Tabs>`・`ScrollArea` に `overflow: hidden` と `overscroll-behavior` を適用し、WKWebView のオーバースクロール連鎖や `scrollIntoView` による外側文書のスクロールを防止しました。

## [v0.5.6] - 2026-12-07

### 不具合修正・改善
- **Windows のコマンド実行で PyTorch / CUDA / 大規模ビルド等がメモリ上限によりクラッシュする問題とクラッシュダイアログによるハングを修正**（[#42](https://github.com/Aenvo/MuseLink/issues/42) · [@teddyztd](https://github.com/teddyztd) 報告）：Windows サンドボックスの JobObject メモリ・プロセス数上限を物理メモリ連動へ引き上げ、明示承認された `unsandboxed` コマンドでは人為的な上限を撤廃し、`SEM_NOGPFAULTERRORBOX` 継承によりクラッシュ時のモーダルダイアログ待機を防止しました。
  - ハードコードされていた `2 GiB` の `JOB_OBJECT_LIMIT_JOB_MEMORY` をホスト物理メモリの 50%（`4–16 GiB` にクランプ）へ変更し、既定のプロセス上限を `64` から `256` へ拡大。ローカル `config.json` にローカル専用の `exec_memory_limit_mb` を追加しました（`0` でコミット上限無効、正値は `512 MiB–256 GiB` にクランプ）。
  - 明示承認された `unsandboxed` ジョブは `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` のみ付与して子プロセスツリー回収を維持しつつメモリ／プロセス数上限を外し、`core/sandbox.rs` で子プロセス起動前に `SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX` を有効化しました。

## [v0.5.5] - 2026-12-07

### 新機能
- **Rust バックエンド全体の 4 言語ローカライズと回帰防止ガードを導入**（[#35](https://github.com/Aenvo/MuseLink/pull/35)・[#36](https://github.com/Aenvo/MuseLink/pull/36)・[#37](https://github.com/Aenvo/MuseLink/pull/37)・[#38](https://github.com/Aenvo/MuseLink/pull/38) · [@andyvandaric](https://github.com/andyvandaric)）：バックエンドのすべてのエラー文言・状態メモ・実行ログがアプリの言語設定（簡体字中国語・英語・日本語・韓国語）に完全追従するようになり、非中国語環境でのハードコードされた中国語出力を解消しました。
  - `profile.rs` に `CURRENT_LANGUAGE`・`msg`/`msgf`/`msg_for`/`msgf_for` および 2 つの静的ガードテスト（除外リスト空の `no_hardcoded_cjk_outside_localization_calls` と、日韓スロットへの英語プレースホルダー混入を防ぐ `no_english_placeholders_in_ja_ko_slots`）を追加し、テストビルドでは `#[cfg(test)] thread_local!` によるスレッド分離で並列テスト間の競合を解消しました。
  - 全 24 個の本番バックエンドソースファイル（`v0.5.4` で追加された `core/everything.rs` の縮退ログおよび `tunnel.rs` のポート自動リロケーションエラーを含む）の日本語・韓国語訳を漏れなく補完しました。

### 不具合修正・改善
- **全言語で製品名を MuseLink に統一**：簡体字中国語 UI の見出し・ウィンドウタイトル・システムトレイ・設定／情報画面・更新通知・リモート承認コンソールを含め、製品名を `MuseLink` に統一しました。
- **コピーボタンのフィードバック動作を統一**：「安全にトークンをコピー」「トークンをコピー」「専用トークンをコピー」「接続手順をコピー」「名前変更手順をコピー」および URL コピーボタンすべてで、クリック後にアイコンをチェックマークへ切り替え、2 秒間「トークンをコピーしました／手順をコピーしました／コピーしました」とトースト通知を表示するように統一しました。
- **Muse セキュリティカード登録時にルート `GET /` が 404 を返して接続に失敗する不具合を修正**（[#41](https://github.com/Aenvo/MuseLink/issues/41) · [@KenNakanaka](https://github.com/KenNakanaka) 報告）：公開 URL のルートパス `/` に機密情報を含まない最小限の稼働応答を追加し、セキュリティカードの疎通確認を通過して `/agent/v1` のトークン検証へ進めるようにしました。
  - `core/api.rs` のルートルーターへ `GET /`（Axum により `HEAD /` も自動対応）を追加し、旧 `/api/*` の有効・無効にかかわらず `Cache-Control: no-store` 付きで `200 {"ok":true}` を返却します。バージョン・パス・トークン状態は一切露出せず、`allow_unauth` のレート制限（超過時 `429`）を維持し、`POST /` や未定義パスは引き続き `404` とします。
  - 公開疎通チェックは `Stats::hit_public` で計測して認証失敗数やファイル活動統計を汚染しないようにし、`health_probe_audit_states` で初回の `200` を記録しつつ連続する `200` の重複記録を抑制（エラーや再接続時にリセット）。単体テストと実 TCP ループバック契約テスト（`tests/tcp_contract.rs`）も追加しました。
  - `lib.rs` と `service.rs` で起動時の言語初期化を前倒し（OS 言語で仮設定し、`AccessRuntime::open` より前に `desktop-state.json` の保存言語を反映）し、起動直後の構成エラーもユーザー言語で表示されるようにしました。

## [v0.5.4] - 2026-12-06

### 新機能
- **Tailscale HTTPS ポート競合時の自動リロケーションに対応**（[#34](https://github.com/Aenvo/MuseLink/pull/34) · [@andyvandaric](https://github.com/andyvandaric)）：Tailscale Funnel / Serve 起動時に設定済み HTTPS ポートが他サービスで使用中の場合、空き候補ポートへ自動切替して継続稼働し、接続画面・初回ガイド・`/agent/v1/connection` で実稼働ポートと切替元ポートを表示します（保存済みポート設定は上書きしません）。
  - Funnel は設定ポート優先後に `8443` / `443` / `10000` の順で探索し、Serve は設定ポートから最大 10 候補を昇順探索します（空き状態の明示的 `443` は維持し、フォールバック時は `443` を回避）。`POST /agent/v1/connection/switch-request` による本機確認済み切替では確認ポートを固定し、競合時は無断変更せずエラーを返します。
  - `TunnelStatus` / `TunnelObservation` に実行時専用の `effective_https_port` と `relocated_from` を保持し（`desktop-state.json` は未変更）、`reconcile_tunnel` による定期監視でも維持したうえで UI から 4 言語バナーを 1 回だけ表示します。
- **ローカル設定による `exec` 同時実行上限の調整に対応**（[#30](https://github.com/Aenvo/MuseLink/pull/30) · 関連 [#28](https://github.com/Aenvo/MuseLink/issues/28) · [@andyvandaric](https://github.com/andyvandaric)）：ハードコードされていた同時実行上限 4 をローカル `config.json` で設定可能な有界値（既定 8・範囲 1–32）へ変更し、短時間待機をファイル操作スロット外へ移すことで複数エージェント利用時の詰まりを解消しました。
  - `core/config.rs` の `BridgeConfig` に `exec_concurrency_limit` を追加（ローカル設定専用で `/agent/v1/*` やリモート承認からは変更不可、`1..=32` にクランプし無制限モードなし）。`core/exec_runtime.rs` は全トークン共通の上限管理と HTTP `429` 応答を維持します。
  - `agent_exec_submit` の `wait_ms` 待機を `file_jobs` 許可の外側へ移し、`ExecJobStatus::Running && wait_ms != Some(0)` の場合のみ実行するよう限定したため、`AwaitingApproval` は即座に `202` を返し `/read`・`/write`・`/list` を遅延させません。

### 不具合修正・改善
- **Tailscale 初回接続ガイド・事前チェック・ステータス分類の改善**：`HTTPS Certificates` 無効時や Tailscale 未サインイン時に「ポートの競合 / ローカルポート競合」と誤表示される不具合を修正し、接続画面と初回ガイドで Tailscale のサインイン状態および `HTTPS Certificates` を事前に非同期検知して DNS 設定画面への直行ボタンと再検出を提供しました。また未検出ツール名（Tailscale / cloudflared）を明示し、ウィンドウ復帰時に依存関係を自動再検出するようにしました。
  - `src/lib/connection-presentation.ts` と `src/App.tsx` で `!api_up && health === "Conflict"` の場合のみローカルポート競合とし、トンネル設定や前提不足は「接続の確認が必要」として `HTTPS Certificates` 関連エラーに `open_tool_setup("tailscale_dns")` ボタンを付与しました。
  - `src-tauri/src/tunnel.rs`・`service.rs`・`lib.rs` にキャッシュ付き非同期コマンド `check_tailscale_preflight`（`tailscale status --json` の `BackendState` / `CertDomains` を解析）を追加し、Windows の `%ProgramFiles%\Tailscale\tailscale.exe` と `%ProgramFiles(x86)%` 探索を補完。`src/lib/use-bridge.ts` はツール未検出または事前チェック未完了時のウィンドウ復帰で自動再検出します。
  - `src/pages/connection.tsx`・`src/components/setup-guide.tsx`・`src/components/connection-switch-dialog.tsx` および 4 言語 `README*.md` で `MagicDNS` / `HTTPS Certificates` ガイドと DNS 直行リンクを既定の Tailscale Funnel と初回ガイド手順 2 にも展開し、Muse クラウド PC を基準に Tailscale Serve と Funnel の使い分けを明確化しました。
- **ログ・診断機能の P2 強化（監査エラー理由・赤黄リスク階層バッジ・環境スナップショット付きエクスポート・Everything 縮退診断ログ）**：失敗した監査ログと `GET /agent/v1/logs` に伏せ字済みのエラー要因を付与し、ログ画面で赤／黄バッジと実行ログ分類タグを表示、エクスポート出力には環境スナップショットと既定オンのローカルパス／ドメイン伏せ字スイッチを追加、さらに Windows Everything の起動・NTFS 失敗を静かに握りつぶさず記録するようにしました。
  - `core/audit.rs` と `core/api.rs` で `AuditEntry` に任意の `error` フィールドを追加（`code >= 400` 時に伏せ字化・160 文字以内で記録し、`GET /agent/v1/logs`・一覧要約・詳細モーダルへ露出）。
  - `src/pages/logs.tsx` で `Badge` の `danger`（`error` / `5xx` / `401` / `403`）・`warning`（`warning` / その他 `4xx`）を適用し、`info` と HTTP `2xx` を落ち着いた「正常」表示に統一、単一の分類タグと独立した「操作 → 詳細」列および詳細モーダル上部の構造化サマリー（種別・結果・発信元・エンドポイント・パス・サイズ・失敗理由）＋展開済み JSON 表示へ刷新。`src/components/log-export-dialog.tsx` と `src-tauri/src/lib.rs` で JSONL/CSV 先頭に環境スナップショット（バージョン・OS・アーキテクチャ・導入形態・トンネル・ポート・依存・インデックス状態）を付与し、ローカルパス・URL・`*.ts.net`・独自ドメイン・トンネル ID の伏せ字化切替に対応しました。
  - `core/everything.rs` を `RuntimeLogCategory::Index`（60 秒重複抑制）へ接続し、作業ディレクトリ作成失敗・管理／NTFS インスタンスの起動失敗や異常終了・ボリューム検証未完了時に伏せ字済み OS エラーを記録します。
- **ユーザーホームが Junction／シンボリックリンク環境で Agent トークンを保存できない不具合と初回起動時のログ書き込み失敗を修正**（[#40](https://github.com/Aenvo/MuseLink/issues/40) · [@applemoremore](https://github.com/applemoremore) 報告）：Windows の Directory Junction 移行済みプロファイルや Unix のシンボリックリンク配下でも Agent トークン保存・リモート承認設定・インデックスキャッシュ削除・ホーム配下の通常フォルダ許可およびデスクトップ検出が誤ブロックされないようにし、初回起動時にデータフォルダ未作成で `entity not found` になる不具合も解消しました。
  - `core/config.rs`・`profile.rs`・`service.rs`・`core/access_runtime.rs` で OS が返す基準ディレクトリ（`dirs::home_dir()`・`dirs::data_local_dir()`）のみを正規化（通常の Windows ドライブでは `\\?\` 接頭辞を除去）し、許可フォルダやデスクトップ検出でも先頭のホーム接頭辞のみを実パスへ置換します。`.muse-bridge` 自体・認証ファイル・ホーム配下のサブフォルダに置かれた Junction／シンボリックリンクは従来通り `reject_reparse_ancestors` とハンドル検証で厳格に拒否します。
  - `core/audit.rs` の `Audit::append` でファイルを開く前に親ディレクトリを作成（`storage::atomic_write` と同等）して Windows 初回起動時の `server.log` `entity not found` を解消し、Junction／シンボリックリンクおよび親ディレクトリ自動作成の単体テストを追加しました。

## [v0.5.3] - 2026-12-06

### 新機能
- **隔離された Muse 向け診断ログ API（`GET /agent/v1/logs`）**：`~/.muse-bridge` 配下の生ログファイル保護を維持したまま、有効な認証済み Muse は追加設定なしで自身の伏せ字済み監査ログとトンネル／インデックス／状態イベントだけを安全に参照でき、リモート診断を迅速化します。
  - `GET /agent/v1/logs` は有効な認証済み Agent トークンのみ許可（未認証・旧トークン・ヘルスプローブ資格情報は拒否）。監査ログは呼び出し元 `token_id` に厳格限定し、他トークン・`/approval/*`・旧 `/api/*`・`/internal/timed-grant` を除外し、`actor` 内のリモート承認端末 ID・名称も除去します。
  - `Audit` にホワイトリスト制の `RuntimeLogCategory`（`tunnel` / `index` / `health` / `service`）を導入して未分類や内部管理ログを不可視化。URL・ローカルポート・ホスト絶対パス・トークンを伏せ字化し、既定 30 件（最大 50 件）・32 KiB 以下のハード上限（`truncated` 付き）で返却します。
- **Muse 起点・本機確認型のトンネル切替と Cloudflare 手順案内**：認証済み Muse は `GET /agent/v1/connection` で `tailscale_cli_ready` / `cloudflare_configured` 準備フラグ（ドメインや認証情報は非公開）を確認し、`POST /agent/v1/connection/switch-request` で Serve / Funnel / Cloudflare 切替を要求できます。AI による無断切替は不可で、全方向（Funnel → Serve を含む）が PC 側の専用確認ダイアログを経て、確認後約 500ms 遅延で切替を実行します。
  - 有効な `POST /agent/v1/connection/switch-request` は現在のトンネルを切らずに `202 Accepted` を返し、同一トークンから `GET /agent/v1/connection/switch-request/{id}` で結果照会が可能。確認ダイアログには発信元 Muse（旧名・メモ含む）・切替前後方式・公開範囲変化・旧 URL 無効化警告を表示し、リモート `/approval` からの代理承認は禁止しています。
  - Cloudflare 未設定時は直ちに `409 cloudflare_not_configured` と段階的なローカル設定案内を返し（AI 経由で認証情報を渡さない）、`DesktopState` に `saved_cloudflare` を保持して Tailscale へ戻した後も再切替できるようにしました。

### 不具合修正・改善
- **内蔵 API 起動ヘルスプローブの堅牢化と詳細な失敗診断ログ出力**（[#39](https://github.com/Aenvo/MuseLink/issues/39) · [@zzahng87-cell](https://github.com/zzahng87-cell) 報告）：起動時および定期監視のローカルヘルスチェックで TCP FIN を待たず `Content-Length` / `chunked` 受信完了時点で即座に判定するよう改善（`HTTP/1.0` および透過ループバックプロキシ対応）し、失敗時の正確な段階・OS エラーコード・伏せ字済みステータス行を `server.log` に記録するようにしました。
  - `service.rs` の `probe_owned_api` / `probe_owned_agent_api` を `probe_local_http_health` へ統合し、`Host: 127.0.0.1:<port>` と 5 秒タイムアウトを採用。失敗時は `RuntimeLogCategory::Health` で `stage`（`connect` / `write` / `read` / `status` / `body`）・`ErrorKind`・OS エラー番号・受信バイト数・短縮ステータス行のみを記録（トークンや外部本文は非記録）し、6 シナリオのクロスプラットフォーム単体テストを追加しました。
- **接続テスト・Cloudflare トンネル終了・起動エラーの失敗診断ログを拡充し、更新警告フィルタ漏れを修正**：接続テスト失敗、`cloudflared` 異常終了、内蔵 API タスク中断、ポートバインド／起動設定エラー時の伏せ字済み診断詳細を `server.log` へ記録するようにし、更新チェック警告が「エラーと警告」フィルタから漏れる不具合を修正しました。
  - `lib.rs` / `service.rs` で `test_public_connection` 失敗時の段階・HTTP ステータス・下位 IO エラー番号を `RuntimeLogCategory::Health` へ記録（URL や応答本文は非記録）。さらに `service.rs` で `api_task` 終了理由・`TcpListener::bind` の OS エラー番号・起動設定エラーを記録し、`publish()` のログレベルを `Health` 状態に応じて分類（`Down`/`Conflict` は `error`、`Degraded` は `warning`）しました。
  - `tunnel.rs` で `cloudflared` の終了コードと伏せ字済みエラー末尾行（URL・ホストパス・トークンをマスク）を収集し、`edge_ready` も `Host: 127.0.0.1:<port>` と HTTP 応答境界読み取りへ堅牢化。`updater.rs` の 9 箇所の `"warn"` を `"warning"` に統一し、`audit.rs` のロック `.unwrap()` を解消しつつ過去ログの `"warn"` 互換を維持しました。

### エンジニアリング・テスト改善
- **コマンド承認待ちキューのフラッド防止上限を追加**：`POST /agent/v1/exec` の承認待ちキューにトークン別・全体ハード上限を設け、暴走や再試行ループによるデスクトップ承認ダイアログの溢れや他トークンの枯渇を防止しました。
  - `core/exec_runtime.rs` にトークン別最大 8 件（`MAX_PENDING_APPROVALS_PER_TOKEN`）・全体最大 24 件（`MAX_PENDING_APPROVALS`）の上限を実装し、超過時は HTTP `429`（`too many pending approvals; wait for approval or expiry`）を返す単体テストを追加しました。
- **Agent トークンストアの直接単体テストを追加**（[#31](https://github.com/Aenvo/MuseLink/pull/31) · [@andyvandaric](https://github.com/andyvandaric)）：`core/agent_tokens.rs` にハッシュ保存・認証照合・旧トークン移行の冪等性・ストア読込ガード（バージョン・32 件上限・ID 重複・サイズ上限）の単体テストを追加しました。
- **フロントエンド多言語テーブル純度チェックの追加**（[#27](https://github.com/Aenvo/MuseLink/pull/27) · [@andyvandaric](https://github.com/andyvandaric)）：`pnpm build` 実行前に `messages.ts` の英語・日本語・韓国語テーブルへの他言語文字混入を自動検出し、CI 単体テストへ組み込みました。
  - `muse-connector/scripts/check-en-purity.mjs` と `check-en-purity.test.mjs` をマージし、`japanese` のハングル混入・`korean` の仮名混入・0 件パース防止へ拡張のうえ `.github/workflows/windows.yml` で `node --test` を実行します。
- **Tailscale Serve/Funnel タイムアウト・借用マッピング回帰テストを拡充**（[#25](https://github.com/Aenvo/MuseLink/pull/25) · 関連 [#24](https://github.com/Aenvo/MuseLink/issues/24) · [@KammyAugust11](https://github.com/KammyAugust11)）：借用マッピング時の HTTPS 事前確認スキップ、空の `CertDomains`、残りのタイムアウト文言の回帰テストを固定しました。
- **GitHub Actions の Node.js 20 非推奨警告を解消**：非推奨の Node.js 20 向けアクションをネイティブ Node.js 24 対応メジャー版へ更新しました。
  - `.github/workflows/windows.yml`、`release.yml`、`signpath-test.yml` を `actions/checkout@v6`・`actions/setup-node@v6`・`pnpm/action-setup@v6`・`actions/upload-artifact@v7`・`actions/download-artifact@v8` へ更新しました。

## [v0.5.2] - 2026-12-05

### 新機能
- **バックグラウンド自動アップデート確認・3 OS ネイティブデスクトップ通知・トレイからの新バージョン直行**：メインウィンドウをシステムトレイに隠している間もバックグラウンドで更新を確認し、新バージョン検出時に Windows / macOS / Linux のネイティブ通知でお知らせします（同一起動セッション内の重複通知を抑えつつ、アプリ終了・再起動後の次回起動時には再度通知。「設定 → 一般」でオン／オフ可能）。トレイメニューの「新バージョン vX.Y.Z が利用可能」から更新詳細ダイアログを直接開けます。
  - Rust 側の `updater.rs` にバックグラウンドチェッカー（起動 15 秒後に初回確認、成功後は 8 時間間隔、失敗時は 30 分後に再試行）を追加し、`tauri-plugin-notification` と `tray.rs` の動的トレイ項目（Linux AppIndicator のスレッド安全性のため表示切替時のみメインスレッドでメニュー再構築）を連携しました。
  - `DesktopState` に `update_notifications_enabled`（既定オン）を追加して設定画面および 4 言語 UI へ反映し、`use-updater.ts` をバックエンドイベント購読へ移行して、通知やトレイクリック時にウィンドウを前面表示して「アプリ情報 → 更新詳細」へ直行するようにしました。
- **読み取り専用接続姿勢エンドポイント `/agent/v1/connection`**：認証済みの Muse が現在のトンネル方式・公開範囲（`tailnet` / `public`）・HTTPS ポート・リモート承認／PIN 設定状況を読み取り専用で確認でき、セキュリティ設定の点検案内に活用できます。
  - `core/api.rs` と `service.rs` に `GET /agent/v1/connection` を追加（Agent トークン認証のみ許可し、未認証・旧トークン・ヘルスプローブ資格情報は拒否）。`version`・`provider`・`exposure`・`tailnet_only`・`https_port`・`tunnel_enabled`・`desired_enabled`・`remote_approval`（`enabled` / `mode` / `pin_configured`）を返し、ホスト名・トンネル ID・ローカルパスは一切露出しません。4 言語の接続手順（`agent-setup.ts`）にも記載しました。

### 不具合修正・改善
- **Tailscale 1.106.4 以降で「Tailscale 設定構造が不明なため転送を変更しませんでした」と誤判定される不具合を修正**（[#23](https://github.com/Aenvo/MuseLink/issues/23) · [@pansy023](https://github.com/pansy023) 報告）：最新 Tailscale の `ServeConfig` トップレベルキーに対応して接続開始・切替時の誤ブロックを解消し、将来未知キーが現れた場合もトップレベルキー名のみを伏せ字安全に表示します。
  - `tunnel.rs` で公式 `ServeConfig` の全 6 キー（`Web`・`TCP`・`AllowFunnel`・`Services`・`Foreground`・`ETag`）を認識し、`ETag` と `Services` を安全に許容するとともに `Foreground` 内のネスト設定を再帰的に検査して `https_port` 競合を検出します。未知キー検出時はドメインやパスを露出せずソート済みキー名のみ表示し、`i18n.tsx` / `messages.ts` の 4 言語診断と単体テストを追加しました。
- **Tailscale Serve/Funnel 初回有効化時のタイムアウトを修正し HTTPS Certificates 事前確認を追加**（[#24](https://github.com/Aenvo/MuseLink/issues/24) · [@duyulo](https://github.com/duyulo) 報告）：新規 Serve/Funnel マッピング作成前に Tailnet の HTTPS Certificates 有効化状態を事前確認して分かりやすい対処手順を案内するとともに、初回証明書発行に備えて書き込み操作のタイムアウトを 90 秒へ延長し、タイムアウト時に該当サブコマンドを表示します。
  - `tunnel.rs` で新規作成前に `tailscale status --json` の `BackendState == "Running"` および空でない `CertDomains` を検証（未設定時は `configuration_conflict` として無駄な再試行を停止）。`run_cli` を読み取り 15 秒・Cloudflare 書き込み 30 秒・Tailscale `serve`/`funnel` 書き込み 90 秒に分離し、トンネル ID・ホスト名・ローカルポートを露出しないサブコマンド名付きエラーと 4 言語診断・単体テストを追加しました。
- **ログ画面の刷新・全画面コピー通知の統一・概要ページの冗長カード整理**：ログ画面の既定を「すべての種別」統合タイムラインとし、検索欄右側のツールチップ付きヘルスチェック折りたたみアイコン、トラブルシューティング向けの時間プリセット（全期間／5 分／15 分／1 時間／6 時間／今日／24 時間／7 日間）と日付またぎ時の月日表示、20／50／100 件ページネーション、「コマンド実行」「承認履歴」での承認・失効イベント一元表示、詳細ダイアログの右上コピーアイコンとアプリ全体のコピー完了トースト統一、さらにトークン作成・接続済み後の概要ページに残っていた冗長な案内カードの非表示化を行いました。
  - バックエンド `core/api.rs` で `/agent/v1/health` と `/api/health?compact=1` の定常連続 200 の重複ディスク記録を抑制（状態変化・失敗・回復は必ず記録）し、フロントエンド `logs.tsx` / `log-export-dialog.tsx` に `all` / `approvals` 範囲、`アクセス` / `実行` / `承認` バッジ、連続 `health 200` 折りたたみ件数（`×N`）、および `/internal/approval-expired`（408）・期限付き自動承認・双方向承認結果の統一表示を追加しました。
- **SignPath Windows コード署名のリリース CI ゲートと独立テストワークフローを追加**：`.github/workflows/release.yml` にリポジトリ変数で制御する SignPath Authenticode 署名と Tauri `.sig` 再署名手順を組み込み（正式証明書取得前は既定オフでリリースを阻害せず、本番リリースでの `test-signing` 使用も防止）、あわせてリリースを作成せずに `test-signing` を単独検証できる手動実行ワークフロー `.github/workflows/signpath-test.yml` を追加しました。
  - SignPath 有効時は未署名の `MuseLink-<version>-windows-x64-setup.exe` のみを送信し、`Get-AuthenticodeSignature` と SHA256 変化を検証したうえで `tauri signer sign --app-version` により Minisign `.sig` を再生成してから `windows-assets` のアップロードとビルド来歴証明（Attestation）を行います。

## [v0.5.1] - 2026-12-04

### セキュリティ強化
- **未認証承認ステートの最小化、「リモート画面のみ」のローカル許可抑止、および公開トンネル＋PIN 未設定の警告追加**：未認証時の `GET /approval/api/state` は `{"authenticated": false}` のみを返し、ペアリング前にホスト名やモードを露出しません。「リモート画面のみ」モードでは対象 PC 側からのコマンド許可を実際に無効化（閲覧・拒否のみ可）し、誤操作を防ぎます。公開 HTTPS トンネル上でリモート承認を有効化しつつ高リスク確認 PIN が未設定の場合、「接続」および「ファイル権限 → リモート承認」に警告バナーと「PIN を設定」「Serve に切替」直通ボタンを表示します。
  - ペアリングロック時の HTTP 429 応答に `retry_after_sec` を追加して Web 画面で残り秒数を表示。拒否された `decide` 試行（404）および承認カードのタイムアウト失効を監査ログへ記録し（失効レコードには `actor = "expired"` と作成・失効時刻を明記）、外部応答は一貫して 404 を維持します。
  - レベル 3（完全許可）で 4 時間を超える時間指定時はデスクトップ・Web 両方で時間数の再入力確認を必須化し、4 言語 README に「Tailscale Serve 内網＋PIN」の推奨構成を明記しました。`service.rs` と `approval-dialog.tsx` で `remote_only` 有効時のローカル `allow_once` / `allow_session` をブロック（緊急拒否は維持）します。
- **推移的依存 `cookie` を `0.18.3` へ更新してセキュリティアドバイザリに対応**（[#22](https://github.com/Aenvo/MuseLink/issues/22) · [@ujjwalD16](https://github.com/ujjwalD16) 報告）：`Cargo.lock` の Tauri 推移的依存 `cookie` を `0.18.2` から `0.18.3` へ更新し、GHSA-8wcq-xq25-7fhm / RUSTSEC-2026-0594 を解消しました。
  - あわせて報告された Linux GTK3 依存の `glib 0.18.5`（RUSTSEC-2024-0429）も確認済みです。Tauri 2.x 上流の GTK3 バインディング（`gtk 0.18` / `webkit2gtk 2.0`）により現時点では `0.20` へ単独更新できませんが、Windows・macOS ビルドには含まれず、MuseLink は対象となる `glib::VariantStrIter` を呼び出していません。
- **オープンソースコード署名ポリシーを追加**（[#21](https://github.com/Aenvo/MuseLink/pull/21)）：`CODE_SIGNING_POLICY.md` を追加し、4 言語すべての README からリンクしました。

### 不具合修正・改善
- **新規トークンダイアログのボタン配置・コピー表示を修正し、端末一覧余白・セッションページング・接続手順を改善**：新規トークン作成ダイアログの主ボタンを「接続手順をコピー」、副ボタンを「トークンを安全にコピー」へ入れ替え、コピー時のフィードバック欠如とトークンコピー後も「コピー済み」表示が残る不具合を修正しました。「リモート承認端末」一覧の上部余白欠落を修正し、リモート承認 Web 画面のブラウザー言語自動判定（その他は英語）、4 時間フォルダー許可の「期限切れ」表示とページング、および複数トークン名衝突防止・Tailscale Serve 初回検証ガイドを追加しました。
  - `agent-connection.tsx` に接続手順コピー時のトースト通知、ダイアログ内フォーカストラップ対応のフォールバック、2 秒後の自動リセット、およびトークンコピー・ダイアログ閉鎖時の即時状態クリアを追加。`agent-setup.ts` の 4 言語接続手順に別トークン使用中の同名コネクタ上書き防止ルールと Tailscale Serve 初回疎通確認ガイドを追加しました。
  - `remote-approval-panel.tsx` の区切り線と `py-4` 余白を統一し、`remote_approval_api.rs` は `400 {"error":"invalid_decision","allowed":["deny","allow_once","allow_session"]}` を返却。R7（無効時 404・`remote_only` ローカル許可抑止）、R8（クロストークン緊急停止の分離）、およびリモート承認経由での機密環境変数除去の回帰テストを追加しました。

## [v0.5.0] - 2026-12-03

### 新機能
- **クロスデバイス リモートコマンド承認コンソール**：Windows の「ファイル権限」で有効化すると、別の PC やスマートフォンのブラウザーから独立した `/approval` 画面でコマンドを承認でき、「リモート優先 / リモートのみ / 両方同時通知」のルーティング、3 分間有効なワンタイムペアリングコード、任意の独立承認 PIN に対応しました。
  - 既存の HTTPS トンネル（Tailscale Serve の Tailnet 限定・Tailscale Funnel・Cloudflare 名前付きトンネル）上に `/approval` をマウントし、既定はオフ（404）です。`Authorization` ヘッダー付きリクエストを拒否して Muse `agent-token` と完全分離し、`HttpOnly; SameSite=Strict` セッション Cookie（`mas_`）と `X-MuseLink-CSRF` で保護します。`remote-approval.json` にはソルト付きハッシュと 10 万回反復 PIN ハッシュのみ保存します（機密パス保護および `mas_` ログ伏せ字対象）。
  - リアルタイム・ロングポーリング（`/approval/api/poll`＋6 秒の再接続猶予）で承認待ち・直近 30 件の実行履歴（Web コンソールでは 5 件ごとにページ分割）・4 時間セッション・期限付き自動承認を同期し、単一 Muse トークンの L1 緊急無効化を提供します（対象 PC の許可フォルダー範囲をリモートから拡大することはできません）。デスクトップ・Web 共通で承認タイムアウトを 3 分（180 秒）へ統一し、4 言語の接続手順を更新しました。
- **段階別の期限付き自動承認と読み取り専用診断の緩和**：「レベル 2・サンドボックス内」および「レベル 3・高リスク完全自動」（15 / 30 / 60 分プリセットまたは最大 24 時間の時間指定）を追加し、構造化リスク警告・免責確認ダイアログ、両端の常駐カウントダウン警告バナー、ワンクリック「取り消して中断」を備えました。あわせて純粋な読み取り専用 Windows 診断コマンドをセッション確認へ緩和しました。
  - `exec_policy.rs` で読み取り専用の `sc query`/`qc`・`reg query`・`wevtutil qe`/`gl`/`el`・`driverquery`・`systeminfo` および読み取り専用 PowerShell レジストリ参照を `RiskTier::Session`（`system_diag_readonly` タグ）とし、変更・エクスポート・複数コマンド連結は引き続き `Always` を維持します。
  - 期限付き自動承認は Muse トークン単位・メモリ限定（再起動・接続一時停止・コマンド実行オフ・トークン無効化で即消去）で、レベル 2 では高リスク・非サンドボックス・難読化・ダウンロード即実行を引き続き手動確認とし、レベル 3 は期限内に対象トークンの全コマンドを自動承認しつつ完全な監査ログを記録します。デスクトップとリモート承認画面の 4 言語対応およびトレイツールチップ連動を実装しました。

### 不具合修正と改善
- **アップデート後に初回設定ガイドが再表示され、接続ページから閉じても右下が消えない不具合を修正**：「接続」ページで「ガイドを閉じる」をクリックすると右下のフローティングガイドが完全に非表示となり復元フラグも消去されます。設定が未完了の場合はボタンが「設定ガイドを続ける」に切り替わり、すでに接続済みのデバイスでは再起動・更新後に再表示されなくなります。
  - `App.tsx` に `"hidden"` 状態と `dismissGuide()` を追加し、Muse 接続済み環境では残留した `localStorage` 復元フラグを自動消去するよう改善しました。`connection.tsx`・`overview.tsx` および `messages.ts` の 4 言語に「設定ガイドを続ける」状態を追加しました。
- **日本語ローカライズの品質改善**（[#20](https://github.com/Aenvo/MuseLink/pull/20) · [@ozekimasaki](https://github.com/ozekimasaki)）：日本語 UI のフォントスタックをロケール対応に修正し、中国語由来の「本機」表記とコネクタ名「Muse 本機ファイル」を自然な日本語に改め、README.ja.md の技術記述を英語版・実装と一致させました。
  - `index.css` に `:lang(ja)` / `:lang(ko)` 別のフォントスタックを追加し、Windows で日本語・韓国語が Microsoft YaHei の中国語字形で表示される問題を修正しました。
  - `agent-setup.ts` のコネクタ表示名を「Muse ローカルファイル」（英語: Muse Local Files）に統一。`messages.ts` 日本語カタログの「本機」7 件を「このコンピューター」に修正し、翻訳調の表現を調整、Tailscale のサインイン用語を「サインイン」に統一しました。
  - `README.ja.md` に SHA-256 派生ワークスペース SID、Windows JobObject 経由の管理下子プロセス回収、4 MiB チャンク推奨のトンネル安定性理由を補完しました。

## [v0.4.1] - 2026-12-01

### 新機能
- **韓国語（한국어）UI およびドキュメント対応を追加**（[#19](https://github.com/Aenvo/MuseLink/pull/19) · ネイティブ校正 [@mingyu_wtf](https://x.com/mingyu_wtf)）：「設定 → 一般 → 表示言語」から韓国語を選択できるようになり、OS ロケールが韓国語の場合は自動選択され、韓国語版の README・変更履歴も同期収録されました。
  - フロントエンド（`i18n.tsx`・`messages.ts`・`agent-setup.ts`・`settings.tsx`・`logs.tsx`・`changelog-dialog.tsx`）と Rust 側（`profile.rs`・`tray.rs`・`lib.rs`・`updater.rs`）に `ko` ロケールを組み込み、`README.ko.md`・`CHANGELOG.ko.md` を追加するとともに `generate-release-notes.ps1` の韓国語優先度と macOS 案内を整備しました。
  - 韓国語ネイティブ校正で全 911 件の UI 文言と主要 7 画面を確認し、266 件を改善しました。説明・通知は `~합니다`、依頼は `~해 주세요`、確認は `~하시겠습니까?` に統一し、硬い印象の `~하십시오` 91 件を置き換え、「選択したフォルダーを開けません」「Cloudflare エッジに接続しました」などの誤訳を修正、`메인 창`・`일시 중지`・`데스크톱`・`인덱스` などの用語を統一しました。

### 不具合修正と改善
- **Linux AppImage のファイル名標準化と AppImageUpdate（`.zsync`）対応**：Linux AppImage の公開ファイル名を `MuseLink-<version>-x86_64.AppImage` に改め、標準の `gh-releases-zsync` 更新情報を埋め込むとともに `.zsync` ファイルを同時配布するようにしました。
  - `.github/workflows/release.yml`・`generate-updater-manifest.ps1`・`generate-release-notes.ps1` および各言語 `README*.md` を更新し、`.upd_info` セクションの検証／埋め込み後に Minisign `.sig` を整合させたうえで `MuseLink-<version>-x86_64.AppImage.zsync` を生成し、`SHA256SUMS.txt` とリリース資産へ追加しました。

## [v0.4.0] - 2026-11-30

### 新機能
- **複数 Muse 向けの個別専用トークン、細かな権限絞り込み、Muse 名の自動同期**（[#5](https://github.com/Aenvo/MuseLink/issues/5) を解決）：1 台のホストで複数の Muse にそれぞれ独立した専用トークンを発行し、操作・フォルダー範囲の個別制限、他クライアントへ影響しない個別の有効化／ローテーション／取り消し、`POST /agent/v1/client/identity` による Muse 名同期（AI が変更できないローカルメモと併用）に対応しました。
  - **ハッシュのみ保存と初回接続前のメモリ一時コピー**：`core/agent_tokens.rs` と `agent-tokens.json`（機密パス保護および Unix `0600` 権限保護対象）を追加し、ディスクには SHA-256 ハッシュと伏せ字ヒント（`mfa_ab12…xy89`）のみ保存します。新規作成または個別ローテーションした平文はプロセス内メモリのみに一時保持され（ディスクへは書き込まれません）、Muse が初回接続するかアプリを再起動するまでは一覧から「トークンをコピー」してプライバシー保護クリップボードへコピーできます。従来の平文 `agent-token` は起動時に自動でハッシュ保存へ移行して旧ファイルを削除するため既存接続は切れません。ヘルスチェックには `GET /agent/v1/health` のみ許可する 30 秒間のメモリ限定プローブ資格情報を使用します。
  - **権限の積集合・ツリー型フォルダー選択・トークン単位のコマンド実行分離**：各トークンで全体のファイル権限を上限として `search` / `read` / `write` / `exec`（全体でオフの項目は無効化＋ホバーツールチップ表示）および許可済みフォルダー／サブフォルダーのツリー選択（パスをクリックしてファイルマネージャー／Finder で開く機能付き）を設定でき、`/agent/v1/roots`・`locations/desktop`・ファイル読み書き・検索（スコープ別キャッシュ分離）へ反映されます。コマンドジョブ、承認ダイアログ（Muse 名・改ざん不可のローカルメモ・旧名注意・クリック可能な対象ディレクトリ・コマンドコピーボタン・「このプロジェクトを一時許可」のツールチップを表示）、セッション許可は `token_id` ごとに分離され、1 つのトークンを停止・ローテーション・取り消しても他の Muse には影響しません。
  - **Muse 名同期と監査の呼び出し元識別**：制御文字・BiDi 偽装文字を拒否し毎分 5 回に制限する `POST /agent/v1/client/identity` を追加し、各トークンの実効権限に合わせて動的に組み立てる接続手順に初回同期と改名時の確認ルールを組み込みました。監査ログおよび CSV エクスポートに `token_name` / `token_id` と承認主体予約フィールドを追加し、「接続」のトークン一覧管理と「設定 → データ」からの導線を 3 言語で整備しました。

## [v0.3.4] - 2026-11-29

### 新機能
- **macOS の Spotlight 高速ファイル検索と自動フォールバック**（[#17](https://github.com/Aenvo/MuseLink/pull/17) · [@Acrabxie](https://github.com/Acrabxie)）：macOS では許可済みフォルダーに限定したシステム標準 Spotlight（`/usr/bin/mdfind`）検索を優先し、未インデックスのフォルダーや候補上限超過時は内蔵ディレクトリ走査インデックスへ自動フォールバックします。
  - `core/spotlight.rs` を追加して `search.rs`・`access_runtime.rs`（`search_spotlight`、`sp-` カーソル）へ統合しました。標準出力の並列読み取りによるパイプ詰まり防止、キャンセル・タイムアウト中断、引用符とワイルドカードのエスケープ、`OsStr` による非破壊パス復元、大文字小文字区別ボリュームでの厳密重複排除、およびキャッシュ付きのサンプル到達検証により、未インデックス領域で空結果が誤返却される問題を防ぎます。
  - macOS の「設定 → データ」で準備完了時に「Spotlight インデックスの準備ができました」を表示するよう 3 言語を同期し、Windows 以外で `open_tool_setup("everything")` を呼んだ際の案内も整備しました。
- **Agent 書き込みの条件付きバージョン検証を追加**：一括 JSON 読み取りおよび書き込み応答で内容ハッシュ `edit_version` を返すようになり、書き込み時に `if_version` を指定することで同一インスタンス内の同時編集による上書きを防げます。
  - `/agent/v1/read`（一括 JSON）と `/agent/v1/write` の成功応答に `sha256-...` 形式の `edit_version` を追加しました。`if_version` 指定時はインスタンス内の `file_commits` 排他ロックのもとで実ファイルハッシュ（16 進大文字小文字を区別せず）を検証し、不一致またはファイル不在なら HTTP 412 を返します（`null` は無条件書き込み、不正形式は HTTP 400）。3 言語の Muse 接続手順も更新しました。

### 不具合修正と改善
- **Tailscale 診断情報の強化、Unix パス仕様の適正化、macOS CI カバレッジ拡充**（[#17](https://github.com/Aenvo/MuseLink/pull/17) · [@Acrabxie](https://github.com/Acrabxie)）：Tailscale の設定解析・実行エラーに使用バイナリパス・出力抜粋・複数行メッセージ（Funnel の初回認証リンクを含む）を表示するようにし、Unix 環境で正当なファイル名とシンボリックリンク脱出テストを整備し、CI で macOS Universal の両アーキテクチャを検証します。
  - `tunnel.rs` でエラー時に標準エラー（空の場合は標準出力）から最大 3 行を保持し、JSON 解析失敗時に実行ファイルパスと出力抜粋を添付しつつ、公式 `Tailscale.app` と Homebrew CLI の検出を維持して `~/.local/bin` 候補を追加しました。
  - `path_guard.rs` でバックスラッシュ区切り・ドライブ/UNC・ADS コロン・末尾ドット/空白・Windows 予約デバイス名を Windows 限定とし、`api.rs` で macOS / Linux 向け `symlink_escape` テストを有効化。`build.rs` に `icons/icon.icns` 監視を追加し、`.github/workflows/windows.yml` の macOS ジョブで `aarch64-apple-darwin` と `x86_64-apple-darwin` の `cargo check` を実行するようにしました。
- **接続障害時の継続リトライ復旧と Cloudflare エッジ接続診断を改善**：一時的な障害では 5 回で諦めずバックオフしながら再試行を続け、ポートや転送設定の競合時は「今すぐ再試行」から手動復帰でき、Cloudflare 名前付きトンネルでは実際のエッジ接続状態とエラー分類を確認できます。
  - スーパーバイザーの 5 回リトライ上限を撤廃し、`15s → 30s → 60s → 120s` の上限付きバックオフへ変更。ポート／設定競合（`Health::Conflict` で自動再試行を停止）と一時障害を区別し、メンテナンス中・終了中の `toggle(true)` を適切に拒否します。
  - 管理下の `cloudflared` を `--loglevel info --metrics 127.0.0.1:0` で起動し、起動直後に短時間待機してからローカル `/ready`（`readyConnections > 0`）を検証。DNS・エッジ・オリジン接続エラーの分類と時刻のみを保持し（生ログは記録せず）、異常終了後の自動再起動時もエッジ復旧まで直前の診断を保持します。「接続」画面にプロセス状態・エッジ接続・本機検証時刻・「今すぐ再試行」を整備しました。
- **認証済み軽量ヘルスチェックの分離**：ローカル帰属確認とエンドポイント検証を固定サイズの専用ヘルスチェックへ切り替え、許可フォルダー数が増えても応答サイズ上限で失敗しないようにしました。
  - `GET /agent/v1/health`（`{"ok": true, "version": "1"}`）と旧版向け `GET /api/health?compact=1` を追加し、`probe_owned_agent_api`・`probe_owned_api`・`test_public_connection` を切り替えました（監査ログへは引き続き記録し、ファイル活動カウントには加算しません）。
- **クロスプラットフォーム初期設定ガイド・ホスト名提案・コマンド実行のプラットフォーム制御**：macOS / Linux でもホスト名を自動提案して OS 別の Tailscale ヘルプを開けるようになり、コマンド実行は Windows かつ読み書き可能な許可範囲がある場合のみ Muse へ案内します。
  - Unix 環境で `libc::gethostname` から既定デバイス名を提案し、`open_tool_setup` に Linux 向け Tailscale ダウンロード／導入ガイド URL を追加。初期設定ガイドの Windows 固定文言を Funnel / Serve / Cloudflare に合わせた案内へ改めました。
  - `ExecRuntime::available` とスナップショットの `exec_supported` / `exec_available`（ユーザー設定トグルの `exec_enabled` と明確に分離）を追加し、`GET /agent/v1/roots` に `exec` フィールドを付与。Windows 以外では旧設定を無効化し `set_exec_enabled(true)` を拒否します。
- **大文字小文字を区別するボリュームでのフォルダー識別重複チェック**：フォルダー選択時にパスの小文字化比較ではなくファイルシステム上の識別情報で重複判定するよう改め、`Project` と `project` を個別に許可できるようにしました。
  - `core/handle` に一時的な `(volume, object)` ディレクトリ識別子を追加し、`pick_directory` で同一フォルダー再選択時に既存のパス表記を維持するとともに、`AccessRuntime::validate` で同一フォルダーを指す重複別名を拒否します（設定ファイル形式の変更なし）。
- **起動時の自動アップデート確認が途中でキャンセルされ新バージョン通知が表示されない不具合を修正**：macOS / Windows / Linux の全プラットフォームで起動時に自動で最新リリースを確認して通知するようになり、トレイ常駐中やスリープ／オフライン復帰後もクールダウン周期に従って再確認します。
  - フロントエンドの `useUpdater` が `snapshot` 全体へ依存したまま 4 秒タイマー実行前に `autoChecked` を立てていた競合を修正（起動直後の `bridge-snapshot` 通知や 1.5 秒のインデックスポーリングでクリーンアップが走り、タイマーが破棄されて初回確認が永久にスキップされていました）。
  - 純粋関数のスケジュール制御（`updater-schedule.ts`）を切り出し、ウィンドウ表示状態・クールダウン（成功後 6 時間／サイレント失敗後 10 分）・`online` 復帰再試行・フォーカス復帰確認を統合。トレイ格納中はタイマーを動かさず、サイレント確認失敗で既知の更新通知を消去せず、サイレント確認中の手動「アップデートを確認」は進行中リクエストを再利用して手動フィードバックへ昇格します。
  - 上部ナビゲーションの「このアプリについて」タブに新バージョン通知ドットを追加し、`updater.rs` に非 200 ステータス・読取中断・マニフェスト解析失敗の警告ログと、開発ビルド限定のクロスプラットフォーム検証用 `auto_update_check_enabled` フラグ（本番ビルドでは無効化）を整備しました。

### セキュリティと安定性の強化
- **ファイル権限縮小時のコマンド即時停止と起動前再検証**（[#18](https://github.com/Aenvo/MuseLink/pull/18)）：ファイル権限を縮小して保存すると、権限を失ったプロジェクトの承認待ち・セッション許可・実行中コマンド（子プロセスツリーを含む）が即座に停止し、他の許可済みプロジェクトはそのまま継続します。
  - `AccessRuntime::save_and_reconcile` の書き込みロック内で `ExecRuntime::reconcile_access` を同期実行し、`run_process` のプロセス起動直前まで `legacy_requests` 読み取りロックを保持して再検証することで、承認から起動までの競合を解消しました。機密な書き込み保護ディレクトリに対する `Operation::Write` 判定もあわせて厳格化しています。
- **Linux / macOS の認証情報ディレクトリとトークンファイルの権限を強化**（[#18](https://github.com/Aenvo/MuseLink/pull/18)）：Unix 環境で専用ディレクトリ `~/.muse-bridge` を `0700`、トークンファイルを `0600` の所有者限定権限で保護し、既存環境もトークン値を変えずに読み込み時に自動移行します。
  - `core/token/private.rs` を追加し、`O_DIRECTORY | O_NOFOLLOW`・`openat` / `renameat`・UID および `nlink == 1` 検証によってシンボリックリンク・ハードリンク・他ユーザー所有のファイルを拒否します。macOS では拡張 ACL が付与されている場合に除去（ACL 非対応ボリュームでは安全にスキップ）し、`agent-token` 読み込み失敗時は旧 API 移行へフォールバックせず起動をブロックします。
- **手動構成および外部変更された Tailscale Serve / Funnel 転送を保護**（[#18](https://github.com/Aenvo/MuseLink/pull/18)）：既存の手動マッピングを借用している場合、一時停止や終了時はローカル API のみ停止し、手動設定や外部で変更された転送ルールを削除せず保持します。
  - トンネル所有状態を `Borrowed` と `Created(mapping)` に分離して `tunnel-owner-v2.json` へ保存（旧 `tunnel-owner.json` は自動削除の根拠にしません）。`stop()` はアプリ作成時のスナップショットと完全一致する場合のみ `off` を実行し、借用または外部変更により保持した際は明確な通知を表示します。
- **旧 `/api/write` で文字列 `content` の明示指定を必須化**（[#18](https://github.com/Aenvo/MuseLink/pull/18)）：`content` を欠くリクエストは HTTP 400 で拒否して元のファイルを保持し、意図しない 0 バイト切り詰めを防ぎます（空ファイルを書く場合は `"content": ""` を指定してください）。
- **リリースワークフローを検証済みの同一タグコミットへ固定**（[#18](https://github.com/Aenvo/MuseLink/pull/18)）：タグ push と手動実行の双方でタグ・3 つのマニフェストのバージョン・多言語変更履歴を事前検証し、すべてのプラットフォーム成果物・更新マニフェスト・リリースノートを同一コミットから生成します。
  - `muse-connector/scripts/resolve-release-source.ps1` と回帰テスト `muse-connector/tests/release_source.py` を追加し、`generate-release-notes.ps1` のリンク先を検証済みコミット SHA に固定しました。あわせて CI（`.github/workflows/windows.yml`）に Linux / macOS の Rust テストとリリース元検証テストを追加しています。

## [v0.3.3] - 2026-11-28

### 改善と新機能
- **Tailscale Serve（Tailnet 内のみ・非公開）接続方式と HTTPS ポート設定を追加**：Muse 側と接続先が同一 Tailnet にある場合、「接続」から Tailscale Serve を選ぶだけでインターネットへ公開せず HTTPS 転送を自動管理でき、ポート 443 が他サービスで使用中の場合も別ポートへ変更できます。
  - `tailscale_serve` プロバイダーと `https_port` 設定（`tunnel.rs`、`profile.rs`、`service.rs`）を追加：Tailscale Funnel は `443`（既定）・`8443`・`10000`、Tailscale Serve は `443`・`8443`・`10000` および任意のポート（`1–65535`）に対応します。選択したポート単位で `--https=<port>` の起動・停止と排他チェックを行い、別ポートのサービスに影響を与えず、手動構成済みの同一ポート `tailscale serve` もそのまま引き継ぎます（443 はポート省略、その他は `:port` を保持）。
  - **誤公開を防ぐ双方向ガード**：`Tailscale Funnel` モードで選択ポートに同一ローカルポート向けの `tailscale serve` 設定を検出した場合は、自動で公開 Funnel へ昇格させず切り替えを案内します。逆に `Tailscale Serve` モードでも、そのポートで公開 Funnel が有効な場合は非公開モードとしての引き継ぎを拒否します。
  - 「接続」画面に HTTPS ポート選択、常時表示のプロバイダー説明、Tailnet 内接続ガイドカード（MagicDNS / HTTPS Certificates のツールチップと Tailscale DNS 管理画面へのリンク付き）を追加し、概要・初回設定ガイド・接続テストの 3 言語文言を統一しました。

### セキュリティと安定性の強化
- **コマンド承認における難読化フラグとダウンロード＆即時実行（download cradle）の検知を強化**（[#15](https://github.com/Aenvo/MuseLink/pull/15) · [@KammyAugust11](https://github.com/KammyAugust11)）：PowerShell の `-EncodedCommand` 省略形およびダウンロード内容を直接実行するパターンを検知し、セッション許可ではなく常に単回承認を必須化しました。
  - `-ec` および長めの `-EncodedCommand` 前方一致（`-enc`・`-enco` など）を常時検知しつつ、短い省略形（`-e`・`-en`）は `powershell` / `pwsh` 呼び出しの引数に限定し、`pip install -e .`・`rg -e`・`node -e` などの通常の開発コマンドの誤検知を防ぎました。
  - 新規リスクタグ `download_cradle` と 3 言語の承認ダイアログ表示を追加し、`Net.WebClient`（`DownloadString` / `DownloadData` / `DownloadFile`）や `Invoke-WebRequest` / `iwr` / `Invoke-RestMethod` / `irm` / `curl` / `wget` と `iex`・インタプリターへのパイプ実行を検知します（ファイルへの単純なダウンロードは影響を受けません）。
- **コマンド実行子プロセスから認証情報系の環境変数を既定で除去**（[#14](https://github.com/Aenvo/MuseLink/pull/14) · [@KammyAugust11](https://github.com/KammyAugust11)）：サンドボックス子プロセスの環境構築時に、一般的なサードパーティ製トークンやシークレット系の環境変数を自動で除外し、ホスト環境の認証情報が実行コマンドから読み取られるのを防ぎます。
  - プラットフォーム非依存の `core/env_scrub.rs` を追加して `sandbox.rs` の `build_clean_env` に組み込み、変数名のみを大文字・小文字区別なしで判定します（`GITHUB_TOKEN`・`AWS_SECRET_ACCESS_KEY`・`OPENAI_API_KEY` などの一覧と `TOKEN` / `SECRET` / `PASSWORD` / `PASSWD` / `API_KEY` / `APIKEY` / `PRIVATE_KEY` / `ACCESS_KEY` / `CREDENTIAL` を含む変数名を除外し、値は一切読み取り・記録しません。`PATH`・`SystemRoot`・`TEMP` などの必須変数は維持されます）。
- **リリース成果物にビルド来歴証明（Build Provenance Attestation）を追加**（[#16](https://github.com/Aenvo/MuseLink/pull/16) · [@KammyAugust11](https://github.com/KammyAugust11)）：リリースワークフローで Windows / Linux / macOS の各配布アセットに対する GitHub ビルド来歴証明を生成するようになり、ダウンロードしたバイナリが本リポジトリのソースコードから GitHub Actions 上でビルドされ、差し替えや改ざんが行われていないことを `gh attestation verify` で検証できるようになりました。

## [v0.3.2] - 2026-11-28

### 改善と新機能
- **初回起動時のシステム言語自動検出（中国語・日本語以外は英語を既定）**：初回起動時に OS の表示言語を自動判定し（簡体字・繁体字中国語は簡体字中国語、日本語は日本語、それ以外の言語環境は English を既定表示）、「設定 → 一般」で手動変更した後は選択した言語を固定保持します。
  - **3 プラットフォームのネイティブ言語取得**：Windows は `GetUserPreferredUILanguages` / `GetUserDefaultLocaleName`、macOS は `NSLocale.preferredLanguages`（Finder 起動時に `LANG` が未設定でも動作）、Linux は `LC_ALL` → `LC_MESSAGES` → `LANG` および `LANGUAGE`（`C` / `POSIX` 時は無視して英語へフォールバック）で判定します。
  - **初回セットアップ整合性と英語フォールバック統一**：自動検出結果は設定保存前には `desktop-state.json` へ先行書き込みせず `fresh_setup` フローを維持し、ウィンドウ初期タイトル・HTML 既定言語・スナップショット読込前フォールバック・Windows NSIS インストーラー既定フォールバックも英語基準に統一しました。
- **アプリ内変更履歴の階層表示と日本語ログのネイティブ対応**：「このアプリについて → 変更履歴 / リリースノート」はデフォルトで要点を簡潔に表示し、バージョンごとにワンクリックで詳細を展開できるようになりました。日本語 UI でも日本語の変更履歴を直接表示します。
  - `CHANGELOG.ja.md` を追加し、日本語 UI のアプリ内ダイアログおよび GitHub リンクでの英語フォールバックを解消しました。
  - CI・リリースワークフローをすべての `CHANGELOG*.md`・`README*.md` を自動検出する構成へ拡張し、言語間のバージョン整合性チェックと全言語リリースノートの自動生成に対応しました。

### セキュリティと安定性の強化
- **旧 `/api` 互換インターフェースを既定オフ化し、「設定 → 互換性」から必要に応じて有効化可能に**（[#10](https://github.com/Aenvo/MuseLink/pull/10) · [@KammyAugust11](https://github.com/KammyAugust11)）：新規インストールおよび `/agent/v1` 利用中の環境では既定で旧 `/api/*` を 404 として公開トークンの露出面を縮小し、旧 File Bridge のみを利用中の環境はアップグレード後も自動で互換性を維持します。
  - **既存ユーザーの精密移行と初回状態の保護**：`desktop-state.json` に `legacy_api_enabled` が未記録の場合、既存の `config.json`・`token` があり `agent-token` 未発行の旧 File Bridge 環境のみ自動でオンを維持します（`desktop-state.json` は先行作成しません）。新規の指定フォルダー設定では旧 `config.json` / `token` を生成しなくなりました。
  - **「設定 → 互換性」カードとライフサイクル整備**：「設定 → 互換性」に互換スイッチ（既存の旧設定または指定フォルダー権限がある場合のみ有効化でき、ドライブ全体モードへは拡張しません）と旧トークンのローテーション／フォルダー表示を追加。オフ時もローカルの旧トークンファイルは保持し、有効な接続面がなくなった場合は自動で接続を一時停止します。
  - **ヘルスチェック整合とレート制限・統計の一貫性**：無効化された `/api/*` は認証前に 404 を返してファイルアクティビティ統計を汚染せず、未認証レート制限は維持します。内蔵ヘルスチェックは Agent トークンがある場合に `/agent/v1/roots` の JSON 応答を検証し、旧サービスの引き継ぎ時は旧 API を自動で有効化（ロールバック時に復元）します。
- **デフォルトの認証情報保護範囲を拡大**（[#9](https://github.com/Aenvo/MuseLink/pull/9) · [@KammyAugust11](https://github.com/KammyAugust11)）：主要なクラウド・コンテナ認証情報フォルダやブラウザのログイン情報ストアをデフォルトで読み取り・検索・書き込みから保護し、ドライブ全体やホームディレクトリの許可時にも漏えいを防ぎます。
  - `.npmrc`・`.pypirc` を書き込み保護のみから全面保護へ引き上げ、`.docker`・`.kube`・`.azure`・gcloud 認証情報ディレクトリを追加しました。
  - 各プラットフォームのブラウザ認証情報ストアを保護対象に追加しました：Windows（Chrome / Edge の `User Data`・Firefox の `Profiles`）、macOS（既存の `~/Library/Keychains` に加え Application Support 配下の Chrome / Edge / Firefox）、Linux（`google-chrome` / `chromium` / `microsoft-edge`・`.mozilla/firefox`）。

## [v0.3.1] - 2026-11-27

### 不具合修正とクロスプラットフォーム対応
- **全プラットフォームで「専用トークンをコピー」が失敗する問題を修正**（[#12](https://github.com/Aenvo/MuseLink/pull/12)）：macOS のネイティブ秘密クリップボード、Linux のシステムクリップボード連携、Windows の競合リトライおよび詳細な失敗表示を実装しました。
  - **macOS ネイティブ秘密クリップボード**：AppKit の `NSPasteboard` に `org.nspasteboard.ConcealedType`・`org.nspasteboard.TransientType` と `CurrentHostOnly` を付与し、履歴ツールへの記録やユニバーサルクリップボード同期を防止しました。
  - **Linux クリップボード対応**：`wl-copy` / `xclip` / `xsel` の標準入力経由で安全に書き込み、コマンドライン引数へのトークン露出とバックグラウンドデーモンによるハングを防止しました。
  - **Windows クリップボードの安定性とプライバシー強化**：`OpenClipboard` に短いバックオフリトライを追加して一時占有による競合を緩和し、`ExcludeClipboardContentFromMonitorProcessing`・`CanIncludeInClipboardHistory`・`CanUploadClipboardData` を 4 バイト `DWORD(0)` 形式で統一しました。
  - **詳細な失敗原因の表示**：初回ガイドと接続カードで失敗原因を 3 言語表示し、「トークンファイルの場所を開く」フォールバック導線を維持しました。
- **macOS / Linux の「ローカルドライブ管理（フルアクセス）」で HTTP 403 になりデスクトップを読み取れない問題を修正**（[#12](https://github.com/Aenvo/MuseLink/pull/12)）：システムルート `/` の検出、Unix 機密パス保護、macOS プライバシー設定導線を整備しました。
  - **Unix ローカルルート検出と検証**：macOS / Linux の `fixed_local_roots()` で `root`（`/`）を返すようにし、エイリアス検証とドライブ選択 UI（「システムルート（/）」）を更新、空ルートマップをフェイルクローズ拒否して `/agent/v1/roots` と `/agent/v1/locations/desktop` の 403 を解消しました。
  - **macOS / Linux の機密パス保護と安全な検索除外境界**：macOS の `~/Library/Keychains` を全面保護し、システムディレクトリ・自動起動（`~/Library/LaunchAgents`・`~/.config/autostart`）・ログインシェル設定（`.zprofile` / `.zshenv` / `.bash_profile`）・`.app` バンドルをデフォルト書き込み保護にしました。バックグラウンド検索からは macOS の `/System`・`/Library`・`/Applications`・`/usr`・`/bin`・`/sbin`・`/private`・`~/Library`（iCloud や他アプリコンテナの TCC 確認連鎖を回避）・写真ライブラリ・`/dev`・非ローカル `/Volumes/*`、Linux の `/proc`・`/sys`・`/dev`・`/run` を除外しました（直接パス読み取りは可能）。
  - **macOS プライバシー権限（TCC）体験とエラー応答の改善**：インデックス前にデスクトップ・書類・ダウンロードを事前プローブし、「フルディスクアクセス設定を開く」ワンクリックボタンを追加。3 言語の接続手順表記を中立化し、`PermissionDenied` を操作案内付きの HTTP 403 にマッピングしました。
- **README の Windows サンドボックス境界記述を修正し 3 言語メタデータを同期**（[#11](https://github.com/Aenvo/MuseLink/pull/11) · [@KammyAugust11](https://github.com/KammyAugust11)）：サンドボックスのタイムアウト制御と `Everyone` / `RESTRICTED` SID の書き込み範囲の記述を正確化し、日英中のヘッダー・プラットフォームバッジ・パッケージメタデータを同期しました。

## [v0.3.0] - 2026-11-27

### 新機能
- **アプリ内自動更新と同期変更履歴ダイアログ**：起動時のサイレント確認、署名検証付きのワンクリック更新（Windows インストーラー版 & Linux AppImage）、アプリ内での変更履歴閲覧に対応しました。
  - **ワンクリック確認と再起動更新**：静的 `latest.json` とコンパイル時固定の Minisign 公開鍵で検証（レート制限のある REST API は不使用）。右下の通知カードと緑色の進捗バーで既存接続を保ったままダウンロードし、サービス（Windows 同梱 `Everything.exe` を含む）を安全に停止して自動再起動します。Windows ポータブル版・Linux `.deb`・macOS / ソースビルドも同じ `latest.json` で通知・詳細表示・直行リンクを提供します。
  - **アプリ内変更履歴ダイアログ**：「このアプリについて」に「変更履歴」「GitHub」「更新を確認」を配置し、同梱コピーで即時表示しつつバックグラウンドで GitHub 最新ログへ同期します。
  - **3 プラットフォーム自動リリースパイプライン**：`.github/workflows/release.yml` と `generate-updater-manifest.ps1` を追加し、`v*` タグで 3 プラットフォームのビルド・テストと `latest.json`・`SHA256SUMS.txt` 生成を自動化しました。
- **Linux および macOS（Apple Silicon & Intel）に対応**（[#3](https://github.com/Aenvo/MuseLink/pull/3)・[#7](https://github.com/Aenvo/MuseLink/pull/7) · [@eightman999](https://github.com/eightman999)、[#6](https://github.com/Aenvo/MuseLink/issues/6) を解決）：3 プラットフォームすべてでファイル API と Tailscale / Cloudflare トンネル設定が動作し、ビルド済みパッケージを提供します。
  - **Linux 対応**：ファイル API（検索 / 一覧 / 読み取り / 書き込み / フォルダ作成）とトンネル設定をカバーし、署名済み AppImage と `.deb` を提供します（ローカルコマンド実行は Windows 専用）。
  - **macOS 対応**：Universal `.dmg` / `.app.zip` を提供し、`Tailscale.app` と Homebrew を自動検出します。Apple 公証未実施のため初回起動時は「システム設定 → プライバシーとセキュリティ」で許可が必要です（ローカルコマンド実行は Windows 専用）。
- **日本語ローカライズ（`ja`）を追加**（[#8](https://github.com/Aenvo/MuseLink/pull/8) · [@eightman999](https://github.com/eightman999)）：UI 全体、システムトレイ、Muse 接続手順、日本語 README に対応し、「設定 → 一般」から切り替えられます。

## [v0.2.2] - 2026-11-27

### 改善と新機能
- **ファイル読み取り上限の引き上げ、チャンク読み取り・生バイナリ直接転送に対応**（[#4](https://github.com/Aenvo/MuseLink/issues/4) を解決）：単一ファイル上限を 10 MiB に拡大し、大容量ファイルや高解像度画像の高速・分割転送に対応しました。
  - **単一ファイル JSON 読み取り上限を 10 MiB に拡大**：書き込み上限と揃え、既存設定のまま高解像度画像を読み取れるようにしました。超過時はチャンク・`raw` 推奨値を含む HTTP `413` を返し、旧 `/api/read` は 2 MiB 互換を維持します。
  - **`offset` / `limit` チャンク読み取り（総サイズ上限なし）**：検証済み OS ハンドルから分割読み取り（JSON 標準 2 MiB・最大 4 MiB）し、`etag` と `if_match` / `If-Match` をサポート（途中変更時は HTTP `409`）。
  - **`raw=1` 生バイナリ直接転送**：Base64 の 33% 膨張を排除し（トンネル経由で実測約 40% 高速化、1 リクエスト最大 32 MiB、チャンク併用可）、`ETag` と `X-File-*` ヘッダーを返却します。
  - **Muse 接続手順を更新**：画像・バイナリは `raw=1` を優先し、大容量ファイルは分割リトライするよう案内を更新しました。

## [v0.2.1] - 2026-11-25

### 改善と新機能
- **デスクトップ UI の全面刷新と情報設計の再構築**：ビジュアルを統一し、接続・ファイル権限・ログ・設定の 4 画面構成を整理しました。
  - **コンポーネント刷新**：有効時の `Switch` を `#48C52C` グリーン＋白ノブに変更し、`Input`・`Select`・公開アドレス欄を透明アウトラインに統一、ログ検索欄に虫眼鏡アイコンを追加し危険操作を赤色で強調しました。
  - **接続ページと初回ガイド刷新**：上部に独立した「ガイド」カードを配置し、デバイス名を行内化、「Muse 接続手順」を接続ページ下部と初回ガイド Step 3 に整理しました。
  - **ファイル権限とログページの整理**：「権限を保存」をヘッダー右側へ移し、ログページは期間フィルターを含む 1 行バーと「同期を一時停止 / 再開」単一ボタンに集約しました。
  - **設定を「一般」と「データ」に再編成**：ローカルデータ、ファイルインデックス、ログ、トークン管理を「データ」に統合しました。
  - **起動とトレイ挙動の改善**：自動起動はデフォルトオフで `--autostart` によりトレイへサイレント起動、手動起動時は常にメインウィンドウを表示し、「閉じる時にトレイへ最小化」（デフォルトオン）を追加しました。
- **コマンド承認と実行状態のリアルタイムロングポーリング**：承認・拒否・完了時に即座に応答が返り、チャットで手動通知する必要がなくなりました。
  - `GET /agent/v1/exec/{job_id}` に `?wait_ms=`（デフォルト `0`、上限 `25000` ms、推奨 `20000` ms）を追加し、スロットやロックを占有せず非同期待機します。
  - 接続手順を継続ポーリング対応へ更新し、承認カウントダウン 0 秒時のボタン無効化による誤クリック防止を追加しました。
- **絞り込みログエクスポートとフォルダ直行**：範囲・結果・期間・キーワードで絞り込んだマスク済みログを `JSONL` / `CSV` で書き出せます。
  - 「設定 → データ → ログデータ」に「ログを消去」「ログをエクスポート」（UTF-8 BOM＋二重トークンマスキング）「フォルダを開く」（10 MiB ローテーションログ）を追加しました。
- **Cloudflare 一時トンネルを削除し MIT ライセンスを整備**：接続方式を Tailscale Funnel と Cloudflare 名前付きトンネルに集約しました。
  - 旧設定の `cloudflare_quick` は Tailscale Funnel へ自動フォールバックします。ルートに [LICENSE](LICENSE)（MIT）を追加し各メタデータと配布物へ同期しました。

### 不具合修正
- **孫プロセスがパイプを継承してジョブが `running` のまま停止する問題を修正**：メインコマンド終了直後に Windows `JobObject` で残留子プロセスツリーを回収し、EOF 待ちの永久ブロックを解消しました。

## [v0.2.0] - 2026-11-25

### 新機能
- **制御付きローカルコマンド実行（Windows・デフォルトオフ）**：許可済みプロジェクトサブディレクトリ内で、書き込み制限付きサンドボックスと承認ダイアログのもと開発ツールやシェルを実行できます。
  - 「ファイル権限 → Muse ファイルツール」に総スイッチとリスク確認を追加し、`/agent/v1/exec`・状態確認・キャンセル API を提供（ドライブルート直下は拒否）。
  - **ワークスペースごとの書き込み制限付きサンドボックス**：`CreateRestrictedToken(WRITE_RESTRICTED)` と正規パス SHA-256 由来の固有 SID により対象サブディレクトリと専用一時領域以外への書き込みを遮断し、`JobObject` のメモリ・プロセス数・タイムアウト制限とフェイルクローズを強制します。
  - **3 段階リスク分類と最前面承認ダイアログ**：読み取りや標準ビルド・テストは自動許可、初回シェル利用・依存変更・`git push` は 120 秒の承認ダイアログ（単発または 4 時間セッション許可）を表示し、機密パス・`..`・強制プッシュ・再帰削除・管理ツール・難読化スクリプト・`unsandboxed` は毎回単発承認を必須とします。
- **デバイス命名と名称変更レシート**（[#1](https://github.com/Aenvo/MuseLink/pull/1)）：複数 PC に固有のデバイス名を設定でき、名称変更手順と Muse 確認レシートを生成できます。
- **コマンド実行ログフィルターと変更履歴ボタン**：ログに「コマンド実行」フィルターを、「このアプリについて」に「変更履歴」ボタンを追加しました。

### セキュリティと安定性の強化
- **ハンドルベースのファイル検証と機密パス保護**（[#2](https://github.com/Aenvo/MuseLink/pull/2)）：OS ハンドルで実パスと属性を再検証してシンボリックリンク脱出・TOCTOU 差し替えを防御し、認証情報とシステムパスをデフォルト保護します。
  - `~/.muse-bridge`・`~/.ssh`・`~/.aws`・`~/.gnupg` をデフォルト遮断し、システムディレクトリ・スタートアップ・シェルプロファイル・`.gitconfig`・アプリディレクトリを書き込み保護にしました。
  - `Everything.exe`・`cloudflared`・コマンド子プロセスを Windows `JobObject` で管理し終了時に一括回収します。
  - `mfa_` トークンのログマスキング、モード切替時の権限保持、Base64 書き込み 10 MiB 検証修正、CSP 厳格化、`RUSTSEC-2026-0592` 対応、機能オフ時の HTTP 403 `exec_disabled` を整備しました。

### エンジニアリングとテスト
- **Windows GitHub Actions CI を追加**：フォーマット、フロントエンドビルド、Rust テスト、シンボリックリンク脱出テスト、Windows カーネルサンドボックステストを自動化しました。

## [v0.1.0] - 2026-11-24

### 初回リリース
- **初回ガイドとファイル権限設定**：特定フォルダまたは固定ドライブの許可とバックグラウンドの Everything ファイル名インデックス構築に対応しました。
- **Muse 専用トークンとファイル API**：独立した `/agent/v1` と `agent-token`（発行・コピー・場所を開く・ローテーション・失効）で検索・一覧・読み取り・書き込み・フォルダ作成をサポートしました。
- **公開トンネル・トレイ管理・Windows 配布**：Tailscale Funnel 標準対応（Cloudflare トンネル対応）、システムトレイ操作、アクセスログ、中英 UI、ポータブル ZIP / NSIS インストーラーを提供しました。
