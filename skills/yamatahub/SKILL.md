---
name: yamatahub
description: YamataHub（yhub）で作業を依頼されたとき、関数・処理単位でClauseを分け、Hubでの編集と検証、差分レビュー、明示的に承認された取り込みを行う。既存のClauseや予約競合の調査にも使う。
---

# YamataHub

## 作業先を確定する

対象ルートで `yhub --version`、`yhub status --json`、`yhub hub list --json` を確認する。元フォルダ、Base、作業コピー（Hub）、出力物を区別する。状態確認だけの依頼では何も変更しない。

- 登録が見つからないときは現在地、YHUB_DATA_DIR、指定された --home を確認する。既存Homeに init を再実行しない。新規管理の依頼に限り、取り込み対象に秘密情報や生成物がないか確認して初期化する。
- 権限エラー時は実行したコマンド、失敗した操作、対象パス、エラーコード、確認できた原因を伝える。許可なく別のHomeやWebサーバーを作らない。管理ファイルは直接編集しない。
- ID、タイトル、scopes、status、path、pending、依存関係を照合する。active なら既存Hubを使い、stack なら着手時に有効化する。merged は完了済み。競合時は重なる範囲とIDを示し、他の作業を勝手に解除しない。

## 1 Clause に 1 つの判断を割り当てる

編集前に、目的・最小スコープ・合格条件・依存先をClauseごとに示す。片方だけ採用、却下、取り消しができる変更は別Clauseにする。同じファイルや同じマイルストーンでも分ける。1件を10分以内でレビューできる大きさを目安にする。

1. 既存関数は `yhub base functions <相対パス> --json` の結果から、原則1関数の本体を `fn:` で予約する。不可分な1処理が複数関数にまたがる場合は、分離できない理由を記し必要な関数だけを列挙する。
2. 新規関数、シグネチャ、トップレベルの初期化などは必要なファイルだけを `file:` で予約する。ファイル全体を予約しても差分は1処理に絞る。同じ範囲が必要な後続作業は待機させ、必要なら `--depends` を使う。
3. 文書は `doc:`、コメントは `comment:`、テストは `test:` を使う。独立した試験や説明は分ける。複数範囲はプロジェクト相対パスで別引数にする。
4. 例として、計算式の修正、表示の変更、ボタンのイベント処理をそれぞれ別のClauseにする。一括レビューが必要ならGroupにまとめ、各Clauseの差分と判断を残す。

既存の大きな作業を分けるときは、先に差分を確認し `yhub draft create <ID>` と `yhub draft list --json` で復元点を確かめる。休止が必要な場合は変更を保持する。分割後の差分を元の変更と照合し、元の作業と二重に取り込まない。

## Hubで編集・検証する

PowerShellで関数の修正を始める例。各コマンドの終了コードと結果を確認する。

```powershell
$id = (yhub clause create '負の数量の小計をゼロにする' 'fn:cart.py#subtotal' --criteria '数量が負なら小計は0' --json | ConvertFrom-Json).id
if ($LASTEXITCODE -ne 0 -or !$id) { throw 'Clause creation failed' }
$work = (yhub hub create $id --json | ConvertFrom-Json).path
if ($LASTEXITCODE -ne 0 -or !$work) { throw 'Hub creation failed' }
```

返されたHub内だけを編集し、文字コード・改行を保つ。未承認の差分を元フォルダや既存の出力先にコピーしない。

- `yhub hub diff $id` で目的外の変更がないか確認する。`yhub check list` で検査内容を確認する。検査は秘匿ファイルを含む一時コピーで動くため、信頼できないコマンドは実行しない。
- `yhub hub verify $id --json` の終了コード、ok、checks、ticket を確認する。checks が空なら自動テストの合格と扱わない。別に実行した検査を区別する。
- ID、目的、範囲、差分要約、検証結果、未確認事項、Hubの場所を報告し、通常は未取り込みで停止する。

## 取り込みは明示的な承認に限る

実装・検証・PR作成の依頼や verify の成功だけで取り込まない。ticket は検証した候補を識別する。人の承認を代替しない。

- 対象のClauseまたはGroupと操作が特定できる明示的な依頼がある場合に限り、その範囲で integrate、approve、merge を実行する。既に明示された承認を重ねて求めない。Groupへの統合とBaseへの反映は別々に扱う。
- 承認後は対象のBase、差分、検証済み候補を再確認する。変更があれば差分と検証を更新し、承認の対象外となった変更は取り込まない。承認された単独ClauseはHub外の登録元から `yhub hub merge <ID> --accept <ticket>` で反映し、`yhub base history` で版を確認する。
- 出力やGitHubへの公開は依頼された範囲に限る。PRを作成してもPR自体は明示の指示なしにマージしない。
- 誤取り込みを発見したら、履歴と未反映の変更を保全し、影響と復元方法を示す。取り消し用の差分もレビュー対象にする。管理状態の書き換えや再初期化で履歴を消さない。
