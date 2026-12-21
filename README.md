# YamataHub (`yhub`)

## 概要

YamataHub（CLI コマンド名: `yhub`）は、PR より小さい、人が 10 分以内でレビューできる単位（Clause）で実装を管理するローカル CLI です。ドキュメント（`doc:`）・コメントのみ（`comment:`）・関数本体（`fn:`）・テスト項目（`test:`）・ファイル全体（`file:`）の区分で、単一ファイル・関数からフォルダ配下一括（`docs/`・`src/`・`tests/` 等）まで編集スコープを予約でき、予約範囲外の変更は機械的に拒否されます。保護テスト資産の登録とブラインド実装用の表示切り替え（`yhub test`）、対象スコープを絞れる任意の検査コマンド実行（`yhub check`）、達成条件（`--criteria` / `--criteria-check`）や前提依存（`--depends`）、スコープ外の気づきを逃がす別件メモ（`finding`）、自動化向けの `--json` 出力に対応しています。元のフォルダは書き換えず、内部で Git を起動しません。

[コマンドと設定](docs/commands.md) · [想定ワークフローと利用例](docs/git-example.md) · [オブジェクト構造](docs/objects.md) · [ビルド方法](docs/build.md)

## クイックスタート

### 1. インストールとシェル設定

安定版 Rust と C コンパイラがある環境で `yhub` をインストールします（ソースからビルドする場合は [ビルド方法](docs/build.md) を参照してください）。`yhub env` をシェルに読み込むと、`hub create`・`hub cd`・`base cd` で自動的にフォルダ移動できます。

```sh
cargo install --git https://github.com/northwest-systems/YamataHub --locked

# bash / zsh / sh（~/.zshrc 等に追記可）
eval "$(yhub env)"
# PowerShell の場合（$PROFILE に追記可）:
# Invoke-Expression (yhub env pwsh | Out-String)
```

### 2. 既存プロジェクトへの導入

対象プロジェクトのフォルダで `yhub init` を実行すると、そのフォルダが Base フォルダとして登録され、Git 管理外のユーザーデータ領域に保存先が自動作成されます（毎回 `--home` を指定する必要はありません）。保護したいテストファイルやフォルダは `yhub test create`、検証時に走らせたいテストランナー等は `yhub check create` で登録します（ドキュメント更新のみ等で検査コマンドが不要な場合は省略できます）。

```sh
cd /path/to/my-app
yhub init
yhub test create tests/ --hidden
yhub check create -- pytest -q
```

関数単位でスコープを管理する場合は、`base functions` で予約可能な関数を確認できます。

```sh
yhub base functions src/cart.py
```

### 3. 小さな単位（Clause / Hub）での編集とレビュー

`clause create` で作業単位を登録すると 16 進数 6 桁の ID が採番されます（エディタは勝手に開きません）。`hub create <ID>` で作業フォルダを作成して移動し、`hub verify` と `hub merge` で取り込みます（作業フォルダ内では `<ID>` を省略できます）。

```sh
yhub clause create "負の数量を0として扱う" fn:src/cart.py#subtotal
yhub hub create <表示されたID>
# 移動先の作業フォルダ内で subtotal 関数本体を編集（予約範囲外や保護テストの変更は拒否されます）
yhub hub verify
yhub hub merge --accept <表示された識別子>
yhub base export /path/to/output
```

ゼロからの新規実装、テスト先行・ブラインド実装、既存プロジェクトへの追加実装（4 Clause 構成）、途中退避や別件メモの具体的な手順は [想定ワークフローと利用例](docs/git-example.md) を参照してください。

## フォルダ構造

リポジトリ内の主なファイルとフォルダです。

```text
YamataHub/
├── .github/workflows/   3 OS でのテスト
├── docs/                コマンド、Git 利用サンプル、オブジェクト構造、ビルド方法、SVG 図
├── src/                 CLI（yhub）とライブラリ
├── tests/               結合テスト
├── Cargo.toml           Rust パッケージの定義
└── config.toml          初期設定のひな形
```

各プロジェクトの保存先（自動作成されるユーザーデータ領域、または `--home` 指定先）には次のように保存されます。

```text
<保存先>/
├── config.toml          除外設定
├── lock                 同時更新を防ぐ排他ロック
├── state.json           Base 履歴、元の Base フォルダパス、各 Clause の状態、テスト保護設定（tests）、検査設定（checks）
├── clauses/             Clause ごとのタイトル・達成条件・コメント（<ID>.toml）
├── drafts/              巻き戻し時に退避した編集差分（<ID>.json）
├── findings/            スコープ外で見つけた別件メモ（<ID>.toml）
├── hubs/                active な Clause の作業コピー（<ID>/）
├── trees/               Base のファイル構成表（<Tree-SHA-256>.json）
└── objects/             ファイル本文（<Blob-SHA-256>）
```
