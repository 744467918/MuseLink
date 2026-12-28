<p align="center">
  <img src="assets/muselink-logo.png" alt="MuseLink アプリアイコン" width="128">
</p>

<h1 align="center">MuseLink — 自分の PC で Muse の能力を拡張するコラボワークベンチ</h1>

<p align="center">
  MuseLink は、Windows・Linux・macOS 上で Muse の能力を拡張するデスクトップワークベンチです。Muse から PC 上の既存コーディング Agent（Claude Code・Codex・Antigravity・Cursor 等）へタスクを指示でき——あなたが承認し、独立 Git Worktree で作業させ、客観的な Git 証拠でレビューできます——さらに認可範囲内のファイル読み書きや書き込み制限付きサンドボックスでのコマンド実行を複数台まとめて管理できます。Muse 公式カスタムコネクタとループバック専用ローカル MCP で接続し、Muse アカウント・パスワード・ログインセッションを保存せず、ログイン模倣や非公式 API の呼び出しも一切行いません。
</p>

<p align="center">
  <a href="README.md">简体中文</a> · <a href="README.en.md">English</a> · <strong>日本語</strong> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a>
  <br>
  <a href="https://github.com/Aenvo/MuseLink/releases/latest">最新版をダウンロード</a> ·
  <a href="#クイックスタート">クイックスタート</a> · <a href="#よくある質問">よくある質問</a> · <a href="#ソースからビルド">ソースからビルド</a> ·
  <a href="CHANGELOG.ja.md">変更履歴</a>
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

![MuseLink バナー：Muse, extended. Your account, untouched. 簡体字中国語・英語・日本語・韓国語（スペイン語ドキュメント含む）対応、Windows・macOS・Linux](assets/muselink-banner.jpg)

![MuseLink の概要ページ。ローカル Agent 連携件数、接続状態、接続エンドポイント、ファイルアクティビティを表示](assets/readme/ja/overview.png)

## セキュリティ境界

MuseLink はアカウントの安全性を犠牲にせず Muse の能力を拡張します。すべての通信は公式コネクタ経路を通り、あなたが承認するまで実行されません。

- **アカウントに触れない**：Muse 公式のカスタムコネクタ経由で接続します。Muse アカウント・パスワード・ログインセッションは保存せず、ログイン模倣や非公式 API の呼び出しも一切行いません。
- **中継サーバーなし**：すべて自分のコンピューター上で動作し、作者が運営する中継サーバーやテレメトリはありません。ファイルとコマンドの通信は、自分で選んだ Tailscale または Cloudflare の暗号化経路のみを通って PC と Muse の間を往復し、ローカル Agent 連携 MCP も `127.0.0.1` のみに待ち受けます。
- **権限は常に有界**：Muse ごとに独立した専用トークンを発行し（ディスクにはハッシュのみ保存）、許可フォルダーと機能スイッチで範囲を限定します。コマンド実行は既定でオフ、有効時も書き込み制限付きサンドボックス内で実行され、高リスク操作には確認が必要で、期限付き自動承認もメモリ限定で期限到達時に自動失効します。
- **オープンソースで検証可能**：MIT ライセンスのため、上記の境界はすべてソースコードで確認できます。技術的な詳細は [権限と接続の境界](#権限と接続の境界)、よくある疑問は [よくある質問](#よくある質問) をご覧ください。

## 主な特長

- **ローカル Agent 連携（Beta）**：Muse が制御されたローカル待機ボックスとループバック専用 MCP を通じて、PC 上の既存コーディング Agent（Claude Code・Codex・Antigravity・Cursor・WorkBuddy・CodeBuddy・DeepSeek Harness 等）へタスクを指示し、タスク単位およびスペース方針による実行ツール指定と他 Agent による誤受領防止に対応します。デスクトップ／IDE 側の Agent が能動的に受注（またはローカル CLI からワンクリック起動し正常終了時の有界「確認中」ハンドシェイクで誤表示を防止）し、独立 Git Worktree 内で実行。スペース単位の連携方針（既定ツール・受信／ワークスペース／方針レビュー必須・クリーン時自動検収の fail-closed ゲート）、一括検収、再起動後も維持される `pending-results`／`result-ack` 結果受領確認、DAG 依存関係キャンバスと連鎖遮断、計画レビュー・確認質問、途中の Agent 交代、最大 10 MiB の画像／ファイル双方向引き継ぎに対応し、完了後は客観的な差分と Git 証拠でレビューでき、逆引き継ぎはあなたが承認するまで Muse 側から不可視です。Worker 身元はクライアント自己申告・未検証であり、検収は独立収集した Git 証拠に基づきます。

- **どこからでもリモート接続、公開範囲で選べる**：固定グローバル IP や複雑なポート開放は不要。暗号化 HTTPS エンドポイントは 3 方式——Tailscale Funnel（既定、インターネットから到達可能、トークン認証）、Tailscale Serve（Tailnet 内限定、エンドポイントが公開網に出ない）、独自ドメインの Cloudflare 名前付きトンネル（インターネットから到達可能、トークン認証）。エンドポイントをインターネットに公開したくない場合は Serve を選んでください。2 つの Tailscale 方式が誤って切り替わることはありません：Serve モードは公開中の Funnel を引き継がず、Funnel モードは既存の Serve 設定を自動で公開に昇格させません。
- **マルチデバイスを名前で指定**：自宅のデスクトップ、仕事用ノート PC、Mac、Linux ホストをまとめて接続可能。デバイスごとに独立した名前とコネクタを持ち、デバイス名で正確に指定でき、別デバイスへ誤って切り替わりません（名前変更の確認同期にも対応）。
- **複数 Muse の個別トークンとツリー型権限絞り込み**：1 台の PC で複数の Muse ごとに独立した専用トークン（SHA-256 ハッシュのみ保存）を発行し、操作スイッチと許可済みフォルダー／サブフォルダーツリーを個別に制限。個別の有効化・ローテーション・取り消し、Muse 名自動同期、AI が変更できない Muse メモでの承認・監査確認に対応します。
- **細かな権限管理と高速ファイル転送**：指定フォルダーまたはローカル固定ドライブ単位で許可範囲を設定。認証情報やシステムパスの既定保護、OS ハンドル検証、高速インデックス検索、大容量ファイルのチャンク読み取り・生バイナリ直接転送に対応します。
- **サンドボックス実行・クロスデバイス リモート承認・帯域外ゼロトラスト分離（Windows / Linux / macOS）**：既定ではオフ。有効にすると書き込み制限付きサンドボックス（Windows はワークスペース固有 SID、Linux は `bubblewrap` 優先＋カーネル Landlock LSM 自動フォールバック、macOS は標準の Seatbelt / `sandbox-exec`）内でプロジェクトコマンドを実行でき、さらに帯域外で完全分離されたクロスデバイス リモート承認コンソール（`/approval`、既定 404）を有効化して、スマホや別 PC のブラウザーからリアルタイム承認・独立高リスク確認 PIN・メモリ限定の段階別自動承認・L1 トークン緊急無効化が行えます。Muse トークンと承認セッションは厳格に分離されており、AI がプロンプトインジェクションを受けても自己承認や許可フォルダー拡大はできません。
- **4 言語ネイティブ対応（简体中文 · English · 日本語 · 한국어）**：デスクトップアプリ、クロスデバイス リモート承認コンソール、トレイ・システム通知、ドキュメントのすべてが 4 言語にネイティブ対応。初回起動時はシステム言語を自動判別し（その他の環境では英語を既定）、設定からいつでも切り替えられるほか、コミュニティ保守のスペイン語 README も提供しています。

## 画面プレビュー

刷新された左サイドバー型ワークベンチでは「概要」「連携」「接続」「権限」「クロスデバイス」「ログ」をわかりやすく統合し、Windows 版にはフレームレス暗色タイトルバーを採用しました。左下の「Agent を接続」から Claude Code・Codex・Antigravity・Cursor 等をローカル MCP に接続し、「連携」キャンバスで差分レビューから安全なマージまで完結できます。

<table>
  <tr>
    <td width="33%" align="center">
      <a href="assets/readme/ja/collab-canvas.png"><img src="assets/readme/ja/collab-canvas.png" alt="連携タブのインタラクティブ DAG 依存キャンバスと幅調整可能な詳細ドロワー。依存関係、Git 差分レビュー、逆引き継ぎを表示"></a><br>
      <sub>連携キャンバス · DAG 依存・客観差分・逆引き継ぎ</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/ja/connect-agent.png"><img src="assets/readme/ja/connect-agent.png" alt="Agent 接続ページ。ループバック専用ローカル MCP スイッチ、接続済み Agent 一覧、ワンクリック設定を表示"></a><br>
      <sub>Agent を接続 · ループバック MCP とワンクリック設定</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/ja/setup-guide.png"><img src="assets/readme/ja/setup-guide.png" alt="公開範囲で選べる接続ページ。Tailscale Serve プライベート接続と複数 Muse トークン管理を表示"></a><br>
      <sub>接続方式 · Tailnet 限定 Serve / Funnel と複数トークン</sub>
    </td>
  </tr>
  <tr>
    <td width="33%" align="center">
      <a href="assets/readme/ja/token-editor.png"><img src="assets/readme/ja/token-editor.png" alt="Muse トークン編集ダイアログ。連携スイッチ、操作スイッチ、ツリー型フォルダー選択を表示"></a><br>
      <sub>権限の絞り込み · 連携・操作スイッチとフォルダーツリー</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/ja/file-access.png"><img src="assets/readme/ja/file-access.png" alt="権限ページのフォルダー認可、コマンドサンドボックス、クロスデバイス リモート承認設定を表示"></a><br>
      <sub>権限とクロスデバイス · サンドボックス・通知先・PIN</sub>
    </td>
    <td width="33%" align="center">
      <a href="assets/readme/ja/timed-grant-dialog.png"><img src="assets/readme/ja/timed-grant-dialog.png" alt="段階別・期限付き自動承認の確認ダイアログ。複数 Muse トークンの一括選択、サンドボックス自動／完全許可の切替、日数指定、構造化リスク説明を表示"></a><br>
      <sub>期限付き自動承認 · 複数 Muse 選択と段階別リスク確認</sub>
    </td>
  </tr>
</table>

### クロスデバイス リモート承認コンソール（独立 Web 画面）

スマホや別 PC に専用アプリをインストールする必要はありません。ブラウザーで対象 PC の `/approval` を開いて 3 分間有効なワンタイムペアリングコードを入力するだけで、連携タスク・逆引き継ぎ・コマンドのリアルタイム承認、期限付き自動承認、L1 緊急無効化が行えます（リモートコマンド実行がオフでも単独で利用可能）：

<table>
  <tr>
    <td width="50%" align="center">
      <a href="assets/readme/ja/web-approval-login.png"><img src="assets/readme/ja/web-approval-login.png" alt="リモート承認コンソールのペアリングログイン画面。3 分ワンタイムコード入力、端末名、帯域外セキュリティ分離の説明を表示"></a><br>
      <sub>ペアリング画面 · 3 分ワンタイムコードと帯域外分離</sub>
    </td>
    <td width="50%" align="center">
      <a href="assets/readme/ja/web-approval-console.png"><img src="assets/readme/ja/web-approval-console.png" alt="リモート承認コンソール本画面。承認待ちタスクや高リスクコマンドの PIN 確認、自動実行スイッチ、L1 トークン緊急無効化、ページ分割履歴を表示"></a><br>
      <sub>承認コンソール · リアルタイム承認・PIN・L1 停止・ページ履歴</sub>
    </td>
  </tr>
</table>

上記のスクリーンショットはすべて MuseLink `v0.7.0` の画面イメージです。デバイス名・フォルダー・URL・トークン・タスク・統計はいずれも仮想デモデータであり、実環境のデータは一切含みません。

## 主な機能

| 機能 | できること |
| --- | --- |
| ローカル Agent 連携（Beta） | `127.0.0.1` 専用のローカル MCP と制御された待機ボックスを通じて、Muse からローカルの Claude Code・Codex・Antigravity・Cursor・WorkBuddy・CodeBuddy・DeepSeek Harness 等へ非同期タスクを指示（ツール／スペース指定ルーティングと誤受領防止に対応）。タスク空間とスペース単位の連携方針（クリーン時自動検収・一括検収を含む）、再起動耐性のある結果受領確認、DAG 依存キャンバスと連鎖遮断、管理下 Git Worktree 分離と客観差分レビュー、計画承認・確認質問、途中の Agent 交代、最大 10 MiB の画像／ファイル双方向引き継ぎ、ローカル CLI 起動（正常終了確認ハンドシェイク付き）とマージ競合ガイドを備えます。 |
| リモート安全接続 | 固定グローバル IP やポート転送は不要。既定の Tailscale Funnel に加え、Tailscale Serve（Tailnet 内限定・インターネット非公開）と独自ドメインの Cloudflare 名前付きトンネルに対応し、用途に応じて安全に接続できます。 |
| マルチデバイス連携 | 複数台の Windows・Linux・macOS コンピューターを同時に接続。デバイスごとに独立した名前・コネクタ・専用トークンを持ち、Muse からデバイス名で正確に指定でき、名前変更の確認同期にも対応します。 |
| ファイルアクセス権限 | 指定したフォルダーとそのサブフォルダー、またはローカルの固定ドライブを許可範囲として選択できます。認証情報や重要なシステムパスは既定で保護されます。 |
| リモートファイルツール | 高速なファイル名検索、フォルダー一覧、ファイル読み取り、書き込み・フォルダー作成を Muse から利用でき、大容量ファイルのチャンク読み取りや `raw=1` 生バイナリ直接転送にも対応します。 |
| 制御されたコマンド実行 | 既定ではオフです。有効にすると、許可済みのプロジェクトサブフォルダー内で開発ツールや制御されたシェル（Windows は PowerShell / cmd、Linux は sh / bash、macOS は zsh / bash / sh）を、Windows / Linux / macOS 書き込み制限付きサンドボックスと 3 段階承認のもとで実行でき、クロスデバイス リモート承認や期限付き自動承認も選択できます。 |
| 専用トークン | 「接続」で複数の Muse ごとに独立した専用トークンを作成し（SHA-256 ハッシュのみ保存、平文は 1 回限り表示）、操作やフォルダー範囲を個別に絞り込み可能。個別の有効化・ローテーション・取り消し、Muse 名の自動同期、呼び出し元記録と自動伏せ字に対応します。 |
| デスクトップ管理 | アクセスログと実行ログを統合した既定の「すべての種別」タイムラインで、時間範囲・結果・種別（すべての種別／ファイル操作／コマンド実行／承認履歴／アクセスログ／実行ログ）・キーワードによる絞り込みや連続ヘルスチェックの既定折りたたみに対応。「設定 → データ」で使用量確認・ログ消去・エクスポート（`JSONL` / `CSV`）やローカルインデックスを管理できます。バックグラウンド自動アップデート確認、Windows / macOS / Linux ネイティブのデスクトップ新バージョン通知（設定で切替可）、トレイメニューからの更新ダイアログ直行、GitHub 同期の変更履歴／リリースノートダイアログ、サインイン時のサイレント自動起動、閉じるときにシステムトレイへ最小化、終了時の管理下子プロセス自動クリーンアップ、简体中文 / English / 日本語 / 한국어 の 4 言語 UI に対応しています。 |

## ダウンロードとインストール

[GitHub Releases](https://github.com/Aenvo/MuseLink/releases/latest) から Windows x64、Linux x64、または macOS Universal（Apple Silicon・Intel 両対応）ビルドを選択してください（Windows 版には WebView2 が必要です）。

| 配布形式 | ダウンロードと起動 |
| --- | --- |
| Windows ポータブル版 | `MuseLink-<version>-windows-x64-portable.zip` をダウンロードし、アーカイブ全体を展開して `muse-connector.exe` を起動します（新バージョン通知とダウンロードページへの直接リンクに対応）。 |
| Windows インストーラー版 | `MuseLink-<version>-windows-x64-setup.exe` をダウンロードしてインストールします（「アプリ情報 → 更新を確認」から Minisign 署名検証付きのアプリ内更新・自動再起動に対応）。 |
| Linux AppImage | `MuseLink-<version>-x86_64.AppImage` をダウンロードし、実行権限を付与してそのまま起動します（Minisign 署名検証付きのアプリ内更新・自動再起動に加え、AppImageUpdate 用の更新情報と `.zsync` にも対応）。 |
| Linux deb | `MuseLink-<version>-linux-x64.deb` をダウンロードし、パッケージマネージャーでインストールします（新バージョン通知・リリースノート表示・ダウンロードリンクに対応）。 |
| macOS インストーラー（Universal） | `MuseLink-<version>-macos-universal.dmg` を開き、`MuseLink.app` を `Applications` へドラッグしてインストールします（Apple Silicon・Intel 両対応、完全な UI 表示は macOS 13 以降を推奨、ネイティブバイナリは Apple Silicon 11.0+／Intel 10.13+ に対応、新バージョン通知とダウンロードリンクに対応）。 |
| macOS ポータブル版（Universal） | `MuseLink-<version>-macos-universal.app.zip` を展開してそのまま `MuseLink.app` を利用できます。 |

同じリリースに含まれる `SHA256SUMS.txt` でダウンロードしたファイルを検証できます。MuseLink の実行ファイルとインストーラーはコード署名されていないため、Windows で不明な発行元の警告が表示される場合があります。Windows リリース向けの無料コード署名について [SignPath Foundation](https://signpath.org) へ申請済みです。署名ポリシーは [CODE_SIGNING_POLICY.md](./CODE_SIGNING_POLICY.md) をご覧ください。

> **macOS 初回起動時の重要なご注意：** macOS ビルドは Apple Developer ID による署名・公証（Notarization）を行っていないため、ブラウザーからダウンロードした初回起動時に Gatekeeper にブロックされます。次の手順で許可してください：
> 1. 一度 `MuseLink.app` を開こうとした後、**システム設定 → プライバシーとセキュリティ** の「セキュリティ」欄を開き、**このまま開く** をクリックします。
> 2. macOS Sequoia（15 以降）で「壊れているため開けません」と表示される場合は、ターミナルで一度だけダウンロード隔離属性を解除してください：
>    ```bash
>    xattr -dr com.apple.quarantine /Applications/MuseLink.app
>    ```
> （ローカルで直接ビルドしたい場合は、下の [ソースからビルド → Linux](#linux) / [macOS](#macos) を参照してください。）

## クイックスタート

既定の接続方法を使うには、[Tailscale](https://tailscale.com/download) をインストールしてサインインしてください。

1. 「概要」または「接続」で「設定ガイドを開始」をクリックします。
2. 許可するフォルダーまたはドライブを選択します。ドライブモードでは利用可能なローカル固定ドライブが既定ですべて選択されます。メニューを開いて絞り込めます。
3. Muse 専用トークンを生成し、選択した接続方式を準備します（Funnel は公開アクセスを許可、Serve は Muse を実行するクラウド PC が同一 Tailnet に参加していることを確認、Cloudflare は「接続」でドメインと名前付きトンネルを設定）。その後、接続を開始してエンドポイントを検証します。
4. このコンピューターのデバイス名を保存し、接続手順を Muse に送ります。Muse がその名前でコネクタを作成または更新したことを確認したら、Muse から表示されるセキュリティカードに専用トークンを貼り付けます。
5. 許可範囲内の機密でないファイルを選び、Muse が返す内容を確認します。
6. **（任意）ローカル開発 Agent 連携を設定**：左サイドバー下部の「Agent を接続」を開き、設定スニペットまたは CLI コマンドをコピーして Claude Code・Codex・Antigravity・Cursor などの MCP 対応ローカル Agent を `127.0.0.1` のローカル MCP に接続します（Claude Code・Codex・Antigravity `agy` はツール別の自動起動と「カスタムパス」検証に対応し、VS Code / Cursor プラグイン版 Claude Code および Codex Desktop 同梱 CLI も自動検出）。あとは Muse からタスクを指示し（実行ツールを明示指定して他ツールによる誤受領を防ぎつつ、外部へは抽象ツール ID のみ開示しローカルパスは非公開）、「連携」画面で承認・必要に応じた再割り当て・Git 差分レビュー・マージを行えます。

   「Agent に接続 → モデルを管理」で Claude Code・Codex・Antigravity ごとに既定モデルを保存でき（CLI 自体の設定は変更しません）、受注待ちタスクの「今すぐ実行」横から直接ドロップダウンを開いて今回のツールとモデルを切り替えることもできます（Codex はローカルキャッシュ一覧を自動表示、Claude はローカル設定と主要エイリアスを集約、Antigravity は必要に応じて `agy models` を取得）。設定値や CLI の自己申告モデルはローカル台帳にのみ記録され（「実行履歴とディレクトリ」で確認可能、プロバイダー側の実ルーティングは保証しません）、管理下プロセスが結果未提出のまま終了した場合は「実行中断」と表示され、確認後に変更を保持したまま「引き受けを再開」できます。

複数台のコンピューターを接続する場合は、それぞれ別のデバイス名、個別のコネクタ、個別の専用トークンを使用します。Muse には「ノートパソコンで `hello.txt` を探して」のようにデバイス名を指定して依頼してください。接続済みデバイスの名前を変更したいときは、「接続」で新しい名前を保存してから更新手順をコピーして Muse に貼り付けます。Muse から確認が届くと更新待ち状態が自動で解除されます。Muse 側で新しい名前を確認した後に「接続」から手動で確認することもできます。

最初にファイル権限を保存すると、バックグラウンドでファイルインデックスが作成されます（既定の「自動」モードでは Windows は同梱の Everything を優先し、macOS は Spotlight 検索を優先して未対象領域で内蔵インデックスへフォールバック、Linux は内蔵インデックスを使用します。「設定 → データ → 検索エンジン」からいつでも「内蔵インデックスのみ」（管理下の Everything プロセスを即時停止）または「外部検索コマンド（JSON v1 プロトコル：`query` はファイル／フォルダー名のキーワードで、`regex=false`・`case_sensitive=false` の場合は大文字小文字を区別しない部分文字列のリテラル一致、空文字は全一致）」へ切り替え可能です。外部コマンドはローカルのデスクトップ画面からのみ設定でき、シェルを経由しない `argv` 配列実行・機密環境変数の除去・タイムアウト／プロセスツリー回収・設定済み実行ファイルおよびローカルスクリプトの自動書き込み保護を適用し、返却パスは認可範囲・機密領域・サブフォルダー限定トークンで厳格にフィルタリングされます）。個別の Muse トークンの作成・ローテーション・有効化／無効化・取り消し・権限絞り込みは「接続」で、ローカルデータ・インデックスの使用量確認／再作成・検索エンジン切替とテスト・ログの消去／エクスポート・全トークンの一括取り消しは「設定 → データ」で管理できます。表示言語（初回起動時はシステム言語を自動検出し、中国語・日本語・韓国語以外は英語を既定表示）、サインイン時の自動起動、閉じるときにシステムトレイへ最小化する設定、および新バージョンのデスクトップ通知のオン／オフは「設定 → 一般」から変更できます。初期の File Bridge（`/api/*`）互換が必要な場合は、「設定 → 互換性」から旧 `/api` インターフェースの切り替えと旧トークンの管理を行えます（MuseLink v0.1.0 以降は不要）。

**共有フォルダを置き換えるとき**は、新しいフォルダを追加して保存を確認してから、元のフォルダを削除してください。ディスク一覧を閉じるときは 1 つ以上選択してください。フォルダの一覧が空の場合や、選択をキャンセルした場合、保存に失敗した場合は、元の許可範囲が有効なままです。保存済みの設定に戻せます。

**ログのエクスポート**は既定で種類ごとに直近 1,000 件が対象です。「以前のアーカイブ履歴を含める」をオンにすると、現在の条件で端末に残る履歴アーカイブをネイティブでストリーミング絞り込みし、環境スナップショットに取得範囲メタデータを記録します。同期を一時停止していても一覧表示は固定されたまま最新の一致ログをエクスポートでき、読み込み失敗時は再試行またはメモリ内記録を含む利用可能分の出力を選択できます（上限 32 MiB）。Muse 別の選択消去はトークン保存先の検証に成功した場合のみ `token_id` 一致分を削除し、所有者不明の履歴と実行ログはすべて保持します。

## 権限と接続の境界

- **ローカル Agent 連携とループバック MCP 分離（Beta）**：ローカル MCP サーバーは `127.0.0.1` のみにバインドし独立した `mcp_` トークンで保護され、公開トンネルへは露出しません。`agent_tasks` 権限と読み書き可能なローカルルートを持つ Muse トークンのみタスクを投入でき、機能照会（`GET /agent/v1/agent-tasks/capabilities`）は抽象ツール ID のみを返しローカルパスや設定を公開しません。コード変更は既定でタスクごとの管理下 Git Worktree に隔離され、マージ前に機密パス検査とメイン作業ツリーの未コミット保護を行います。Worker 身元はローカルクライアント自己申告・未検証（API メタデータおよびツールチップに明記）であり、検収は MuseLink が独立収集した Git 証拠に基づきます（収集が不完全な場合は明示的なドリフト警告を付与）。逆引き継ぎ（Agent → Muse）はローカルまたはリモートで承認されるまで Muse 側から完全に不可視で、読み取り専用ソース検証は許可フォルダーおよびタスク固有 worktree／handoff 配下のみ許可し（`.git`・認証情報・`record.json` を遮断）、パス traversal や範囲外パスを拒否します。クロスデバイス リモート承認コンソール（`/approval`）はリモートコマンド実行スイッチと分離されており、コマンド実行がオフでも連携タスクと逆引き継ぎの承認に利用できます。

- **ファイルと機密パスの保護**：Muse の操作は保存されたアクセス権限の範囲と現在の OS アカウントの権限に制限されます。フォルダー選択時はファイルシステム上の識別情報で重複判定するため、大文字小文字を区別するボリュームでは同名異ケースのフォルダーを個別に許可できます。認証情報フォルダー、トークンを含む設定ファイル、ブラウザーの認証情報ストア（`~/.muse-bridge`、`~/.ssh`、`~/.aws`、`~/.gnupg`、`~/.docker`、`~/.kube`、`~/.azure`、gcloud、`~/.npmrc`、`~/.pypirc`、macOS の `~/Library/Keychains`、Chrome / Edge / Firefox の認証情報コンテナーなど）は既定で除外され、システムフォルダー、スタートアップ／自動起動フォルダー、シェルプロファイル、`.gitconfig`、アプリ自身のディレクトリ（macOS の `.app` バンドルを含む）は既定で書き込み保護されます。読み取りとアトミック書き込みは、開いた OS ハンドル越しに実パスと属性を検証して実行されます。Windows のフォルダーモードおよびローカルディスク管理モードでは LAN 上の SMB／UNC ネットワーク共有フォルダーも許可できます（割り当て済みドライブは正規 UNC パスへ自動変換され、ファイルの読み書き・オンデマンド検索のみ許可（ローカルとネットワークの混合検索はカーソルページングに対応し、インデックスや範囲の変更時は再検索を要求、サブフォルダー限定トークンの隔離も厳格適用）しコマンド実行は無効、Everything の常時監視対象外、ルート単位のオフライン分離により共有オフライン時も起動を妨げず対象要求のみ 503 を返却。なお SMB クライアント側ではサーバー側シンボリックリンクの検知や共有ホスト側の同時変更抑止はできません）。
- **macOS のネットワークボリューム**：フォルダーモードとローカルディスクモードの双方でマウント済みの SMB、NFS、WebDAV 等の共有に対応します。ネットワークフォルダーでは許可された読み書きとオンデマンド検索のみ可能で、コマンド実行は禁止されます。マウントを解除しても許可は保持され、同じパスにローカルフォルダーが現れても許可を継承できず逆引き継ぎ元にも使えません。元のパスに再マウントするとアクセスが再開します。「権限」→「ネットワークフォルダーを追加」から共有内のフォルダーを選択するかマウント済みパス（例 `/Volumes/Share/Design`）を入力でき、一覧が空の場合は「Finder を開く」から ⌘K でサーバに接続して戻り、確認のうえ保存できます。マウント状態はシステム記録に基づき、現在の読み書き可否を保証するものではありません。
- **ワークスペースごとの書き込み制限付きサンドボックス**：ローカルコマンド実行は Windows・Linux・macOS の 3 プラットフォームに対応し既定でオフです。「ファイル権限」から有効化して読み書き可能な範囲を少なくとも 1 つ許可した場合のみ Muse への接続手順に案内されます（有効化後は接続手順を送り直してください）。Windows は `CreateRestrictedToken(WRITE_RESTRICTED)`・ワークスペース固有 SID・`JobObject` ハード制限を採用し、作業ディレクトリ内の `.git/hooks` と `.git/config` を書き込み禁止にしたうえ実行中は非継承の削除防止ハンドルで `.git`／hooks のリネーム・削除回避を阻止します（`Everyone`／`RESTRICTED` SID に書き込み権限がある場所にも書き込み可能）。Linux は `bubblewrap` を優先（読み取り専用ルート FS、作業ディレクトリとジョブ専用一時ディレクトリのみ書き込み可、`--unshare-pid --die-with-parent`、`.git/hooks` 読み取り専用固定、`~/.muse-bridge` や `~/.ssh` 等の機密ディレクトリを `--tmpfs` で遮蔽）し、`bwrap` や非特権 userns が使えない場合はカーネル標準の Landlock LSM（Kernel ≥ 5.13）へ自動フォールバックします。macOS は内蔵の `/usr/bin/sandbox-exec`（Seatbelt）で書き込み制限プロファイルを動的生成し、作業ディレクトリとジョブ専用一時ディレクトリ以外の書き込みを既定拒否、`.git/hooks`・`.git/config` 書き込み禁止および `.git` リネーム／削除／上書き回避の阻止、`LaunchAgents`/`LaunchDaemons` 保護、`~/.muse-bridge`・`~/.ssh`・`~/Library/Keychains` 等の遮蔽を適用します。Linux・macOS ともに独立プロセスグループ（`setsid`/`killpg`）で子プロセスツリー全体を回収します。すべてのプラットフォームでドライブ／`/` ルート直下実行を拒否し、内部・認証情報環境変数を除去、サンドボックス利用不可時は非サンドボックスへ降格せず失敗で停止します。
  - サンドボックスの確認に失敗するとコマンド実行を一時停止します。「ファイル権限」で「再検出」を選ぶか、MuseLink を再起動してください。確認に成功すると、以前から有効だった場合のみ実行を再開します。
- **3 段階のリスク分類・クロスデバイス リモート承認・期限付き自動承認**：
  - **自動許可**：プロジェクト内の一般的な読み取り専用コマンドや標準ビルド／テストコマンド（`git status`/`diff`/`log`、`cargo test`/`check`、`pnpm build`、`pytest` など）は中断なく実行され、短時間で完了した場合は HTTP 200 を直接返します。読み取り専用の直接実行コマンドはワークスペースの書き込み ACL を変更しません。
  - **プロジェクト単位のセッション承認と読み取り専用診断**：プロジェクト内で初めて制御されたシェル（Windows の `powershell`/`cmd`、Linux の `sh`/`bash`、macOS の `zsh`/`bash`/`sh`）を使う場合、読み取り専用の診断（Windows の `sc query`/`reg query`/`wevtutil qe`、Linux の `systemctl status`/`journalctl`、macOS の `launchctl list`/`sw_vers`）、依存関係の追加・変更、または `git push` を実行する場合は、ローカル承認ダイアログまたはペアリング済みリモート承認コンソールへ通知します（デスクトップ・Web 共通で 3 分 / 180 秒未応答時は自動拒否）。`GET /agent/v1/exec/<job_id>?wait_ms=20000` で結果を即座に受け取り、「今回のみ許可」または「このセッションでプロジェクトを許可」（4 時間有効・フォルダー単位で分離）を選択できます。
  - **常に単回承認**：機密パス（`.git/hooks`・`~/.ssh`・`~/.muse-bridge`・`~/Library/Keychains`・`LaunchAgents` 等）、親ディレクトリ参照（`..`）、強制プッシュ、再帰／強制削除、システム変更・権限昇格ツール（`sudo`・`systemctl restart`・`launchctl unload`・`security`・`osascript` 等）、難読化スクリプト、ダウンロード＆即時実行（download cradle）、または `unsandboxed` 指定のリクエストは、セッション許可を使えず常に 1 回ごとの承認が必要です。
  - **クロスデバイス リモート承認コンソールと帯域外ゼロトラスト分離（`/approval`・既定オフ）**：Windows / Linux / macOS の「ファイル権限」からオンにできます（オフ時は `/approval/*` すべて 404）。帯域外の資格情報分離と最小権限の原則で設計されています：
    - **双方向の資格情報分離**：`/approval/*` は `Authorization` ヘッダー付きリクエストを厳格に拒否するため、Muse の `mfa_` トークンでは**承認画面へのアクセス・自己承認・自動承認の有効化が一切できません**。逆に承認ブラウザー側は `HttpOnly; SameSite=Strict`（HTTPS 時は `Secure` 付与）の `mas_` セッション Cookie のみを使用し、`/agent/v1/*` のファイル／コマンド API は呼び出せません。
    - **総当たり・CSRF・XSS・クリックジャッキング対策**：3 分間 1 回限りの高エントロピー・メモリ限定ペアリングコード（使用後即破棄・試行制限付き）で登録し、全書き込み API で `X-MuseLink-CSRF` ＋ `Sec-Fetch-Site` / `Origin` を検証、厳格な CSP・`X-Frame-Options: DENY`・`X-Content-Type-Options: nosniff`・`Cache-Control: no-store` を付与します。ディスク上の `remote-approval.json` にはソルト付きハッシュと 10 万回反復の独立 PIN ハッシュのみを保存し、機密パス保護（AI から不可視）およびログ内の `mas_` 自動伏せ字の対象です。
    - **L1 縮小限定ポリシーと推奨構成**：**公式推奨構成は「Tailscale Serve（Tailnet 内のみ）＋独立高リスク確認 PIN」**です。公開トンネル（Funnel / Cloudflare）利用時は `/approval` ペアリング画面に外部から到達できるため、必ず独立 PIN を有効にしてください（未設定時は「接続」とリモート承認設定に警告バナーを表示します）。「リモート優先 / リモートのみ / 両方同時通知」ルーティング（リモート優先は最小化時にローカルのフォーカスを奪わず、オフライン時のみローカルへフォールバック。リモートのみはフォールバックせずタイムアウト失効）、高リスク確認 PIN（拒否・緊急停止は PIN 不要）、単一 Muse トークンの L1 緊急無効化に対応し、**対象 PC の `AccessPolicy` 許可フォルダー範囲をリモートから追加・拡大することは禁止されています**。
    - **Tailscale メッシュのセルフチェック案内（通知のみ・OS 設定は変更しません）**：Tailscale Serve / Funnel 利用時は、既定で同一アカウント内の端末同士が共有サービスへ到達できます。ファイル共有やリモートデスクトップがオフなら問題ありませんが、有効な場合は設定を確認してください（Windows：ファイル共有 `135/139/445`・リモートデスクトップ `3389`、macOS / Linux：SMB `445`・SSH `22`・画面共有 `5900`）。上級者は Tailscale の Access Controls（ACL）で端末間通信を制限できます（「接続」画面に折りたたみ式チェックリストを備え、MuseLink が OS ファイアウォールや共有設定を変更することはありません。Cloudflare 名前付きトンネルは Tailscale メッシュを使用しません）。
    - 「リモート優先」では、最後の端末が切断されてから 6 秒間待ちます。再接続がなければ、まだ通知していない有効な承認待ちの要求をこの PC で一度だけ通知します。「リモートのみ」では通知しません。
  - **期限付き自動承認**では、ダイアログを開いたときだけ Muse を事前に選択します。更新時に選択は増えません。対象、レベル、期間を変更したら再確認が必要です。15・30・60 分から選ぶか、1～24 時間の整数で指定します。複数選択から完全許可に切り替える場合は、Muse を 1 つ選び直してください。
    - サンドボックス内では複数のトークンを選択でき、1～7 日の整数でも指定できます。24 時間を超える場合は 5 秒待って日数を再入力します。リモートでは設定済みの PIN も確認します。完全許可は全体で同時に 1 つの Muse のみ有効で、1～24 時間または 1～3 日（最長 72 時間）を指定できます。画面上に現在の公開範囲を明示し、4 時間超は時間数の再入力、24 時間超は待機と日数の再入力が必要で、リモートから 24 時間超を有効にするにはデスクトップ側で独立 PIN の事前設定が必須です。
    - デスクトップとブラウザの「すべて選択」は、選択した許可だけを取り消します。新規、更新、レベル変更、失効後の再付与による許可とそのジョブには影響しません。取り消し時は選択対象の実行中コマンド中断が既定でオン（必要に応じて解除可能）、4 時間のプロジェクトセッション許可の解除は任意選択です。
    - 許可はメモリ内にのみ保持され、両画面に残り時間が表示されます。単調時計とシステム時刻で失効を判定し、監査ログに記録します。再起動、更新、接続の一時停止、実行の無効化、トークンの無効化で該当する許可を解除します。
- **緊急停止・伏せ字・クリーン終了**：コマンド実行のオフや接続の一時停止を行うと、すべての実行中コマンドと承認待ちジョブを即座に中止して子プロセスツリーを終了します。個別の Muse 専用トークンを無効化・ローテーション・取り消した場合は、そのトークンのジョブとセッション許可のみ停止し、他の接続済み Muse には影響しません。ファイル権限を縮小して保存した際も、権限を失ったプロジェクトの実行中コマンド（子プロセスを含む）を停止し、関連する承認とセッションを取り消します（書き込み済みファイルは保持され、他プロジェクトは継続します）。監査ログ・実行時ログは `mfa_` 専用トークンを自動で伏せ、呼び出し元トークン名を記録し、「ログ」画面では既定の統合タイムラインで連続する正常ヘルスチェックを折りたたみつつ、**Muse ごとの絞り込み**や「ファイル操作」「コマンド実行」「承認履歴」（承認および期限付き自動承認の失効記録を含む）、「アクセスログ」「実行ログ」で絞り込みおよび `JSONL` / `CSV` エクスポートができます。アプリ終了時には Windows の JobObject 経由で管理下の `Everything.exe`、`cloudflared`、コマンド子プロセスを自動で終了します。
- **権限変更と旧 `/api` の互換性**：最初にアクセス権限を保存すると、選択した範囲に対して検索・読み取り・書き込みが有効になります。指定フォルダーへ切り替えると元の許可範囲に含まれる操作だけが引き継がれ、フォルダーからドライブへ切り替える際は選択ドライブでの全操作有効化を確認します。初期の File Bridge 向け旧 `/api` インターフェースは既定でオフになっており（`/api/*` はすべて 404 を返し、旧トークンも自動生成せず、公開面は `/agent/v1` のみになります。旧 File Bridge のみを利用中の環境はアップグレード時に自動でオンを維持）、必要に応じて「設定 → 互換性」から切り替えられます。旧 API は指定フォルダーまたは既存の旧設定の範囲に限定され（現在の Muse のドライブ権限には影響しません）、旧 File Bridge の読み取り専用設定を維持し、旧 `/api/write` では文字列 `content` の明示指定を必須としています（空ファイルは `"content": ""`）。
- **複数 Muse トークン・接続診断とトンネル**：1 台のコンピューターで複数の Muse 向けに独立した専用トークンを作成できます（ディスクには SHA-256 ハッシュのみ保存し、平文は作成時・個別ローテーション時に 1 回限り表示してプライバシー保護クリップボードへコピー可能。従来の `agent-token` はアップグレード時に自動移行します）。トークンごとに操作権限とフォルダー範囲の絞り込み、個別の有効化・ローテーション・取り消し、および `POST /agent/v1/client/identity` による Muse 名の自動同期（AI が変更できないローカルメモと併用して承認ダイアログや監査ログに表示）に対応します。有効な認証済み Muse トークンは追加設定なしで隔離された診断ログ `GET /agent/v1/logs` も標準利用できます（`~/.muse-bridge` の生ログ保護は維持し、監査ログは呼び出し元 `token_id` のみに厳格隔離して `/approval/*`・他トークン・リモート端末 ID を除外、実行ログもホワイトリスト分類の伏せ字済みイベントのみ 30–50 件・32 KiB 以下で返却）。Linux と macOS では認証情報ディレクトリを `0700`、トークンファイルを `0600` の所有者限定権限で保護します。ローカルおよび接続先の認証確認には `GET /agent/v1/health` のみを許可する短命なメモリ限定プローブ資格情報を使用するため許可フォルダー数に影響されません。また認証済み Muse は読み取り専用の `GET /agent/v1/connection` から現在のトンネル方式・公開範囲（`tailnet` / `public`）・HTTPS ポート・`tailscale_cli_ready` / `cloudflare_configured` 準備フラグ・リモート承認／PIN の状態（ホスト名・トンネル ID・ローカルパスは非公開）を確認でき、`POST /agent/v1/connection/switch-request` でローカル確認付きのトンネル切替を要求できます（AI の無断切替は不可。常に `202 Accepted` で PC 側に専用確認ダイアログを表示し、確認後約 500ms で切替を実行。Cloudflare 未設定時は `409` で認証情報を AI 経由にせずローカル設定手順を案内し、Tailscale 切替時も設定済み Cloudflare 情報を保持）。一時的な障害では最長 2 分間隔のバックオフで自動復旧を継続します（ポートや転送設定の競合時は自動再試行を停止し、解消後に「今すぐ再試行」から復帰できます）。Cloudflare の名前付きトンネルはローカルの `/ready` でエッジ接続を確認し、「接続」画面にプロセス状態・エッジ接続・ローカル検証時刻・分類済みエラー診断（生ログは記録しません）を表示します。Muse クラウド PC が本機と同じ Tailscale ネットワークに参加しておりインターネットへ公開したくない場合は、「接続」で **Tailscale Serve（Tailnet 内のみ）** に切り替えられます。それ以外の場合は Tailscale Funnel または Cloudflare 名前付きトンネルをご利用ください。Tailscale Funnel はポート `443`（既定）・`8443`・`10000` に、Tailscale Serve は任意の HTTPS ポート（`1–65535`）に対応し、ポート `443` を使用する他のサービスと共存できます（選択したポートに同一ローカルポート向けの `tailscale serve` 設定がある場合、Funnel モードは自動で公開 Funnel へ昇格させず切り替えを案内し、Serve モードも公開中の Funnel を誤って引き継ぎません。既存の手動 Serve / Funnel 設定は借用扱いとなり、一時停止や終了時はローカル API のみ停止して手動設定や外部で変更された転送設定を保持します）。Cloudflare の名前付きトンネルにはアカウント内の利用可能なドメインが必要です。プロバイダーやポートの変更で接続 URL が変わった場合は Muse 側の URL も更新してください。
- **ファイルサイズ上限・大容量読み取り・条件付き書き込み**：`/agent/v1/read` の一括 JSON 読み取り上限は **10 MiB** で、読み取りおよび `/agent/v1/write` の応答に内容ハッシュ `edit_version` を返します。既存ファイルの更新時に `if_version` を渡すと同一 MuseLink インスタンス内の競合書き込みを HTTP 412 で検出し、再読込して統合できます（外部のローカルエディターはコミットロックを共有しません）。さらに `offset` / `limit` によるチャンク読み取り（総ファイルサイズに**固定上限なし**、JSON チャンクは既定 2 MiB・最大 4 MiB、`if_match` / `ETag` で途中変更を検出）と、`raw=1` による生バイナリ直接転送（Base64 膨張なし、1 リクエスト最大 32 MiB、4 MiB 超はトンネルの安定性のため 4 MiB チャンクを推奨）に対応しています。単一ファイルの書き込み上限は **10 MiB**、旧 `/api/read` は v0.3 互換のため **2 MiB** を維持しています。

## よくある質問

### 公式の Muse デスクトップアプリがあるのに、なぜ MuseLink が必要なのですか？

公式アプリは 1 台の Windows PC 上でのファイル操作や画面操作に対応していますが、ターミナル／シェルがなくコマンドやスクリプトを実行できません。また Linux 版や複数台トークン統治、ローカル開発 Agent のオーケストレーションも備えていません。MuseLink は公式アプリと補完関係にあります：**公式アプリが PC 操作を担い、MuseLink がローカルのコーディング Agent（Claude Code・Codex・Antigravity・Cursor 等）への指示、書き込み制限付きサンドボックスでのコマンド実行、Windows・Linux・macOS 複数台の権限統治を担います**——すべて公式カスタムコネクタ経由で、アカウントには一切触れません（詳細は [セキュリティ境界](#セキュリティ境界) と [権限と接続の境界](#権限と接続の境界) を参照）。

### ローカルファイルへ直接トンネルで MCP サーバーをつないではダメなのですか？

純粋なファイルアクセスだけであれば、その方法でも動きます。ただし引き換えに端末全体の鍵をそのまま渡すことになり、承認ステップも監査記録もなく、誰がタスクを引き受けて結果を検収したかも残りません。MuseLink の中間レイヤーは意図的な設計です——各トークンは選択したフォルダーと機能スイッチに厳格限定され、コマンド実行は既定オフで書き込み制限付きサンドボックスと承認のもとで動作し、タスクは指定した Agent へ振り分けられて Git 証拠と監査ログ付きで返ります。単純な直結だけが目的ならトンネルで十分ですが、Muse にローカル Agent を指揮させつつ検証可能な統制を保ちたいなら MuseLink が適しています（詳細は [セキュリティ境界](#セキュリティ境界) と [権限と接続の境界](#権限と接続の境界) を参照）。

### ローカル Agent 連携で、現在作業中の Git ブランチが壊れることはありませんか？

既定ではありません。Git リポジトリでは、MuseLink がタスクごとに独立した管理下 Git Worktree コピーを作成して Agent に作業させるため、メインの作業ディレクトリには触れません。客観的な差分をレビューして検収後に手動で「メインディレクトリへマージ」を実行する仕組みで、マージ前にもメイン側の未コミット変更を保護します（詳細は [権限と接続の境界](#権限と接続の境界) を参照）。

### リモートコマンド実行をオフにしたまま、スマホから連携タスクだけリモート承認できますか？

はい。クロスデバイス リモート承認コンソール（`/approval`）はリモートコマンド実行スイッチから分離されているため、コマンド実行を完全にオフにしたまま「権限」で `/approval` だけを有効化し、スマホや別端末のブラウザーから Muse 連携タスクと逆引き継ぎを承認できます（詳細は [権限と接続の境界](#権限と接続の境界) を参照）。

### 固定グローバル IP やルーターのポート開放は必要ですか？

不要です。接続は Tailscale Funnel、Tailscale Serve、または独自ドメインの Cloudflare 名前付きトンネルで確立されます。エンドポイントをインターネットに公開したくない場合は、Muse のクラウド PC が同じ Tailnet に参加していれば Tailscale Serve を選択でき、入口は自分の Tailnet 内に限定されます（詳細は [権限と接続の境界](#権限と接続の境界) を参照）。

### 第三者の中継サーバーを経由したり、データが収集されたりしますか？

いいえ。MuseLink は MIT ライセンスのオープンソースであり、完全に自分のコンピューター上で動作します。独自の中継クラウドやテレメトリサーバーは持たず、ファイルとコマンドの通信は自分で選んだ Tailscale または Cloudflare の暗号化経路のみを通ります。

### MuseLink を使うと Muse アカウントに影響はありますか？

MuseLink はあなたの Muse アカウントに一切触れません。Muse 公式のカスタムコネクタ経由で接続し、ローカルに保存するのは各 Muse 向けに発行した専用アクセストークンのハッシュのみです。アカウント情報やパスワードの保存、ログイン模倣、非公式 API の呼び出しは行わないため、アカウント起因のリスクはこの経路に含まれません。管理が必要なのはローカル側です：トークンを外部に漏らさないこと、公開エンドポイント（Funnel / Cloudflare トンネル）は必要なときだけ開くこと、Tailnet 内で完結できる場合は Tailscale Serve を優先することをおすすめします（詳細は [セキュリティ境界](#セキュリティ境界) と [権限と接続の境界](#権限と接続の境界) を参照）。

### トークンはどう保存されますか？漏洩した場合はどう対処できますか？

ディスク上には SHA-256 ハッシュのみが保存され、平文は作成時または個別ローテーション時に 1 回限り表示され、ログでも自動的に伏せ字化されます。Muse ごとに独立トークンを発行して操作やフォルダー範囲を絞り込めるため、漏洩が疑われても他の Muse に影響を与えずにそのトークンだけを即座に無効化・ローテーション・取り消しできます（詳細は [権限と接続の境界](#権限と接続の境界) を参照）。

### サンドボックスを起動できない場合、サンドボックスなしで実行されますか？

いいえ。Linux では `bubblewrap` が使えない環境でカーネル標準の Landlock LSM（Kernel ≥ 5.13）へ自動フォールバックしますが、Windows・Linux・macOS のいずれであっても利用可能なサンドボックスがない場合は実行自体を厳格に拒否し、非サンドボックスへ静かに降格することはありません（詳細は [権限と接続の境界](#権限と接続の境界) を参照）。

### Muse が自分でコマンドを承認したり、許可フォルダーを広げたりできますか？

できません。クロスデバイス リモート承認コンソール（`/approval`）は既定でオフ（404）であり、有効時も独立した帯域外セッションで動作し、Muse トークン付きのリクエストを厳格に拒否します。逆に承認ブラウザー側からもファイル／コマンド API は呼び出せず、リモートから許可フォルダーを追加・拡大することも禁止されています（詳細は [権限と接続の境界](#権限と接続の境界) を参照）。

### 複数台のコンピューターを同時に接続できますか？

はい。Windows・Linux・macOS を混在させて複数台同時に接続できます。各 PC に固有のデバイス名・コネクタ・専用トークンが割り当てられるため、Muse からデバイス名を指定して混同なく操作できます（詳細は [クイックスタート](#クイックスタート) を参照）。

### コマンド実行は既定でオンになっていますか？

いいえ。Windows・Linux・macOS の 3 プラットフォームすべてでサポートしていますが、既定ではオフです。本機の「ファイル権限」で明示的に有効化し、読み書き可能なプロジェクトフォルダーを 1 つ以上許可して初めて Muse へコマンド機能が案内されます（詳細は [権限と接続の境界](#権限と接続の境界) を参照）。

### サンドボックス内で Playwright・Puppeteer 等のマルチプロセスツールが「アクセス拒否」で失敗する場合は？

書き込み制限付きサンドボックスは通常の単一プロセスや作業ディレクトリ内のコマンド向けです。Playwright・Puppeteer・Electron など外部ドライバーや子プロセスを起動するマルチプロセス実行系が拒否されるのは意図された隔離動作であり、サンドボックスを緩める対象ではありません。`POST /agent/v1/exec` で `"unsandboxed": true` を指定し、承認を得たうえでサンドボックス外で実行してください（該当パターン検知時は `sandbox_hint` でも案内します。詳細は [権限と接続の境界](#権限と接続の境界) を参照）。

### Tailscale Serve で本機は接続済み表示なのに、Muse から繋がらない・無応答切断される場合は？

次の順に確認してください。(1) **Muse 側のプロキシ経路（最優先）**——Muse が HTTP プロキシのあるサンドボックスやクラウド環境で動作している場合、`*.ts.net` 宛の通信は既定の外部出力ではなく、その環境が Tailnet 用に用意したプロキシ経路・ポートを通す必要がある場合があります。既定出口を経由すると無応答切断（`RemoteDisconnected` / `Empty reply` 等）になり、PC のオフラインやアプリ未起動と非常に似た症状を示すため、端末故障を疑う前にプロキシ経路を確認してください。(2) **Tailnet と証明書設定**——Muse と本機が同じ Tailnet に参加し、Tailscale 管理画面で MagicDNS と HTTPS Certificates が有効になっているか確認します。(3) **本機サービスの状態**——MuseLink の「接続」画面で稼働状態と HTTPS ポートが Muse 側の URL と一致しているか確認します（詳細は [権限と接続の境界](#権限と接続の境界) を参照）。

### ローカル自己チェックが通らない、または Tailscale が Out of sync になり接続後に切れる場合は？

主な原因は次の 2 つに分かれます。(1) **ローカル自己チェック未確認は外部到達不能を意味しない**——本機から自分自身の `*.ts.net` へ接続する自己チェックは、ローカルのプロキシ／VPN ルーティングやルーターの NAT ヘアピン非対応により失敗しやすいため、そのまま Muse 側から実接続を確認してください。実際の Muse リクエストが届くと到達確認済みへ自動更新されます。(2) **本機のプロキシ／VPN 環境による Tailscale 同期障害**——Tailscale が `Out of sync` やコーディネーションサーバー接続不可を示したり、接続後にタイムアウトして切断される場合は、本機のプロキシ／VPN 設定（TUN モード、ノードの到達性、バイパスルール等）を見直してください。必要に応じて `tailscaled` / `tailscale` / `tailscale-ipn` プロセス、`100.64.0.0/10` サブネット、`tailscale.com` / `tailscale.io` ドメインを直接通信（DIRECT）に設定すると安定します（詳細は [権限と接続の境界](#権限と接続の境界) を参照）。

### macOS で「壊れているため開けません」や Gatekeeper の警告が出た場合はどうすればいいですか？

配布中の macOS ビルドは現時点で Apple Developer ID の公証を受けていないため、初回起動時に Gatekeeper にブロックされます。一度開こうとした後に **システム設定 → プライバシーとセキュリティ** で **このまま開く** を選び、macOS Sequoia（15 以降）でなお警告が出る場合はターミナルで `xattr -dr com.apple.quarantine /Applications/MuseLink.app` を 1 回実行してください（詳細は [ダウンロードとインストール](#ダウンロードとインストール) を参照）。

## ソースからビルド

フロントエンドの依存関係をインストールし、Chrome で `pnpm -C muse-connector test:reliability` を実行します。`CHROME_PATH` で Chromium の実行ファイルも指定できます。デスクトップとリモート画面のテストでは模擬データを使い、Tauri の起動は不要です。

### Windows

Windows、WebView2、Node.js 22.12 以降、pnpm、Rust MSVC ツールチェーン、Visual Studio C++ Build Tools が必要です。リポジトリのルートから次を実行して開発環境を起動します。

```powershell
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector tauri dev
```

開発モードでは本番とは分離されたローカル設定とシミュレーション接続を使用します。フロントエンドのビルド、テスト実行、NSIS インストーラー作成は次のとおりです。

```powershell
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --bundles nsis
```

インストーラーは `muse-connector/src-tauri/target/release/bundle/nsis/` に出力されます。`TAURI_SIGNING_PRIVATE_KEY` を設定せずに未署名のローカルインストーラーをビルドする場合は、`--config '{\"bundle\":{\"createUpdaterArtifacts\":false}}'` を付けて実行してください。バイナリのみ必要な場合は `pnpm -C muse-connector tauri build --no-bundle` を実行すると `muse-connector/src-tauri/target/release/muse-connector.exe` が生成されます。

### Linux

Rust ツールチェーン、Node.js 22.12 以降、pnpm、およびシステムパッケージ `build-essential`、`pkg-config`、`libwebkit2gtk-4.1-dev`、`libgtk-3-dev`、`libayatana-appindicator3-dev`、`librsvg2-dev`、`libsoup-3.0-dev`、`libxdo-dev`、`libssl-dev` が必要です。Debian / Ubuntu では次を実行します。

```bash
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev \
  libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev libxdo-dev libssl-dev
```

リポジトリのルートから実行します。

```bash
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --no-bundle
```

リリースバイナリは `muse-connector/src-tauri/target/release/muse-connector` に出力されます。ローカル UI 開発には同じく `pnpm -C muse-connector tauri dev` を使用できます（Windows と同じ分離構成）。

**設定：** Linux 版 Tailscale をインストールした後、一度 `sudo tailscale set --operator=$USER` を実行してください。実行しないとアプリから Funnel を構成できません（serve 設定が拒否されます）。

**サンドボックスコマンド実行：** Linux でも制御されたコマンド実行とクロスデバイス リモート承認を利用できます（既定オフ）。読み取り専用ルート FS・PID 隔離・`.git/hooks` 固定・機密ディレクトリ遮蔽を有効にするため `bubblewrap`（`sudo apt install bubblewrap`）の導入を推奨します。`bubblewrap` または非特権 userns が使えない場合はカーネル Landlock LSM（Kernel ≥ 5.13）へ自動フォールバックし、どちらも使えない場合はフェイルクローズで拒否します。

### macOS

Rust ツールチェーン、Node.js 22.12 以降、pnpm、および Xcode Command Line Tools（`xcode-select --install`）が必要です。リポジトリのルートから実行します。

```bash
pnpm -C muse-connector install --frozen-lockfile
pnpm -C muse-connector build
cargo test --manifest-path muse-connector/src-tauri/Cargo.toml --locked
pnpm -C muse-connector tauri build --bundles app --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

アプリバンドルは `muse-connector/src-tauri/target/release/bundle/macos/` に出力されます。バイナリのみ必要な場合は `pnpm -C muse-connector tauri build --no-bundle` を実行すると `muse-connector/src-tauri/target/release/muse-connector` が生成されます。ローカル UI 開発には同じく `pnpm -C muse-connector tauri dev` を使用できます。

**設定：** 公式サイトまたは Mac App Store から Tailscale アプリをインストールしてサインインしてください。アプリバンドル内の CLI（`/Applications/Tailscale.app/Contents/MacOS/Tailscale`）と Homebrew でインストールした `tailscale` / `cloudflared`（`/opt/homebrew/bin`）を自動検出します。「ローカルドライブを管理（選択した範囲で全操作を許可）」でデスクトップ・書類・ダウンロードなどの保護フォルダーへアクセスする際は、システム確認ダイアログで許可するか、「システム設定 → プライバシーとセキュリティ」で `MuseLink` に該当権限または「フルディスクアクセス」を付与してください。

**サンドボックスコマンド実行：** macOS でも制御されたコマンド実行とクロスデバイス リモート承認を利用できます（既定オフ）。追加依存なしで標準の `/usr/bin/sandbox-exec`（Seatbelt）書き込み制限付きサンドボックスを使用し、書き込み先を許可済みワークスペースとジョブ専用一時ディレクトリに限定、`.git/hooks` と `.git/config` をロックし、`~/.muse-bridge`・`~/.ssh`・`~/Library/Keychains` 等を遮蔽します。Finder や Dock から起動した場合も Homebrew（`/opt/homebrew/bin`）・`/usr/local/bin`・`~/.cargo/bin` などの標準開発ツール `PATH` を自動で補完します。

**ご注意：** 配布済みの macOS ビルドは現在アドホック署名かつ未公証のため、ブラウザーからダウンロードした初回起動時に Gatekeeper にブロックされます（上の「ダウンロードとインストール」の手順で許可するか、このセクションの手順でローカルビルドをご利用ください）。

## コミュニティ

本プロジェクトは [LINUX DO](https://linux.do/) コミュニティと連携・紹介されています。使い方の質問・交流・機能アイデアは [GitHub Discussions](https://github.com/Aenvo/MuseLink/discussions) へ、確認済みの不具合や互換性フィードバックは [GitHub Issues](https://github.com/Aenvo/MuseLink/issues) からお寄せください。

## ライセンスと謝辞

本プロジェクトは [MIT License](./LICENSE) のもとでオープンソース公開されています。旧ファイル API は [muse-file-bridge](https://github.com/TTNAN/muse-file-bridge) v0.3 プロトコルに基づいています。サードパーティ製コンポーネントとライセンス表示については [THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md) をご覧ください。
