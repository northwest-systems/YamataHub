# 想定ワークフローと利用例

[クイックスタート](../README.md) · [コマンドと設定](commands.md) · [オブジェクト構造](objects.md) · [ビルド方法](build.md)

`yhub` で想定している代表的な 4 つの使い方をまとめます。以下の例はすべて `eval "$(yhub env)"`（PowerShell は `Invoke-Expression (yhub env pwsh | Out-String)`）を読み込んだ状態を前提としています。

1. [ゼロからの新規実装と最初のテスト作成](#1-ゼロからの新規実装と最初のテスト作成)
2. [テストの運用（ブラインド実装と仕様変更時のテスト更新）](#2-テストの運用ブラインド実装と仕様変更時のテスト更新)
3. [既存 Git プロジェクトへの追加実装（4 つの Clause 構成）](#3-既存-git-プロジェクトへの追加実装4-つの-clause-構成)
4. [作業の途中退避（`draft`）と別件発見（`finding`）](#4-作業の途中退避draftと別件発見finding)

---

## 1. ゼロからの新規実装と最初のテスト作成

まだコードもテストも 1 つもない空のプロジェクトから立ち上げる手順です。`test:` スコープの未マージ Clause がある状態なら、まだ Base に存在しない新規テストファイルでもそのまま `check create` で登録して最初の検証を通せます。

```sh
mkdir my-calc && cd my-calc
yhub init

# 最初の実装ファイル（file:）とテストファイル（test:）を作る Clause を登録
c1=$(yhub clause create "加算関数の初期実装と単体テスト作成" \
  file:calc.py test:test_calc.py)

# 作業フォルダを作成して移動
yhub hub create "$c1"

cat > calc.py <<'PY'
def add(a, b):
    return a + b
PY

cat > test_calc.py <<'PY'
from calc import add

def test_add():
    assert add(2, 3) == 5

if __name__ == "__main__":
    test_add()
    print("YAMATA_PASS")
PY

# 作成したテストを検査として登録し、検証・マージする
# （以降に関数単位 fn:calc.py#add で編集する場合はマージ後に check create / update で関数検査を登録します）
yhub check create file:calc.py test_calc.py -- python3 -B test_calc.py
yhub hub verify
yhub hub merge --accept <表示された識別子>
```

マージが完了すると Base（`revision 1`）に `calc.py` と `test_calc.py` が確定し、以降は `test_calc.py` が回帰検査として保護されます。

---

## 2. テストの運用（ブラインド実装と仕様変更時のテスト更新）

### 2-A. テストを先に作り、ワーカーには隠して実装させる（ブラインド実装）

AI ワーカーがテストの入力値を見てハードコードするのを防ぎたい場合は、人間（または計画担当）が先にテストを Base へマージしたあと、`check hide` で作業フォルダからテストファイルを隠して実装させます。

```sh
# 1. 先に新しい関数（骨組み）と受け入れテストを Base に追加しておく
prep=$(yhub clause create "clamp関数の骨格と受け入れテストを追加" \
  file:calc.py test:test_calc.py)
yhub hub create "$prep"

cat >> calc.py <<'PY'

def clamp(val, low, high):
    return val
PY

cat > test_calc.py <<'PY'
from calc import add, clamp

def test_add():
    assert add(2, 3) == 5

def test_clamp():
    assert clamp(-5, 0, 10) == 0
    assert clamp(15, 0, 10) == 10
    assert clamp(4, 0, 10) == 4

if __name__ == "__main__":
    test_add()
    test_clamp()
    print("YAMATA_PASS")
PY

# まだ未実装なので、ここではまず骨格確認用の検査またはテスト追加後に hide する
# （既存仕様が通る状態でマージする例、または次の 2-B のように同時更新する）
```

既に Base にあるテストを隠して実装 Clause を渡す流れは次の通りです。

```sh
# 全テストを秘匿モードにする（以降の hubs/<ID>/ にはテストファイルが展開されない）
yhub check hide

# 実装ワーカーにはテストを見せず、文章の達成条件（--criteria）だけを渡す
impl=$(yhub clause create "clampの上下限丸めを実装" fn:calc.py#clamp \
  --criteria "val が low 未満なら low、high 超なら high、範囲内なら val を返すこと")

yhub hub create "$impl"
# ここでは test_calc.py は存在せず、yhub hub context で達成条件と対象関数だけを確認できる
yhub hub context

# calc.py の clamp 関数本体を実装して検証する
# （もし失敗しても、エラー出力自体は表示されるため不具合の原因は確認・修正できる）
yhub hub verify
yhub hub merge --accept <表示された識別子>

# 必要に応じてテストを再表示に戻す
yhub check unhide
```

### 2-B. 仕様変更で「実装」と「既存の保護テスト」を同時に修正する

通常、`fn:` や `file:` だけの Clause からは登録済みテストを書き換えられません（`protected test` エラー）。仕様変更でテストの期待値も一緒に変える場合は、人間が明示的に `test:` スコープを併記します。

```sh
chg=$(yhub clause create "負数の扱いを仕様変更しテスト期待値も更新" \
  fn:cart.py#subtotal test:test_cart.py#test_subtotal)

yhub hub create "$chg"
# cart.py の subtotal 本体と、test_cart.py の test_subtotal 本体だけを編集
# （別関数 total や test_total を触ると範囲外エラーで拒否される）
yhub hub verify
yhub hub merge --accept <表示された識別子>
```

---

## 3. 既存 Git プロジェクトへの追加実装（4 つの Clause 構成）

1 つの大きな PR に混ざりがちな「機能変更＋テスト」「別関数の追加実装」「コメント整備」「README 更新」を、Git コミット前に **10 分以内でレビューできる 4 つの Clause** に分けて進める例です。

### 初期導入（初回のみ）

既存の `cart.py`（`subtotal`, `total`）、`test_cart.py`（`test_subtotal`, `test_total`）、`README.md` がある Git リポジトリで初期化します。

```sh
cd /path/to/shop-repo
git switch -c feat/cart-rules

yhub init
yhub check create fn:cart.py#subtotal test_cart.py -- python3 -B test_cart.py
yhub check create fn:cart.py#total test_cart.py -- python3 -B test_cart.py
yhub check create doc:README.md test_cart.py -- python3 -B test_cart.py
```

### 4 つの Clause の登録と並行・順序作業

```sh
# Clause 1: 関数本体 + テスト項目
c1=$(yhub clause create "負の数量を0として扱う仕様変更とテスト更新" \
  fn:cart.py#subtotal test:test_cart.py#test_subtotal)

# Clause 2: 同ファイル内の別関数 + 別テスト項目（Clause 1 と並行展開が可能）
c2=$(yhub clause create "小計50以上で送料を無料にする" \
  fn:cart.py#total test:test_cart.py#test_total)

# Clause 3: コメントのみ（実行コードの変更は構文木比較で機械的に拒否される）
c3=$(yhub clause create "金額計算関数のコメントを補足" \
  comment:cart.py)

# Clause 4: ドキュメントのみ（Clause 2 のマージ後に着手する前提依存 --depends を設定）
c4=$(yhub clause create "READMEに送料と数量の仕様を追記" \
  doc:README.md --depends "$c2" --criteria "送料無料の閾値50を明記すること")
```

```sh
# 競合しない Clause 1 と Clause 2 を並行して展開
yhub hub create "$c1"
yhub hub create "$c2"

# Clause 1 に移動して編集 → 検証 → マージ（自動で Base フォルダへ戻る）
yhub hub cd "$c1"
# cart.py#subtotal と test_cart.py#test_subtotal を編集
yhub hub verify
yhub hub merge --accept <表示された識別子>

# Clause 2 に移動して編集 → 検証 → マージ
yhub hub cd "$c2"
# cart.py#total と test_cart.py#test_total を編集
yhub hub verify
yhub hub merge --accept <表示された識別子>

# c1・c2 が完了して cart.py が空き、c2 への依存も解消されたため Clause 3 と Clause 4 を展開
yhub hub create "$c3"
# cart.py にコメントのみ追記（既存の関数検査がそのまま使われる）
yhub hub verify
yhub hub merge --accept <表示された識別子>

yhub hub create "$c4"
# README.md を編集
yhub hub verify
yhub hub merge --accept <表示された識別子>

# 4 つの Clause が順番に積まれた履歴を確認
yhub base history
```

### Git 作業ツリーへの反映とコミット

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

---

## 4. 作業の途中退避（`draft`）と別件発見（`finding`）

### 作業途中で別の優先作業に切り替える（`hub stack` → `draft apply`）

マシンリソースを空けたいときや、同じスコープを触る緊急修正を先に通したいときは、`hub stack`（`hub delete`）で差分だけを `drafts/` に退避して作業フォルダを閉じます。

```sh
# hubs/<c1>/ で作業中に一時退避してスコープ予約を解放する
yhub hub stack

# 他の緊急作業をマージした後、最新 Base から通常どおり作業フォルダを再作成する
yhub hub create "$c1"

# 退避していた差分を確認して適用する（Base 側と衝突していれば書き換えずに失敗する）
yhub draft list --clause "$c1"
yhub draft apply
```

### 作業中に見つけたスコープ外の課題を逃がす（`finding` → `promote`）

`fn:cart.py#subtotal` の作業中に別箇所のバグやリファクタリング案を見つけたとき、その場で範囲外を編集せず `finding` に記録し、後から正式な Clause に昇格させます。

```sh
# hubs/<c1>/ 内で別件メモを記録（発見元 Clause が自動記録される）
fid=$(yhub finding create "端数処理の丸め規則を整理する" \
  --kind proposal \
  --body "割引導入時に小数点以下の扱いが必要になる" \
  --scopes fn:cart.py#total)

# 後から一覧を確認し、採用するものを新規 stack Clause に昇格させる
yhub finding list --status open
new_clause=$(yhub finding promote "$fid")
```
