# 想定ワークフローと利用例

[クイックスタート](../README.md) · [コマンドと設定](commands.md) · [オブジェクト構造](objects.md) · [ビルド方法](build.md)

`yhub` で想定している代表的な 4 つの使い方をまとめます。以下の例はすべて `eval "$(yhub env)"`（PowerShell は `Invoke-Expression (yhub env pwsh | Out-String)`）を読み込んだ状態を前提としています。

1. [ゼロからの新規実装と最初のテスト作成](#1-ゼロからの新規実装と最初のテスト作成)
2. [テストの運用（ブラインド実装と仕様変更時のテスト更新）](#2-テストの運用ブラインド実装と仕様変更時のテスト更新)
3. [既存 Git プロジェクトへの追加実装（4 つの Clause 構成）](#3-既存-git-プロジェクトへの追加実装4-つの-clause-構成)
4. [作業の途中退避（`draft`）と別件発見（`finding`）](#4-作業の途中退避draftと別件発見finding)

---

## 1. ゼロからの新規実装と最初のテスト作成

まだコードもテストも 1 つもない空のプロジェクトから立ち上げる手順です。`yhub test create` はまだ存在しない予定フォルダ（`tests/` など）も先に保護登録でき、`yhub check create` には `pytest` や `unittest` などの標準コマンドをラッパーなしでそのまま登録できます。

```sh
mkdir my-calc && cd my-calc
yhub init
yhub test create tests/
yhub check create -- pytest -q

# フォルダ配下一括スコープ（file:src/ と test:tests/）で初期実装と単体テストを作成
first_id=$(yhub clause create "加算関数の初期実装と単体テスト作成" \
  file:src/ test:tests/)

yhub hub create "$first_id"
mkdir -p src tests

cat > src/calc.py <<'PY'
def add(a, b):
    return a + b
PY

cat > tests/test_calc.py <<'PY'
from src.calc import add

def test_add():
    assert add(2, 3) == 5
PY

# pytest が終了コード 0 で通れば承認チケットが発行される（.pytest_cache は初期設定で自動除外）
yhub hub verify
yhub hub merge --accept <表示された識別子>
```

マージが完了すると Base（`revision 1`）に `src/calc.py` と `tests/test_calc.py` が確定し、以降は `tests/` 配下がすべて保護テストとして扱われます（`test:` スコープを持たない Clause からは書き換えられません）。

---

## 2. テストの運用（ブラインド実装と仕様変更時のテスト更新）

### 2-A. テストを先に作り、ワーカーには隠して実装させる（ブラインド実装）

AI ワーカーがテストの入力値を見てハードコードするのを防ぎたい場合は、人間（または計画担当）が受け入れテストを Base に追加したあと、`yhub test hide` で作業フォルダから `tests/` を隠して実装させます。

```sh
# 1. 新しい関数の骨格と受け入れテスト用の Clause を作成して Base に積む
prep_id=$(yhub clause create "clamp関数の骨格と受け入れテストを追加" \
  file:src/calc.py test:tests/test_calc.py)
yhub hub create "$prep_id"

cat >> src/calc.py <<'PY'

def clamp(val, low, high):
    raise NotImplementedError
PY

cat >> tests/test_calc.py <<'PY'

def test_clamp():
    assert clamp(-5, 0, 10) == 0
    assert clamp(15, 0, 10) == 10
    assert clamp(4, 0, 10) == 4
PY
```

既に Base にあるテスト群を隠して実装 Clause だけを渡す流れは次の通りです。

```sh
# 登録済みテストを一括で秘匿モードにする（以降の非 test: Hub には tests/ が展開されない）
yhub test hide

# 実装ワーカーにはテストファイルを見せず、文章の達成条件（--criteria）だけを渡す
impl_id=$(yhub clause create "clampの上下限丸めを実装" fn:src/calc.py#clamp \
  --criteria "val が low 未満なら low、high 超なら high、範囲内なら val を返すこと")

yhub hub create "$impl_id"
# 作業コピー内に tests/ は存在せず、yhub hub context で達成条件と対象関数だけを確認できる
yhub hub context

# src/calc.py の clamp 関数本体だけを実装して検証する
# （テスト失敗時は pytest の失敗出力がそのまま表示されるため、テスト全文を見せずに修正できる）
yhub hub verify
yhub hub merge --accept <表示された識別子>

# 必要に応じていつでも再表示に戻せる（承認チケットも失効しない）
yhub test unhide
```

### 2-B. 仕様変更で「実装」と「既存の保護テスト」を同時に修正する

通常、`fn:` や `file:` だけの Clause からは `tests/` 配下を一切変更できません。仕様変更でテストの期待値も一緒に変える場合は、明示的に `test:` スコープを併記します。

```sh
change_id=$(yhub clause create "負数の扱いを仕様変更しテスト期待値も更新" \
  fn:src/cart.py#subtotal test:tests/test_cart.py#test_subtotal)

yhub hub create "$change_id"
# src/cart.py の subtotal 本体と、tests/test_cart.py の test_subtotal 本体だけを編集
# （別関数 total や test_total を触ると範囲外エラーで拒否される）
yhub hub verify
yhub hub merge --accept <表示された識別子>
```

---

## 3. 既存 Git プロジェクトへの追加実装（4 つの Clause 構成）

1 つの大きな PR に混ざりがちな「機能変更＋テスト」「別関数の追加実装」「フォルダ横断のコメント整備」「ドキュメント一括更新」を、Git コミット前に **10 分以内でレビューできる 4 つの Clause** に分けて進める例です。

### 初期導入（初回のみ・3 コマンド）

既存の `src/cart.py`（`subtotal`, `total`）、`tests/test_cart.py`（`test_subtotal`, `test_total`）、`docs/spec.md` がある Git リポジトリで初期化します。`check create` に `--target file:src/ test:tests/` を付けることで、`src/` や `tests/` を触る Clause では `pytest` を必須にしつつ、`docs/` だけの Clause では不要なテスト実行を省略できます。

```sh
cd /path/to/shop-repo
git switch -c feat/cart-rules

yhub init
yhub test create tests/
yhub check create --target file:src/ test:tests/ -- pytest -q
```

### 4 つの Clause の登録と並行・順序作業

```sh
# Clause 1: 関数本体 + テスト項目
clause_sub=$(yhub clause create "負の数量を0として扱う仕様変更とテスト更新" \
  fn:src/cart.py#subtotal test:tests/test_cart.py#test_subtotal)

# Clause 2: 同ファイル内の別関数 + 別テスト項目（Clause 1 と並行展開が可能）
clause_tot=$(yhub clause create "小計50以上で送料を無料にする" \
  fn:src/cart.py#total test:tests/test_cart.py#test_total)

# Clause 3: src/ フォルダ配下のコメントのみ一括整備（実行コード変更は構文木比較で拒否）
clause_cmt=$(yhub clause create "金額計算モジュールのコメントを補足" \
  comment:src/)

# Clause 4: docs/ フォルダ配下のドキュメントのみ（Clause 2 完了後を --depends で指定）
clause_doc=$(yhub clause create "仕様書に送料と数量のルールを追記" \
  doc:docs/ --depends "$clause_tot" --criteria "送料無料の閾値50を明記すること")
```

```sh
# 競合しない Clause 1 と Clause 2 を並行して展開
yhub hub create "$clause_sub"
yhub hub create "$clause_tot"

# Clause 1 に移動して編集 → 検証（pytest 自動実行）→ マージ（自動で Base フォルダへ戻る）
yhub hub cd "$clause_sub"
# src/cart.py#subtotal と tests/test_cart.py#test_subtotal を編集
yhub hub verify
yhub hub merge --accept <表示された識別子>

# Clause 2 に移動して編集 → 検証 → マージ
yhub hub cd "$clause_tot"
# src/cart.py#total と tests/test_cart.py#test_total を編集
yhub hub verify
yhub hub merge --accept <表示された識別子>

# src/ が空いたため Clause 3 を展開し、コメントのみ追記して検証・マージ
yhub hub create "$clause_cmt"
yhub hub verify
yhub hub merge --accept <表示された識別子>

# Clause 2 への依存が解消された Clause 4 を展開（docs/ は紐づく check が 0 件でもそのまま検証・承認可能）
yhub hub create "$clause_doc"
# docs/spec.md 等を編集・新規追加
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

マシンリソースを空けたいときや、同じスコープ（または親フォルダ `comment:src/` など）を触る緊急修正を先に通したいときは、`hub stack`（`hub delete`）で差分だけを `drafts/` に退避して作業フォルダを閉じます。

```sh
# hubs/<clause_sub>/ で作業中に一時退避してスコープ予約を解放する
yhub hub stack

# 他の緊急作業をマージした後、最新 Base から通常どおり作業フォルダを再作成する
yhub hub create "$clause_sub"

# 退避していた差分を確認して適用する（Base 側と衝突していれば 1 ファイルも書き換えずに失敗する）
yhub draft list --clause "$clause_sub"
yhub draft apply
```

### 作業中に見つけたスコープ外の課題を逃がす（`finding` → `promote`）

`fn:src/cart.py#subtotal` の作業中に別箇所のバグやリファクタリング案を見つけたとき、その場で範囲外を編集せず `finding` に記録し、後から正式な Clause に昇格させます。

```sh
# hubs/<clause_sub>/ 内で別件メモを記録（発見元 Clause が自動記録される）
finding_id=$(yhub finding create "端数処理の丸め規則を整理する" \
  --kind proposal \
  --body "割引導入時に小数点以下の扱いが必要になる" \
  --scopes fn:src/cart.py#total)

# 後から一覧を確認し、採用するものを新規 stack Clause に昇格させる
yhub finding list --status open
next_clause=$(yhub finding promote "$finding_id")
```
