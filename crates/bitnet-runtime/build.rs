#[path = "../windows_resources.rs"]
mod windows_resources;

fn main() {
    windows_resources::embed(&[
        ("bitnet-engine", "BitNet background service"),
        ("bitnet-maint", "BitNet maintenance utility"),
    ]);
}
