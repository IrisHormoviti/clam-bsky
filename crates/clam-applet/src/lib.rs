//! The applet protocol and its blocking client.
//!
//! An applet is a separate process whose user interface the shell draws. The
//! applet declares surfaces over a Unix socket and drives them by setting
//! properties and invoking callbacks; the shell compiles the applet's `.slint`
//! with the interpreter and answers with the callbacks the user triggers. This
//! crate is the shared half: the shell uses the server types, each applet the
//! blocking client, exactly as `clam-dialog` is shared between the shell and
//! the applets.

pub mod actions;
pub mod client;
pub mod keyboard;
pub mod launch;
pub mod protocol;
pub mod socket;

pub use client::{AppletError, AppletSession};
pub use launch::{AppInfo, app_info, entry_path};
pub use protocol::{ClientMessage, EmbedSlot, Placement, ServerEvent, SurfaceRequest, VERSION};
pub use socket::{pid_path as applet_pid_path, socket_path};

use std::path::PathBuf;

/// The installed `.slint` file of an applet package.
///
/// A package lives under `clam/applets/<package>` in the data directories
/// (`/usr/share/clam/applets/…` on the device), so an applet resolves its own
/// UI without a compiled-in path.
pub fn ui_path(package: &str, file: &str) -> Option<PathBuf> {
	package_path(package, file)
}

/// A file in an applet's installed package: its `.slint`, its icons, anything
/// the program ships alongside its UI.
pub fn package_path(package: &str, file: &str) -> Option<PathBuf> {
	// A self-contained home bundle keeps its package next to its program, so
	// the bundle works wherever the user puts it.
	if let Ok(executable) = std::env::current_exe()
		&& let Some(dir) = executable.parent()
	{
		let path = dir.join(file);
		if path.is_file() {
			return Some(path);
		}
	}
	// `XDG_DATA_HOME` comes next, so an applet installed by the user shadows a
	// system package of the same id.
	let mut dirs: Vec<PathBuf> = Vec::new();
	match std::env::var_os("XDG_DATA_HOME") {
		Some(dir) if !dir.is_empty() => dirs.push(PathBuf::from(dir)),
		_ => {
			if let Some(home) = std::env::var_os("HOME") {
				dirs.push(PathBuf::from(home).join(".local/share"));
			}
		}
	}
	let data_dirs = std::env::var("XDG_DATA_DIRS")
		.unwrap_or_else(|_| String::from("/usr/local/share:/usr/share"));
	dirs.extend(
		data_dirs
			.split(':')
			.filter(|dir| !dir.is_empty())
			.map(PathBuf::from),
	);
	dirs.into_iter()
		.map(|dir| dir.join("clam/applets").join(package).join(file))
		.find(|path| path.is_file())
}
