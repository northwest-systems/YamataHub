# YamataHub

## 概要

YamataHub は、複数の人や AI が同じファイルの別々の関数を並行して編集できるローカル CLI です。各自の作業コピーで編集し、予約した範囲の変更だけを検証して取り込みます。元のフォルダは書き換えず、内部で Git を起動しません。

[コマンドと設定](docs/commands.md) · [オブジェクト構造](docs/objects.md)

## クイックスタート

小計を計算する `subtotal` と、それを呼び出す `total` を別々の Hub に予約します。小計の計算を直したとき、編集していない `total` のテストも実行されることを確認します。

安定版 Rust と C コンパイラを用意し、リポジトリ直下で以下を同じシェルから実行してください。例は macOS・Linux 向けです。

```sh
cargo build --locked
root=$(mktemp -d)
mkdir "$root/source"
cat > "$root/source/cart.rs" <<'RUST'
// 数量に単価を掛けて小計を求める。
pub fn subtotal(qty: i32) -> i32 { qty * 10 }
// 小計に送料を加える。
pub fn total(qty: i32) -> i32 { subtotal(qty) + 5 }
RUST
cat > "$root/source/test_subtotal.rs" <<'RUST'
mod cart;
// 負の数量では小計がゼロになることを確認する。
fn main() { assert_eq!(cart::subtotal(-1), 0); println!("YAMATA_PASS"); }
RUST
cat > "$root/source/test_total.rs" <<'RUST'
mod cart;
// 商品2個の合計に送料が含まれることを確認する。
fn main() { assert_eq!(cart::total(2), 25); println!("YAMATA_PASS"); }
RUST

# この例の保存先を指定して YamataHub を実行します。
yamata_demo() { ./target/debug/yamata --home "$root/core" "$@"; }
yamata_demo init "$root/source"
runner='mkdir target && rustc "$1" -o target/check && target/check'
yamata_demo check 'cart.rs#subtotal' test_subtotal.rs -- sh -c "$runner" sh test_subtotal.rs
yamata_demo check 'cart.rs#total' test_total.rs -- sh -c "$runner" sh test_total.rs
work=$(yamata_demo open first 'cart.rs#subtotal')
yamata_demo open second 'cart.rs#total'
```

`first` の作業コピーで、負の数量をゼロとして扱うようにします。

```sh
sed 's/qty \* 10/qty.max(0) * 10/' "$root/source/cart.rs" > "$work/cart.rs"
yamata_demo verify first
```

両方の関数に `PASS` が表示され、末尾に差分と `--accept` に続く識別子が出ます。差分を確認し、承認する場合だけ次の `識別子` をその値に置き換えてください。

```sh
yamata_demo merge first --accept 識別子
yamata_demo sync second
yamata_demo export
```

最後に表示されたフォルダの `cart.rs` で変更を確認できます。`$root/source/cart.rs` は元のままです。

## フォルダ構造

リポジトリ内の主なファイルとフォルダです。

```text
YamataHub/
├── .github/workflows/   3 OS でのテスト
├── docs/                コマンド、オブジェクト構造、SVG 図
├── src/                 CLI とライブラリ
├── tests/               結合テスト
├── Cargo.toml           Rust パッケージの定義
└── config.toml          初期設定のひな形
```

クイックスタートの `$root` 以下には次のように保存されます。作業用・出力用のフォルダは操作に応じて作られます。

```text
$root/
├── source/              元のプロジェクト
└── core/                --home で指定した保存先
    ├── config.toml      除外設定
    ├── state.json       Base、各 Hub、検査の管理情報
    ├── lock             同時更新を防ぐロック
    ├── objects/         ファイルの内容
    ├── work-<UUID>/     編集中の Hub の作業コピー
    ├── saved-<UUID>/    cancel で退避した下書き
    └── export-<UUID>/   export で書き出した Base
```
