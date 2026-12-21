# ビルド方法

[クイックスタート](../README.md) · [コマンドと設定](commands.md) · [Git での利用サンプル](git-example.md) · [オブジェクト構造](objects.md)

## 必要な環境

- 安定版 Rust ツールチェーン（Rust 2024 Edition 対応）
- C コンパイラ（構文解析用の `tree-sitter` のビルドに使用します）
  - macOS: Xcode Command Line Tools
  - Linux (Debian / Ubuntu): `build-essential`
  - Windows: Visual Studio C++ Build Tools

## ソースからのビルド

リポジトリを取得し、リリース用の実行ファイルをビルドします。

```sh
git clone https://github.com/northwest-systems/YamataHub.git
cd YamataHub
cargo build --release --locked
```

実行ファイルは `target/release/yhub`（Windows では `target\release\yhub.exe`）に出力されます。

クローンしたソースから `PATH`（`~/.cargo/bin`）へインストールする場合は次を実行します。

```sh
cargo install --path . --locked
```

## 結合テストの実行

YamataHub 本体のビルドと実行に Python は不要ですが、[結合テスト](../tests/hubs.rs)ではサンプルの検査コマンドとして `python`（Python 3）を実行します。[CI](../.github/workflows/hubs.yml) と同様に、`PATH` 上で `python` が使える環境を用意して実行してください。

```sh
cargo test --locked
```
