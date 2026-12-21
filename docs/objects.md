# オブジェクト構造

[フォルダ構造](../README.md#フォルダ構造) · [コマンドと設定](commands.md) · [想定ワークフローと利用例](git-example.md) · [ビルド方法](build.md)

**Core** はプロジェクトごとに軽量な論理状態（`state.json`）、作業単位の文書（`clauses/`）、退避差分（`drafts/`）、別件メモ（`findings/`）、稼働中の作業コピー（`hubs/`）、ファイル構成表（`trees/`）、ファイル本文（`objects/`）を管理します。

![Core は state.json を確定点とし、clauses・drafts・findings・hubs と不変の trees・objects を分離して管理する](objects.svg)

## Core と保存領域の分離

| パス | 役割 |
| --- | --- |
| `config.toml` | `.gitignore` 形式の除外パターン設定です（初期値で `.pytest_cache`・`__pycache__`・`*.pyc` 等を除外）。 |
| `lock` | `state.json` 更新中の同時書き換えを防ぐ OS ファイルロックです。検査コマンド実行中は解放します。 |
| `state.json` | 現在の Base 版・Tree ID・積み上げ履歴・各 Clause の状態とスコープ・テスト保護設定（`tests`）・検査設定（`checks`）を保持する一括確定ファイルです。 |
| `clauses/<ID>.toml` | Clause ごとのタイトル、文章の達成条件（`criteria`）、作業・レビューコメント一覧です。`state.json` から文章を分離し、マージ後も記録として残します。 |
| `drafts/<ID>.json` | `hub delete`（`stack`）やスコープ変更、または `draft create` で退避したスコープ内の差分データです。 |
| `findings/<ID>.toml` | 作業中に見つかったスコープ外の不具合（`issue`）や改善提案（`proposal`）の記録です。`finding promote` で `stack` の Clause に昇格できます。 |
| `hubs/<ID>/` | `active` 状態の Clause だけが持つ実ファイルの作業コピーです。`stack` や `merged` では存在しません。 |
| `trees/<SHA-256>.json` | 相対パスを `Blob`（内容ハッシュと実行権限）に対応付ける不変のファイル構成表（`Tree`）です。 |
| `objects/<SHA-256>` | ファイル本文の不変バイト列です。同じ内容は一度だけ保存します。 |

すべての識別子（Clause・Comment・Check・Draft・Finding）は衝突検査済みの小文字 16 進数 6 桁（`[0-9a-f]{6}`）で採番します。これによりパストラバーサル、Windows 予約デバイス名、大小文字非区別ファイルシステムでの衝突を防ぎます。

## `state.json` と `trees/`・`objects/` の参照

| フィールド | 型 | 内容 |
| --- | --- | --- |
| `revision` | `u64` | マージのたびに増える現在の Base 版番号（`init` 時は `0`）。 |
| `base` | `String` | 現在の Base のファイル構成を指す `trees/<SHA-256>.json` の ID。 |
| `source` | `Option<PathBuf>` | `init` 時に登録した元の Base フォルダのパス（`base cd` で参照）。 |
| `next_seq` | `u64` | Draft の新旧順を決める単調増加の通し番号。 |
| `history` | `Vec<BaseEntry>` | 各 `revision` の `tree` ID と取り込まれた `clause` ID の積み上げ履歴。 |
| `clauses` | `BTreeMap<String, ClauseState>` | Clause ID ごとの予約スコープ（`scopes`）、前提依存（`depends`）、必須検査（`criteria_checks`）、状態（`status`）。 |
| `tests` | `BTreeMap<String, TestRule>` | 小文字正規化パスをキーとするテスト保護ルール（相対ファイル／フォルダ `path` と秘匿フラグ `hidden`）。 |
| `checks` | `BTreeMap<String, Check>` | Check ID ごとの検査設定（適用対象 `targets`、任意の期待出力 `expect`、実行コマンド `command`）。 |

全ファイルのパス一覧（`Tree`）を `trees/<SHA-256>.json` に切り出しているため、ファイル数が多いプロジェクトでも `state.json` は常に数 KB に保たれ、単一ファイルの一時書き出し＋置換（`atomic`）だけで全 Clause の状態遷移を一括確定できます。

## Clause の 3 状態とスコープ管理

`ClauseStatus` は次の 3 状態だけを持ち、作業していない待機状態がスコープ予約を握り続けてデッドロックするのを防ぎます。

- **`stack`**: 作業コピーを持たず、スコープも専有していない待機状態です。
- **`active`**: `hubs/<ID>/` に最新 Base を展開し、予約スコープを専有している状態です。`session_id`（UUID）、展開時の Base Tree ID `start`、承認チケット `verified`、検証中の候補 Tree ID `verifying` を保持します。
- **`merged`**: 検証と承認を経て Base に取り込まれた完了状態です。取り込まれた `revision` を記録します。

`Scope` は編集区分 `kind`（`doc` / `comment` / `fn` / `test` / `file`。将来 `yaml` や `docker` 等を追加しやすい列挙型）、相対パス `file`（末尾 `/` の場合はフォルダ配下一括スコープ）、任意の要素名 `symbol`（関数名など）の組です。同じファイルでも別々のトップレベル関数（例: `fn:src/cart.py#subtotal` と `fn:src/cart.py#total`、または `test:tests/test_cart.py#test_a` と `test:tests/test_cart.py#test_b`）であれば同時に `active` にできます。一方、ファイル全体やフォルダ一括スコープと配下パス（例: `doc:docs/` と `doc:docs/guide.md`、`comment:src/` と `fn:src/cart.py#subtotal`）のような親子パス関係は競合として機械的に拒否します。

- **`fn` と要素指定 `test`**: 開始時・編集後・最新 Base のそれぞれで構文木から関数本体の位置を解析し、予約した本体以外（引数、別関数、範囲外の空白、実行権限）が 1 バイトでも変わっていれば拒否します。`tests` に登録された保護テストパス配下は `test` 区分を明示した Clause だけが変更できます。
- **`comment`（単一ファイルまたはフォルダ一括）**: 変更された各ソースファイルを構文木に解析し、コメントノードを除いた非コメント構文木（構造・トークン・Python のブロックインデント含む）と実行権限が完全一致することを確認し、新規ファイル作成やファイル削除は拒否します。
- **`doc`（単一ファイルまたはフォルダ一括）**: 変更された各ファイルが文書拡張子・非実行権限の UTF-8 テキストであることを確認し、バイナリやスクリプトの混入を拒否します。

## Draft（退避差分）と単一再開ルート

`active` から `stack` に巻き戻す際は、作業コピー自体は削除し、開始 Base からのスコープ内変更だけを `drafts/<ID>.json` に退避します（要素単位の変更は `Symbol { kind, file, symbol, old_body, new_body }`、ファイル単位・フォルダ配下各ファイルの変更は `Whole { kind, file, old, new }` で保持します）。

再開時は常に `hub create` で最新 Base を新規展開し、必要な場合のみ `draft apply` で差分を当てます。適用前に対象すべてが現在の予約スコープ内であり、退避元の関数本体またはファイル Blob と一致することをメモリ上で一括検証し、1 箇所でも衝突があればファイルを一切書き換えずに失敗させます。

## Test・Check・承認チケットと GC 保護

`hub verify` は次の情報をまとめてハッシュ化し、該当するすべての検査（0 件の場合を含む）に合格した候補の承認チケットを `verified` に記録します。

- Base の `revision`、稼働セッションの `session_id`、予約 `scopes`
- 登録済みの保護テストパス一覧（`tests` のパス集合。表示フラグ `hidden` は除外）
- 今回実行対象となった `checks`（全体検査、スコープ一致検査、`criteria_checks`）と除外パターン `ignore`
- 最新 Base に予約範囲の変更を投影した候補 `Tree` の ID

検査コマンドの実行中は `lock` を解放しますが、事前に候補 `Tree` を `trees/` に保存して `verifying` に記録するため、並行して `gc` や別 Hub の `hub merge` が走っても検証中のオブジェクトは回収されません。また `TestRule.hidden` は作業コピーへの展開制御のみに使い、承認チケットのハッシュ計算からは除外しているため、`yhub test hide` / `yhub test unhide` で一時的に表示を切り替えても検証済みの承認チケットはそのまま有効です。`hub merge` は `state.json` の保存完了時点で成功確定とし、作業コピー削除や GC の後処理失敗は警告として分離します。
