//! Minimal INI reader/writer for `.directory` and `kdeglobals`.
//!
//! The files ClamOS edits are data files: they must be read conservatively and
//! edited without disturbing keys we do not own.  The writer therefore preserves
//! the original lines byte-for-byte and only splices in the key being set.
//!
//! Shared by `clam-theme` (the theme store) and `clam-configd` (the `.directory`
//! merge, where the parse/render pair is used instead of line splicing because
//! the daemon must reconstruct the file from generated keys plus a residue).

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

pub type Sections = BTreeMap<String, BTreeMap<String, String>>;

/// Parse an INI document into sections and keys.
///
/// Values keep everything after the first `=`, including leading `#` colour
/// literals.  Only a line whose first non-space character is `#` or `;` is a
/// comment.
pub fn parse(text: &str) -> Sections {
	let mut sections: Sections = BTreeMap::new();
	let mut current = String::new();

	for raw in text.lines() {
		let line = raw.trim_start_matches('\u{feff}');
		let trimmed = line.trim();
		if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
			continue;
		}

		if let Some(name) = section_name(trimmed) {
			current = name;
			sections.entry(current.clone()).or_default();
			continue;
		}

		if let Some((key, value)) = trimmed.split_once('=') {
			let key = key.trim();
			if key.is_empty() {
				continue;
			}
			sections
				.entry(current.clone())
				.or_default()
				.insert(key.to_string(), unquote(value.trim()));
		}
	}

	sections
}

/// Read and parse an INI file.
pub fn read(path: &Path) -> io::Result<Sections> {
	let text = fs::read_to_string(path)?;
	Ok(parse(&text))
}

/// Look up a key in a parsed document.
pub fn get<'a>(sections: &'a Sections, section: &str, key: &str) -> Option<&'a str> {
	sections
		.get(section)
		.and_then(|s| s.get(key))
		.map(String::as_str)
}

/// Return a copy of `text` with `section/key` set to `value`, preserving every
/// other line exactly.
pub fn set_value(text: &str, section: &str, key: &str, value: &str) -> String {
	let mut out = String::new();
	let mut current: Option<String> = None;
	let mut found_section = false;
	let mut wrote = false;

	for line in text.lines() {
		let trimmed = line.trim();
		if let Some(name) = section_name(trimmed) {
			if current.as_deref() == Some(section) && !wrote {
				out.push_str(&format!("{key}={value}\n"));
				wrote = true;
			}
			if name == section {
				found_section = true;
			}
			current = Some(name);
			out.push_str(line);
			out.push('\n');
			continue;
		}

		if current.as_deref() == Some(section)
			&& !wrote && let Some((k, _)) = trimmed.split_once('=')
			&& k.trim() == key
		{
			out.push_str(&format!("{key}={value}\n"));
			wrote = true;
			continue;
		}

		out.push_str(line);
		out.push('\n');
	}

	if !wrote {
		if !found_section {
			if !out.is_empty() && !out.ends_with("\n\n") {
				out.push('\n');
			}
			out.push_str(&format!("[{section}]\n"));
		}
		out.push_str(&format!("{key}={value}\n"));
	}

	out
}

/// Atomically replace `path` with `content`, creating parent directories.
pub fn atomic_write(path: &Path, content: &str) -> io::Result<()> {
	atomic_replace(path, content, true)
}

/// Atomically replace `path` without waiting for the card to flush. A settings
/// toggle must be visible to the provider's next scan immediately; the
/// filesystem still writes the rename back on its own.
pub fn atomic_write_fast(path: &Path, content: &str) -> io::Result<()> {
	atomic_replace(path, content, false)
}

fn atomic_replace(path: &Path, content: &str, sync: bool) -> io::Result<()> {
	if let Some(parent) = path.parent() {
		fs::create_dir_all(parent)?;
	}
	let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("tmp");
	let tmp = path.with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));
	{
		let mut file = fs::File::create(&tmp)?;
		file.write_all(content.as_bytes())?;
		if sync {
			file.sync_all()?;
		}
	}
	fs::rename(&tmp, path)?;
	Ok(())
}

/// Write only when the content actually changes.  Returns true when a write
/// happened.
pub fn write_if_changed(path: &Path, content: &str) -> io::Result<bool> {
	if let Ok(existing) = fs::read_to_string(path)
		&& existing == content
	{
		return Ok(false);
	}
	atomic_write(path, content)?;
	Ok(true)
}

/// `write_if_changed` for a file another process reads immediately, such as
/// the live settings file. The rename is atomic, but the data flush is left
/// to the filesystem so the change is not held behind an SD-card `fsync`.
pub fn write_if_changed_fast(path: &Path, content: &str) -> io::Result<bool> {
	if let Ok(existing) = fs::read_to_string(path)
		&& existing == content
	{
		return Ok(false);
	}
	atomic_write_fast(path, content)?;
	Ok(true)
}

fn section_name(trimmed: &str) -> Option<String> {
	if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
		Some(trimmed[1..trimmed.len() - 1].trim().to_string())
	} else {
		None
	}
}

fn unquote(value: &str) -> String {
	let bytes = value.as_bytes();
	if bytes.len() >= 2 {
		let first = bytes[0];
		let last = bytes[bytes.len() - 1];
		if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
			return value[1..value.len() - 1].to_string();
		}
	}
	value.to_string()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_colour_values_with_hash() {
		let doc = parse("[Colors]\nSurface=#ffffff\n");
		assert_eq!(get(&doc, "Colors", "Surface"), Some("#ffffff"));
	}

	#[test]
	fn preserves_unrelated_lines() {
		let original =
			"# header\n[Desktop Entry]\nType=Directory\nName=Themes\n\n[Radio]\nEnabled=true\n";
		let updated = set_value(original, "Radio", "Selected", "clam-default");
		assert!(updated.contains("# header\n"));
		assert!(updated.contains("Enabled=true\n"));
		assert!(updated.contains("Selected=clam-default\n"));
	}

	#[test]
	fn inserts_missing_section() {
		let updated = set_value("[Desktop Entry]\nName=Themes\n", "Radio", "Enabled", "true");
		assert!(updated.ends_with("[Radio]\nEnabled=true\n"));
	}
}
