fn main() {
    println!("cargo:rerun-if-changed=rw-helper.rc");
    println!("cargo:rerun-if-changed=rw-helper.manifest");
    // Windows starts the helper only with an administrator's consent (UAC),
    // however it is launched
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("rw-helper.rc", embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
}
