// Compiles proto/setu/v1/control.proto with a pure-Rust protobuf compiler
// (protox), so building does not require a system `protoc`.
fn main() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../proto");
    let file = format!("{root}/setu/v1/control.proto");
    println!("cargo:rerun-if-changed={file}");
    let fds = protox::compile([&file], [root]).expect("compile control.proto");
    prost_build::Config::new()
        .compile_fds(fds)
        .expect("generate Rust for control.proto");
}
