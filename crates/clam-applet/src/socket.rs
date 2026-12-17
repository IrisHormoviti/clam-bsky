//! Where the shell and its applets meet.
//!
//! No daemon owns these paths: the shell creates the socket and writes its pid
//! while it runs, and the applet removes the session marker when it is done.

use std::path::PathBuf;

pub fn runtime_dir() -> PathBuf {
	std::env::var_os("XDG_RUNTIME_DIR")
		.filter(|value| !value.is_empty())
		.map(PathBuf::from)
		.unwrap_or_else(fallback_dir)
}

/// The session's runtime directory even when this client was started outside
/// the shell's environment: the dialog socket is exported with it, and the
/// shell's sockets live in the same directory.
fn fallback_dir() -> PathBuf {
	std::env::var_os("CLAM_DIALOG_SOCKET")
		.filter(|value| !value.is_empty())
		.map(PathBuf::from)
		.and_then(|path| path.parent().map(|dir| dir.to_path_buf()))
		.filter(|dir| dir.is_dir())
		.unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn socket_path() -> PathBuf {
	std::env::var_os("CLAM_APPLET_SOCKET")
		.filter(|value| !value.is_empty())
		.map(PathBuf::from)
		.unwrap_or_else(|| runtime_dir().join("clam-applet.sock"))
}

pub fn pid_path() -> PathBuf {
	std::env::var_os("CLAM_APPLET_PID")
		.filter(|value| !value.is_empty())
		.map(PathBuf::from)
		.unwrap_or_else(|| runtime_dir().join("clam-applet.pid"))
}
