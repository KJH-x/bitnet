#[path = "../windows_resources.rs"]
mod windows_resources;

fn main() {
    windows_resources::embed(&[("bitnet-tui", "BitNet terminal client")]);
}
