//! Theme manifest loading and data-only validation.
//!
//! A theme is a directory whose `.directory` is the manifest.  It may contain
//! colours, metrics, fonts, assets, and an optional KDE colour scheme.
//!
//! A theme should not contain code, executables, or control entries, but the
//! tree scan reports those as warnings rather than refusing the theme: nothing
//! in a theme is ever executed, and a stray file (a note, a preview, a file
//! copied off a card that carries the executable bit) must not stop the theme
//! from being applied.  What is fatal is the manifest itself and any asset it
//! references whose path is absolute, contains `..`, or escapes the theme
//! directory.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::paths::Paths;
use clam_ini::{self as ini, Sections};

pub const DEFAULT_ACCENT: &str = "138,111,240";

/// The font roles a theme's `[Fonts]` section may set, smallest first. Every
/// size the UI draws names one of these, so a theme controls the whole type
/// ladder from one place.
pub const FONT_ROLES: &[&str] = &[
	"Micro", "Caption", "Small", "Body", "Large", "Title", "Heading", "Banner",
];

#[derive(Default, Debug)]
pub struct Report {
	pub errors: Vec<String>,
	pub warnings: Vec<String>,
}

impl Report {
	pub fn error(&mut self, message: impl Into<String>) {
		self.errors.push(message.into());
	}

	pub fn warn(&mut self, message: impl Into<String>) {
		self.warnings.push(message.into());
	}

	pub fn ok(&self) -> bool {
		self.errors.is_empty()
	}
}

impl fmt::Display for Report {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		for error in &self.errors {
			writeln!(f, "error: {error}")?;
		}
		for warning in &self.warnings {
			writeln!(f, "warning: {warning}")?;
		}
		Ok(())
	}
}

#[derive(Clone, Debug)]
pub struct Theme {
	pub id: String,
	pub dir: PathBuf,
	pub name: String,
	pub comment: String,
	pub icon: Option<String>,
	pub sections: Sections,
}

#[allow(dead_code)]
impl Theme {
	pub fn get(&self, section: &str, key: &str) -> Option<&str> {
		ini::get(&self.sections, section, key)
	}

	pub fn color(&self, key: &str) -> Option<&str> {
		self.get("Colors", key)
	}

	pub fn metric(&self, key: &str) -> Option<f64> {
		self.get("Metrics", key).and_then(|v| v.trim().parse().ok())
	}

	/// A type-size role from `[Fonts]`, in design pixels.
	pub fn font(&self, key: &str) -> Option<f64> {
		self.get("Fonts", key)
			.and_then(|v| v.trim().parse().ok())
			.filter(|size: &f64| size.is_finite() && *size > 0.0)
	}

	pub fn asset(&self, key: &str) -> Option<&str> {
		self.get("Assets", key).filter(|v| !v.trim().is_empty())
	}

	pub fn font_file(&self) -> Option<&str> {
		self.get("Fonts", "File").filter(|v| !v.trim().is_empty())
	}

	pub fn kde_scheme(&self) -> Option<&str> {
		self.get("Clam Theme", "KdeColorScheme")
			.filter(|v| !v.trim().is_empty())
	}

	pub fn icon_theme(&self) -> Option<&str> {
		self.get("Icons", "Theme").filter(|v| !v.trim().is_empty())
	}

	pub fn icon_path(&self) -> Option<&str> {
		self.get("Icons", "Path").filter(|v| !v.trim().is_empty())
	}

	pub fn variant(&self) -> &str {
		self.get("Clam Theme", "Variant").unwrap_or("light")
	}

	pub fn schema(&self) -> Option<&str> {
		self.get("Clam Theme", "Schema")
	}
}

#[derive(Clone, Debug)]
pub struct ThemeEntry {
	pub id: String,
	pub name: String,
	pub comment: String,
	pub icon: Option<String>,
	pub dir: PathBuf,
	pub valid: bool,
}

/// Load a theme directory and validate it.  Returns the theme even when it has
/// errors so callers can report the individual problems.
pub fn load(dir: &Path, id: &str) -> Result<(Theme, Report), String> {
	let mut report = Report::default();
	let manifest = dir.join(".directory");
	let text = fs::read_to_string(&manifest)
		.map_err(|e| format!("{}: cannot read .directory: {e}", dir.display()))?;
	let sections = ini::parse(&text);

	let entry = sections.get("Desktop Entry");
	if entry.is_none() {
		report.warn("[Desktop Entry] is missing; title and icon fall back to the folder name");
	}

	if let Some(kind) = entry.and_then(|e| e.get("Type"))
		&& !kind.eq_ignore_ascii_case("Directory")
	{
		report.error(format!(
			"[Desktop Entry] Type={kind} is not Directory; a theme is data, not a control or app"
		));
	}
	for forbidden in ["Exec", "TryExec", "RadioValue", "Path", "URL"] {
		if entry.is_some_and(|e| e.contains_key(forbidden)) {
			report.error(format!(
				"[Desktop Entry] {forbidden} is not allowed in a theme manifest"
			));
		}
	}

	let name = entry
		.and_then(|e| e.get("Name"))
		.map(|s| s.trim().to_string())
		.filter(|s| !s.is_empty())
		.unwrap_or_else(|| id.to_string());
	let comment = entry
		.and_then(|e| e.get("Comment"))
		.map(|s| s.trim().to_string())
		.unwrap_or_default();
	let icon = entry
		.and_then(|e| e.get("Icon"))
		.map(|s| s.trim().to_string())
		.filter(|s| !s.is_empty());

	if let Some(schema) = ini::get(&sections, "Clam Theme", "Schema")
		&& schema.trim() != "1"
	{
		report.error(format!(
			"unsupported [Clam Theme] Schema={schema}; this build understands Schema=1"
		));
	}

	validate_colors(&sections, &mut report);
	validate_metrics(&sections, &mut report);
	validate_fonts(&sections, &mut report);
	validate_assets(dir, &sections, &mut report);

	if let Some(scheme) =
		ini::get(&sections, "Clam Theme", "KdeColorScheme").filter(|v| !v.trim().is_empty())
		&& let Some(path) = check_asset(dir, scheme, &mut report, "KdeColorScheme")
	{
		validate_kde_scheme(&path, &mut report);
	}

	if let Some(icon) = &icon
		&& looks_like_path(icon)
	{
		check_asset(dir, icon, &mut report, "[Desktop Entry] Icon");
	}

	validate_tree(dir, &mut report);

	let theme = Theme {
		id: id.to_string(),
		dir: dir.to_path_buf(),
		name,
		comment,
		icon,
		sections,
	};
	Ok((theme, report))
}

fn validate_colors(sections: &Sections, report: &mut Report) {
	let Some(colors) = sections.get("Colors") else {
		return;
	};
	for (key, value) in colors {
		let value = value.trim();
		if key.eq_ignore_ascii_case("Accent") {
			report.error("[Colors] Accent is not a theme field; accent comes from kdeglobals");
			continue;
		}
		if value.is_empty() {
			report.error(format!("[Colors] {key} is empty"));
		} else if !is_color(value) {
			report.error(format!(
				"[Colors] {key}={value} is not a colour (#rgb, #rrggbb, or #aarrggbb)"
			));
		}
	}
}

fn validate_fonts(sections: &Sections, report: &mut Report) {
	let Some(fonts) = sections.get("Fonts") else {
		return;
	};
	let numeric = FONT_ROLES
		.iter()
		.copied()
		.chain(["PixelSize", "SmallPixelSize", "Weight"]);
	for key in numeric {
		let Some(value) = fonts.get(key) else {
			continue;
		};
		match value.trim().parse::<f64>() {
			Ok(number) if number.is_finite() && number > 0.0 => {}
			_ => report.error(format!("[Fonts] {key}={value} is not a positive number")),
		}
	}
}

fn validate_metrics(sections: &Sections, report: &mut Report) {
	let Some(metrics) = sections.get("Metrics") else {
		return;
	};
	for (key, value) in metrics {
		let value = value.trim();
		match value.parse::<f64>() {
			Ok(number) if number.is_finite() => {}
			_ => report.error(format!("[Metrics] {key}={value} is not a finite number")),
		}
	}
}

fn validate_assets(dir: &Path, sections: &Sections, report: &mut Report) {
	if let Some(fonts) = sections.get("Fonts")
		&& let Some(file) = fonts.get("File").filter(|v| !v.trim().is_empty())
	{
		check_asset(dir, file, report, "Fonts/File");
	}
	if let Some(assets) = sections.get("Assets") {
		for (key, value) in assets {
			let value = value.trim();
			if !value.is_empty() {
				check_asset(dir, value, report, &format!("Assets/{key}"));
			}
		}
	}
	if let Some(icons) = sections.get("Icons")
		&& let Some(path) = icons.get("Path").filter(|v| !v.trim().is_empty())
	{
		check_asset(dir, path, report, "Icons/Path");
	}
}

fn is_color(value: &str) -> bool {
	let Some(hex) = value.strip_prefix('#') else {
		return false;
	};
	matches!(hex.len(), 3 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit())
}

fn looks_like_path(value: &str) -> bool {
	value.contains('/') || value.starts_with('.') || Path::new(value).extension().is_some()
}

/// Validate a relative asset path and return the resolved path when it exists.
fn check_asset(dir: &Path, value: &str, report: &mut Report, label: &str) -> Option<PathBuf> {
	let value = value.trim();
	if value.is_empty() {
		return None;
	}

	let path = Path::new(value);
	if path.is_absolute() || !is_safe_relative(path) {
		report.error(format!(
			"{label}={value} must be a relative path inside the theme"
		));
		return None;
	}

	let joined = dir.join(path);
	if !joined.exists() {
		report.warn(format!(
			"{label}={value} does not exist; the theme will fall back"
		));
		return None;
	}

	match (fs::canonicalize(dir), fs::canonicalize(&joined)) {
		(Ok(root), Ok(target)) if !target.starts_with(&root) => {
			report.error(format!(
				"{label}={value} points outside the theme directory"
			));
			None
		}
		_ => Some(joined),
	}
}

fn is_safe_relative(path: &Path) -> bool {
	path.components()
		.all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}

fn validate_kde_scheme(path: &Path, report: &mut Report) {
	let text = match fs::read_to_string(path) {
		Ok(text) => text,
		Err(error) => {
			report.error(format!(
				"cannot read KDE colour scheme {}: {error}",
				path.display()
			));
			return;
		}
	};
	let sections = ini::parse(&text);
	if !sections.contains_key("General") {
		report.warn(format!(
			"KDE colour scheme {} has no [General] section",
			path.display()
		));
	}
}

const DANGEROUS_EXTENSIONS: &[&str] = &[
	"qml", "js", "mjs", "ts", "sh", "bash", "zsh", "fish", "py", "rb", "pl", "php", "cgi", "so",
	"dll", "dylib", "exe", "bin", "desktop", "jar", "wasm", "appimage",
];

fn validate_tree(dir: &Path, report: &mut Report) {
	let Ok(root) = fs::canonicalize(dir) else {
		report.error(format!("cannot resolve theme directory {}", dir.display()));
		return;
	};
	let mut seen = HashSet::new();
	walk(&root, &root, report, &mut seen);
}

fn walk(root: &Path, dir: &Path, report: &mut Report, seen: &mut HashSet<PathBuf>) {
	let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
	if !seen.insert(canonical) {
		return;
	}

	let Ok(entries) = fs::read_dir(dir) else {
		return;
	};
	for entry in entries.flatten() {
		let path = entry.path();
		let name = entry.file_name().to_string_lossy().to_string();
		let Ok(meta) = fs::symlink_metadata(&path) else {
			continue;
		};

		if meta.file_type().is_symlink() {
			match fs::canonicalize(&path) {
				Ok(target) if !target.starts_with(root) => report.warn(format!(
					"symlink escapes the theme: {} -> {}",
					path.display(),
					target.display()
				)),
				Ok(target) if target.is_dir() => walk(root, &target, report, seen),
				Ok(_) => check_file(&path, report),
				Err(error) => report.warn(format!("broken symlink {}: {error}", path.display())),
			}
			continue;
		}

		if meta.is_dir() {
			walk(root, &path, report, seen);
			continue;
		}

		if name == ".directory" {
			continue;
		}
		check_file(&path, report);
	}
}

// A stray file is a warning, not an error: the theme is still usable and
// nothing in it is ever run.  `clam-theme validate --strict` can still fail.
fn check_file(path: &Path, report: &mut Report) {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		if let Ok(meta) = fs::metadata(path)
			&& meta.permissions().mode() & 0o111 != 0
		{
			report.warn(format!("executable file in theme: {}", path.display()));
		}
	}

	if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
		let extension = extension.to_ascii_lowercase();
		if DANGEROUS_EXTENSIONS.contains(&extension.as_str()) {
			report.warn(format!(
				"disallowed file type .{extension}: {}",
				path.display()
			));
		}
	}
}

/// Scan the theme stores: the user's bundles and the image's, with a user
/// bundle of the same id hiding the system one.  Hidden directories are
/// skipped; a directory without a `.directory` is reported as invalid so
/// `validate --all` can explain it.
pub fn scan(paths: &Paths) -> Vec<ThemeEntry> {
	let mut themes: Vec<ThemeEntry> = Vec::new();
	let mut seen: HashSet<String> = HashSet::new();
	for store in [paths.themes(), paths.system_themes()] {
		themes.extend(
			scan_store(&store)
				.into_iter()
				.filter(|entry| seen.insert(entry.id.clone())),
		);
	}
	themes.sort_by_key(|a| a.name.to_lowercase());
	themes
}

fn scan_store(dir: &Path) -> Vec<ThemeEntry> {
	let Ok(entries) = fs::read_dir(dir) else {
		return Vec::new();
	};

	entries
		.flatten()
		.filter_map(|entry| {
			let path = entry.path();
			let name = entry.file_name().to_string_lossy().to_string();
			if !entry.file_type().ok()?.is_dir() || name.starts_with('.') {
				return None;
			}
			let manifest = path.join(".directory");
			if !manifest.exists() {
				return Some(ThemeEntry {
					id: name.clone(),
					name: name.clone(),
					comment: String::new(),
					icon: None,
					dir: path,
					valid: false,
				});
			}
			match load(&path, &name) {
				Ok((theme, report)) => Some(ThemeEntry {
					id: theme.id,
					name: theme.name,
					comment: theme.comment,
					icon: theme.icon,
					dir: theme.dir,
					valid: report.ok(),
				}),
				Err(_) => Some(ThemeEntry {
					id: name.clone(),
					name,
					comment: String::new(),
					icon: None,
					dir: path,
					valid: false,
				}),
			}
		})
		.collect()
}

pub fn active_id(paths: &Paths) -> Option<String> {
	let sections = ini::read(&paths.theme_ini()).ok()?;
	ini::get(&sections, "Theme", "Id")
		.map(str::to_string)
		.filter(|id| !id.is_empty())
}

/// Ensure the user's theme store exists.  The section's generated
/// `.directory` — served by `clam-configd`, selected from `theme.ini` — is the
/// radio parent, so there is no parent file to seed here.
pub fn ensure_store(paths: &Paths) -> Result<(), String> {
	fs::create_dir_all(paths.themes()).map_err(|e| format!("create theme store: {e}"))
}

/// Apply a validated theme.  Writes the active id, the parent radio selection,
/// the KDE colour scheme, and the optional icon theme link.  Never writes
/// accent colour.
pub struct ApplyOptions {
	pub keep_kde_scheme: bool,
}

pub fn apply(paths: &Paths, theme: &Theme, options: &ApplyOptions) -> Result<(), String> {
	write_active(paths, &theme.id, theme.icon_theme())?;

	if !options.keep_kde_scheme
		&& let Some(scheme) = theme.kde_scheme()
	{
		let source = theme.dir.join(scheme);
		// A manifest may point at an asset that is not there; validate has
		// already warned.  Skip it here rather than fail after the active
		// id and radio selection have been written.
		if source.exists() {
			let destination = paths.color_schemes().join(format!("{}.colors", theme.id));
			if source != destination {
				fs::create_dir_all(paths.color_schemes())
					.map_err(|e| format!("create colour scheme directory: {e}"))?;
				fs::copy(&source, &destination).map_err(|e| {
					format!(
						"install colour scheme {} -> {}: {e}",
						source.display(),
						destination.display()
					)
				})?;
			}
			set_kde_color_scheme(paths, &theme.id)?;
		}
	}

	if let Some(name) = theme.icon_theme() {
		if let Some(path) = theme.icon_path() {
			let source = theme.dir.join(path);
			// Missing icon path: warned by validate, fall back to the theme name.
			if source.exists() {
				link_icon_theme(paths, name, &source)?;
			}
		}
		// Qt apps read the system icon theme from kdeglobals; the shell also
		// reads it back through `clam-theme env`.
		set_kde_icon_theme(paths, name)?;
	}

	Ok(())
}

pub fn write_active(paths: &Paths, id: &str, icon_theme: Option<&str>) -> Result<(), String> {
	let path = paths.theme_ini();
	let mut text = fs::read_to_string(&path).unwrap_or_default();
	text = ini::set_value(&text, "Theme", "Id", id);
	if let Some(icon) = icon_theme.filter(|v| !v.trim().is_empty()) {
		text = ini::set_value(&text, "Theme", "IconTheme", icon);
	}
	ini::write_if_changed(&path, &text).map_err(|e| format!("write {}: {e}", path.display()))?;
	Ok(())
}

pub fn set_kde_color_scheme(paths: &Paths, id: &str) -> Result<(), String> {
	let path = paths.kdeglobals();
	let mut text = fs::read_to_string(&path).unwrap_or_default();
	text = ini::set_value(&text, "General", "ColorScheme", id);
	ini::write_if_changed(&path, &text).map_err(|e| format!("write {}: {e}", path.display()))?;
	Ok(())
}

pub fn set_kde_icon_theme(paths: &Paths, name: &str) -> Result<(), String> {
	let path = paths.kdeglobals();
	let mut text = fs::read_to_string(&path).unwrap_or_default();
	text = ini::set_value(&text, "Icons", "Theme", name);
	ini::write_if_changed(&path, &text).map_err(|e| format!("write {}: {e}", path.display()))?;
	Ok(())
}

/// Set the accent default only when the user has no accent yet.
pub fn ensure_default_accent(paths: &Paths) -> Result<(), String> {
	let path = paths.kdeglobals();
	let text = fs::read_to_string(&path).unwrap_or_default();
	let parsed = ini::parse(&text);
	if ini::get(&parsed, "General", "AccentColor").is_some() {
		return Ok(());
	}
	let updated = ini::set_value(&text, "General", "AccentColor", DEFAULT_ACCENT);
	ini::write_if_changed(&path, &updated).map_err(|e| format!("write {}: {e}", path.display()))?;
	Ok(())
}

fn link_icon_theme(paths: &Paths, name: &str, source: &Path) -> Result<(), String> {
	if !source.exists() {
		return Err(format!(
			"icon theme path does not exist: {}",
			source.display()
		));
	}
	fs::create_dir_all(paths.icons()).map_err(|e| format!("create icon directory: {e}"))?;
	let target = paths.icons().join(name);
	match fs::symlink_metadata(&target) {
		Ok(meta) if meta.file_type().is_symlink() => {
			let current = fs::canonicalize(&target).ok();
			let wanted = fs::canonicalize(source).ok();
			if current == wanted {
				Ok(())
			} else {
				Err(format!(
					"{} already exists and points elsewhere; leaving it alone",
					target.display()
				))
			}
		}
		Ok(_) => Err(format!(
			"{} already exists and is not a symlink; leaving it alone",
			target.display()
		)),
		Err(_) => std::os::unix::fs::symlink(source, &target)
			.map_err(|e| format!("create {}: {e}", target.display())),
	}
}

pub fn copy_dir(source: &Path, target: &Path) -> std::io::Result<()> {
	fs::create_dir_all(target)?;
	for entry in fs::read_dir(source)? {
		let entry = entry?;
		let from = entry.path();
		let to = target.join(entry.file_name());
		let file_type = entry.file_type()?;
		if file_type.is_dir() {
			copy_dir(&from, &to)?;
		} else if file_type.is_symlink() {
			let link = fs::read_link(&from)?;
			std::os::unix::fs::symlink(link, &to)?;
		} else {
			fs::copy(&from, &to)?;
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::fs;

	fn temp_theme(tag: &str) -> PathBuf {
		let dir =
			std::env::temp_dir().join(format!("clam-theme-test-{tag}-{}", std::process::id()));
		let _ = fs::remove_dir_all(&dir);
		fs::create_dir_all(&dir).unwrap();
		fs::write(
			dir.join(".directory"),
			"[Desktop Entry]\nType=Directory\nName=Test\n\n[Colors]\nWindow=#ffffff\n",
		)
		.unwrap();
		dir
	}

	#[test]
	fn stray_files_are_warnings_not_errors() {
		let dir = temp_theme("stray");
		fs::write(dir.join("notes.txt"), "a note").unwrap();
		fs::write(dir.join("run.sh"), "#!/bin/sh\n").unwrap();
		fs::write(dir.join("foo.desktop"), "[Desktop Entry]\n").unwrap();
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			let path = dir.join("notes.txt");
			let mut perms = fs::metadata(&path).unwrap().permissions();
			perms.set_mode(0o755);
			fs::set_permissions(&path, perms).unwrap();
		}

		let (_theme, report) = load(&dir, "stray").unwrap();
		assert!(
			report.ok(),
			"stray files must not refuse the theme: {:?}",
			report.errors
		);
		assert!(
			!report.warnings.is_empty(),
			"stray files should be reported"
		);

		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn font_roles_parse_and_must_be_positive() {
		let dir = temp_theme("fonts");
		fs::write(
			dir.join(".directory"),
			"[Desktop Entry]\nType=Directory\nName=Test\n\n[Fonts]\nBody=17\nBanner=54\n",
		)
		.unwrap();
		let (theme, report) = load(&dir, "fonts").unwrap();
		assert!(report.ok(), "{:?}", report.errors);
		assert_eq!(theme.font("Body"), Some(17.0));
		assert_eq!(theme.font("Banner"), Some(54.0));
		assert_eq!(theme.font("Missing"), None);

		fs::write(
			dir.join(".directory"),
			"[Desktop Entry]\nType=Directory\nName=Test\n\n[Fonts]\nBody=0\n",
		)
		.unwrap();
		let (_theme, report) = load(&dir, "fonts").unwrap();
		assert!(!report.ok(), "a zero type size must be refused");

		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn manifest_problems_are_errors() {
		let dir = temp_theme("bad");
		fs::write(dir.join(".directory"), "[Colors]\nWindow=not-a-colour\n").unwrap();
		let (_theme, report) = load(&dir, "bad").unwrap();
		assert!(!report.ok(), "a bad colour must refuse the theme");
		let _ = fs::remove_dir_all(&dir);
	}
}
