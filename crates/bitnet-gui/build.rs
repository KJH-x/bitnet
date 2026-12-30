#[path = "../windows_resources.rs"]
mod windows_resources;

fn main() {
    windows_resources::embed(&[
        ("bitnet-gui", "BitNet Desktop Client"),
        ("panel-preview", "BitNet Panel Preview"),
    ]);
}
