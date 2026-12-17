//! `clam-theme`: the data-only theme tool.
//!
//! Themes are directories whose `.directory` is the manifest.  The store's own
//! `.directory` — its radio and name — is served by `clam-configd` when the
//! settings mount is present, and its `Exec=clam-theme apply %v` is run by the
//! shell.  This program validates manifests, applies themes, seeds the default
//! theme, and reports the active theme to launchers.

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use clam_theme::paths::Paths;
use clam_theme::theme::{self, ApplyOptions, Report};

/// The shipped theme used when the user has not selected one. The light theme
/// is the default; `clam-dusk` is seeded beside it so it can be selected from
/// the Themes folder.
const DEFAULT_THEME: &str = "clam-dawn";

fn main() -> ExitCode {
	let args: Vec<String> = std::env::args().skip(1).collect();
	match run(&args) {
		Ok(code) => ExitCode::from(code as u8),
		Err(message) => {
			eprintln!("clam-theme: {message}");
			ExitCode::from(2)
		}
	}
}

fn run(args: &[String]) -> Result<i32, String> {
	let Some(command) = args.first().map(String::as_str) else {
		usage();
		return Ok(0);
	};

	let rest = &args[1..];
	match command {
		"init" => cmd_init(rest),
		"sync" => cmd_sync(rest),
		"apply" => cmd_apply(rest),
		"reset" => cmd_reset(rest),
		"list" => cmd_list(rest),
		"validate" => cmd_validate(rest),
		"install" => cmd_install(rest),
		"env" => cmd_env(rest),
		"help" | "--help" | "-h" => {
			usage();
			Ok(0)
		}
		other => Err(format!("unknown command {other:?}; try `clam-theme help`")),
	}
}

/// The active theme, but only when its manifest still loads. A deleted or
/// renamed theme leaves a stale id in `theme.ini`; treating that as "nothing
/// active" lets `init` repair it instead of leaving the shell on fallbacks.
fn active_theme(paths: &Paths) -> Option<String> {
	let id = theme::active_id(paths)?;
	let dir = paths.resolve(&id)?;
	match theme::load(&dir, &id) {
		Ok((_, report)) if report.ok() => Some(id),
		_ => None,
	}
}

fn cmd_init(args: &[String]) -> Result<i32, String> {
	let quiet = has_flag(args, "--quiet");
	let no_accent = has_flag(args, "--no-accent");
	let paths = Paths::discover();
	let active = active_theme(&paths);

	// The user's store is where their own bundles go; the image's themes stay
	// where they are and are read in place, so nothing is copied and a system
	// theme is never modified.
	theme::ensure_store(&paths)?;
	if !no_accent {
		theme::ensure_default_accent(&paths)?;
	}

	// If nothing is active, activate the shipped default so the shell and the
	// parent radio agree from first boot.
	if active.is_none()
		&& let Some(dir) = paths.resolve(DEFAULT_THEME)
		&& let Ok((default, report)) = theme::load(&dir, DEFAULT_THEME)
		&& report.ok()
	{
		theme::apply(
			&paths,
			&default,
			&ApplyOptions {
				keep_kde_scheme: false,
			},
		)?;
	}

	if !quiet {
		println!("theme store: {}", paths.themes().display());
		println!(
			"active theme: {}",
			theme::active_id(&paths).as_deref().unwrap_or("(none)")
		);
	}
	Ok(0)
}

fn cmd_sync(args: &[String]) -> Result<i32, String> {
	let quiet = has_flag(args, "--quiet");
	let strict = has_flag(args, "--strict");
	let paths = Paths::discover();

	theme::ensure_store(&paths)?;

	let mut problems = 0;
	for entry in theme::scan(&paths) {
		if !entry.valid {
			problems += 1;
			if !quiet {
				eprintln!(
					"warning: {} is not a valid theme (no valid .directory)",
					entry.id
				);
			}
		}
	}

	if !quiet {
		println!("theme store ready: {}", paths.themes().display());
	}

	if problems > 0 && strict {
		return Ok(1);
	}
	Ok(0)
}

/// Clear the active theme record.  The section's generated radio derives its
/// selection from this file, so removing it is what makes a reset leave nothing
/// selected (`docs/clam-configd.md` §5.2).  The bundles themselves are the
/// user's and are not touched.
fn cmd_reset(args: &[String]) -> Result<i32, String> {
	if !args.is_empty() {
		return Err("usage: clam-theme reset".into());
	}
	let paths = Paths::discover();
	match fs::remove_file(paths.theme_ini()) {
		Ok(()) => {}
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
		Err(error) => return Err(format!("reset theme: {error}")),
	}
	println!("reset active theme");
	Ok(0)
}

fn cmd_apply(args: &[String]) -> Result<i32, String> {
	let Some(id) = positional(args) else {
		return Err("usage: clam-theme apply <theme-id> [--keep-kde-scheme] [--quiet]".into());
	};
	let quiet = has_flag(args, "--quiet");
	let keep_kde_scheme = has_flag(args, "--keep-kde-scheme");
	let paths = Paths::discover();
	let dir = theme_dir(&paths, &id)?;

	let (active, report) = theme::load(&dir, &id)?;
	if !report.ok() {
		eprint_report(&report);
		return Err(format!("theme {id:?} is invalid"));
	}
	if !quiet && !report.warnings.is_empty() {
		eprint_report(&report);
	}

	theme::apply(&paths, &active, &ApplyOptions { keep_kde_scheme })?;

	if !quiet {
		println!("applied theme: {id}");
	}
	Ok(0)
}

fn cmd_list(args: &[String]) -> Result<i32, String> {
	let json = has_flag(args, "--json");
	let paths = Paths::discover();
	let active = theme::active_id(&paths);
	let entries = theme::scan(&paths);

	if json {
		let value: Vec<_> = entries
			.iter()
			.map(|entry| {
				serde_json::json!({
					"id": entry.id,
					"name": entry.name,
					"comment": entry.comment,
					"icon": entry.icon,
					"path": entry.dir,
					"active": active.as_deref() == Some(entry.id.as_str()),
					"valid": entry.valid,
				})
			})
			.collect();
		println!(
			"{}",
			serde_json::to_string(&value).map_err(|e| e.to_string())?
		);
		return Ok(0);
	}

	for entry in entries {
		let marker = if active.as_deref() == Some(entry.id.as_str()) {
			"*"
		} else if entry.valid {
			" "
		} else {
			"!"
		};
		println!("{marker} {:<20} {}", entry.id, entry.name);
	}
	Ok(0)
}

fn cmd_validate(args: &[String]) -> Result<i32, String> {
	let strict = has_flag(args, "--strict");
	let quiet = has_flag(args, "--quiet");
	let all = has_flag(args, "--all");
	let paths = Paths::discover();

	let targets: Vec<(String, PathBuf)> = if all {
		theme::scan(&paths)
			.into_iter()
			.map(|entry| (entry.id, entry.dir))
			.collect()
	} else if let Some(path) = flag_value(args, "--path") {
		let path = PathBuf::from(path);
		let id = path
			.file_name()
			.and_then(|s| s.to_str())
			.unwrap_or("theme")
			.to_string();
		vec![(id, path)]
	} else if let Some(id) = positional(args) {
		vec![(id.clone(), theme_dir(&paths, &id)?)]
	} else {
		return Err(
			"usage: clam-theme validate <theme-id> | --all | --path <dir> [--strict]".into(),
		);
	};

	let mut errors = 0;
	let mut warnings = 0;
	for (id, dir) in targets {
		if !dir.join(".directory").exists() {
			errors += 1;
			if !quiet {
				eprintln!("error: {id}: missing .directory");
			}
			continue;
		}
		let (_theme, report) = theme::load(&dir, &id)?;
		errors += report.errors.len();
		warnings += report.warnings.len();
		if !quiet || !report.errors.is_empty() {
			for error in &report.errors {
				eprintln!("error: {id}: {error}");
			}
			for warning in &report.warnings {
				eprintln!("warning: {id}: {warning}");
			}
		}
	}

	if warnings > 0 && strict {
		errors += warnings;
	}
	if !quiet {
		println!("validated: {errors} error(s), {warnings} warning(s)");
	}
	Ok(if errors > 0 { 1 } else { 0 })
}

fn cmd_install(args: &[String]) -> Result<i32, String> {
	let Some(source) = positional(args) else {
		return Err("usage: clam-theme install <theme-directory> [--force] [--quiet]".into());
	};
	let force = has_flag(args, "--force");
	let quiet = has_flag(args, "--quiet");
	let home = Paths::discover();
	let source = PathBuf::from(source);

	if !source.is_dir() {
		return Err(format!("{} is not a directory", source.display()));
	}
	let id = source
		.file_name()
		.and_then(|s| s.to_str())
		.ok_or_else(|| "theme directory has no name".to_string())?
		.to_string();
	let target = home.theme(&id);

	let (_theme, report) = theme::load(&source, &id)?;
	if !report.ok() {
		eprint_report(&report);
		return Err(format!("theme {id:?} is invalid"));
	}
	if !report.warnings.is_empty() && !quiet {
		eprint_report(&report);
	}

	if target.exists() && !force {
		return Err(format!(
			"{} already exists; use --force to replace it",
			target.display()
		));
	}
	if target.exists() {
		fs::remove_dir_all(&target).map_err(|e| format!("remove {}: {e}", target.display()))?;
	}
	theme::copy_dir(&source, &target).map_err(|e| format!("install {id}: {e}"))?;
	theme::ensure_store(&home)?;

	if !quiet {
		println!("installed theme: {id}");
	}
	Ok(0)
}

fn cmd_env(args: &[String]) -> Result<i32, String> {
	let json = has_flag(args, "--json");
	let paths = Paths::discover();
	let id = theme::active_id(&paths);

	let (name, path, icon_theme, has_scheme) = match &id {
		Some(id) => match paths.resolve(id).map(|dir| theme::load(&dir, id)) {
			Some(Ok((theme, _))) => (
				theme.name.clone(),
				Some(theme.dir.clone()),
				theme.icon_theme().map(str::to_string),
				theme.kde_scheme().is_some(),
			),
			_ => (id.clone(), None, None, false),
		},
		None => (String::new(), None, None, false),
	};

	if json {
		let value = serde_json::json!({
			"id": id,
			"name": name,
			"path": path.as_ref().map(|p| p.to_string_lossy().to_string()),
			"iconTheme": icon_theme,
			"kdeColorScheme": if has_scheme { id.clone() } else { None },
		});
		println!(
			"{}",
			serde_json::to_string(&value).map_err(|e| e.to_string())?
		);
		return Ok(0);
	}

	println!(
		"export CLAM_THEME_ID={}",
		sh_quote(id.as_deref().unwrap_or(""))
	);
	println!("export CLAM_THEME_NAME={}", sh_quote(&name));
	println!(
		"export CLAM_THEME_PATH={}",
		sh_quote(
			path.as_ref()
				.map(|p| p.to_string_lossy().to_string())
				.unwrap_or_default()
				.as_str()
		)
	);
	println!(
		"export CLAM_ICON_THEME={}",
		sh_quote(icon_theme.as_deref().unwrap_or(""))
	);
	println!(
		"export CLAM_KDE_COLOR_SCHEME={}",
		sh_quote(if has_scheme {
			id.as_deref().unwrap_or("")
		} else {
			""
		})
	);
	Ok(0)
}

fn theme_dir(paths: &Paths, id: &str) -> Result<PathBuf, String> {
	if id.is_empty() || id == "." || id == ".." || id.contains('/') {
		return Err(format!("invalid theme id {id:?}"));
	}
	paths
		.resolve(id)
		.ok_or_else(|| format!("theme {id:?} is not installed"))
}

fn eprint_report(report: &Report) {
	for error in &report.errors {
		eprintln!("error: {error}");
	}
	for warning in &report.warnings {
		eprintln!("warning: {warning}");
	}
}

fn positional(args: &[String]) -> Option<String> {
	args.iter().find(|arg| !arg.starts_with('-')).cloned()
}

fn has_flag(args: &[String], flag: &str) -> bool {
	args.iter().any(|arg| arg == flag)
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
	let mut iter = args.iter();
	while let Some(arg) = iter.next() {
		if arg == flag {
			return iter.next().cloned();
		}
	}
	None
}

fn sh_quote(value: &str) -> String {
	if value
		.chars()
		.all(|c| c.is_ascii_alphanumeric() || "_-./:".contains(c))
	{
		value.to_string()
	} else {
		format!("'{}'", value.replace('\'', "'\\''"))
	}
}

fn usage() {
	println!(
		"clam-theme — data-only theme tool\n\
		 \n\
		 Usage:\n\
		   clam-theme init [--no-accent] [--quiet]\n\
		   clam-theme sync [--quiet] [--strict]\n\
		   clam-theme apply <theme-id> [--keep-kde-scheme] [--quiet]\n\
		   clam-theme reset\n\
		   clam-theme list [--json]\n\
		   clam-theme validate <theme-id>|--all|--path <dir> [--strict]\n\
		   clam-theme install <theme-directory> [--force] [--quiet]\n\
		   clam-theme env [--sh|--json]\n"
	);
}
