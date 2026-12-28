include!("build_revision.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_revision.rs");
    emit_build_revision();
}
