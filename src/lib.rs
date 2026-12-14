pub mod fencing;
pub mod protocol;
pub mod spec;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
pub mod store;
pub mod worktree;
