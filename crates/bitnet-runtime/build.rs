#[path = "../windows_resources.rs"]
mod windows_resources;

fn main() {
    windows_resources::embed(&[
        ("bitengine", "BitNet background service"),
        ("bitmaint", "BitNet maintenance utility"),
    ]);
}
