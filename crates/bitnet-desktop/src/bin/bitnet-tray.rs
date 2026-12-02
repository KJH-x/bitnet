#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    bitnet_desktop::tray::run_resident();
}
