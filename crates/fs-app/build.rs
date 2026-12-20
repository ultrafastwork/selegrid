//! Gives the program its icon (number 1, which NSH's windows use), name and
//! version, as Explorer and the taskbar show them.

fn main() {
    println!("cargo:rerun-if-changed=../../installer/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon_with_id("../../installer/icon.ico", "1")
        .set("ProductName", "FastSpreadsheet")
        .set("FileDescription", "FastSpreadsheet");
    if let Err(err) = resource.compile() {
        // The program works without them.
        println!("cargo:warning=no icon in the program: {err}");
    }
}
