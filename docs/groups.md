# Group のレビューと Scope の版管理

Group は複数の Clause をまとめてレビューし、Base に一度で反映する単位です。従来の未所属の Clause では引き続き `hub merge` を使えます。

## 最初の Group を作る

次の例では登録済みプロジェクトに `src/cart.py` のトップレベル関数 `subtotal` があるとします。PowerShell で各コマンドの成否を確認しながら進めてください。

```powershell
$groupId = (yhub group create "数量の計算" --description "負数と上限の扱いを統一" --json | ConvertFrom-Json).id
$negativeQuantityClauseId = (yhub clause create "負数をゼロにする" fn:src/cart.py#subtotal --group $groupId --json | ConvertFrom-Json).id
$clauseWorkspace = (yhub hub create $negativeQuantityClauseId --json | ConvertFrom-Json).path
# $clauseWorkspace 内の subtotal 本体を編集する
yhub hub diff $negativeQuantityClauseId
$clauseVerification = yhub hub verify $negativeQuantityClauseId --json | ConvertFrom-Json
if ($LASTEXITCODE -eq 0 -and $clauseVerification.ok -and $clauseVerification.ticket) {
    yhub hub integrate $negativeQuantityClauseId --accept $clauseVerification.ticket
}
```

`integrate` は作業コピーを回収し、Group 内の先頭版を進めます。Base はそのままです。後続の Clause を同じ関数に作ると、先ほどの変更が入った状態で開始できます。

```powershell
$quantityLimitClauseId = (yhub clause create "数量に上限を設ける" fn:src/cart.py#subtotal --group $groupId --depends $negativeQuantityClauseId --json | ConvertFrom-Json).id
yhub hub create $quantityLimitClauseId
# 同様に編集、差分確認、検証、integrate を行う
yhub group diff $groupId --clause $quantityLimitClauseId
yhub group diff $groupId
yhub group comment $groupId "負数と上限の境界値を確認"
yhub group export $groupId ./preview
```

既存の待機中の作業は `group add GROUP ID...` で追加し、`group remove GROUP ID` で外します。所属できる Group は一つです。表示順は所属順、変更履歴は統合順です。Group 間の前提は作成時に `group create TITLE --depends GROUP...` で指定します。先行 Group のマージ後は `group rebase` で新しい Base に合わせてください。

## 統合版の検証と承認

```powershell
$groupVerification = yhub group verify $groupId --json | ConvertFrom-Json
$groupVerification.checks
# 差分と検査結果をレビューしてから実行する
yhub group approve $groupId --accept $groupVerification.ticket
yhub group merge $groupId
```

全件の統合が完了すると、対象の検査を統合版に対して再実行できます。検査が空の場合は別途動作確認してください。承認と取り込みをまとめる場合は `group merge GROUP --accept TICKET` を使います。Base の更新後は先に作業中の Hub を退避または統合し、`group rebase GROUP` で再適用して再検証します。競合すると Group 全体の更新が中止されます。

Web では左の Group のレビューを開くと、統合差分を確認できます。各 Clause の Verify と Integrate を終えてから Verify Group と Merge Group を実行します。作業を保留するには `group close`、再開には `group reopen` を使います。

## 特定の箇所の変更だけを調べる

```powershell
yhub scope history fn:src/cart.py#subtotal
yhub scope diff fn:src/cart.py#subtotal 2
yhub scope history comment:src/cart.py
```

初期状態を r0 とし、保存済みツリーを順に比較します。関数の本体が変わったときだけその関数の版が進みます。1 回の Group マージに同じ関数の変更が 2 件あると、Base が 1 版進む間に関数は 2 版進みます。履歴の `clause` で変更元を確認できます。未マージ分も調べる場合は `--group GROUP` を追加します。

- 履歴はファイルパスとシンボル名から取得します。改名や移動を自動追跡しません。
- コメントは本文と順序を比較します。コメント履歴と差分は単一ファイルを指定してください。
- ディレクトリは履歴のみ、差分は単一のテキストファイルまたはその中の対象を指定します。
- 新しい保存項目を理解しない旧版の CLI と同じ管理領域を交互に更新しないでください。
