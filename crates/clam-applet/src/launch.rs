//! The applet's own entry and the menu it shows without a target.
//!
//! An applet launched from a file has something to draw. Launched from the
//! applications folder it has no target, so it presents this menu instead: the
//! shell's system dialog, built from the applet's own `.directory`. The entry is
//! the only source of the name, icon, version and author, so a package
//! installed by hand describes its About card without a rebuild.

use std::path::PathBuf;

use clam_dialog::{DialogAnswer, DialogError, DialogOption, DialogRequest, DialogSession};

/// The parts of an applet's entry the menu shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppInfo {
	pub name: String,
	pub icon: Option<String>,
	pub version: Option<String>,
	pub author: Option<String>,
}

impl AppInfo {
	/// The About card's body, with only the fields the entry carries.
	fn about(&self) -> String {
		match (&self.version, &self.author) {
			(Some(version), Some(author)) => format!("Version {version}\nby {author}"),
			(Some(version), None) => format!("Version {version}"),
			(None, Some(author)) => format!("by {author}"),
			(None, None) => String::new(),
		}
	}
}

/// An applet entry's path: `applications/<id>/.directory` (a bundle folder,
/// whose own entry is the applet), `applications/<id>.directory` or
/// `applications/<id>.desktop`, in the XDG data directories with the user's own
/// first.
///
/// The id is the entry's file or folder name, which is not the UI package name:
/// an applet called `clam-text-editor` ships its package as `text-editor`. So the
/// running program's own name is tried after the package, and the entry names
/// itself.
pub fn entry_path(package: &str) -> Option<PathBuf> {
	let program = program_name().filter(|program| program != package);
	let names: Vec<&str> = std::iter::once(package).chain(program.as_deref()).collect();
	data_dirs().into_iter().find_map(|dir| {
		let applications = dir.join("applications");
		names.iter().find_map(|name| {
			[
				format!("{name}/.directory"),
				format!("{name}.directory"),
				format!("{name}.desktop"),
			]
			.into_iter()
			.map(|file| applications.join(file))
			.find(|path| path.is_file())
		})
	})
}

fn program_name() -> Option<String> {
	std::env::current_exe()
		.ok()?
		.file_stem()
		.map(|stem| stem.to_string_lossy().into_owned())
		.filter(|stem| !stem.is_empty())
}

/// What the applet's entry says about it. A missing entry or `[App]` section
/// omits a value rather than inventing one; the name falls back to the package.
pub fn app_info(package: &str) -> Option<AppInfo> {
	let sections = clam_ini::read(&entry_path(package)?).ok()?;
	let field = |section: &str, key: &str| {
		sections
			.get(section)
			.and_then(|values| values.get(key))
			.map(|value| value.trim().to_string())
			.filter(|value| !value.is_empty())
	};
	Some(AppInfo {
		name: field("Desktop Entry", "Name").unwrap_or_else(|| package.to_string()),
		icon: field("Desktop Entry", "Icon"),
		version: field("App", "Version"),
		author: field("App", "Author"),
	})
}

/// Show the applet's menu until the user closes it.
///
/// The menu is the system dialog over the dialog socket, so the shell draws the
/// card, keys and sounds like any other dialog and the applet only supplies
/// data. Today it carries `About`, the applet's own settings come here next.
pub fn menu(package: &str) -> Result<(), DialogError> {
	let info = app_info(package);
	let name = info
		.as_ref()
		.map(|info| info.name.clone())
		.unwrap_or_else(|| package.to_string());
	let icon = info.as_ref().and_then(|info| info.icon.clone());
	let mut session = DialogSession::connect()?;

	loop {
		let mut list = DialogRequest::list(
			"",
			vec![DialogOption {
				id: String::from("about"),
				label: String::from("About"),
			}],
		)
		.with_title(name.clone());
		if let Some(icon) = &icon {
			list = list.with_icon(icon.clone());
		}
		match session.ask(&list) {
			Ok(answer) if answer == "about" => {}
			Ok(_) => continue,
			Err(DialogError::Cancelled | DialogError::Closed) => return Ok(()),
			Err(error) => return Err(error),
		}

		let mut about =
			DialogRequest::message(info.as_ref().map(AppInfo::about).unwrap_or_default())
				.with_title(name.clone());
		if let Some(icon) = &icon {
			about = about.with_icon(icon.clone());
		}
		about.answers.push(DialogAnswer::new("ok", "OK"));
		match session.ask(&about) {
			Ok(_) => {}
			Err(DialogError::Cancelled | DialogError::Closed) => return Ok(()),
			Err(error) => return Err(error),
		}
	}
}

fn data_dirs() -> Vec<PathBuf> {
	let mut dirs = Vec::new();
	if let Some(dir) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
		dirs.push(PathBuf::from(dir));
	} else if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
		dirs.push(PathBuf::from(home).join(".local/share"));
	}
	let system = std::env::var("XDG_DATA_DIRS")
		.unwrap_or_else(|_| String::from("/usr/local/share:/usr/share"));
	dirs.extend(
		system
			.split(':')
			.filter(|dir| !dir.is_empty())
			.map(PathBuf::from),
	);
	dirs
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::Mutex;

	/// The data directories live in the environment, so these tests take turns.
	static ENV: Mutex<()> = Mutex::new(());

	fn tree(name: &str) -> PathBuf {
		let root =
			std::env::temp_dir().join(format!("clam-applet-launch-{name}-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&root);
		std::fs::create_dir_all(root.join("applications")).unwrap();
		root
	}

	#[test]
	fn the_entry_supplies_the_about_data() {
		let _env = ENV.lock().unwrap();
		let root = tree("info");
		// A unique package keeps the system directories from supplying a match.
		let package = format!("clam-test-applet-{}", std::process::id());
		std::fs::write(
			root.join(format!("applications/{package}.directory")),
			"[Desktop Entry]\nType=Application\nName=Text editor\n\
			 Icon=text-x-generic\n\n[App]\nVersion=0.1.0\nAuthor=Iris Hormoviti\n",
		)
		.unwrap();
		// SAFETY: the test mutex makes this the only writer in the crate.
		unsafe {
			std::env::set_var("XDG_DATA_HOME", &root);
			std::env::set_var("XDG_DATA_DIRS", root.join("missing"));
		}

		let info = app_info(&package).expect("the entry");
		assert_eq!(info.name, "Text editor");
		assert_eq!(info.icon.as_deref(), Some("text-x-generic"));
		assert_eq!(info.version.as_deref(), Some("0.1.0"));
		assert_eq!(info.author.as_deref(), Some("Iris Hormoviti"));
		assert_eq!(info.about(), "Version 0.1.0\nby Iris Hormoviti");

		unsafe {
			std::env::remove_var("XDG_DATA_HOME");
			std::env::remove_var("XDG_DATA_DIRS");
		}
		std::fs::remove_dir_all(root).ok();
	}

	#[test]
	fn a_bundle_folder_entry_is_found() {
		let _env = ENV.lock().unwrap();
		let root = tree("bundle");
		let package = format!("clam-test-bundle-{}", std::process::id());
		std::fs::create_dir_all(root.join("applications").join(&package)).unwrap();
		std::fs::write(
			root.join(format!("applications/{package}/.directory")),
			"[Desktop Entry]\nType=Application\nName=Bundle app\n",
		)
		.unwrap();
		unsafe {
			std::env::set_var("XDG_DATA_HOME", &root);
			std::env::set_var("XDG_DATA_DIRS", root.join("missing"));
		}

		let path = entry_path(&package).expect("the bundle entry");
		assert_eq!(
			path,
			root.join(format!("applications/{package}/.directory"))
		);
		assert_eq!(app_info(&package).unwrap().name, "Bundle app");

		unsafe {
			std::env::remove_var("XDG_DATA_HOME");
			std::env::remove_var("XDG_DATA_DIRS");
		}
		std::fs::remove_dir_all(root).ok();
	}

	#[test]
	fn the_running_program_names_the_entry() {
		let _env = ENV.lock().unwrap();
		let root = tree("program");
		let program = program_name().expect("a program name");
		std::fs::write(
			root.join(format!("applications/{program}.directory")),
			"[Desktop Entry]\nType=Application\nName=From the program\n",
		)
		.unwrap();
		unsafe {
			std::env::set_var("XDG_DATA_HOME", &root);
			std::env::set_var("XDG_DATA_DIRS", root.join("missing"));
		}

		let info = app_info("another-package").expect("the entry");
		assert_eq!(info.name, "From the program");

		unsafe {
			std::env::remove_var("XDG_DATA_HOME");
			std::env::remove_var("XDG_DATA_DIRS");
		}
		std::fs::remove_dir_all(root).ok();
	}

	#[test]
	fn a_plain_desktop_entry_works_too() {
		let _env = ENV.lock().unwrap();
		let root = tree("desktop");
		let package = format!("clam-test-viewer-{}", std::process::id());
		std::fs::write(
			root.join(format!("applications/{package}.desktop")),
			"[Desktop Entry]\nType=Application\nName=Image viewer\n",
		)
		.unwrap();
		unsafe {
			std::env::set_var("XDG_DATA_HOME", &root);
			std::env::set_var("XDG_DATA_DIRS", root.join("missing"));
		}

		let info = app_info(&package).expect("the entry");
		assert_eq!(info.name, "Image viewer");
		assert_eq!(info.version, None);
		assert_eq!(info.author, None);
		assert_eq!(info.about(), "");

		unsafe {
			std::env::remove_var("XDG_DATA_HOME");
			std::env::remove_var("XDG_DATA_DIRS");
		}
		std::fs::remove_dir_all(root).ok();
	}
}
