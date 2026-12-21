/// yhub のサブコマンドを実行し、失敗時にエラーを報告する。
fn main() -> anyhow::Result<()> {
    yamatahub::hub::run()
}
