# Git リポジトリでの利用サンプル（4 つの Clause 構成）

[クイックスタート](../README.md) · [コマンドと設定](commands.md) · [オブジェクト構造](objects.md) · [ビルド方法](build.md)

1 つの大きな PR に混ぜがちな「仕様変更＋テスト修正」「別関数の機能追加」「コメント整備」「README 更新」を、Git コミット前に **10 分以内でレビューできる 4 つの Clause** に分けてローカル管理する例です。

## 前提とする Git プロジェクト

既存の Git リポジトリに以下の 3 ファイルがある想定です。

- `cart.py`: `subtotal(qty)` と `total(qty)` の 2 関数を持つ実装ファイル
- `test_cart.py`: `test_subtotal()` と `test_total()` を持つテストファイル
- `README.md`: 仕様ドキュメント

```python
# cart.py
def subtotal(qty):
    return qty * 10

def total(qty):
    return subtotal(qty) + 5
```

```python
# test_cart.py
from cart import subtotal, total

def test_subtotal():
    assert subtotal(2) == 20

def test_total():
    assert total(2) == 25

if __name__ == "__main__":
    test_subtotal()
    test_total()
    print("YAMATA_PASS")
```

---

## 1. Git ブランチ作成と `yhub` 初期化

プロジェクト直下で `yhub init` を実行すると、現在のフォルダが **Base フォルダ**として登録され、Git 管理外のユーザーデータ領域に保存先が自動作成されます（以降 `--home` の指定は不要です）。

```sh
cd /path/to/shop-repo
git switch -c feat/cart-rules

# hub create / hub cd / base cd で自動ディレクトリ移動を有効化します
# （PowerShell の場合: Invoke-Expression (yhub env pwsh | Out-String)）
eval "$(yhub env)"

yhub init
yhub check create fn:cart.py#subtotal test_cart.py -- python3 -B test_cart.py
yhub check create fn:cart.py#total test_cart.py -- python3 -B test_cart.py
yhub check create doc:README.md test_cart.py -- python3 -B test_cart.py
```

---

## 2. 4 つの Clause を登録する

`clause create` は 16 進数 6 桁の ID を採番して `stack`（待機状態）に登録するだけで、エディタ（vim 等）は開きません。

```sh
# Clause 1: 関数本体 + 対応するテスト項目（仕様変更と期待値の同時更新）
c1=$(yhub clause create "負の数量を0として扱う仕様変更とテスト更新" \
  fn:cart.py#subtotal test:test_cart.py#test_subtotal)

# Clause 2: 同じファイル内の別関数 + 別テスト項目（Clause 1 と並行作業可能）
c2=$(yhub clause create "小計50以上で送料を無料にする" \
  fn:cart.py#total test:test_cart.py#test_total)

# Clause 3: コメントのみ（実行コードの変更は機械的に拒否される）
c3=$(yhub clause create "金額計算関数のコメントを補足" \
  comment:cart.py)

# Clause 4: ドキュメントのみ（コード・テストとは独立して並行作業可能）
c4=$(yhub clause create "READMEに送料と数量の仕様を追記" \
  doc:README.md)

yhub clause list
```

---

## 3. 作業コピー（Hub）の作成・移動・並行編集

コンフリクトしない Clause 1・2・4 は同時に `hub create` で作業フォルダを作成できます。`eval "$(yhub env)"` を読み込んでいるため、`hub create` で作成した作業フォルダへそのまま移動し、`hub cd` と `base cd` で行き来できます。

```sh
# Clause 1 の作業フォルダを作成して移動
yhub hub create "$c1"

# 別関数・別ファイルなので Clause 2 と Clause 4 も並行して展開できる
yhub hub create "$c2"
yhub hub create "$c4"

# ※この時点で Clause 3（comment:cart.py）を展開しようとすると、
#   cart.py の関数が編集中なのでエラーでブロックされ stack に留まります。
# yhub hub create "$c3"  -> Error: scope reserved by ...

# 作業する Hub を切り替える（または yhub base cd で元の Git フォルダへ戻る）
yhub hub cd "$c1"
```

### Clause 1 の編集・検証・マージ（`fn:` + `test:`）
カレントディレクトリが `hubs/<c1>/` 内にあるため、`hub diff`・`hub verify`・`hub merge` では `<ID>` を省略できます。

```sh
# hubs/<c1>/ 内で cart.py の subtotal と test_cart.py の test_subtotal だけを編集
yhub hub diff
yhub hub verify
yhub hub merge --accept <表示された識別子>
# マージ完了と同時に作業フォルダが回収され、元の Git フォルダ（Base フォルダ）に自動で戻ります
```

### Clause 2 と Clause 4 の編集・検証・マージ（`fn:` / `doc:`）

```sh
yhub hub cd "$c2"
# hubs/<c2>/ 内で cart.py の total と test_cart.py の test_total を編集
yhub hub verify
yhub hub merge --accept <表示された識別子>

yhub hub cd "$c4"
# hubs/<c4>/ 内で README.md を編集
yhub hub verify
yhub hub merge --accept <表示された識別子>
```

### Clause 3 の展開・編集・マージ（`comment:`）
Clause 1・2 のマージで `cart.py` の予約が空いたため、待機していた Clause 3 を展開できます。`cart.py` には既に関数検査が登録されているため、`comment:cart.py` 用の追加検査は不要です。

```sh
yhub hub create "$c3"
# hubs/<c3>/ 内で cart.py に # コメントだけを追記（ロジックを1文字でも変えると拒否されます）
yhub hub verify
yhub hub merge --accept <表示された識別子>
```

積み上がった履歴は `yhub base history` で確認できます。

```sh
yhub base history
```

---

## 4. Git 作業ツリーへの反映とコミット

元の Git リポジトリ（`/path/to/shop-repo`）はまだ無変更のままです。完成した Base を一時フォルダに書き出して反映し、Git で最終確認してコミットします（各 Clause の `hub merge` ごとに書き出して 4 コミットに分けることも可能です）。

```sh
yhub base cd
out=$(mktemp -d)
yhub base export "$out/export"
cp -R "$out/export/." .
rm -rf "$out"

git status
git diff
git add -A
git commit -m "feat(cart): 数量下限ガードと送料無料ルールを追加"
```
