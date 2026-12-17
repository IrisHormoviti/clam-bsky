//! The shell's theme and session status, for a compiled applet.
//!
//! A compiled applet carries its own copy of `theme.slint`, so the shell's
//! `UiTheme` values never reach it by themselves. This module reads the same
//! active theme and session state the shell paints, and `apply_shell_theme!`
//! writes them into one of the applet's windows.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use clam_theme::paths::Paths;
use clam_theme::theme;
use slint::Color;

const FONT_ROLES: &[(&str, &str)] = &[
	("font-micro", "Micro"),
	("font-caption", "Caption"),
	("font-small", "Small"),
	("font-body", "Body"),
	("font-large", "Large"),
	("font-title", "Title"),
	("font-heading", "Heading"),
	("font-banner", "Banner"),
];

/// The roles a theme manifest sets, resolved against the active bundle.
#[derive(Clone, Debug, Default)]
pub struct Skin {
	pub window: Option<Color>,
	pub surface: Option<Color>,
	pub surface_alt: Option<Color>,
	pub text: Option<Color>,
	pub text_muted: Option<Color>,
	pub header_text: Option<Color>,
	pub border_light: Option<Color>,
	pub border_dark: Option<Color>,
	pub shadow: Option<Color>,
	pub window_shadow: Option<Color>,
	pub danger: Option<Color>,
	pub menu_canvas: Option<Color>,
	pub radius: Option<f32>,
	pub card_radius: Option<f32>,
	pub fonts: Vec<(&'static str, f32)>,
	pub dark: bool,
}

impl Skin {
	pub fn load() -> Skin {
		let paths = Paths::discover();
		let Some(id) = theme::active_id(&paths) else {
			return Skin::default();
		};
		let Some(dir) = paths.resolve(&id) else {
			return Skin::default();
		};
		let Ok((theme, report)) = theme::load(&dir, &id) else {
			return Skin::default();
		};
		if !report.ok() {
			return Skin::default();
		}
		Skin {
			window: theme.color("Window").and_then(parse_color),
			surface: theme.color("Surface").and_then(parse_color),
			surface_alt: theme.color("SurfaceAlt").and_then(parse_color),
			text: theme.color("Text").and_then(parse_color),
			text_muted: theme.color("TextMuted").and_then(parse_color),
			header_text: theme.color("HeaderText").and_then(parse_color),
			border_light: theme.color("BorderLight").and_then(parse_color),
			border_dark: theme.color("BorderDark").and_then(parse_color),
			shadow: theme.color("Shadow").and_then(parse_color).map(|shadow| {
				let opacity = theme.metric("ShadowOpacity").unwrap_or(0.12).clamp(0.0, 1.0);
				shadow.with_alpha(opacity as f32)
			}),
			window_shadow: theme.color("Shadow").and_then(parse_color).map(|shadow| {
				let opacity = theme
					.metric("WindowShadowOpacity")
					.unwrap_or(0.35)
					.clamp(0.0, 1.0);
				shadow.with_alpha(opacity as f32)
			}),
			danger: theme.color("Danger").and_then(parse_color),
			menu_canvas: theme.color("MenuCanvas").and_then(parse_color),
			radius: theme.metric("Radius").map(|value| value as f32),
			card_radius: theme.metric("CardRadius").map(|value| value as f32),
			fonts: FONT_ROLES
				.iter()
				.filter_map(|(token, key)| theme.font(key).map(|value| (*token, value as f32)))
				.collect(),
			dark: theme.variant().eq_ignore_ascii_case("dark"),
		}
	}
}

/// `#rgb` or `#rrggbb`, the two forms a manifest may use.
fn parse_color(value: &str) -> Option<Color> {
	let hex = value.trim().strip_prefix('#')?;
	let digits = |index: usize| u8::from_str_radix(&hex[index..index + 2], 16).ok();
	match hex.len() {
		6 => Some(Color::from_rgb_u8(digits(0)?, digits(2)?, digits(4)?)),
		3 => {
				let nibble = |index: usize| {
					u8::from_str_radix(&hex[index..index + 1], 16)
						.ok()
						.map(|value| value * 17)
				};
				Some(Color::from_rgb_u8(nibble(0)?, nibble(1)?, nibble(2)?))
			}
			_ => None,
	}
}

fn config_dir() -> Option<PathBuf> {
	std::env::var_os("XDG_CONFIG_HOME")
		.filter(|value| !value.is_empty())
		.map(PathBuf::from)
		.or_else(|| {
			std::env::var_os("HOME")
				.filter(|value| !value.is_empty())
				.map(|home| Path::new(&home).join(".config"))
		})
}

/// The session accent from `kdeglobals`, or the skin's green.
pub fn accent() -> Color {
	config_dir()
		.and_then(|dir| std::fs::read_to_string(dir.join("kdeglobals")).ok())
		.and_then(|text| {
			let ini = clam_ini::parse(&text);
			let mut parts = clam_ini::get(&ini, "General", "AccentColor")?
				.split(',')
				.map(str::trim);
			let rgb = (
				parts.next()?.parse().ok()?,
				parts.next()?.parse().ok()?,
				parts.next()?.parse().ok()?,
			);
			Some(Color::from_rgb_u8(rgb.0, rgb.1, rgb.2))
		})
		.unwrap_or_else(|| Color::from_rgb_u8(0x35, 0xd6, 0x7f))
}

/// Dark text on a pale accent, white on a dark one.
pub fn accent_text(accent: Color) -> Color {
	let luminance = 0.2126 * f32::from(accent.red())
		+ 0.7152 * f32::from(accent.green())
		+ 0.0722 * f32::from(accent.blue());
	if luminance > 150.0 {
		Color::from_rgb_u8(0x24, 0x22, 0x2a)
	} else {
		Color::from_rgb_u8(0xff, 0xff, 0xff)
	}
}

fn settings_hour24() -> bool {
	config_dir()
		.and_then(|dir| std::fs::read_to_string(dir.join("clam/settings.ini")).ok())
		.and_then(|text| {
			let ini = clam_ini::parse(&text);
			clam_ini::get(&ini, "Clock", "Hour24").map(str::trim).map(str::to_string)
		})
		.map_or(true, |value| value != "false")
}

fn settings_date_format() -> Option<String> {
	config_dir()
		.and_then(|dir| std::fs::read_to_string(dir.join("kdeglobals")).ok())
		.and_then(|text| {
			let ini = clam_ini::parse(&text);
			clam_ini::get(&ini, "Date", "Format")
				.map(str::trim)
				.filter(|format| !format.is_empty())
				.map(str::to_string)
		})
}

fn local_time() -> libc::tm {
	let seconds = SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|duration| duration.as_secs())
		.unwrap_or(0) as libc::time_t;
	let mut local: libc::tm = unsafe { std::mem::zeroed() };
	unsafe {
		libc::localtime_r(&seconds, &mut local);
	}
	local
}

fn strftime(format: &str, local: &libc::tm) -> String {
	let Ok(format) = std::ffi::CString::new(format) else {
		return String::new();
	};
	let mut buffer = [0u8; 64];
	let len = unsafe {
		libc::strftime(
			buffer.as_mut_ptr().cast(),
			buffer.len(),
			format.as_ptr(),
			local,
		)
	};
	if len == 0 {
		return String::new();
	}
	String::from_utf8_lossy(&buffer[..len]).into_owned()
}

fn localize_time() {
	static ONCE: std::sync::Once = std::sync::Once::new();
	ONCE.call_once(|| unsafe {
		libc::setlocale(libc::LC_TIME, c"".as_ptr());
	});
}

fn format_date(local: &libc::tm, pattern: &str) -> String {
	localize_time();
	let year = local.tm_year + 1900;
	let month = local.tm_mon + 1;
	let day = local.tm_mday;
	let values = [
		("dddd", strftime("%A", local)),
		("ddd", strftime("%a", local)),
		("MMMM", strftime("%B", local)),
		("MMM", strftime("%b", local)),
		("YYYY", year.to_string()),
		("YY", format!("{:02}", year.rem_euclid(100))),
		("MM", format!("{month:02}")),
		("DD", format!("{day:02}")),
		("M", month.to_string()),
		("D", day.to_string()),
	];
	let mut out = String::new();
	let mut rest = pattern;
	while !rest.is_empty() {
		if let Some((token, value)) = values.iter().find(|(token, _)| rest.starts_with(token)) {
			out.push_str(value);
			rest = &rest[token.len()..];
		} else {
			let character = rest.chars().next().unwrap();
			out.push(character);
			rest = &rest[character.len_utf8()..];
		}
	}
	out.trim().to_string()
}

fn clock() -> String {
	let local = local_time();
	let hour = local.tm_hour;
	let minute = local.tm_min;
	if settings_hour24() {
		return format!("{hour:02}:{minute:02}");
	}
	let (hour, meridiem) = match hour {
		0 => (12, "AM"),
		1..=11 => (hour, "AM"),
		12 => (12, "PM"),
		_ => (hour - 12, "PM"),
	};
	format!("{hour}:{minute:02} {meridiem}")
}

fn date() -> String {
	format_date(
		&local_time(),
		&settings_date_format().unwrap_or_else(|| "MMM DD".to_string()),
	)
}

fn battery() -> (i32, bool) {
	let dir = Path::new("/sys/class/power_supply");
	let Ok(entries) = std::fs::read_dir(dir) else {
		return (100, false);
	};
	let mut capacity = None;
	let mut charging = false;
	let mut online = false;
	for entry in entries.flatten() {
		let path = entry.path();
		let read = |name: &str| {
			std::fs::read_to_string(path.join(name))
				.ok()
				.map(|text| text.trim().to_string())
		};
		match read("type").as_deref() {
			Some("Battery") => {
				if let Some(value) = read("capacity").and_then(|text| text.parse().ok()) {
					capacity = Some(value);
				}
				if let Some(status) = read("status") {
					charging |= matches!(status.as_str(), "Charging" | "Full");
				}
			}
			Some("Mains") | Some("USB") => {
				online |= read("online").as_deref() == Some("1");
			}
			_ => {}
		}
	}
	(capacity.unwrap_or(100), charging || online)
}

fn wifi() -> bool {
	let Ok(entries) = std::fs::read_dir("/sys/class/net") else {
		return true;
	};
	for entry in entries.flatten() {
		let name = entry.file_name().to_string_lossy().into_owned();
		if name.starts_with("wlan") || name.starts_with("wlp") {
			let state =
				std::fs::read_to_string(entry.path().join("operstate")).unwrap_or_default();
			if state.trim() == "up" {
				return true;
			}
		}
	}
	false
}

fn hotspot() -> bool {
	Path::new("/run/clam/hotspot/state").is_file()
}

/// The values the top strip shows.
#[derive(Clone, Debug)]
pub struct Status {
	pub clock: String,
	pub date: String,
	pub battery: i32,
	pub charging: bool,
	pub wifi: bool,
	pub hotspot: bool,
}

impl Status {
	pub fn now() -> Status {
		let (battery, charging) = battery();
		Status {
			clock: clock(),
			date: date(),
			battery,
			charging,
			wifi: wifi(),
			hotspot: hotspot(),
		}
	}
}

/// Apply the active theme and session status to one of an applet's windows.
///
/// The applet's `UiTheme` and `UiStatus` globals are its own compiled copies,
/// so the setters have to be written in the applet's scope; this macro is the
/// one place they are listed.
#[macro_export]
macro_rules! apply_shell_theme {
	($window:expr) => {{
		use $crate::theme::{accent, accent_text, Skin, Status};
		use slint::ComponentHandle;
		let skin = Skin::load();
		let accent = accent();
		let accent_text = accent_text(accent);
		let status = Status::now();
		let ui = $window.global::<UiTheme>();
		{
			let mut set = |value: Option<slint::Color>, apply: &mut dyn FnMut(slint::Color)| {
				if let Some(value) = value {
					apply(value);
				}
			};
			set(skin.window, &mut |v| ui.set_sky_top(v));
			set(skin.surface_alt, &mut |v| ui.set_sky_bottom(v));
			set(skin.surface, &mut |v| ui.set_panel(v));
			set(skin.border_light, &mut |v| ui.set_panel_border(v));
			set(skin.surface_alt, &mut |v| ui.set_bar(v));
			set(skin.surface, &mut |v| ui.set_bar_selected(v));
			set(skin.text, &mut |v| ui.set_ink(v));
			set(skin.text_muted, &mut |v| ui.set_ink_muted(v));
			set(skin.header_text, &mut |v| ui.set_ink_on_dark(v));
			set(skin.surface, &mut |v| ui.set_dialog_panel_top(v));
			set(skin.surface_alt, &mut |v| ui.set_dialog_panel_bottom(v));
			set(skin.surface, &mut |v| ui.set_dialog_header_top(v));
			set(skin.surface_alt, &mut |v| ui.set_dialog_header_bottom(v));
			set(skin.surface, &mut |v| ui.set_dialog_key_top(v));
			set(skin.surface_alt, &mut |v| ui.set_dialog_key_bottom(v));
			set(skin.border_dark, &mut |v| ui.set_dialog_key_edge(v));
			set(skin.border_light, &mut |v| ui.set_dialog_key_rim(v));
			set(skin.border_dark, &mut |v| ui.set_dialog_key_pressed_top(v));
			set(skin.window, &mut |v| ui.set_dialog_key_pressed_bottom(v));
			set(
				if skin.dark {
					skin.border_light
				} else {
					skin.border_dark
				},
				&mut |v| ui.set_hairline(v),
			);
			set(skin.window, &mut |v| ui.set_scroll_track(v));
			set(skin.surface, &mut |v| ui.set_scroll_thumb_top(v));
			set(skin.surface_alt, &mut |v| ui.set_scroll_thumb_bottom(v));
			set(
				if skin.dark {
					skin.border_light
				} else {
					skin.border_dark
				},
				&mut |v| ui.set_scroll_thumb_edge(v),
			);
			set(skin.border_dark, &mut |v| ui.set_dialog_groove_top(v));
			set(skin.border_light, &mut |v| ui.set_dialog_groove_bottom(v));
			set(Some(accent.brighter(0.55)), &mut |v| {
				ui.set_dialog_select_top(v)
			});
			set(Some(accent), &mut |v| ui.set_dialog_select_bottom(v));
			set(skin.text, &mut |v| ui.set_dialog_ink(v));
			set(skin.text_muted, &mut |v| ui.set_dialog_muted(v));
			set(skin.menu_canvas, &mut |v| ui.set_menu_canvas(v));
			set(skin.window_shadow, &mut |v| ui.set_window_shadow(v));
		}
		ui.set_dark(skin.dark);
		ui.set_accent(accent);
		ui.set_accent_text(accent_text);
		ui.set_accent_strong(slint::Color::from_rgb_u8(0xff, 0xb3, 0x00));
		ui.set_open_motion(267);
		if let Some(radius) = skin.card_radius {
			ui.set_card_radius(radius);
		}
		for (name, value) in &skin.fonts {
			match *name {
				"font-micro" => ui.set_font_micro(*value),
				"font-caption" => ui.set_font_caption(*value),
				"font-small" => ui.set_font_small(*value),
				"font-body" => ui.set_font_body(*value),
				"font-large" => ui.set_font_large(*value),
				"font-title" => ui.set_font_title(*value),
				"font-heading" => ui.set_font_heading(*value),
				"font-banner" => ui.set_font_banner(*value),
				_ => {}
			}
		}
		let bar = $window.global::<UiStatus>();
		bar.set_clock(status.clock.as_str().into());
		bar.set_date(status.date.as_str().into());
		bar.set_battery(status.battery);
		bar.set_charging(status.charging);
		bar.set_wifi(status.wifi);
		bar.set_hotspot(status.hotspot);
	}};
}
