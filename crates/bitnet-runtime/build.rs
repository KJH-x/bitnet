#[path = "../windows_resources.rs"]
mod windows_resources;

fn main() {
    windows_resources::embed(&[
        ("bitnet-engine", "BitNet Background Service"),
        ("bitnet-maint", "BitNet Maintenance Utility"),
    ]);
}
