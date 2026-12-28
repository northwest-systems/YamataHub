# Group のレビューと Scope の版管理

Group は複数の Clause をまとめてレビューし、Base に一度で反映する単位です。未所属の Clause では引き続き `hub merge` を使えます。

[PowerShell 版](#powershell-版) と [Bash 版](#bash-版) のどちらかを選んでください。Group 対応版の `yhub` を PATH に置いて実行します。各例は一時フォルダに新しいプロジェクトを登録します。既存のプロジェクトには書き込みません。

どちらも同じ関数を 2 件の Clause で編集します。`#` を含む Scope は全体を二重引用符で囲みます。`hub integrate` は作業コピーを回収して Group 内の版を進めます。Base が変わるのは `group merge` のときです。

## PowerShell 版

PowerShell で、次のブロックを順に同じセッションで実行します。最初のブロックでは一時プロジェクトを作り、Group を検証するところまで進めます。

```powershell
# Windows PowerShell 5.1 でも外部コマンドの失敗時に処理を止める
function Invoke-Yhub {
    yhub @args
    if ($LASTEXITCODE -ne 0) { throw "yhub の実行に失敗しました" }
}

$demoRoot = Join-Path ([IO.Path]::GetTempPath()) ("yhub-" + [guid]::NewGuid())
$sourceDirectory = Join-Path $demoRoot "src"
New-Item -ItemType Directory -Path $sourceDirectory -Force -ErrorAction Stop | Out-Null
Push-Location -ErrorAction Stop $demoRoot
try {
    Set-Content -ErrorAction Stop -LiteralPath "src/cart.py" -Encoding ascii -Value "def subtotal(quantity): return quantity"
    Invoke-Yhub init
    $groupId = Invoke-Yhub group create "数量の計算" --description "数量を 0 から 100 の範囲に制限"

    # 1 件目で負数をゼロにする
    $negativeQuantityClauseId = yhub clause create "負数をゼロにする" "fn:src/cart.py#subtotal" --group $groupId
    $clauseWorkspace = Invoke-Yhub hub create $negativeQuantityClauseId
    Set-Content -ErrorAction Stop -LiteralPath (Join-Path $clauseWorkspace "src/cart.py") -Encoding ascii -Value "def subtotal(quantity): return max(0, quantity)"
    Invoke-Yhub hub diff $negativeQuantityClauseId
    $clauseVerification = Invoke-Yhub hub verify $negativeQuantityClauseId --json | ConvertFrom-Json
    if (!$clauseVerification.ok -or !$clauseVerification.ticket) { throw "負数の検証に失敗" }
    Invoke-Yhub hub integrate $negativeQuantityClauseId --accept $clauseVerification.ticket

    # 2 件目で同じ関数に上限を追加する
    $quantityLimitClauseId = yhub clause create "上限を 100 にする" "fn:src/cart.py#subtotal" --group $groupId --depends $negativeQuantityClauseId
    $clauseWorkspace = Invoke-Yhub hub create $quantityLimitClauseId
    Set-Content -ErrorAction Stop -LiteralPath (Join-Path $clauseWorkspace "src/cart.py") -Encoding ascii -Value "def subtotal(quantity): return min(100, max(0, quantity))"
    Invoke-Yhub hub diff $quantityLimitClauseId
    $clauseVerification = Invoke-Yhub hub verify $quantityLimitClauseId --json | ConvertFrom-Json
    if (!$clauseVerification.ok -or !$clauseVerification.ticket) { throw "上限の検証に失敗" }
    Invoke-Yhub hub integrate $quantityLimitClauseId --accept $clauseVerification.ticket

    Invoke-Yhub group diff $groupId --clause $quantityLimitClauseId
    Invoke-Yhub group diff $groupId
    Invoke-Yhub group comment $groupId "負数と上限の境界値を確認"
    Invoke-Yhub group export $groupId "./preview"
    $groupVerification = Invoke-Yhub group verify $groupId --json | ConvertFrom-Json
    if (!$groupVerification.ok -or !$groupVerification.ticket) { throw "Group の検証に失敗" }
    $groupVerification.checks
    Get-Content -LiteralPath "./preview/src/cart.py"
} finally {
    Pop-Location
}
```

差分と検査結果を確認してから、一時プロジェクトの Base に取り込みます。

```powershell
Push-Location -ErrorAction Stop $demoRoot
try {
    Invoke-Yhub group approve $groupId --accept $groupVerification.ticket
    Invoke-Yhub group merge $groupId
    Invoke-Yhub scope history "fn:src/cart.py#subtotal"
    Invoke-Yhub scope diff "fn:src/cart.py#subtotal" 2
    Invoke-Yhub scope history "comment:src/cart.py"
} finally {
    Pop-Location
}
```

## Bash 版

Bash と Python 3 が必要です。Python 3 は検証結果の JSON から承認チケットを取り出すために使います。次のブロックは同じ Bash セッションで順に実行します。

```bash
verification_ticket() {
    python3 -c '
import json, sys
result = json.load(sys.stdin)
if not result.get("ok") or not result.get("ticket"):
    sys.exit("検証に失敗しました")
print(result.get("checks", []), file=sys.stderr)
print(result["ticket"])
'
}

demo_root=$(mktemp -d)
(
    set -euo pipefail
    cd "${demo_root:?}"
    mkdir src
    printf '%s\n' 'def subtotal(quantity): return quantity' > src/cart.py
    yhub init
    group_id=$(yhub group create "数量の計算" --description "数量を 0 から 100 の範囲に制限")

    # 1 件目で負数をゼロにする
    negative_quantity_clause_id=$(yhub clause create "負数をゼロにする" "fn:src/cart.py#subtotal" --group "$group_id")
    clause_workspace=$(yhub hub create "$negative_quantity_clause_id")
    printf '%s\n' 'def subtotal(quantity): return max(0, quantity)' > "$clause_workspace/src/cart.py"
    yhub hub diff "$negative_quantity_clause_id"
    clause_ticket=$(yhub hub verify "$negative_quantity_clause_id" --json | verification_ticket)
    yhub hub integrate "$negative_quantity_clause_id" --accept "$clause_ticket"

    # 2 件目で同じ関数に上限を追加する
    quantity_limit_clause_id=$(yhub clause create "上限を 100 にする" "fn:src/cart.py#subtotal" --group "$group_id" --depends "$negative_quantity_clause_id")
    clause_workspace=$(yhub hub create "$quantity_limit_clause_id")
    printf '%s\n' 'def subtotal(quantity): return min(100, max(0, quantity))' > "$clause_workspace/src/cart.py"
    yhub hub diff "$quantity_limit_clause_id"
    clause_ticket=$(yhub hub verify "$quantity_limit_clause_id" --json | verification_ticket)
    yhub hub integrate "$quantity_limit_clause_id" --accept "$clause_ticket"

    yhub group diff "$group_id" --clause "$quantity_limit_clause_id"
    yhub group diff "$group_id"
    yhub group comment "$group_id" "負数と上限の境界値を確認"
    yhub group export "$group_id" "./preview"
    yhub group verify "$group_id" --json | verification_ticket > group-ticket
    printf '%s\n' "$group_id" > group-id
    cat ./preview/src/cart.py
)
```

差分と検査結果を確認してから、一時プロジェクトの Base に取り込みます。

```bash
(
    set -euo pipefail
    cd "${demo_root:?}"
    group_id=$(<group-id)
    group_ticket=$(<group-ticket)
    yhub group approve "$group_id" --accept "$group_ticket"
    yhub group merge "$group_id"
    yhub scope history "fn:src/cart.py#subtotal"
    yhub scope diff "fn:src/cart.py#subtotal" 2
    yhub scope history "comment:src/cart.py"
)
```

## 結果の確認

両方の例で、出力先の `preview/src/cart.py` は次の内容になります。

```python
def subtotal(quantity): return min(100, max(0, quantity))
```

Base は 1 版進み、`subtotal` は 2 版進みます。関数の第 2 版の差分には上限の追加だけが表示されます。コメントの変更は 0 件です。履歴の `clause` で変更元を確認できます。未マージ分も調べる場合は `--group GROUP` を追加します。

## 既存のプロジェクトで使うとき

既存の待機中の作業は `group add GROUP ID...` で追加し、`group remove GROUP ID` で外します。所属できる Group は一つです。表示順は所属順、変更履歴は統合順です。Group 間の前提は作成時に `group create TITLE --depends GROUP...` で指定します。

全件の統合が完了すると、対象の検査を統合版に対して再実行できます。検査が空の場合は別途動作確認してください。承認と取り込みをまとめる場合は `group merge GROUP --accept TICKET` を使います。Base の更新後は先に作業中の Hub を退避または統合し、`group rebase GROUP` で再適用して再検証します。競合すると Group 全体の更新が中止されます。

Web では左の Group のレビューを開くと、統合差分を確認できます。各 Clause で「検証」→「Group に統合」の順に操作します。全件の統合後、Group のレビュー画面で「Group を検証」→「Base に取り込む」と進みます。作業を保留するには `group close`、再開には `group reopen` を使います。

- 履歴はファイルパスとシンボル名から取得します。改名や移動を自動追跡しません。
- コメントは本文と順序を比較します。コメント履歴と差分は単一ファイルを指定してください。
- ディレクトリは履歴のみ、差分は単一のテキストファイルまたはその中の対象を指定します。
- 新しい保存項目を理解しない旧版の CLI と同じ管理領域を交互に更新しないでください。
