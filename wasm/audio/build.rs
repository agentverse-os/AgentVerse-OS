// The module's stack: Rust gives a wasm module 1 MB by default, this one needs a few KB (its state is static). Every
// recording brings up an instance, so a phone keeps the megabyte. Only for the browser's target: the build machine's
// own linker does not take the flag.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") {
        println!("cargo:rustc-link-arg-cdylib=-zstack-size=65536");
    }
}
