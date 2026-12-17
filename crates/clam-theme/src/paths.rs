//! XDG-ish path discovery with no external crates.

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Paths {
	pub config: PathBuf,
	pub data: PathBuf,
}

impl Paths {
	pub fn discover() -> Paths {
		let home = env_path("HOME").unwrap_or_else(|| PathBuf::from("/home/root"));
		let config = env_path("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
		let data = env_path("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
		Paths { config, data }
	}

	/// `~/.local/share/themes`, where the user's own themes live. A bundle here
	/// shadows a system theme of the same id.
	pub fn themes(&self) -> PathBuf {
		self.data.join("themes")
	}

	/// The user's copy of a theme, whether or not it exists.
	pub fn theme(&self, id: &str) -> PathBuf {
		self.themes().join(id)
	}

	/// The themes the image ships, at the XDG data location. They are read-only:
	/// nothing is ever written here, so a user bundle shadows rather than edits
	/// one.
	pub fn system_themes(&self) -> PathBuf {
		env_path("CLAM_THEME_SYSTEM_DIR").unwrap_or_else(|| PathBuf::from("/usr/share/themes"))
	}

	/// Where a theme id resolves to: the user's bundle first, then the system's.
	pub fn resolve(&self, id: &str) -> Option<PathBuf> {
		let user = self.theme(id);
		if user.is_dir() {
			return Some(user);
		}
		let system = self.system_themes().join(id);
		system.is_dir().then_some(system)
	}

	pub fn theme_ini(&self) -> PathBuf {
		self.config.join("clam/theme.ini")
	}

	pub fn kdeglobals(&self) -> PathBuf {
		self.config.join("kdeglobals")
	}

	pub fn color_schemes(&self) -> PathBuf {
		self.data.join("color-schemes")
	}

	pub fn icons(&self) -> PathBuf {
		self.data.join("icons")
	}
}

fn env_path(name: &str) -> Option<PathBuf> {
	std::env::var_os(name)
		.filter(|v| !v.is_empty())
		.map(PathBuf::from)
}
