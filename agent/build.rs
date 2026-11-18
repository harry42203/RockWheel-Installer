//! On Windows the program carries its icon (id 1, also the tray's) and its
//! description, which Task Manager's Startup list and the notification
//! settings show as its name.
fn main() {
    println!("cargo:rerun-if-changed=../app/icons/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = tauri_winres::WindowsResource::new();
        res.set_icon_with_id("../app/icons/icon.ico", "1")
            .set("FileDescription", "RockWheel Last.fm")
            .set("ProductName", "RockWheel")
            .set("InternalName", "rw-lastfm-agent");
        res.compile().expect("the Windows resources");
    }
}
