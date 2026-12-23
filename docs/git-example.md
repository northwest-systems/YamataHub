# 想定ワークフローと利用例

[クイックスタート](../README.md) · [コマンドと設定](commands.md) · [オブジェクト構造](objects.md) · [ビルド方法](build.md)

`yhub` で想定している代表的な使い方をまとめます。すべての操作は CLI だけでも、`yhub web` で起動するブラウザ画面（Tokyo Night ワークベンチ）からでも全く同じように実行できます。以下の CLI 例は `eval "$(yhub env)"`（PowerShell は `Invoke-Expression (yhub env pwsh | Out-String)`）を読み込んだ状態を前提としています。

1. [ゼロからの新規実装と最初のテスト作成](#1-ゼロからの新規実装と最初のテスト作成)
2. [キー指定の秘匿（`yhub hide`）によるブラインド実装と内部資料保護](#2-キー指定の秘匿yhub-hideによるブラインド実装と内部資料保護)
3. [既存 Git プロジェクトへの追加実装（4 つの Clause 構成）](#3-既存-git-プロジェクトへの追加実装4-つの-clause-構成)
4. [作業の途中退避（`draft`）・別件発見（`finding`）・ブラウザ UI（`yhub web`）](#4-作業の途中退避draft別件発見findingブラウザ-uiyhub-web)

---

## 1. ゼロからの新規実装と最初のテスト作成

まだコードもテストも 1 つもない空のプロジェクトから立ち上げる手順です。`yhub hide set` はまだ存在しない予定フォルダ（`tests/` など）も先にキー登録でき、`yhub check create` には `pytest` などの標準コマンドをラッパーなしでそのまま登録できます。

```sh
mkdir my-calc && cd my-calc
yhub init
yhub hide set test1 tests/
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

---

## 2. キー指定の秘匿（`yhub hide`）によるブラインド実装と内部資料保護

### 2-A. 受け入れテストや解答資料をキー単位で隠して実装させる

`yhub hide` はテストに限らず、複数のテストスイート（`test1`、`e2e`）や解答・内部仕様書（`answers`）など任意のパスにキー名を付けて切り替えられます。

```sh
# テスト群を "test1"、内部仕様書フォルダを "answers" として登録
yhub hide set test1 tests/
yhub hide set answers docs/answers/ --hidden

# 1. 先に新しい関数の骨格と受け入れテストを Base に追加しておく（この時点では test1 は表示中）
prep_id=$(yhub clause create "clamp関数の骨格と受け入れテストを追加" \
  file:src/calc.py test:tests/test_calc.py)
yhub hub create "$prep_id"
# src/calc.py と tests/test_calc.py を追記して仮実装・マージ（またはテスト追加）
```

受け入れテストが Base に入ったあと、`yhub hide test1` を実行してワーカーに実装 Clause を渡します。

```sh
# キー "test1" を秘匿状態にする（以降の作業フォルダには tests/ が一切出力されない）
yhub hide test1

# ワーカーにはテストファイルを見せず、文章の達成条件（--criteria）だけを渡す
impl_id=$(yhub clause create "clampの上下限丸めを実装" fn:src/calc.py#clamp \
  --criteria "val が low 未満なら low、high 超なら high、範囲内なら val を返すこと")

yhub hub create "$impl_id"
# 作業フォルダ内に tests/ や docs/answers/ は存在せず、hub context で達成条件と対象関数だけを確認できる
yhub hub context

# src/calc.py の clamp 関数本体だけを実装して検証する
# （テスト失敗時は pytest の失敗出力が表示されるため、テスト全文を見せずに修正できる）
yhub hub verify
yhub hub merge --accept <表示された識別子>
```

### 2-B. 親フォルダ一括スコープでの秘匿維持と、明示解除（`unhide`）による編集

`answers`（`docs/answers/`）が秘匿中（`hide`）の間は、親フォルダ全体 `doc:docs/` を予約した Clause でも `docs/answers/` は作業フォルダに出力されず、誤って閲覧・上書きされることがありません。テストや秘匿資料そのものを編集したいときは `yhub unhide <KEY>` で明示的に解除します。

```sh
# 仕様変更でテスト自体も編集したいときは test1 を表示状態に戻す
yhub unhide test1

change_id=$(yhub clause create "負数の扱いを仕様変更しテスト期待値も更新" \
  fn:src/cart.py#subtotal test:tests/test_cart.py#test_subtotal)

yhub hub create "$change_id"
yhub hub verify
yhub hub merge --accept <表示された識別子>
```

---

## 3. 既存 Git プロジェクトへの追加実装（4 つの Clause 構成）

1 つの大きな PR に混ざりがちな「機能変更＋テスト」「別関数の追加実装」「フォルダ横断のコメント整備」「ドキュメント一括更新」を、Git コミット前に **10 分以内でレビューできる 4 つの Clause** に分けて進める例です。

### 初期導入（初回のみ）

```sh
cd /path/to/shop-repo
git switch -c feat/cart-rules

yhub init
yhub hide set test1 tests/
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
# 競合しない Clause 1 と Clause 2 を並行して開始
yhub hub create "$clause_sub"
yhub hub create "$clause_tot"

# Clause 1 に移動して編集 → 検証（pytest 自動実行）→ マージ（自動で Base フォルダへ戻る）
yhub hub cd "$clause_sub"
yhub hub verify
yhub hub merge --accept <表示された識別子>

# Clause 2 に移動して編集 → 検証 → マージ
yhub hub cd "$clause_tot"
yhub hub verify
yhub hub merge --accept <表示された識別子>

# src/ が空いたため Clause 3 を開始し、コメントのみ追記して検証・マージ
yhub hub create "$clause_cmt"
yhub hub verify
yhub hub merge --accept <表示された識別子>

# Clause 2 への依存が解消された Clause 4 を開始（docs/ は紐づく check が 0 件でもそのまま検証・承認可能）
yhub hub create "$clause_doc"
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

## 4. 作業の途中退避（`draft`）・別件発見（`finding`）・ブラウザ UI（`yhub web`）

### ブラウザ UI（`yhub web`）での操作と差分レビュー

ターミナル操作の代わりにブラウザ上で Clause 作成、上下／左右比較 Diff レビュー、`hide` キー切替、`Verify` → `Merge` を行う場合は次を実行します。

```sh
# フォアグラウンドで起動（Ctrl+C で停止）
yhub web start

# バックグラウンドで起動・状態確認・停止する場合
yhub web -d  # yhub web start -d と同じ
yhub web status
yhub web stop
```

### 作業途中で別の優先作業に切り替える（`hub stack` → `draft apply`）

```sh
# hubs/<clause_sub>/ で作業中に一時退避してスコープ予約を解放する
yhub hub stack

# 他の緊急作業をマージした後、最新 Base から通常どおり作業フォルダを再作成して差分を当てる
yhub hub create "$clause_sub"
yhub draft list --clause "$clause_sub"
yhub draft apply
```

### 作業中に見つけたスコープ外の課題を逃がす（`finding` → `promote`）

```sh
finding_id=$(yhub finding create "端数処理の丸め規則を整理する" \
  --kind proposal \
  --body "割引導入時に小数点以下の扱いが必要になる" \
  --scopes fn:src/cart.py#total)

yhub finding list --status open
next_clause=$(yhub finding promote "$finding_id")
```
