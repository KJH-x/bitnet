#[path = "../windows_resources.rs"]
mod windows_resources;

fn main() {
    windows_resources::embed(&[("bitnet-cli", "BitNet command line")]);
}
