# オブジェクト構造

[フォルダ構造](../README.md#フォルダ構造) · [コマンドと設定](commands.md) · [想定ワークフローと利用例](git-example.md) · [ビルド方法](build.md)

**Core** はプロジェクトごとに軽量な論理状態（`state.json`）、作業単位の文書（`clauses/`）、退避差分（`drafts/`）、別件メモ（`findings/`）、稼働中の作業コピー（`hubs/`）、ファイル構成表（`trees/`）、ファイル本文（`objects/`）を管理します。CLI と `yhub web` はこの同じ Core を排他ロック経由で直接読み書きするため、Web 専用の DB や同期処理は一切存在しません。

![Core は state.json を確定点とし、clauses・drafts・findings・hubs と不変の trees・objects を分離して管理する](objects.svg)

## Core と保存領域の分離

| パス | 役割 |
| --- | --- |
| `config.toml` | `.gitignore` 形式の除外パターン設定です（初期値で `.pytest_cache`・`__pycache__`・`*.pyc` 等を除外）。 |
| `lock` | `state.json` 更新中の同時書き換えを防ぐ OS ファイルロックです。検査コマンド実行中は解放します。 |
| `state.json` | 現在の Base 版・Tree ID・積み上げ履歴・各 Clause の状態とスコープ・秘匿キー設定（`hides`）・検査設定（`checks`）を保持する一括確定ファイルです。 |
| `clauses/<ID>.toml` | Clause ごとのタイトル、文章の達成条件（`criteria`）、作業・レビューコメント一覧です。`state.json` から文章を分離し、マージ後も記録として残します。 |
| `drafts/<ID>.json` | `hub delete`（`stack`）やスコープ変更、または `draft create` で退避したスコープ内の差分データです。 |
| `findings/<ID>.toml` | 作業中に見つかったスコープ外の不具合（`issue`）や改善提案（`proposal`）の記録です。`finding promote` で `stack` の Clause に昇格できます。 |
| `hubs/<ID>/` | `active` 状態の Clause だけが持つ実ファイルの作業コピーです。`stack` や `merged` では存在しません。 |
| `trees/<SHA-256>.json` | 相対パスを `Blob`（内容ハッシュと実行権限）に対応付ける不変のファイル構成表（`Tree`）です。 |
| `objects/<SHA-256>` | ファイル本文の不変バイト列です。同じ内容は一度だけ保存します。 |

すべての自動採番識別子（Clause・Comment・Check・Draft・Finding）は衝突検査済みの小文字 16 進数 6 桁（`[0-9a-f]{6}`）で管理し、秘匿設定（`hides`）はユーザーが命名したキー（`test1` 等）で管理します。

## `state.json` と `trees/`・`objects/` の参照

| フィールド | 型 | 内容 |
| --- | --- | --- |
| `revision` | `u64` | マージのたびに増える現在の Base 版番号（`init` 時は `0`）。 |
| `base` | `String` | 現在の Base のファイル構成を指す `trees/<SHA-256>.json` の ID。 |
| `source` | `Option<PathBuf>` | `init` 時に登録した元の Base フォルダのパス（`base cd` で参照）。 |
| `next_seq` | `u64` | Draft の新旧順を決める単調増加の通し番号。 |
| `history` | `Vec<BaseEntry>` | 各 `revision` の `tree` ID と取り込まれた `clause` ID の積み上げ履歴。 |
| `clauses` | `BTreeMap<String, ClauseState>` | Clause ID ごとの予約スコープ（`scopes`）、前提依存（`depends`）、必須検査（`criteria_checks`）、状態（`status`）。 |
| `hides` | `BTreeMap<String, HideRule>` | 小文字正規化キー名（`key`）ごとの秘匿対象ファイル／フォルダ群（`paths`）と現在の秘匿状態（`hidden`）。 |
| `checks` | `BTreeMap<String, Check>` | Check ID ごとの検査設定（適用対象 `targets`、任意の期待出力 `expect`、実行コマンド `command`）。 |

全ファイルのパス一覧（`Tree`）を `trees/<SHA-256>.json` に切り出しているため、ファイル数が多いプロジェクトでも `state.json` は常に数 KB に保たれ、単一ファイルの一時書き出し＋置換（`atomic`）だけで全 Clause の状態遷移を一括確定できます。

## Clause の 3 状態とスコープ管理

`ClauseStatus` は次の 3 状態だけを持ち、作業していない待機状態がスコープ予約を握り続けてデッドロックするのを防ぎます。

- **`stack`**: 作業コピーを持たず、スコープも専有していない待機状態です。
- **`active`**: `hubs/<ID>/` に最新 Base（秘匿中のファイルを除く）を出力し、予約スコープを専有している状態です。`session_id`（UUID）、開始時の Base Tree ID `start`、承認チケット `verified`、検証中の候補 Tree ID `verifying` を保持します。
- **`merged`**: 検証と承認を経て Base に取り込まれた完了状態です。取り込まれた `revision` を記録します。

`Scope` は編集区分 `kind`（`doc` / `comment` / `fn` / `test` / `file`）、相対パス `file`（末尾 `/` の場合はフォルダ配下一括スコープ）、任意の要素名 `symbol`（関数名など）の組です。同じファイルでも別々のトップレベル関数（例: `fn:src/cart.py#subtotal` と `fn:src/cart.py#total`）であれば同時に `active` にできます。一方、フォルダ一括スコープと配下パス（例: `doc:docs/` と `doc:docs/guide.md`、`comment:src/` と `fn:src/cart.py#subtotal`）のような親子パス関係は競合として機械的に拒否します。

- **`fn` と要素指定 `test`**: 開始時・編集後・最新 Base のそれぞれで構文木から関数本体の位置を解析し、予約した本体以外（引数、別関数、範囲外の空白、実行権限）が 1 バイトでも変わっていれば拒否します。
- **`comment`（単一ファイルまたはフォルダ一括）**: 変更された各ソースファイルを構文木に解析し、コメントノードを除いた非コメント構文木と実行権限が完全一致することを確認し、新規ファイル作成やファイル削除は拒否します。
- **`doc`（単一ファイルまたはフォルダ一括）**: 変更された各ファイルが文書拡張子・非実行権限の UTF-8 テキストであることを確認し、バイナリやスクリプトの混入を拒否します。

## Draft（退避差分）と単一再開ルート

`active` から `stack` に巻き戻す際は、作業コピー自体は削除し、開始 Base からのスコープ内変更だけを `drafts/<ID>.json` に退避します（要素単位の変更は `Symbol { kind, file, symbol, old_body, new_body }`、ファイル単位・フォルダ配下各ファイルの変更は `Whole { kind, file, old, new }` で保持します）。再開時は常に `hub create` で最新 Base を新規展開し、必要な場合のみ `draft apply` で差分を当て、1 箇所でも衝突があればファイルを一切書き換えずに失敗させます。

## Hide・Check・承認チケットと GC 保護

`hub verify` は Base の `revision`、稼働セッション `session_id`、予約 `scopes`、前提 `depends`、必須 `criteria_checks`、登録 `checks`、除外設定 `ignore`、および最新 Base に予約範囲の変更を投影した完全な候補 `Tree`（秘匿中のファイルもすべて含めた状態）の ID をハッシュ化し、該当する検査（0 件の場合を含む）に合格した候補の承認チケットを `verified` に記録します。

- `HideRule.hidden` は作業フォルダ（`hubs/<ID>/`）への出力と編集ブロックの制御のみに使い、承認チケットのハッシュ計算からは除外しているため、`yhub hide <KEY>` / `yhub unhide <KEY>` で表示を切り替えても検証済みの承認チケットはそのまま有効です。
- 検査コマンド実行中は `lock` を解放しますが、`verifying` および `history`・`drafts` が参照する `Tree` と `Blob` は `gc` の回収対象から保護されるため、並行実行中の候補保護と取り込み済み Clause の差分閲覧が両方維持されます。
