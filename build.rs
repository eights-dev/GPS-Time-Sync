// Windows only:
// * embed a manifest that asks for administrator rights. Changing the system clock
//   (SetSystemTime) requires SeSystemtimePrivilege, which only elevated processes hold,
//   so Windows shows a UAC prompt at launch;
// * embed the app icon (assets/icon.ico, resource ID 1) and version info, so the .exe has
//   its icon in Explorer, the taskbar, Alt-Tab, Task Manager and pinned shortcuts.
use embed_manifest::manifest::ExecutionLevel;
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }

    embed_manifest(new_manifest("GpsTimeSync").requested_execution_level(ExecutionLevel::RequireAdministrator))
        .expect("unable to embed Windows manifest");

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico")
        .set("FileDescription", "GPS Time Sync")
        .set("ProductName", "GPS Time Sync")
        .set("OriginalFilename", "gps-time-sync.exe");
    // The icon is cosmetic: if the Windows resource compiler (rc.exe from the Windows SDK,
    // or windres for the GNU toolchain) isn't available, build anyway and say why.
    if let Err(e) = res.compile() {
        println!("cargo:warning=App icon not embedded in the .exe (resource compiler unavailable: {e})");
    }
}
