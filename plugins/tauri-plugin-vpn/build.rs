// The VPN plugin is driven from Rust (no JS commands), so it exposes no commands.
const COMMANDS: &[&str] = &[];

fn main() {
    tauri_plugin::Builder::new(COMMANDS).android_path("android").build();
}
