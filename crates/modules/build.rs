//! Link the system sqlite3 for the launcher's launch-frequency database.
//!
//! The launcher keeps how often each app was launched so the most-used ones
//! float to the top. That is one small table, so instead of pulling a Rust
//! sqlite crate (and its bundled C build) the module calls the system library
//! directly through `extern "C"`. It is the same approach the standalone
//! launcher used, and `libsqlite3.so` ships with every Arch install.

fn main() {
    println!("cargo:rustc-link-lib=sqlite3");
}
