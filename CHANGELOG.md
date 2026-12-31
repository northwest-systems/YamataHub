# Changelog

このプロジェクトの主な変更履歴を記載します。バージョン番号は Semantic Versioning に準拠します。

## [0.4.1] - 2027-01-01

- Clause一覧で状態フィルターとID・タイトル検索を併用できます。検索を解除するとGroupの開閉状態が戻ります。
- Findingsを中央の専用タブに移し、Clause一覧のスクロールから分離しました。
- Group見出し・一覧行・タブの高さを統一し、操作ボタンと丸いヘルプアイコンの間隔を調整しました。

## [0.4.0] - 2027-01-01

- 前提ClauseをIDとタイトルで検索し、選択を保持したまま絞り込めます。候補一覧は最大6件分の高さでスクロールできます。
- Groupの進捗と取り込み先を明示しました。Stage はGroupへの反映、Merge はBaseへの取り込みです。CLIのコマンド名は従来どおりです。
- 状態タグと操作ボタンの形を分け、取り込み済みのGroupを初期表示で折りたたみます。Activeには対象外のGroupを表示しません。

## [0.3.3] - 2026-12-31

### Added

- **`yhub draft apply --adapt` / `--dry-run`**: 先行変更と重ならない退避差分を 3-way 行比較で合成して復元する `--adapt` と、書き込まずに適用予定の差分を確認する `--dry-run`（Web UI の `Preview` / `Adapt`）を追加しました。
- **操作ガイドと無効理由のヘルプ**: ヘッダーの `Help` と各操作横の `?` ヒントから、画面レイアウトをずらさずに反映先（Group / Base）とボタン無効時の理由を確認できるようにしました。
- **UI ラベル・バッジとボタン幅の統一**: 状態バッジ・ペイン見出しを英語表記（ホバーで日本語説明）に統一し、操作ボタンとヒントの幅を標準規格に揃えました。

### Changed

- **Web UI の大幅な軽量化**: 一覧取得（`/api/state?lite=1`）から未選択項目の重い差分・元コード生成を分離してオンデマンド取得（`/api/detail`）に変更し、構文解析と不変 Blob 差分のメモリキャッシュを追加しました。
- **差分表示とスコープ選択の改善**: 未変更行を前後 3 行に絞って折りたたみ展開できるようにし、最大行番号に合わせた桁幅調整と検索可能な複数選択スコープピッカーを追加しました。

## [0.3.2] - 2026-12-28

### Web UI

- Clause と Group の参照をタイトルで表示し、ホバーで ID を確認できるようにしました。
- 操作名を短い英語にそろえ、日本語の説明をホバー時に表示します。Group への所属変更は Attach と Detach、削除は Delete で行います。
- 検証を通過した状態を「検証済」と表示します。

## [0.3.1] - 2026-12-28

### Web UI

- Clause、比較方式、タブ、絞り込み、Group の開閉状態、左右ペインの幅を URL に記録し、再読み込みや別タブで復元できるようにしました。
- ブラウザの「戻る」「進む」で、Clause や表示方法を切り替える前の画面に移動できます。
- 待機中の Clause でも、最新の退避差分を上下比較・左右比較で確認できます。
- 内蔵 JavaScript の文末にセミコロンを明記しました。

## [0.3.0] - 2026-12-27

### Added

- **Group** で複数の Clause をまとめてレビューできます。`yhub hub integrate` で Group 内に変更を蓄積し、`yhub group verify` と `yhub group approve` を経て `yhub group merge` で Base に一度で反映できます。
- **Scope の履歴と差分** を `yhub scope history` と `yhub scope diff` で確認できます。同じ関数を複数の Clause で変更しても各変更を追跡できます。
- **Web UI** に Group ごとの一覧、統合差分、レビューコメント、左右のペインの幅調整を追加しました。
- [PowerShell と Bash の実行例](docs/groups.md) を追加しました。

### 更新時の注意

既存の未所属 Clause も使用できます。Group を保存した管理領域を旧版の CLI や Web サーバーから更新しないでください。

## [0.2.0] - 2026-12-22

### Added
- **`yhub web`**: Tokyo Night（Dark / Light・アクセント切替対応）で統一した単一画面ブラウザワークベンチを追加（`yhub web [start]` でのフォアグラウンド起動（`Ctrl+C` で停止）および `yhub web [start] -d` / `yhub web stop` / `yhub web status` でのバックグラウンド管理、`--port`・`--host`・`--no-open`・`--read-only` 対応、外部ランタイム不要の単一バイナリ内蔵）。Clause / Hub / Hide / Check / Draft / Finding / Base の全操作をブラウザからも実行可能。
- **`yhub hide` / `yhub unhide` のキー管理化**: テストに限らず任意のファイル・フォルダ群をユーザー定義キー（例: `test1`、`internal-docs`）で登録し、`yhub hide <KEY>` / `yhub unhide <KEY>` で作業コピー（`hubs/<ID>/`）への展開・秘匿を切り替えられるように拡張。
- **リリース管理**: タグ（`v*`）連動の 3 OS リリースビルドワークフロー（`.github/workflows/release.yml`）と `CHANGELOG.md` を追加。

### Changed
- 従来のテスト専用サブコマンド `yhub test` を廃止し、より汎用的なキー指定の `yhub hide`（`set` / `list` / `show` / `delete` および `yhub hide <KEY>` / `yhub unhide <KEY>`）へ統合。`hide` 有効中は親フォルダ一括スコープ予約時にも対象パスが作業コピーへ漏れない完全秘匿ルールに統一。

## [0.1.0] - 2026-12-21

### Added
- PR より小さい 10 分レビュー単位（Clause / Hub）で実装を管理する Git 非依存のローカル CLI `yhub`。
- 5 区分の編集スコープ（`doc:` / `comment:` / `fn:` / `test:` / `file:`）および末尾 `/` によるフォルダ配下一括スコープ予約・構文木検証。
- `state.json`・`clauses/*.toml`・`drafts/*.json`・`findings/*.toml`・`hubs/<ID>/`・`trees/`・`objects/` の分離保存構造と `--home` 自動解決、`yhub env` シェル移動統合、`--json` 出力。
- 任意スコープ対象・終了コード判定対応の検査コマンド管理（`yhub check`）、前提依存（`--depends`）、達成条件（`--criteria` / `--criteria-check`）、別件メモ管理と昇格（`yhub finding`）。
