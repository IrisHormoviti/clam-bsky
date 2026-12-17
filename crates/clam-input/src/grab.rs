//! The pad handover marker.
//!
//! Every UI process reads the same device, so the one that should act on it
//! raises a marker file and refreshes it while it holds the pad. Everyone else
//! drops pad events while a fresh marker exists. A marker that stops being
//! refreshed means its owner is gone.
//!
//! Only the process that created the marker removes it: an existing marker
//! belongs to someone else and two owners of one file would each remove the
//! other's.

use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How often a holder refreshes the marker.
pub const REFRESH: Duration = Duration::from_secs(5);

/// How long a marker still means something. Three refreshes plus slack, the
/// same window the shell has always used.
pub const MAX_AGE: Duration = Duration::from_secs(15);

const PATH_ENV: &str = "HISHELL_SESSION_INPUT_GRAB";
const PATH_DEFAULT: &str = "/tmp/clam-session/input-grab";

/// Where the marker lives. The session exports the path; the fallback is the
/// one the shell, the keyboard and the dialogs have always shared.
pub fn marker_path() -> PathBuf {
	std::env::var_os(PATH_ENV)
		.filter(|value| !value.is_empty())
		.map(PathBuf::from)
		.unwrap_or_else(|| PathBuf::from(PATH_DEFAULT))
}

/// Whether someone else holds the pad right now.
pub fn fresh(path: &Path) -> bool {
	let Ok(metadata) = std::fs::metadata(path) else {
		return false;
	};
	metadata
		.modified()
		.map(|when| when.elapsed().unwrap_or_default() < MAX_AGE)
		.unwrap_or(false)
}

/// An owned pad handover.
pub struct Grab {
	path: PathBuf,
	file: std::fs::File,
	refreshed: Instant,
}

impl Grab {
	/// Take the pad for `owner`, unless a fresh marker says someone else has
	/// it. The caller drops the value to give the pad back.
	pub fn take(owner: &str) -> Option<Self> {
		let path = marker_path();
		if fresh(&path) {
			return None;
		}
		if let Some(parent) = path.parent() {
			let _ = std::fs::create_dir_all(parent);
		}
		let file = std::fs::File::create(&path).ok()?;
		let mut grab = Self {
			path,
			file,
			refreshed: Instant::now(),
		};
		grab.write(owner);
		Some(grab)
	}

	/// Refresh the marker if it is due. Call it from the owner's loop.
	pub fn refresh(&mut self, owner: &str) {
		if self.refreshed.elapsed() < REFRESH {
			return;
		}
		self.refreshed = Instant::now();
		self.write(owner);
	}

	fn write(&mut self, owner: &str) {
		let stamp = SystemTime::now()
			.duration_since(UNIX_EPOCH)
			.map(|since| since.as_secs())
			.unwrap_or(0);
		let _ = self.file.seek(SeekFrom::Start(0));
		let _ = self.file.write_all(format!("{owner} {stamp}\n").as_bytes());
		let _ = self.file.flush();
	}
}

impl Drop for Grab {
	fn drop(&mut self) {
		let _ = std::fs::remove_file(&self.path);
	}
}
