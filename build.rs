//! Compile the Bluesky applet's two surfaces into the binary.

use std::path::Path;

fn main() {
	let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
	let config = slint_build::CompilerConfiguration::new().with_include_paths(vec![
		manifest.join("ui/common/ui"),
		manifest.join("ui/common/hishell-toolkit/ui"),
	]);
	slint_build::compile_with_config(manifest.join("bluesky.slint"), config)
		.expect("compile bluesky.slint");
}
