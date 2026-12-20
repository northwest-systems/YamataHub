// YamataHub の CLI を起動し、実行結果を返す。
fn main() -> anyhow::Result<()> {
    yamatahub::hub::run()
}
