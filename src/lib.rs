pub mod fencing;
pub mod spec;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
pub mod store;
