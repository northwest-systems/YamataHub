# コマンドと設定

[Group のレビューと Scope の版管理](groups.md)

[クイックスタート](../README.md) · [想定ワークフローと利用例](git-example.md) · [オブジェクト構造](objects.md) · [ビルド方法](build.md)

```text
yhub [--json] [--home <保存先>] <コマンド> [引数...]
```

`--json` を付けるとすべての CLI 操作結果を機械可読な JSON で出力します。対象プロジェクトのフォルダで `yhub init` を実行すると、そのフォルダ（Base フォルダ）と保存先の対応がユーザーデータ領域（環境変数 `YHUB_DATA_DIR`、未設定時は OS 標準のユーザーデータフォルダ配下の `yhub/`）に登録されます。以降は登録済みの Base フォルダ配下および `hubs/<ID>/` 配下から **`--home` なしで全コマンドを実行できます**（明示的に `--home <保存先>` を指定することも可能です）。

`<TARGET>` は編集区分付きのスコープ指定（例: `fn:src/cart.py#subtotal`・`comment:src/`・`doc:docs/`・`test:tests/test_cart.py#test_sub`・`file:assets/`。接頭辞省略時は `#` があれば `fn:`、なければ `file:`）、各 `<ID>` は自動採番される小文字 16 進数 6 桁の識別子です。末尾に `/` を付けたパス（例: `doc:docs/`・`test:tests/`）はフォルダ配下の全ファイルを再帰的に対象とします。`clause create` や `hub create` がエディタ（vim 等）を自動起動することはありません。

![初期化と秘匿キー・検査登録の後に Clause と Hub を作成し、CLI または yhub web で変更の検証と承認を経て Base に取り込む流れ](workflow.svg)

## 編集スコープの区分（`<TARGET>`）

| 区分 | 指定書式 | 許可される変更（範囲外は機械的に拒否） |
| --- | --- | --- |
| `doc` | `doc:<PATH>` / `doc:<DIR>/` | UTF-8 ドキュメント（`.md` / `.markdown` / `.txt` / `.rst` / `.adoc`）の作成・編集・削除。フォルダ指定時も配下の変更ファイルすべてに文書拡張子・UTF-8・非実行権限を強制し、バイナリ混入を拒否します。 |
| `comment` | `comment:<PATH>` / `comment:<DIR>/` | Rust・Python・JavaScript ソース内のコメントのみの変更（既存ファイル対象）。構文木を比較し、コメント以外のコード・構造が 1 箇所でも変わると拒否します。 |
| `fn` | `fn:<PATH>#<FUNC>` | 指定した既存トップレベル関数の本体ブロックのみの変更。同ファイル内の別関数と並行して `active` にできます。 |
| `test` | `test:<PATH>[#<FUNC>]` / `test:<DIR>/` | テストファイル（特定テスト関数またはフォルダ配下一括）や新規テストの作成・編集を許可します。 |
| `file` | `file:<PATH>` / `file:<DIR>/` | 変数・型・新規関数追加・画像などのバイナリを含む任意のファイル全体（またはフォルダ配下一括）の作成・変更・削除。 |

親子関係にあるパス（例: `doc:docs/` と `doc:docs/guide.md`、`comment:src/` と `fn:src/cart.py#subtotal`）は自動的にスコープ競合として判定され、同時 `active` による上書き事故を防ぎます。

## レビュー画面の URL

Clause を選んで「左右比較」を開くと、URL の末尾に `#project=…&clause=…&tab=diff&view=split` のような表示状態が付きます。同じ Web サーバーでその URL を開くか、再読み込みすると同じ画面に戻ります。Clause やタブの移動はブラウザの「戻る」「進む」でもたどれます。

- 絞り込み、Group の折りたたみとレビュー画面、左右ペインの調整幅も復元します。
- 待機中の Clause に退避差分があれば、選択中の比較方式で最新の退避内容を表示します。
- URL にはプロジェクトの絶対パス、未保存の入力、承認チケットを含めません。リンクは表示状態を指定するためのもので、過去の差分を固定するものではありません。

## プロジェクト全体・Base・ブラウザ UI（`web` / `env` / `init` / `status` / `gc` / `base`）

| 書式 | 動作 |
| --- | --- |
| `web [start] [-d\|--daemon] [--port <PORT>] [--host <HOST>] [--no-open] [--read-only]` | 内蔵のローカルブラウザ操作画面（Tokyo Night 統一ワークベンチ、既定 `http://127.0.0.1:4173`）を起動します。`-d` 省略時はフォアグラウンド起動（`Ctrl+C` で停止）、`-d` 指定時はバックグラウンドで起動してプロンプトへ戻ります。`--port 0` で空きポートを自動選択し、`--read-only` で閲覧専用にできます。 |
| `web stop` | `yhub web -d` または `yhub web start -d` でバックグラウンド稼働中のローカル Web サーバーを停止します。 |
| `web status` | バックグラウンド Web サーバーの稼働状態（URL・PID・閲覧専用有無）を表示します。`yhub web status --json` で JSON を出力します。停止中は通常表示で `stopped`、JSON で `{"running":false}` を返します。 |
| `env [sh\|bash\|zsh\|pwsh]` | `hub create`・`hub cd`・`base cd`・`hub merge`・`hub stack` 実行時に自動でディレクトリ移動するシェル関数を出力します。 |
| `init [SOURCE]` | 元フォルダ（省略時はカレントフォルダ `.`）を一度だけ読み取って Base フォルダとして登録し、初期 Base（`revision 0`）を作ります。 |
| `status` | 現在の Base 版と全 Clause の状態・draft 件数・スコープ・タイトルを表示します。 |
| `gc` | 現在の Base と積層履歴、稼働中 Hub、退避差分のいずれからも参照されない `trees/` と `objects/` を削除します。 |
| `base cd` | 登録元の Base フォルダへ移動します（シェル関数未読込時はパスを表示します）。 |
| `base show` | 現在の Base の版番号・Tree ハッシュ・直近の Clause・管理ファイル一覧を表示します。 |
| `base history` | `revision 0` から現在までの Base 積み上げ履歴（版・Tree・Clause ID・タイトル）を表示します。 |
| `base functions <FILE>` | Base 内の指定ファイルから予約可能なトップレベル関数を `fn:パス#関数名`（テストファイルは `test:パス#関数名`）で列挙します。 |
| `base export <DEST>` | 現在の Base を `--home` 外の空または新規ディレクトリ `<DEST>` に書き出します。 |

### 除外設定（`config.toml`）

`--home` 直下の `config.toml` に `.gitignore` 形式のパターンを記載します。初回から指定する場合は `init` 前に用意してください。なければ [初期設定](../config.toml)（`.git`、`node_modules`、`target`、`__pycache__`、`.pytest_cache`、`.ruff_cache`、`.mypy_cache`、`*.pyc`、`.venv`、`.env*` 等）が作成されます。

```toml
ignore = [".git", ".pytest_cache", "__pycache__", "*.pyc", ".env", ".env.*", "*.key", "*.pem"]
```

大文字と小文字は区別しません。変更は次のコマンドから有効になり、**既に Base に含まれる管理対象ファイルは後から除外パターンを追加しても変更・削除を追跡します。** シンボリックリンクは扱えません。

## キー指定の秘匿管理（`hide` / `unhide`）

テストに限らず、評価用スイート・解答例・社内向け仕様書・参照実装など任意のファイルやフォルダ群にキー名（例: `test1`、`internal-docs`）を付け、作業フォルダ（`hubs/<ID>/`）から隠すかどうかをキー単位で切り替えます。

| 書式 | 動作 |
| --- | --- |
| `hide set <KEY> <PATH...> [--hidden]`（別名: `create` / `add`） | キー名 `<KEY>` に 1 つ以上のファイルまたはフォルダ（例: `tests/unit/`、`docs/answers/`）を登録・更新します。まだ Base に存在しない新規予定パスも先に登録できます。`--hidden` を付けると登録と同時に秘匿状態（`hide`）にします。 |
| `hide list` | 登録済みの全キー、状態（`hidden` / `visible`）、対象パス一覧を表示します。 |
| `hide show <KEY>` | 指定したキーの設定と、現在の Base 内で該当するファイル一覧を表示します。 |
| `hide <KEY...>` | 指定したキー（例: `yhub hide test1`）を秘匿状態にし、現在 `active` な作業フォルダからも該当ファイルを即座に隠します。 |
| `hide [--all]` | 登録済みの**全キーを一括**で秘匿状態にします。 |
| `unhide [<KEY...>] [--all]` | 指定したキー（省略時または `--all` 指定時は**全キーを一括**）の秘匿を解除し、`active` な作業フォルダへ該当ファイルを即座に復元します。 |
| `hide delete <KEY...>`（別名: `remove`） | 指定したキーの登録を削除します（秘匿されていたファイルは稼働中の作業フォルダへ復元されます）。 |

- **完全秘匿ルール**: `hide` が有効（秘匿中）なパスは、どの Clause の作業フォルダ（`hubs/<ID>/`）にも出力されず編集・新規作成できません。親フォルダ一括スコープ（例: `doc:docs/`）を予約した場合でも、秘匿中のサブパス（例: `docs/answers/`）は作業フォルダに出力されず安全に保護されます。秘匿対象そのものを編集したいときは、先に `yhub unhide <KEY>` で明示的に解除してください。
- **検証時の自動合流**: `hub verify` 実行時は OS 一時領域に秘匿ファイルを含む完全な候補ツリーを展開して検査コマンドを実行し、失敗時の `stdout` / `stderr` はそのまま表示されます。`hide` / `unhide` の切り替えだけで既存の承認チケットが失効することはありません。

## 検査コマンドの管理（`check` CRUD）

`hub verify` 時に自動実行するテストランナーやリンターなどの検証コマンドを管理します。

| 書式 | 動作 |
| --- | --- |
| `check create [--target <TARGET...>] [--expect <TEXT>] -- <CMD...>` | 検査コマンドを登録し、採番した `<CHECK_ID>` を表示します。`--target` 省略時はすべての Clause に適用する全体検査になります。 |
| `check list` | 登録済みの全検査（ID・適用対象・期待出力・コマンド）を一覧表示します。 |
| `check show <CHECK_ID>` | 指定した検査の詳細を表示します。 |
| `check update <CHECK_ID> [--target <TARGET...>\|--all-targets] [--expect <TEXT>\|--clear-expect] [-- <CMD...>]` | 登録済みの検査の適用対象、標準出力の期待文字列、または実行コマンドを更新します。 |
| `check delete <CHECK_ID>` | 指定した検査を削除します。 |

### 検査の照合と合否判定

- **適用対象の絞り込みと任意実行**:
  - `--target` なしの検査はすべての Clause の `hub verify` で実行されます。
  - `--target <TARGET...>` を指定した検査（例: `--target file:src/`）は、Clause の予約スコープと対象パスが重なる（または同一ファイルを指す）とき、もしくは Clause に `--criteria-check <CHECK_ID>` で明示指定されたときに実行されます。
  - ドキュメント（`doc:`）やコメント（`comment:`）のみの Clause など、**該当する `check` が 0 件の場合でも `hub verify` はエラーになりません**（スコープ・構文木検証と差分確認を経て承認チケットを発行します）。
- **終了コードによる標準判定**:
  - コマンドが**終了コード `0`** で終了し、かつ除外設定（`config.toml`）外の管理ツリーを汚染していなければ合格になります。`pytest` のように失敗時に終了コード `1`、テスト 0 件時に `5` を返すランナーを `yhub check create -- pytest -q` のまま登録できます。
  - 標準出力に特定の文字列が含まれることも必須にしたい場合のみ、`--expect <TEXT>` を指定してください。

## 作業単位とコメントの管理（`clause` CRUD）

Clause の状態は **`stack`（待機中・スコープ予約なし）**、**`active`（`hubs/<ID>/` に展開してスコープ専有中）**、**`merged`（Base に取り込み済み）** の 3 つだけです。

| 書式 | 動作 |
| --- | --- |
| `clause create <TITLE> <TARGET...> [--depends <ID...>] [--criteria <TEXT...>] [--criteria-check <CHECK_ID...>]` | 新規 Clause を `stack` 状態で作成し、16 進数 6 桁の `<CLAUSE_ID>` を表示します。前提 Clause（`--depends`）、文章の達成条件（`--criteria`）、合格必須の受け入れ検査（`--criteria-check`）はすべて任意です。 |
| `clause list [--status <stack\|active\|merged>]` | Clause を状態・draft 件数・スコープ・タイトル付きで一覧表示します。 |
| `clause show <CLAUSE_ID>` | Clause の詳細、前提依存、達成条件、紐づく draft、コメント一覧を表示します。 |
| `clause update <CLAUSE_ID> [--title <TITLE>] [--scopes <TARGET...>] [--depends <ID...>\|--clear-depends] [--criteria <TEXT...>\|--clear-criteria] [--criteria-check <CHECK_ID...>\|--clear-criteria-checks]` | タイトル、編集スコープ、前提依存、達成条件を更新します。`active` 中に `--scopes` を変更した場合、編集差分があれば `drafts/` に退避して一度 `hubs/<ID>/` を閉じて `stack` に戻し、新スコープが競合・依存・秘匿条件を満たしていれば最新 Base で再展開、そうでなければ `stack` で待機します。 |
| `clause delete <CLAUSE_ID>` | `stack` 状態の未マージ Clause（および `clauses/<ID>.toml` と紐づく draft）を削除します。 |
| `clause comment create <CLAUSE_ID> <BODY> [--author <NAME>]` | `clauses/<ID>.toml` にコメントを追加し、`<COMMENT_ID>` を表示します。 |
| `clause comment list <CLAUSE_ID>` | 指定 Clause のコメントを一覧表示します。 |
| `clause comment update <CLAUSE_ID> <COMMENT_ID> <BODY>` | コメント本文を更新します。 |
| `clause comment delete <CLAUSE_ID> <COMMENT_ID>` | コメントを削除します。 |

## 作業コピーと検証・取り込み（`hub` CRUD）

**`hub delete`（`stack`）・`clause update --scopes`・`hub merge` の前にはエディタやワーカーによる編集を止めてください。** カレントディレクトリが `hubs/<CLAUSE_ID>/` 配下にある場合、`[CLAUSE_ID]` は省略できます。

| 書式 | 動作 |
| --- | --- |
| `hub create <CLAUSE_ID>`（別名: `activate`） | 他 `active` Hub とのスコープ競合がなく、前提 Clause が `merged` で、対象スコープ自体が `hide` 秘匿中でなければ、最新 Base（秘匿中パスを除く）を `hubs/<CLAUSE_ID>/` に新規出力して移動します。 |
| `hub cd <CLAUSE_ID>` | `active` な `hubs/<CLAUSE_ID>/` へ移動します（シェル関数未読込時はパスを表示します）。 |
| `hub list` | 現在 `active` な Hub の作業パス・スコープ・Base 更新有無（`pending`）・タイトルを表示します。 |
| `hub show [CLAUSE_ID]` | 指定 `active` Hub の作業状態と承認チケットの有無を表示します。 |
| `hub context [CLAUSE_ID]` | 指定 Clause の達成条件（`criteria`）と、最新 Base の予約スコープ部分のコードを表示します。 |
| `hub diff [CLAUSE_ID]` | `hubs/<CLAUSE_ID>/` の変更と最新 Base との差分を表示します。 |
| `hub verify [CLAUSE_ID]` | スコープ・構文木検証を行った上で、OS 一時領域に全ファイル（秘匿中ファイルを含む）を揃えた候補コピーを作り、該当する `check` と `criteria-check` を実行して、合格時に差分と承認チケット（`--accept <TICKET>`）を表示します。 |
| `hub merge [CLAUSE_ID] --accept <TICKET>` | 検証した候補とチケットが一致する場合に Base を更新して `merged`（`history` 記録）にし、`hubs/<CLAUSE_ID>/` を回収します（シェル統合時は自動で Base フォルダに戻ります）。 |
| `hub delete [CLAUSE_ID] [--discard]`（別名: `stack`） | スコープ内の編集差分があれば `drafts/` に退避した上で `hubs/<CLAUSE_ID>/` を削除し、Clause を `stack` に巻き戻します（`--discard` 指定時は退避せず破棄して戻します）。 |

## Workbench で操作の反映先を確認する

ヘッダーの **Help** で操作一覧を開きます。Hub・Group・Draft の操作ボタン横の `?` にポインターを合わせるか、Tab キーでフォーカスすると、画面レイアウトを動かさずにポップアップヒントで説明を読めます。無効な操作でも `?` から理由（未検証、全メンバー未統合、Base 先行更新など）を確認できます。

| 操作 | 反映先と効果 |
| --- | --- |
| Verify | 変更と検査結果を確かめる。Base は変わらない |
| Integrate | 個別の Hub を Group に反映する。後続の Hub が先行変更を引き継ぐ |
| Approve | CLI で Group 全体の検証結果を承認する。Base はまだ変わらない |
| Merge | 検証済みの単独 Hub または検証・承認済みの Group を Base へ取り込む。元フォルダへの出力は別操作 |

## 退避差分の管理（`draft` CRUD）

### 先行変更を維持して復元する

通常の Apply はファイル全体を予約した場合、退避時の元ファイルと現在の内容が違うと停止します。
別の行だけが編集されたときは、稼働中の Hub で次の順に確認します。識別子は例です。

```powershell
yhub draft apply b0cf40 1a1203 --adapt --dry-run
yhub draft apply b0cf40 1a1203 --adapt
yhub hub diff b0cf40
yhub hub verify b0cf40
```

Preview（`--adapt --dry-run`）は現在の作業コピーに加わる差分を表示し、作業ファイルを更新しません。
Adapt は元の行を基準に先行変更と退避変更を並べ、同一編集は一度だけ、重ならない編集は両方残します。
適用時には再計算するので、プレビュー後に内容が変わった場合はもう一度確認してください。

重複範囲の異なる変更、同じ位置への異なる挿入、削除との衝突、バイナリや実行属性の競合は自動解決しません。
競合時は `yhub draft show 1a1203` と `yhub hub diff b0cf40` を照合し、現在の Hub 内で必要な変更だけを編集して再検証します。
関数予約には従来の関数単位の判定を使います。適用しただけでは Base は変わりません。

`git stash` と同様に、退避した差分は `hub create` で最新 Base を開いたあと `draft apply` で適用します。再開経路を通常の作業開始と統一しており、退避元から対象関数やファイルが変わっていて衝突する場合や現在の予約スコープ外になる場合は、1 ファイルも書き換えずに `draft apply` を失敗させます。

| 書式 | 動作 |
| --- | --- |
| `draft create [CLAUSE_ID] [--note <TEXT>]` | `active` な Hub を閉じずに現在のスコープ内変更を `drafts/` に保存し、`<DRAFT_ID>` を表示します。 |
| `draft list [--clause <CLAUSE_ID>]` | 退避済みの draft を新しい順に一覧表示します。 |
| `draft show <DRAFT_ID>` | 指定した draft の詳細と差分（unified diff）を表示します。 |
| `draft update <DRAFT_ID> --note <TEXT>` | draft の補足メモを更新します。 |
| `draft apply [CLAUSE_ID] [<DRAFT_ID>] [--adapt] [--dry-run]` | `active` な `hubs/<CLAUSE_ID>/` に draft（省略時はその Clause の最新）を適用します。 |
| `draft delete <DRAFT_ID>` | 指定した draft を削除します。 |

## スコープ外の別件メモ（`finding` CRUD / `promote`）

作業中に予約スコープ外の不具合や改善点を見つけた場合、範囲外を直接触らずに別件メモとして記録し、後から新規 `stack` Clause に昇格できます。

| 書式 | 動作 |
| --- | --- |
| `finding create <TITLE> [--kind <issue\|proposal>] [--body <TEXT>] [--scopes <TARGET...>] [--from-clause <ID>]` | 別件メモを作成し `<FINDING_ID>` を表示します（`hubs/<ID>/` 内から実行すると発見元 Clause が自動記録されます）。 |
| `finding list [--status <open\|accepted\|deferred\|dismissed\|resolved>] [--kind <issue\|proposal>]` | 別件メモを絞り込んで一覧表示します。 |
| `finding show <FINDING_ID>` | 別件メモの詳細を表示します。 |
| `finding update <FINDING_ID> [--title <TITLE>] [--body <TEXT>] [--kind <...>] [--status <...>] [--scopes <TARGET...>]` | 別件メモの内容や対応状態を更新します。 |
| `finding promote <FINDING_ID> [<TARGET...>]` | 別件メモから新規 `stack` Clause を作成して状態を `accepted` に更新し、新しい `<CLAUSE_ID>` を表示します。 |
| `finding delete <FINDING_ID>` | 別件メモを削除します。 |
