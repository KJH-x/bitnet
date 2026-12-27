#[path = "../windows_resources.rs"]
mod windows_resources;

fn main() {
    windows_resources::embed(&[
        ("bitnet-gui", "BitNet desktop client"),
        ("panel-preview", "BitNet panel preview"),
    ]);
}
