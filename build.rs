// On Windows, embed a manifest that asks for administrator rights.
// Changing the system clock (SetSystemTime) requires SeSystemtimePrivilege,
// which only elevated processes hold, so Windows will show a UAC prompt at launch.
use embed_manifest::manifest::ExecutionLevel;
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_manifest(new_manifest("GpsTimeSync").requested_execution_level(ExecutionLevel::RequireAdministrator))
            .expect("unable to embed Windows manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
