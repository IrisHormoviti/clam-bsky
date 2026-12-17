//! Playing shell sounds, best effort.
//!
//! The shell resolves event ids against the installed XDG sound theme; the
//! applet does the same lookup itself and hands the file to `pw-play`.
//! The theme keeps a PCM `.wav` copy next to each `.oga` for the names that go
//! through `pw-play`, whose libsndfile has no Vorbis decoder on this image; the
//! `.oga` is the fallback. Failure is never fatal — a silent connection is
//! better than a failed one.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// The event played while a connection is being established (§5.6).
pub const SERVICE_LOGIN: &str = "service-login";

/// XDG data directories, `/usr/share` always last. This is also where a theme
/// declared in the configuration directories is looked up.
fn data_dirs() -> Vec<PathBuf> {
	let mut dirs: Vec<PathBuf> = std::env::var("XDG_DATA_DIRS")
		.ok()
		.filter(|value| !value.is_empty())
		.unwrap_or_else(|| "/usr/local/share:/usr/share".to_string())
		.split(':')
		.filter(|dir| !dir.is_empty())
		.map(PathBuf::from)
		.collect();
	if !dirs.iter().any(|dir| dir == Path::new("/usr/share")) {
		dirs.push(PathBuf::from("/usr/share"));
	}
	dirs
}

/// The file backing a sound event in the installed theme.
pub fn sound_file(event: &str) -> Option<PathBuf> {
	find(&data_dirs(), event, |path| path.is_file())
}

/// ClamOS ships the first; the second is the spec's last fallback.
const CLAMOS_THEME: &str = "3ds";
const FALLBACK_THEME: &str = "freedesktop";

/// The themes to try: the one the desktop declares, then the theme ClamOS
/// ships, then the spec's fallback.
fn themes() -> Vec<String> {
	let mut themes: Vec<String> = Vec::new();
	if let Ok(desktop) = std::env::var("XDG_CURRENT_DESKTOP") {
		for desktop in desktop.split(':').filter(|name| !name.is_empty()) {
			if let Some(theme) = declared_theme(desktop) {
				themes.push(theme);
			}
		}
	}
	for theme in [CLAMOS_THEME, FALLBACK_THEME] {
		if !themes.iter().any(|name| name == theme) {
			themes.push(theme.to_string());
		}
	}
	themes
}

/// XDG configuration directories, `/etc/xdg` always last.
fn config_dirs() -> Vec<PathBuf> {
	let value = std::env::var("XDG_CONFIG_DIRS")
		.ok()
		.filter(|value| !value.is_empty())
		.unwrap_or_else(|| "/etc/xdg".to_string());
	let mut dirs: Vec<PathBuf> = value
		.split(':')
		.filter(|dir| !dir.is_empty())
		.map(PathBuf::from)
		.collect();
	if !dirs.iter().any(|dir| dir == Path::new("/etc/xdg")) {
		dirs.push(PathBuf::from("/etc/xdg"));
	}
	dirs
}

/// The theme a desktop environment declares, from its `sounds/theme` file.
fn declared_theme(desktop: &str) -> Option<String> {
	let relative = Path::new(desktop).join("sounds").join("theme");
	for dir in config_dirs() {
		let Ok(text) = std::fs::read_to_string(dir.join(&relative)) else {
			continue;
		};
		let theme = text.trim();
		if !theme.is_empty() && !theme.contains('/') {
			return Some(theme.to_string());
		}
	}
	None
}

fn find(dirs: &[PathBuf], event: &str, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
	for dir in dirs {
		for theme in themes() {
			for extension in ["wav", "oga"] {
				let path = dir
					.join("sounds")
					.join(&theme)
					.join("stereo")
					.join(format!("{event}.{extension}"));
				if exists(&path) {
					return Some(path);
				}
			}
		}
	}
	None
}

/// Play a sound event without waiting for it. Errors are ignored.
pub fn play(event: &str) {
	if let Some(path) = sound_file(event) {
		if let Some(mut child) = spawn(Command::new("pw-play").arg(path)) {
			std::thread::spawn(move || {
				let _ = child.wait();
			});
		}
	}
}

fn spawn(command: &mut Command) -> Option<Child> {
	command
		.stdin(Stdio::null())
		.stdout(Stdio::null())
		.stderr(Stdio::null())
		.spawn()
		.ok()
}

#[cfg(test)]
mod tests {
	use super::find;
	use std::path::{Path, PathBuf};

	fn usr_share() -> Vec<PathBuf> {
		vec![PathBuf::from("/usr/share")]
	}

	#[test]
	fn prefers_the_clamos_theme() {
		assert_eq!(
			find(&usr_share(), "service-login", |_| true),
			Some(PathBuf::from(
				"/usr/share/sounds/3ds/stereo/service-login.wav"
			))
		);
	}

	#[test]
	fn prefers_the_pcm_copy() {
		let pcm = |path: &Path| path.to_string_lossy().ends_with(".wav");
		assert_eq!(
			find(&usr_share(), "service-login", pcm),
			Some(PathBuf::from(
				"/usr/share/sounds/3ds/stereo/service-login.wav"
			))
		);
	}

	#[test]
	fn falls_back_to_the_ogg_copy() {
		let ogg = |path: &Path| path.to_string_lossy().ends_with(".oga");
		assert_eq!(
			find(&usr_share(), "service-login", ogg),
			Some(PathBuf::from(
				"/usr/share/sounds/3ds/stereo/service-login.oga"
			))
		);
	}

	#[test]
	fn falls_back_to_the_freedesktop_theme() {
		let exists = |path: &Path| path.to_string_lossy().contains("/freedesktop/");
		assert_eq!(
			find(&usr_share(), "service-login", exists),
			Some(PathBuf::from(
				"/usr/share/sounds/freedesktop/stereo/service-login.wav"
			))
		);
	}

	#[test]
	fn reports_nothing_when_the_theme_is_absent() {
		assert_eq!(
			find(&[PathBuf::from("/nowhere")], "service-login", |_| false),
			None
		);
	}
}
