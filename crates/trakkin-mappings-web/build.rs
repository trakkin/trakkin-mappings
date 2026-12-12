fn main() {
    if cfg!(feature = "bundled") {
        println!("cargo:rerun-if-changed=../../frontend/build");
    }
}
