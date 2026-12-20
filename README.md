# YamataHub

既存のプロジェクトに管理ファイルを追加せず、複数の担当者が同じファイルの別の関数を変更できるローカル CLI です。元のフォルダから一度取り込み、以降は Core の保存先だけに書き込みます。内部で Git を起動しません。

- **Core** はプロジェクトごとに Base、各 Hub、検査設定を管理します。保存先は `--home` で指定します。
- **Base** は受け入れ済みのファイル一式です。同じ内容は一度だけ保存します。
- **Hub** は人や AI が編集できる独立したコピーです。通常のエディタで使えます。
- **Scope** は Base に取り込める範囲です。例えば `app.py#a` は関数 a の本体だけを指します。ここではこの変更区分を Hunk と呼びます。

## まず試す

新しい安定版 Rust、C コンパイラ、例と結合試験には Python 3 の `python` コマンドを使います。次は Unix 系端末の例です。保存先の親フォルダは事前に用意してください。

```sh
cargo build --locked
root=$(mktemp -d)
mkdir "$root/source"
printf 'def a():\n    return 1\n\ndef b():\n    return a() * 2\n' > "$root/source/app.py"
printf 'from app import a\nassert a() > 0\nprint("YAMATA_PASS")\n' > "$root/source/test_a.py"
printf 'from app import b\nassert b() == 2\nprint("YAMATA_PASS")\n' > "$root/source/test_b.py"

# この例の Core を使ってコマンドを実行します。
yamata_demo() { ./target/debug/yamata --home "$root/app" "$@"; }
yamata_demo init "$root/source"
yamata_demo list app.py
yamata_demo check 'app.py#a' test_a.py -- python -B test_a.py
yamata_demo check 'app.py#b' test_b.py -- python -B test_b.py
yamata_demo open first 'app.py#a'
yamata_demo open second 'app.py#b'
yamata_demo context first
```

open が表示した first の作業場所で a を `return 2` に変えてください。次の verify では a が合格しても b が失敗します。テストを書き換えて通すことはできません。a を `return 2 - 1` に直すと両方通ります。

```sh
yamata_demo diff first
yamata_demo verify first
# 表示された差分を確認し、承認する場合のみ末尾の値を指定
yamata_demo merge first --accept 検証後の識別子
yamata_demo status
# second の編集を止めてから実行
yamata_demo sync second
yamata_demo export
```

export は Core の保存先に現在の Base を出力します。元への反映や公開は人が行います。上の例では second が開いたままなので、同期前に勝手にファイルを上書きしません。

## 取り込みから除外するファイル

Core の保存先（`--home`）にある `config.toml` の `ignore` を編集します。初回の取り込みから指定するには、保存先にこのファイルだけを置いてから `init` を実行します。ファイルがなければ [初期設定](config.toml) が作成されます。

```toml
ignore = [".git", ".env", ".env.*", "*.key", "*.pem", "build/", "*.log", "!keep.log"]
```

パターンはプロジェクトのルートを基準に、英字の大文字と小文字を区別せず、`.gitignore` 形式で判定します。上の例では `build/` とログファイルを除外し、除外ディレクトリの外にある `keep.log` は残します。指定した一覧がすべての除外ルールです。`ignore = []` にすると秘密情報や Git の管理ファイルも取り込み対象になります。

初期化後の変更は次のコマンドから有効です。**Base にあるファイルは引き続き管理し、変更も削除も検出します。** 元フォルダは再走査しません。新規ファイルの予約後にそのパスを除外した場合は、除外を解除するか、`cancel` で下書きを退避してください。ルールの変更後はマージ前に再検証が必要です。

## 変更の管理

- Rust、Python、JavaScript の通常のトップレベル関数を構文解析します。list に出ないメソッド、重複名、解析エラーなどは関数指定の対象外です。ファイル単位ならパスだけを指定します。ファイルの予約と同ファイル内の関数予約は両立しません。
- open は複数の対象をまとめて予約できます。未登録ファイルの追加にはそのパスを予約します。範囲外の変更は全体を拒否します。必要なら本人が `extend NAME path#function` で追加許可し、それ以外はエディタで戻してください。予約済みの別関数やテストには拡張できません。
- 関数の位置は毎回調べ直します。開始時の内容に許可された本体を置き直して編集結果とバイト単位で比較し、別の関数・引数・import・空白の変更も検出します。最新の Base に同じ変更を載せ、検査した内容だけを取り込みます。
- 編集停止後に `pause NAME` で変更を保存し、作業場所を回収します。予約は維持されます。休止中の Hub はマージ時に自動同期します。`resume NAME` で再展開します。開いている Hub は次の検証・休止時に最新の Base を使います。作業ファイルにも反映するには編集を止めて `sync NAME` を実行します。
- `cancel NAME` は下書きを saved-... に退避し予約を解除します。`gc` はどの Base・Hub・検査からも参照されない保存データを削除します。マージ時にも回収します。全履歴の保存や元フォルダの継続的な監視は行いません。

## 未編集の関数も検査する

関数単位の作業では、同じファイルの list に出る全関数に検査を登録します。ファイル単位の作業にはファイル全体の検査を登録します。**毎回、他のファイルも含めた全登録テストを実行**します。未登録の別ファイルの動作までは自動で確認できないため、呼び出し元や統合テストも登録してください。

- `check TARGET TEST -- COMMAND ... TEST` は Base 内の既存テストを保護します。テストのパスをコマンドに独立した引数として渡します。登録は追記のみです。
- `check 'app.py#a' extra.py --from /path/to/extra.py -- python -B extra.py` は外部で書いた追加テストをアプリ内に固定し、検証用コピーだけに配置します。既存ファイルの置き換えはできません。
- 信頼する検査プログラムは、実際に1件以上実行して成功したときだけ標準出力に独立した行で `YAMATA_PASS` を出し、終了コード0を返してください。既存テストを変更できない場合は実行件数と結果を確認するラッパーを使います。出力の自己申告だけでテスト品質や実行件数を証明できるわけではありません。
- 検査ごとに独立した一時コピーを作って回収します。検査中の対象ファイルの変更、検査後の変更、他のマージ、テスト追加、範囲変更があれば再検証が必要です。

## 動作条件と限界

ローカルの信頼できるコードとテスト用です。コマンドは実行ユーザーの権限で動きます。作業コピーの分離は OS のサンドボックスではありません。外部通信や元フォルダへの直接アクセスは防げません。AI に管理権限や秘密情報を渡さないでください。context は必要な本体の抽出を補助する機能で、読み取り制限ではありません。

リンクは扱いません。**pause・sync・merge は編集プロセスを停止してから実行**してください。作業場所とその中の除外ファイルは回収されます。必要な未管理データを置かないでください。依存関係は検査用コマンド側で用意します。

管理情報は state.json を一時ファイルから置換し、内容は objects に保持します。並行更新には OS のファイルロックを使います。電源断耐性は未保証です。PR #1 の旧仕様読み込みライブラリは互換性のために残し、新 CLI からは使いません。
