pub mod spec;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

mod files;
mod scope;
pub mod hub;
