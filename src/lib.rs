pub mod spec;

/// ビルド時のパッケージバージョンを返す。
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

mod files;
pub mod hub;
mod scope;

pub use hub::web;
