// Legacy binary name kept as its own target (its own file, so Cargo no
// longer warns that src/main.rs backs multiple build targets). The
// LaunchAgent plist historically points at this exact binary path.
fn main() {
    grok_connect_bot::main_entry();
}
