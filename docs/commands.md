# コマンドと設定

[クイックスタート](../README.md) · [Git での利用サンプル](git-example.md) · [オブジェクト構造](objects.md) · [ビルド方法](build.md)

```text
yhub [--home <保存先>] <コマンド> [引数...]
```

対象プロジェクトのフォルダで `yhub init` を実行すると、そのフォルダ（Base フォルダ）と保存先の対応がユーザーデータ領域（環境変数 `YHUB_DATA_DIR`、未設定時は OS 標準のユーザーデータフォルダ配下の `yhub/`）に登録されます。以降は登録済みの Base フォルダ配下および `hubs/<ID>/` 配下から **`--home` なしで全コマンドを実行できます**（明示的に `--home <保存先>` を指定することも可能です）。

`<TARGET>` は編集区分付きのスコープ指定（例: `fn:cart.py#subtotal`・`comment:cart.py`・`doc:README.md`・`test:test_cart.py#test_sub`・`file:assets/logo.png`。接頭辞省略時は `#` があれば `fn:`、なければ `file:`）、各 `<ID>` は自動採番される小文字 16 進数 6 桁の識別子です。`clause create` や `hub create` がエディタ（vim 等）を自動起動することはありません。

![初期化と検査登録の後に Clause と Hub を作成し、変更の検証と承認を経て Base に取り込む流れ](workflow.svg)

## 編集スコープの区分（`<TARGET>`）

| 区分 | 指定書式 | 許可される変更（範囲外は機械的に拒否） |
| --- | --- | --- |
| `doc` | `doc:<PATH>` | UTF-8 ドキュメント（`.md` / `.markdown` / `.txt` / `.rst` / `.adoc`）の作成・編集・削除。バイナリや実行権限付与は拒否します。 |
| `comment` | `comment:<PATH>` | Rust・Python・JavaScript ソース内のコメントのみの変更。構文木を比較し、コメント以外のコード・構造が 1 箇所でも変わると拒否します。 |
| `fn` | `fn:<PATH>#<FUNC>` | 指定した既存トップレベル関数の本体ブロックのみの変更。同ファイル内の別関数と並行して `active` にできます。 |
| `test` | `test:<PATH>[#<FUNC>]` | `test:` を明示した Clause に限り、保護されたテストファイル（またはその中の特定テスト関数）や新規テストの編集を許可します。 |
| `file` | `file:<PATH>` | 変数・型・新規関数追加・画像などのバイナリを含む任意のファイル全体の作成・変更・削除。 |

## プロジェクト全体と Base（`env` / `init` / `status` / `gc` / `base`）

| 書式 | 動作 |
| --- | --- |
| `env [sh\|bash\|zsh\|pwsh]` | `hub create`・`hub cd`・`base cd`・`hub merge`・`hub stack` 実行時に自動でディレクトリ移動するシェル関数を出力します。 |
| `init [SOURCE]` | 元フォルダ（省略時はカレントフォルダ `.`）を一度だけ読み取って Base フォルダとして登録し、初期 Base（`revision 0`）を作ります。 |
| `status` | 現在の Base 版と全 Clause の状態・draft 件数・スコープ・タイトルを表示します。 |
| `gc` | 現在の Base、稼働中 Hub、外部テスト、退避差分のいずれからも参照されない `trees/` と `objects/` を削除します。 |
| `base cd` | 登録元の Base フォルダへ移動します（シェル関数未読込時はパスを表示します）。 |
| `base show` | 現在の Base の版番号・Tree ハッシュ・直近の Clause・管理ファイル一覧を表示します。 |
| `base history` | `revision 0` から現在までの Base 積み上げ履歴（版・Tree・Clause ID・タイトル）を表示します。 |
| `base functions <FILE>` | Base 内の指定ファイルから予約可能なトップレベル関数を `fn:パス#関数名`（登録済みテストファイルは `test:パス#関数名`）で列挙します。 |
| `base export <DEST>` | 現在の Base を `--home` 外の空または新規ディレクトリ `<DEST>` に書き出します。 |

### 除外設定（`config.toml`）

`--home` 直下の `config.toml` に `.gitignore` 形式のパターンを記載します。初回から指定する場合は `init` 前に用意してください。なければ [初期設定](../config.toml) が作成されます。

```toml
ignore = [".git", ".env", ".env.*", "*.key", "*.pem", "build/", "*.log", "!keep.log"]
```

大文字と小文字は区別しません。変更は次のコマンドから有効になり、**既に Base に含まれる管理対象ファイルは後から除外パターンを追加しても変更・削除を追跡します。** シンボリックリンクは扱えません。

## 検査の管理（`check` CRUD）

| 書式 | 動作 |
| --- | --- |
| `check create <TARGET> <TEST> [--from <PATH>] -- <CMD...>` | 対象スコープ、テストパス、実行コマンドを登録し、採番した `<CHECK_ID>` を表示します。 |
| `check list` | 登録済みの全検査を一覧表示します。 |
| `check show <CHECK_ID>` | 指定した検査の詳細を表示します。 |
| `check update <CHECK_ID> [--target <TARGET>] [--test <TEST>] [--from <PATH>] [-- <CMD...>]` | 登録済みの検査条件を更新します。 |
| `check delete <CHECK_ID>` | 指定した検査を削除します。 |

### 検査コマンドの要件

`hub verify` に必要な実行環境は `check` に登録したコマンドで決まります（本体のビルド環境は [ビルド方法](build.md) を参照してください）。

- 関数単位（`fn:`）で予約する場合は、同じファイルで `base functions` が返す**すべてのトップレベル関数**（Rust・Python・JavaScript 対応）に検査を登録します。`comment:` は同ファイルの全関数検査（または `comment:` / `file:` 検査）があればそのまま検証できます。`doc:` には `doc:` または `file:`、`file:` には `file:` の検査が必要です。
- `<TEST>` は検証用コピー内の相対パスであり、`--` 以降のコマンド引数にも同じパスを独立した引数として渡します。登録されたテストファイルは `test:` 以外の区分では編集対象にできません。`test:` スコープはそのファイル自身が検査の `<TEST>` として登録されていれば追加検査なしで検証できます。
- `--from <PATH>` は外部テストの内容を登録時に `objects/` へ固定保存し、検証用の一時コピーにだけ配置します。
- 1 件以上のテストが実行されてすべて成功したときだけ、標準出力に独立した行で `YAMATA_PASS` を出し、終了コード 0 を返してください。検査中に管理対象ファイルが書き換わると不合格になります。

## 作業単位とコメントの管理（`clause` CRUD）

Clause の状態は **`stack`（待機中・スコープ予約なし）**、**`active`（`hubs/<ID>/` に展開してスコープ専有中）**、**`merged`（Base に取り込み済み）** の 3 つだけです。

| 書式 | 動作 |
| --- | --- |
| `clause create <TITLE> <TARGET...>` | 新規 Clause を `stack` 状態で作成し、16 進数 6 桁の `<CLAUSE_ID>` を表示します。 |
| `clause list [--status <stack\|active\|merged>]` | Clause を状態・draft 件数・スコープ・タイトル付きで一覧表示します。 |
| `clause show <CLAUSE_ID>` | Clause の詳細、紐づく draft、コメント一覧を表示します。 |
| `clause update <CLAUSE_ID> [--title <TITLE>] [--scopes <TARGET...>]` | タイトルや編集スコープを更新します。`active` 中に `--scopes` を変更した場合、編集差分があれば `drafts/` に退避して一度 `hubs/<ID>/` を閉じて `stack` に戻し、新スコープが他 `active` と衝突しなければ最新 Base で再展開、衝突すれば `stack` で待機します。 |
| `clause delete <CLAUSE_ID>` | `stack` 状態の未マージ Clause（および `clauses/<ID>.toml` と紐づく draft）を削除します。 |
| `clause comment create <CLAUSE_ID> <BODY> [--author <NAME>]` | `clauses/<ID>.toml` にコメントを追加し、`<COMMENT_ID>` を表示します。 |
| `clause comment list <CLAUSE_ID>` | 指定 Clause のコメントを一覧表示します。 |
| `clause comment update <CLAUSE_ID> <COMMENT_ID> <BODY>` | コメント本文を更新します。 |
| `clause comment delete <CLAUSE_ID> <COMMENT_ID>` | コメントを削除します。 |

## 作業コピーと検証・取り込み（`hub` CRUD）

**`hub delete`（`stack`）・`clause update --scopes`・`hub merge` の前にはエディタやワーカーによる編集を止めてください。** カレントディレクトリが `hubs/<CLAUSE_ID>/` 配下にある場合、`[CLAUSE_ID]` は省略できます。

| 書式 | 動作 |
| --- | --- |
| `hub create <CLAUSE_ID>`（別名: `activate`） | 他 `active` Hub とスコープが衝突しなければ、最新 Base を `hubs/<CLAUSE_ID>/` に新規展開して移動します（シェル関数未読込時はパスを表示します）。 |
| `hub cd <CLAUSE_ID>` | `active` な `hubs/<CLAUSE_ID>/` へ移動します（シェル関数未読込時はパスを表示します）。 |
| `hub list` | 現在 `active` な Hub の作業パス・スコープ・Base 更新有無（`pending`）・タイトルを表示します。 |
| `hub show [CLAUSE_ID]` | 指定 `active` Hub の作業状態と承認チケットの有無を表示します。 |
| `hub context [CLAUSE_ID]` | 最新 Base から指定 Clause の予約スコープ部分のコードを表示します。 |
| `hub diff [CLAUSE_ID]` | `hubs/<CLAUSE_ID>/` の変更と最新 Base との差分を表示します。 |
| `hub verify [CLAUSE_ID]` | OS 一時領域に候補コピーを作って全登録検査を実行し、合格時に差分と承認チケット（`--accept <TICKET>`）を表示します。 |
| `hub merge [CLAUSE_ID] --accept <TICKET>` | 検証した候補とチケットが一致する場合に Base を更新して `merged`（`history` 記録）にし、`hubs/<CLAUSE_ID>/` を回収します（シェル統合時は自動で Base フォルダに戻ります）。 |
| `hub delete [CLAUSE_ID] [--discard]`（別名: `stack`） | スコープ内の編集差分があれば `drafts/` に退避した上で `hubs/<CLAUSE_ID>/` を削除し、Clause を `stack` に巻き戻します（`--discard` 指定時は退避せず破棄して戻します）。 |

## 退避差分の管理（`draft` CRUD）

`git stash` と同様に、退避した差分は `hub create` で最新 Base を開いたあと `draft apply` で適用します。再開経路を通常の作業開始と統一しており、退避元から対象関数やファイルが変わっていて衝突する場合や現在の予約スコープ外になる場合は、1 ファイルも書き換えずに `draft apply` を失敗させます。

| 書式 | 動作 |
| --- | --- |
| `draft create [CLAUSE_ID] [--note <TEXT>]` | `active` な Hub を閉じずに現在のスコープ内変更を `drafts/` に保存し、`<DRAFT_ID>` を表示します。 |
| `draft list [--clause <CLAUSE_ID>]` | 退避済みの draft を新しい順に一覧表示します。 |
| `draft show <DRAFT_ID>` | 指定した draft の詳細と差分（unified diff）を表示します。 |
| `draft update <DRAFT_ID> --note <TEXT>` | draft の補足メモを更新します。 |
| `draft apply [CLAUSE_ID] [<DRAFT_ID>]` | `active` な `hubs/<CLAUSE_ID>/` に draft（省略時はその Clause の最新）を適用します。 |
| `draft delete <DRAFT_ID>` | 指定した draft を削除します。 |
