# YamataHub (`yhub`)

## 概要

YamataHub（CLI コマンド名: `yhub`）は、PR より小さい、人が 10 分以内でレビューできる単位（Clause）で実装を管理するローカル CLI です。ドキュメント（`doc:`）・コメントのみ（`comment:`）・関数本体（`fn:`）・テスト項目（`test:`）・ファイル全体（`file:`）の区分で、単一ファイル・関数からフォルダ配下一括（`docs/`・`src/`・`tests/` 等）まで編集スコープを予約でき、予約範囲外の変更は機械的に拒否されます。テストに限らず任意のファイル・フォルダ群をキー名で作業フォルダから隠す切り替え（`yhub hide <KEY>` / `yhub unhide <KEY>`）、対象スコープを絞れる任意の検査コマンド実行（`yhub check`）、達成条件（`--criteria` / `--criteria-check`）や前提依存（`--depends`）、別件メモ（`finding`）、そして CLI なしでもブラウザから全操作・差分レビューができるオプションのローカル UI（`yhub web`）を備えています。元のフォルダは書き換えず、内部で Git を起動しません。

[コマンドと設定](docs/commands.md) · [想定ワークフローと利用例](docs/git-example.md) · [オブジェクト構造](docs/objects.md) · [ビルド方法](docs/build.md) · [変更履歴](CHANGELOG.md)

## クイックスタート

### 1. インストールとシェル設定

GitHub Releases の配布バイナリを `PATH` に置くか、安定版 Rust と C コンパイラがある環境で `cargo install` を実行します（ソースからビルドする場合は [ビルド方法](docs/build.md) を参照してください）。`yhub env` をシェルに読み込むと、`hub create`・`hub cd`・`base cd` で自動的にフォルダ移動できます。

```sh
cargo install --git https://github.com/northwest-systems/YamataHub --locked

# bash / zsh / sh（~/.zshrc 等に追記可）
eval "$(yhub env)"
# PowerShell の場合（$PROFILE に追記可）:
# Invoke-Expression (yhub env pwsh | Out-String)
```

### 2. 既存プロジェクトへの導入

対象プロジェクトのフォルダで `yhub init` を実行すると、そのフォルダが Base フォルダとして登録され、Git 管理外のユーザーデータ領域に保存先が自動作成されます（毎回 `--home` を指定する必要はありません）。作業フォルダから隠したいテストや内部資料があれば `yhub hide set`、検証時に走らせたいテストランナー等は `yhub check create` で登録します（不要な場合は省略できます）。

```sh
cd /path/to/my-app
yhub init
yhub hide set test1 tests/ --hidden
yhub check create -- pytest -q
```

### 3. 小さな単位（Clause / Hub）での編集とレビュー（CLI または `yhub web`）

ブラウザから操作・差分レビューしたい場合は `yhub web` を起動すると、Tokyo Night 統一のローカル操作画面（既定 `http://127.0.0.1:4173`）が開きます（`yhub web` を使わず CLI だけでも 100% 同じ操作が完結します）。

```sh
# ブラウザ UI で操作する場合（任意・Ctrl+C で停止、-d でバックグラウンド起動 / stop で停止）
yhub web start
# バックグラウンド起動する場合:
# yhub web -d  （yhub web start -d と同じ）
# yhub web status
# yhub web stop

# CLI で操作する場合
yhub clause create "負の数量を0として扱う" fn:src/cart.py#subtotal
yhub hub create <表示されたID>
# 移動先の作業フォルダ内で subtotal 関数本体を編集（予約範囲外や秘匿中パスの変更は拒否されます）
yhub hub verify
yhub hub merge --accept <表示された識別子>
yhub base export /path/to/output
```

ゼロからの新規実装、ブラインド実装（`yhub hide` / `yhub unhide`）、既存プロジェクトへの追加実装（4 Clause 構成）、途中退避や別件メモの具体的な手順は [想定ワークフローと利用例](docs/git-example.md) を参照してください。

## フォルダ構造

リポジトリ内の主なファイルとフォルダです。

```text
YamataHub/
├── .github/workflows/   3 OS でのテスト（hubs.yml）とタグ連動リリース（release.yml）
├── docs/                コマンド、利用サンプル、オブジェクト構造、ビルド方法、SVG 図
├── src/                 CLI（yhub）・ローカル Web UI（yhub web）とライブラリ
├── tests/               結合テスト
├── CHANGELOG.md         バージョン変更履歴
├── Cargo.toml           Rust パッケージの定義
└── config.toml          初期設定のひな形
```

各プロジェクトの保存先（自動作成されるユーザーデータ領域、または `--home` 指定先）には次のように保存されます。

```text
<保存先>/
├── config.toml          除外設定
├── lock                 同時更新を防ぐ排他ロック
├── state.json           Base 履歴、元フォルダパス、各 Clause の状態、秘匿キー設定（hides）、検査設定（checks）
├── clauses/             Clause ごとのタイトル・達成条件・コメント（<ID>.toml）
├── drafts/              巻き戻し時に退避した編集差分（<ID>.json）
├── findings/            スコープ外で見つけた別件メモ（<ID>.toml）
├── hubs/                active な Clause の作業コピー（<ID>/）
├── trees/               Base のファイル構成表（<Tree-SHA-256>.json）
└── objects/             ファイル本文（<Blob-SHA-256>）
```
