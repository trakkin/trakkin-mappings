use std::env;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=migrations");
    // Debug builds read the frontend from disk while running.
    let embeds_frontend =
        cfg!(feature = "bundled") && env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_none();
    if embeds_frontend {
        println!("cargo:rerun-if-changed=../../frontend/build");
    }
}
