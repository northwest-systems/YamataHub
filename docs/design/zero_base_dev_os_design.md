# YamataHub（旧仮称CDER）確定設計仕様書 & 微細PR実装計画（YamataUI 仕様併記）
*(Codex `gpt-6.3-astra` アーキテクチャレビュー指摘 全面統合版)*

> [!IMPORTANT]
> **v2 → v2.1 への決定的な進化（Astra3 レビューで発見された8大ブロッカーの解消とスリム化）**
> 1. **SQLite廃止 ＆「要求正本」と「実行状態」の物理分離（ABA問題の根絶）**：Gitブランチ切替でLeaseや実行状態が巻き戻る罠と二重管理の不整合を排除するため、Phase 1からSQLiteを削除。Git管理可能な **要求・検査定義（`<repo>/.cder/`）** と、checkoutの影響を受けない **外部ローカル実行状態（`<state-dir>/<project-id>/`：不変スナップショット＋原子的ポインタ切替）** に完全分離した。
> 2. **`input_digest` × `artifact_digest` × `lease_nonce` による5段階拘束**：単なる世代番号ではなく、「ベースコミット・担当Clause改訂・依存成果物ハッシュ・変更許可・検査定義」の合成ハッシュ（`input_digest`）で成果物・証拠・承認を厳格に拘束する。
> 3. **双方向 Default Deny と検査条件の聖域化**：自己申告 `Receipt` との一致だけで合格にしない。実行前に確定した `Clause.authorization`（`read / write / export / checks`）と実差分を双方向照合し、保護された受入テスト設定の改変や「実行テスト0件での終了コード0偽装」を機械拒絶する。
> 4. **リモート反復開発プロトコル（`NeedContext` / `NeedVerification` / `Checkpoint`）**：`superbot` や `Cloudflare Workers` 等の非マウント環境が「一発当て推量API」にならないよう、共通 `json-stdio-bridge` 上で **許可範囲内の追加ファイル断片要求・登録済み `check_id` のローカル試行要求・中間チェックポイント保存** をサポートする。
> 5. **`1 Attempt = 1 外部Worktree` と3段階信頼境界**：停止不能なWorkerやWindowsのファイルロックが人間の巻き取りや他試行を破壊しないよう、作業領域をAttempt単位でリポジトリ外に分離。また未信頼コードの静的検疫と動的テスト実行の信頼境界を分離する。
> 6. **Phase 1 MVP の再定義**：並列作業の依存同期と **「統合候補（Merge Candidate）に対する直列再検査」** をPhase 1必須に昇格させる一方、SQLite・全言語Tree-sitter・MCP常駐・Rule Compiler・UI開発をPhase 2以降へ延期し、核となる信頼性を最短・最少トークンで実装する。

---

## 1. 目的と基本原則

- **CLI完結（Headless Core）**：コアにWeb UIや特定デザイン系（LUMEN UI等）は一切含めない。全操作・Local Review・介入をCLI（人間向け2D整形表示 ＋ 外部連携用共通JSON出力）で完結させる。将来のデフォルトUI構築自体を本OSの実戦受入試験（ドッグフーディング）とする。
- **AI・クラウド全停止サバイバル**：最後にローカルへ永続化された状態（チェックポイント含む）から、AI・クラウド・さらにはCDER CLI自体が停止しても、平文ファイル（`.cder/` と `UNIT.md`）および標準Git操作だけで人間が作業を再開・完遂できる。
- **実行者の完全交換可能性**：`Human`、ローカルプロセス（`codex`, `claude`, `agy` 等）、リモート非マウント基盤（`superbot`, `Cloudflare Workers` 等）を単一の実行契約で切り替えられる。
- **Deterministic First & Default Deny**：機械判定可能な境界・整合性検査を先行させ、未検査・解析不能な項目を暗黙に `PASS` としない（`PASS / FAIL / UNKNOWN` の厳格分離）。

---

## 2. 永続化と一貫性アーキテクチャ（SQLiteレス・物理2層分離）

Git操作（`checkout / reset / worktree`）による実行状態の巻き戻り（ABA問題）と、人間のエディタ直接編集との競合を防ぐため、データを **「宣言的な要求正本」** と **「動的な実行状態」** に物理分離する。

```text
[1] リポジトリ内：宣言的正本（Git管理可能・人間が直接編集可能・単一の管理Worktreeから読取）
<repo-root>/.cder/
├── project.toml                # project_id, 既定ポリシー, 登録アダプタ一覧
├── intents/
│   └── I-001.md                # 指示原本・改訂履歴（原文参照アンカー付き）
├── clauses/
│   └── C-001.toml              # 要求仕様・Expected・事前認可(read/write/export)・検証check_id群
└── checks/
    └── chk-search.toml         # 【保護対象】信頼済み検証コマンド・保護入力パス・必須テスト件数条件

[2] リポジトリ外：ローカル実行状態（checkout不変・OS標準データ領域・短パス）
<local-data-dir>/cder/<project-id>/
├── locks/
│   └── state.lock              # OSファイルロック(LockFileEx / flock): 数msの状態遷移時のみ保持
├── state/
│   ├── current.json            # 原子的renameで切り替わる現在状態スナップショットポインタ
│   └── snapshots/<seq>.json    # 不変の状態スナップショット（クラッシュ時は直前確定版へ即復旧）
├── units/<unit-id>.json        # Unit論理状態・依存関係・通知取得カーソル
├── attempts/<attempt-id>/
│   ├── packet.json             # 配布したWorkPacketと input_digest
│   ├── checkpoints/            # リモート/ローカルからの途中差分退避
│   └── submission.json         # 提出パッチ・Receipt・artifact_digest・消費メトリクス
├── evidence/<evidence-id>.json # input_digest + artifact_digest に拘束された機械検査結果
├── proposals/<prop-id>.toml    # 要求外の未実装提案（独立プレーンテキスト）
├── events/ledger.jsonl         # 追記専用の全イベント・失敗・トークン消費ログ
└── wt/<unit-id>-<attempt-seq>/ # 【リポジトリ外】Attempt専用の短いGit Worktree + UNIT.md
```

### 外部エディタ編集の安全な取り込み
- 人間が `<repo-root>/.cder/clauses/*.toml` を直接編集した場合、次回CLI実行時にファイル内容のSHA-256変化を検出し、構文検証の上で新しい仕様スナップショットとして確定させる。構文エラーや未解決競合がある間は、関連Unitの受入・統合を機械的に停止（フェイルクローズ）する。

---

## 3. 最小データモデルと双方向 Default Deny

エンティティは **`Intent` / `Clause` / `Unit` / `Attempt` / `Evidence`**（＋平文 `Proposal`）の最小構成としつつ、論理的に不可欠な「事前認可」「Expected/Actual分離」「未確定状態」を `Clause` と `Evidence` の構造内に厳密保持する。

### 3.1 `Clause` スキーマ（事前認可と合格条件の一体定義）

```toml
id = "C-001"
intent_id = "I-001"
area = "list/search"                     # 機能領域タグ（現在の仕様書 SPEC.md / 2D仕様図鑑の自動編纂キー）
supersedes = []                          # 上書き・廃止した旧Clause ID（例: ["C-003"]）
source_anchor = "I-001#L3-L4"            # 指示原本や既存仕様への明確な根拠参照
origin = "explicit"                      # explicit | derived | assumption
resolution = "confirmed"                 # unresolved | confirmed | superseded
statement = "一覧を名前で部分一致検索でき、空文字時は全件表示する"

[expected]
changes = ["検索クエリ入力処理", "部分一致フィルタ関数"]
preserve = ["既存の列構成", "初期表示のソート順"]
# 仕様解釈ズレ防止用の入出力具体例（コードを書く前・読む前に人間が3秒で解釈の正誤を判定できる）
examples = [
  { case = "部分一致", input = "query='商事'", expected = "'ABC商事' が表示される" },
  { case = "境界:空文字", input = "query=''", expected = "全件が元の並び順で表示される" },
  { case = "解釈確認(assumption)", input = "query='abc'", expected = "大文字'ABC'にも一致する（要確認）" }
]

[authorization]
read = ["src/**", "tests/**"]            # ローカル読取許可
write = ["src/list/**"]                  # 変更許可パス（Default Deny境界）
export = ["src/list/**", "src/types/**"] # リモート(superbot/CF Workers)への外部送信許可境界
dependency_changes = false               # Cargo.toml / package.json 等の依存追加を禁止
allowed_public_symbols = ["filterList"]  # 事前承認された公開変更（空なら公開API追加禁止）

[verification]
required_checks = ["chk-list-unit", "chk-order-regression"]
manual_checks = []                       # 自動テスト不能環境(GUI実機・外部連携等)での人間確認項目
confirm_modes = ["auto"]                 # auto | notify | review | preview | manual (併用可: ["review", "preview"])
```

### 3.1.1 `Intent` と `Clause` の違い（なぜ2つに分けるのか）
- **`Intent`（依頼原本＝「あなたが言った生の発言」・1回の依頼に1つ）**：複数の要望が混ざった自然言語の原文記録（例：「検索を足して。表示順は変えず、再起動しても保持して」）。AIによる改変禁止の証拠原本。
- **`Clause`（個別条項＝「1つずつ合否判定・承認・差戻しできる最小単位」・1つのIntentから複数生成）**：上記1つのIntentを `C-001(検索)` / `C-002(順序維持)` / `C-003(再起動保持)` に分解したもの。これにより「`C-001` は合格で確定、`C-002` だけ差し戻し、`C-003` は途中で要件撤回」という **Gitブランチより細かい部分承認・部分変更** が可能になる。

### 3.1.2 仕様解釈の正誤判定と「誤解釈による自己合格」の防止
AIが仕様を誤解したまま「誤解に沿ったコード」と「誤解に沿ったテスト」を両方書くと、機械テストはPASSしてしまう。これを追加LLMレビュー（高トークン消費）なしで防ぐため、以下の2段構えをとる。
1. **解釈の炙り出し（`origin` 分類 ＋ `examples` 具体例表）**：指示原文に明記された事項（`explicit`）、既存コード規約から一意に導出された事項（`derived`、参照先必須）、**AIが補完した解釈（`assumption`）** を厳格に分離し、各Clauseに2〜4件の入出力具体例（正常・境界・対象外）を持たせる。
2. **残トークン節約モード／事前5秒チェック**：`assumption` を含む条項は自動で `confirm_modes` に `review` フラグが立つ（または `--confirm-assumptions` 設定時は実装前に5秒だけ具体例表を人間へ提示する）。人間は500行のコードではなく **「AIが仮置きした解釈（assumption）と3行の入出力例」** だけを見て解釈違いを即座に修正できる。

### 3.3 Git単位より1〜2段細かい「マイクロ・ローカルPR」とテスト過不足レンズ
**ローカルPR（Local Review）は廃止しないどころか本OSの中核機能である。** Gitブランチ全体の巨大Diffをそのまま見せるのではなく、CLI（および常駐サーバー不要の単一静的HTMLレポート出力 `--format html`）で **1〜2段粒度を下げたスライス表示** を行う。
- **粒度1（Clauseスライス）**：Git変更ハンク（Hunk）を `Clause` 単位に切り分け、「どの条項のための、どの数行の変更か」と「どの条項にも紐づかない無所属・付随ハンク」を分離表示する。条項単位での個別承認・個別差戻しが可能。
- **粒度2（本体コードとテストの分離 ＆ テスト過不足レンズ — 0トークン機械集計）**：残トークンが少なく人間が目視確認する場合や、自動テストが走らない環境を支援するため、以下を機械抽出して並置する。
  1. **カバー範囲の対照**：`Clause.expected.examples`（必要な正常系・境界ケース）に対し、どのテスト関数が対応しているか（未カバーの境界例がないか、自動テスト不能環境では `manual_checks` がチェック済みか）。
  2. **過剰テスト警告（Test Bloat Alert）**：本体変更量に対してテストコード行数・ケース数が異常肥大している場合や、要求外の内部実装詳細を固定しすぎているテストをハイライトし、不要テストの削除指示を1コマンドで行えるようにする。

### 3.4 人間が「現在の仕様」を常時追える生きた仕様アーチファクト（0トークン自動編纂）
依頼（`Intent`）を繰り返すと、「過去の変更差分の山」だけでは **「結局、今このシステムの正式仕様はどうなっているのか？」** を人間が追えなくなる。これを解決するため、`cder integrate` 完了時（および `cder spec` 実行時）に、LLMを一切使わず構造化データから以下の2つのアーチファクトを自動生成・更新する。
1. **リポジトリ内 Markdown 仕様台帳（`.cder/SPEC.md` または `docs/SPEC.md`）**：
   - `superseded`（後から変更・廃止された古い条項）を除外し、**現在有効（`integrated & active`）な `Clause` だけを機能領域（`area`）ごとに整理した「現在の正式仕様書」**。
   - 各仕様項目に「現在の振る舞いと入出力例」「いつどの依頼で決まったか」「現在その仕様を保証している実コードとテスト名」が自動で紐づくため、ドキュメントと実装が絶対に乖離しない。
2. **人間向け2次元ビジュアル仕様図鑑（単一静的HTML `spec-atlas.html`）**：
   - 常駐UIサーバー不要で出力される1枚の閲覧用HTML。機能ごとの現在の仕様カード・関連マップ・未確定（`assumption`）フィルタに加え、トグル1つで「旧仕様 → 現仕様への変遷履歴」を2次元で俯瞰できる。

### 3.2 `input_digest` と `artifact_digest` による厳格Fencing

古い仕様・依存先変更・Gate後の手動書き換えによる誤合格を100%防ぐため、以下の合成ハッシュを計算する。

```text
input_digest = SHA256(
    project_id || base_commit ||
    sorted(assigned_clause_content_hashes) ||
    sorted(dependency_unit_artifact_digests) ||
    authorization_hash || verification_check_defs_hash
)
artifact_digest = SHA256( git_tree_hash_of_worktree_including_untracked )
```

- **5段階の再照合バリア**：① `Submission` 受領時、② `Gate` 開始時、③ `Gate` 終了時、④ `Review` 承認時（承認レコード自体に `input_digest` と `artifact_digest` を刻印）、⑤ `Integrate` 統合直前。1ビットでも変化していれば旧証拠・旧承認は自動失効（`stale`）する。
- **双方向 Default Deny**：
  - `Expected → Actual`：`required_checks` がすべて保護定義どおり実行・合格しているか（未確定 `unresolved` 条項が残っていれば完了不可）。
  - `Actual → Authorization`：変更された全ファイル・依存定義変更が担当 `Clause.authorization.write` 集合の和集合内に収まっているか。Workerの `Receipt` に正直に書かれていても、`Clause.authorization` にない範囲変更は機械的に `FAIL (UNAUTHORIZED_CHANGE)` とする。機械判定できない意味的妥当性は勝手に `PASS` にせず `UNKNOWN`（Review対象）として扱う。

---

## 4. リモート反復開発対応・汎用アダプタ契約（Human / Local / Superbot / Cloudflare Workers）

Cloudflare Workers や superbot 等のリモート実行基盤で「事前バンドルだけでは不足するファイルの追加参照」や「ローカルコンパイラ・テストを使った反復修正」を可能にしつつ、コアの肥大化を防ぐため、すべての外部連携を **共通 `Executor Protocol`（JSON over stdio / Pull型ステートマシン）** に統一する。HTTP通信・認証・キュー制御は薄いブリッジプログラム（`cf-worker-bridge`, `superbot-bridge`）側に分離する。

```mermaid
sequenceDiagram
    participant C as CDER Core (Local)
    participant B as Adapter / Bridge (Local Process or HTTP Bridge)
    participant R as Remote Worker (superbot / Cloudflare Workers)

    C->>B: Dispatch(WorkPacket: lease_nonce, input_digest, Clauses, initial export files)
    B->>R: ジョブ投入 / セッション開始
    loop 反復開発ターン (上限回数・トークン予算付き)
        R-->>B: NeedContext(["src/types/item.ts:1-60"])
        B-->>C: 中間要求: NeedContext
        Note over C: Clause.authorization.read & export を検査<br/>秘密情報補助スキャン実施
        C->>B: ContextResult(許可断片のみ返却 / 範囲外はDenied)
        B->>R: ファイル断片提供
        R-->>B: NeedVerification(check_id="chk-list-unit", candidate_patch)
        B-->>C: 中間要求: NeedVerification + Checkpoint保存
        Note over C: 静的検疫後、登録済み check_id のみを隔離実行<br/>(任意のシェルコマンド要求は構造上不可) + UNIT.md更新
        C->>B: VerificationResult(FAIL: ソート順回帰テスト失敗ログ, export検閲済)
        B->>R: 診断結果返却
    end
    R-->>B: Submit(final_patch, receipt)
    B-->>C: Submission(lease_nonce, input_digest, patch, receipt)
    Note over C: 最終Gate検問 & Evidence確定
```

### アダプタ能力宣言と柔軟なセッション戦略
固定的な「毎回必ずセッション破棄」は強制しない。アダプタが `[capabilities]`（`session_resume`, `context_request`, `verification_request`, `checkpoint`, `cancel`）を宣言し、Coreは「同一セッションへの差分継続」「再構成して新規Attempt起動」「別アダプタ/人間への移譲」を失敗回数やコンテキスト増加量に応じて選択できる設計とする。また、**転送サイズ（bytes）・モデル入力トークン・総消費トークン** を分離計測し、同一エラー連発や予算超過を防ぐリトライ上限（Circuit Breaker）を設ける。

---

## 5. 信頼境界・テスト保護・停止不能Worker/Windows耐性

### 5.1 未信頼コード実行の3段階信頼境界と検査保護
1. **静的検疫（コード未実行）**：`lease_nonce` / `input_digest` 照合、パス正規化、Windows大文字小文字衝突検査、予約名・末尾空白/ドット・Symlink/Junction/Reparse Point拒否、`authorization.write` 外および **保護対象（`.cder/**`, `checks` の `protected_inputs`＝既存受入テストやテスト設定）** への変更拒否。
2. **動的検査（`Verification Policy` 実行）**：
   - Workerが指定したコマンドではなく、`.cder/checks/<check_id>.toml` に事前登録された信頼済みコマンドのみを実行する。
   - **0件実行PASS偽装の防止**：終了コード0だけでなく、期待されるテストスイート実行件数（`min_executed_tests` / レポート出力検証）を満たさない場合は `FAIL` または `UNKNOWN` とする。
   - **実行隔離ポリシー**：環境変数サニタイズ（APIキー・クラウド認証情報の除去）＋一時HOME/APPDATA分離を標準適用し、隔離ランナー（WSL2隔離環境・コンテナ・OSサンドボックス等）が利用可能な場合はネットワーク遮断下で自動実行する。未信頼リモートアダプタ由来かつホストに隔離ランナーがない場合は、動的実行前に人間承認（`awaiting_exec_approval`）で停止できる安全弁を持つ。

### 5.2 停止不能Workerを無力化する人間巻き取り（`1 Attempt = 1 External Worktree`）
- `Unit` と `Worktree` を1対1固定にしない。各 `Attempt` はリポジトリ外の短い専用パス `<ext-state>/wt/<unit>-<attempt>` を使用する。
- **Takeover手順**：
  1. `cder takeover <unit>` 実行時、現在稼働中のAttemptへ停止要求（Windows Job Object破棄 / Unix PGIDシグナル / リモートCancel）を送る。
  2. プロセス完全消滅が確認でき、ファイルロックもなければ作業領域を引き継ぐ。**万一子孫プロセスが停止しない・Windowsファイルロックが解放されない場合でも待機せず、旧Worktreeを `abandoned_quarantine` として切り離し、直近の確定チェックポイント（および回収可能な安全差分）から人間用の新Worktree `<unit>-human-<seq>` を即座に生成する**。これによりゾンビプロセスによる人間編集の上書きは物理的に起きない。
  3. Worktree削除（`git worktree remove`）がWindowsのAV/IDEロックで失敗しても完了判定と切り離し、`cleanup_pending` キューで非同期回収するため状態破損が起きない。

### 5.3 AI・クラウド・CDER全面停止時のサバイバル保証
- `dispatch` 時、`Checkpoint` 受領時、要求変更時、Gate終了時の全タイミングで、作業Worktree直下の `UNIT.md` を自動更新する（担当要求、基準コミット、変更許可/禁止範囲、最後に回収した差分状況、そのままコピペ実行できるテストコマンド、通常の `git merge` による手動完了手順を記載）。
- **明確な保証境界**：「最後にローカルへ永続化された確定状態またはCheckpointから、AI・クラウド・CDER CLIなしで人間が即座に作業再開できること」（※リモート側メモリ内にあり未送信の作業分は対象外と明示）。

---

## 6. 並列同期と「統合候補（Merge Candidate）」直列再検査（Phase 1必須）

個別Unitが古いBase上でGateに合格しても、並列他Unitとマージした瞬間に意味的破綻が起きる問題を防ぐため、状態遷移において **`accepted`（単体合格・承認済）と `integrated`（ベースブランチ統合完了）を厳格に区別** する。

```text
planned → ready → running → submitted → verifying ─┬─→ review → accepted → integrating → integrated
                     ↑                             ├─→ failed ──┘               │
                     └─────────────────────────────┴─→ stale  ←─────────────────┘ (統合再検査失敗/競合時)
```

1. **完了イベント同期**：先行Unitが統合（または依存成果物が確定）すると、変更パス・`artifact_digest`・確定事項が自動記録され、`depends_on` や参照範囲が交差する他Unitの `input_digest` が再計算されて差分通知（または `stale` 検知）が行われる。
2. **直列 Integration Gate**：`cder integrate` はプロジェクト単位で直列化され、一時的な統合検証Worktree上で **「最新のターゲットブランチ ＋ 当該Unitの成果物」をマージした状態のツリーに対して再度 `required_checks` を実行** する。これに合格して初めてターゲットブランチ参照を進める。

---

## 7. スリム化した段階的実装計画（週次トークン予算を大幅節約）

Astra3の指摘どおり、効果が未実証な複雑機構をPhase 1から徹底排除し、最も価値が高い「契約・隔離・並列同期・リモート反復・人間巻き取り・安全統合」の縦断コアに集中する。

### Phase 1：高信頼ヘッドレスMVP（実装対象・Go範囲）
- **永続化・排他**：リポジトリ内 `.cder/`（Intent / Clause / Protected Check TOML）＋ リポジトリ外状態ストア（不変スナップショット＋原子的ポインタ＋短時間ファイルロック、**SQLiteなし**）
- **境界・Fencing**：`input_digest` / `artifact_digest` / `lease_nonce` 5段階照合、4権限（`read / write / export / checks`）による双方向Default Deny
- **アダプタ（3種＋実証1種）**：`human`、汎用 `local-process`（代表CLI 1種以上で実機検証）、汎用 `json-stdio-bridge`（`NeedContext / NeedVerification / Checkpoint / Submit` 対応）＋ 非マウント環境を模擬/接続するリモートブリッジ実証1種
- **検査・同期・統合**：静的検疫 ＋ 保護 `Verification Policy` 実行 ＋ CLI Local Review（Expected/Actual/Authorization/Evidence/Proposal表示・個別承認・差戻し）＋ `depends_on`/交差変更同期 ＋ **直列 Integration Gate** ＋ `UNIT.md` サバイバル投影
- **ベースライン計測**：受入済みClause当たり総消費トークン（計画・初期・追加参照・実装・検査・再試行・手戻り内訳）、初回合格率、人間介入時間の自動記録

### Phase 1 必須受入試験（正常系デモだけでなく異常系15項目を自動テスト化）
1. TOML直接編集競合の検知とフェイルクローズ / 2. Gitブランチ切替時のABA防止 / 3. クラッシュ時の直前スナップショット復旧 / 4. Gate中・Gate後の変更による旧証拠・旧承認失効 / 5. 遅延・重複Submission拒否 / 6. リモート `NeedContext` の `export` 境界強制 / 7. リモート `NeedVerification` の登録 `check_id` 限定実行 / 8. 保護テスト改변・0件実行PASSの拒否 / 9. Receipt正直申告による未認可変更の拒否 / 10. 停止不能Worker存在下での別Worktree安全な人間Takeover / 11. Windowsファイルロック時の削除保留と状態保護 / 12. 2並列Unitの依存反映と統合候補再検査での不整合検出 / 13. AI・クラウド・CDER停止時の `UNIT.md`＋純粋Git再開 / 14. リトライ上限Circuit Breaker動作 / 15. Windows・WSL2（およびUNIX系パス規則）でのポータブル動作

### Phase 2 以降（Phase 1 の実測ベースライン取得後に投資判断）
- 言語別 Tree-sitter 公開シンボル解析と骨格抽出の高度化
- 低コスト/ローカルLLMによる Tier 1 意味監査と失効条件付きキャッシュ
- ローカルCLI向け MCP / Hook リアルタイム連携、SQLite高速検索インデックス（実測で遅い場合のみ）
- 蓄積メトリクスに基づく `Rule Compiler`（旧Dreaming）
- **本OS自身（`YamataHub`）を使った「`YamataUI`（デフォルトLocal Review & Spec Atlas UI）」の自律ドッグフーディング開発**

---

## 8. 正式名称・`agy` トークン温存・人間レビュー用の微細PR分割計画

### 8.1 プロジェクト構成と実装分担（`agy` トークン極小化）
- **コア開発基盤：`YamataHub`**（CLI名：`yamata`、リポジトリ内定義ディレクトリ：`.yamata/`、外部状態領域：`<local-data>/yamatahub/`）
- **UIコンポーネント基盤（低優先・モック承認後に着手）：`YamataUI`**
  - 標準 **Web Components（Custom Elements + Shadow DOM、フレームワーク非依存）** 縛り。
  - **テーマ体系**：**Tokyo Night** を唯一のベースとし、**Dark / Light** の2モード × **Default / モノクロ / レッド / パープル / グリーン / ブルー / イエロー / オレンジ / ゲーミング（新規ボーダーを生やさず既存アクセント色のみ滑らかに変化）** に対応。
  - **幾何・タイポグラフィ**：**`Cascadia Mono`（＋`BIZ UDゴシック`, `tabular-nums slashed-zero`）** を正式採用。全要素を **角丸 `0px`** に統一してボーダーと角の不整合を根絶。ステータスや表記欄は文字数によらず **`ch` 単位の固定等幅＋超過時 `...`（ellipsis）** とし、本文・コード・シェルは横スクロールさせず **自動折り返し** とする。
  - **コピペ安全性＆1画面完結・ウインドウ分岐**：Diff / Shell / HTML ソースでは **行番号と `+`/`-`/`$` 記号を別要素（非選択ガター）** に分離し、マウス範囲選択だけで純粋なコードがコピーできる構造とする。別PJ・タスク状況・稼働LLM・作業タブ（Diff / Shell / HTML / Spec）を **ドラッグ可変幅カラムの1画面** に集約し、任意のPJやタブを **`BroadcastChannel` 同期付きの別ウインドウ（および画面内2分割）へ分岐** できる。
- **実装エンジン分担**：`agy` 側のトークン消費を最小限に抑えるため、各PRのコード実装と単体テスト実行ループは **`codex exec -m gpt-6.2-sol`** または **`gpt-6.1-terra`** に明確な1-PR契約を渡して実行させ、`agy` は薄いオーケストレーションと最終差分検品のみを行う（Codex週次40%未満・agy週次50%未満を大幅に下回る省燃費運用）。

### 8.2 人間が1つずつ無理なく見られる微細PRロードマップ（1 PR ＝ 約150〜380行・単一責務）

| PR番号 | ブランチ / PR単位 | 変更内容（単一責務） | 主な検証テスト |
|---|---|---|---|
| **PR-01** | `pr-01-spec-schema` | `YamataHub` Cargo初期化、`.yamata/` 平文スキーマ（`Intent`, `Clause`[根拠分類・具体例・4権限], `Protected Check`）と外部直接編集ハッシュ検知 | TOML往復・構文エラー時のFail-Close試験 |
| **PR-02** | `pr-02-external-store` | checkout不変の外部状態ストア、短時間ファイルロック（Win `LockFileEx` / Unix `flock`）、不変スナップショット＋原子的ポインタ切替 | 並列書込競合・クラッシュ復旧・Git branch切替ABA防止試験 |
| **PR-03** | `pr-03-digest-fencing` | `input_digest` × `artifact_digest` × `lease_nonce` 算出と5段階バリア検証器 | Gate中/承認後の変更による旧証拠・旧承認自動失効試験 |
| **PR-04** | `pr-04-worktree-takeover` | `1 Attempt = 1 外部短パスWorktree` 管理、各遷移での `UNIT.md` 自動投影、停止不能Worker隔離 `takeover`、Winロック非同期削除 | 停止不能ダミープロセス下での人間Takeover・純粋Git再開試験 |
| **PR-05** | `pr-05-universal-adapter` | `human` / `local-process`（Win JobObject・Unix PGID）/ `json-stdio-bridge`（`NeedContext`[`export`検閲]・`NeedVerification`・`Checkpoint`）＋ リモート実証ブリッジ | `superbot` / `CF Workers` 想定の追加参照・境界外拒否・登録テスト反復試験 |
| **PR-06** | `pr-06-default-deny-gate` | 静的パッチ検疫（トラバーサル・Symlink・保護テスト変更拒否）、隔離 `check_id` 実行、`min_executed_tests`（0件実行PASS防止）、Circuit Breaker | Receipt正直申告の未認可変更拒否・0件テスト偽装拒否試験 |
| **PR-07** | `pr-07-micro-pr-and-spec` | 条項スライス型マイクロLocal PR（本体/テスト分離・テスト過不足/肥大警告・個別承認/差戻し）＋ 0トークン `SPEC.md` & `spec-atlas.html` 自動編纂 | 過剰テスト警告・`superseded` 除外の最新仕様書出力試験 |
| **PR-08** | `pr-08-sync-integration` | 2並列 `depends_on`/交差変更通知 ＋ 一時マージWorktreeでの直列 `Integration Gate` 再検査（全15受入試験の統合完走） | 2並列Unitの意味競合検出と安全マージE2E試験 |
| **PR-U1〜U3** | `yamata-ui-*` *(低優先)* | モック承認済みの `YamataUI` Web Components（テーマ基盤 → Diff/Clause部品 → `yamata --json` ビューア）を `YamataHub` 自身のテスト課題として実装 | 全テーマ・`1Il/0O` 視認性・Web Components単体動作試験 |
