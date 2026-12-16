fn main() {
    println!("cargo:rerun-if-changed=clipo.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let _ = embed_resource::compile("clipo.rc", embed_resource::NONE);
}
