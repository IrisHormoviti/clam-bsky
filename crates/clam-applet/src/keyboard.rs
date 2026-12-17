//! A client for the system keyboard's text-entry request files.
//!
//! The shell has the same client in `ui/shell/src/keyboard.rs`; this one is
//! shaped as a poll, so an applet can keep its own event loop and still follow
//! a live request. The exchange is described in `docs/KEYBOARD.md`.
//!
//! A `watch` request publishes the typed text and its caret in `live`, and the
//! applet may replace the field with `field` while the request is active. That
//! is what lets an editor move between lines without closing the keyboard. A
//! backspace at the start of the line changes no text, so it is reported in
//! `backspace` instead; the applet decides what a join means.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Where the cursor starts in the requested text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor {
	Start,
	End,
	/// Before the final `.`, so backspace edits a name and not its extension.
	Stem,
}

impl Cursor {
	fn as_str(self) -> &'static str {
		match self {
			Self::Start => "start",
			Self::End => "end",
			Self::Stem => "stem",
		}
	}
}

/// What to ask the keyboard for.
#[derive(Clone, Debug)]
pub struct Request {
	pub prompt: String,
	pub text: String,
	pub cursor: Cursor,
	/// Mask the text and offer the reveal toggle.
	pub secret: bool,
	/// Publish every edit in `live` and leave the up/down d-pad to the applet.
	pub watch: bool,
	/// Return may put a newline in the text instead of accepting. The writer
	/// escapes it so the `key=value` files stay line based.
	pub multiline: bool,
}

impl Request {
	pub fn new(prompt: impl Into<String>, text: impl Into<String>) -> Self {
		Self {
			prompt: prompt.into(),
			text: text.into(),
			cursor: Cursor::End,
			secret: false,
			watch: false,
			multiline: false,
		}
	}

	pub fn cursor(mut self, cursor: Cursor) -> Self {
		self.cursor = cursor;
		self
	}

	pub fn secret(mut self, secret: bool) -> Self {
		self.secret = secret;
		self
	}

	pub fn watch(mut self, watch: bool) -> Self {
		self.watch = watch;
		self
	}

	pub fn multiline(mut self, multiline: bool) -> Self {
		self.multiline = multiline;
		self
	}
}

/// What the keyboard reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
	/// The text or caret changed while the request was active.
	Text { text: String, cursor: usize },
	/// The user accepted (`ok`) or cancelled. A cancel carries no text.
	Done { ok: bool, text: String },
}

/// The request directory, shared with the keyboard.
pub fn dir() -> PathBuf {
	std::env::var("CLAMKEYBOARD_ENTRY_DIR")
		.ok()
		.filter(|value| !value.is_empty())
		.map_or_else(|| PathBuf::from("/tmp/clam-keyboard"), PathBuf::from)
}

fn field<'a>(body: &'a str, key: &str) -> Option<&'a str> {
	let prefix = format!("{key}=");
	body.lines()
		.find_map(|line| line.strip_prefix(prefix.as_str()))
}

/// A value in a `key=value` file is one line. A backslash escapes a backslash
/// and a newline, which only a multiline request can carry; the keyboard
/// decodes the same way.
fn encode(text: &str) -> String {
	let mut out = String::with_capacity(text.len());
	for ch in text.chars() {
		match ch {
			'\\' => out.push_str("\\\\"),
			'\n' => out.push_str("\\n"),
			'\r' => {}
			_ => out.push(ch),
		}
	}
	out
}

fn decode(text: &str) -> String {
	let mut out = String::with_capacity(text.len());
	let mut chars = text.chars();
	while let Some(ch) = chars.next() {
		if ch != '\\' {
			out.push(ch);
			continue;
		}
		match chars.next() {
			Some('n') => out.push('\n'),
			Some('\\') => out.push('\\'),
			Some(other) => {
				out.push('\\');
				out.push(other);
			}
			None => out.push('\\'),
		}
	}
	out
}

fn id_for(now: SystemTime) -> String {
	format!(
		"{}-{:x}",
		std::process::id(),
		now.duration_since(SystemTime::UNIX_EPOCH)
			.map(|value| value.as_nanos())
			.unwrap_or(0)
	)
}

fn write_atomic(dir: &Path, name: &str, body: &str) -> bool {
	let temporary = dir.join(format!("{name}.tmp.{}", std::process::id()));
	if std::fs::write(&temporary, body).is_err() {
		return false;
	}
	std::fs::rename(&temporary, dir.join(name)).is_ok()
}

fn remove_if_ours(dir: &Path, name: &str, id: &str) {
	let path = dir.join(name);
	let Ok(body) = std::fs::read_to_string(&path) else {
		return;
	};
	if field(&body, "id").map(str::trim) == Some(id) {
		let _ = std::fs::remove_file(path);
	}
}

/// One request, from the files that announce it to the reply that ends it.
pub struct Session {
	id: String,
	dir: PathBuf,
	/// The request may carry newlines, so its values are escaped.
	multiline: bool,
	/// The last text and caret reported, so a poll does not repeat them.
	seen: Option<(String, usize)>,
	done: bool,
}

impl Session {
	/// Ask for text. `None` means no keyboard is running.
	pub fn start(request: Request) -> Option<Self> {
		let dir = dir();
		if std::fs::create_dir_all(&dir).is_err() {
			return None;
		}
		let id = id_for(SystemTime::now());
		// The compositor uses this marker to let the keyboard's panel show
		// while a request has no Wayland text field behind it.
		if std::fs::write(dir.join("entry-active"), format!("{id}\n")).is_err() {
			return None;
		}
		let body = format!(
			"id={id}\nprompt={}\ncursor={}\ntext={}\n{}{}{}",
			request.prompt.replace(['\n', '\r'], " "),
			request.cursor.as_str(),
			request.text.replace(['\n', '\r'], " "),
			if request.secret { "secret=1\n" } else { "" },
			if request.watch { "watch=1\n" } else { "" },
			if request.multiline {
				"multiline=1\n"
			} else {
				""
			},
		);
		if !write_atomic(&dir, "request", &body) {
			let _ = std::fs::remove_file(dir.join("entry-active"));
			return None;
		}
		Some(Self {
			id,
			dir,
			multiline: request.multiline,
			seen: None,
			done: false,
		})
	}

	/// Replace the field while the request is active. The keyboard keeps its
	/// caret at `cursor`, a byte offset into `text`.
	pub fn set_text(&self, text: &str, cursor: usize) {
		if self.done {
			return;
		}
		let value = if self.multiline {
			encode(text)
		} else {
			text.replace(['\n', '\r'], " ")
		};
		let body = format!("id={}\ntext={}\ncursor={cursor}\n", self.id, value);
		let _ = write_atomic(&self.dir, "field", &body);
	}

	/// The next report, or `None` when nothing changed since the last poll.
	pub fn poll(&mut self) -> Option<Event> {
		if self.done {
			return None;
		}
		if let Ok(body) = std::fs::read_to_string(self.dir.join("response"))
			&& field(&body, "id").map(str::trim) == Some(self.id.as_str())
			&& let Some(status) = field(&body, "status")
		{
			let text = field(&body, "text").unwrap_or_default().to_string();
			let text = if self.multiline { decode(&text) } else { text };
			let _ = std::fs::remove_file(self.dir.join("response"));
			let _ = std::fs::remove_file(self.dir.join("live"));
			let _ = std::fs::remove_file(self.dir.join("entry-active"));
			remove_if_ours(&self.dir, "backspace", &self.id);
			self.done = true;
			return Some(Event::Done {
				ok: status.trim() == "ok",
				text,
			});
		}
		if let Ok(body) = std::fs::read_to_string(self.dir.join("live"))
			&& field(&body, "id").map(str::trim) == Some(self.id.as_str())
			&& let Some(text) = field(&body, "text")
		{
			let text = text.to_string();
			let text = if self.multiline { decode(&text) } else { text };
			let cursor = field(&body, "cursor")
				.and_then(|value| value.trim().parse().ok())
				.unwrap_or(text.len());
			if self.seen.as_ref() != Some(&(text.clone(), cursor)) {
				self.seen = Some((text.clone(), cursor));
				return Some(Event::Text { text, cursor });
			}
		}
		None
	}

	/// Whether backspace was pressed at the start of the line since the last
	/// call. Only a watch request reports it; the keyboard leaves its field
	/// alone, so the applet must load the joined line with `set_text`.
	pub fn take_backspace(&self) -> bool {
		if self.done {
			return false;
		}
		let path = self.dir.join("backspace");
		let Ok(body) = std::fs::read_to_string(&path) else {
			return false;
		};
		let _ = std::fs::remove_file(&path);
		field(&body, "id").map(str::trim) == Some(self.id.as_str())
	}

	/// Stop waiting for the request. The keyboard closes itself when it sees
	/// the cancel; removing the marker is what lets the compositor drop its
	/// panel.
	pub fn cancel(&mut self) {
		let waiting = !self.done;
		self.done = true;
		if waiting {
			let temporary = self.dir.join(format!("cancel.tmp.{}", std::process::id()));
			if std::fs::write(&temporary, format!("id={}\n", self.id)).is_ok() {
				let _ = std::fs::rename(&temporary, self.dir.join("cancel"));
			}
		}
		remove_if_ours(&self.dir, "entry-active", &self.id);
		remove_if_ours(&self.dir, "request", &self.id);
		remove_if_ours(&self.dir, "field", &self.id);
		remove_if_ours(&self.dir, "live", &self.id);
		remove_if_ours(&self.dir, "backspace", &self.id);
	}
}

impl Drop for Session {
	fn drop(&mut self) {
		self.cancel();
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn scratch(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!(
			"clam-applet-keyboard-{}-{name}",
			std::process::id()
		));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		std::fs::write(dir.join("ready"), b"ready").unwrap();
		dir
	}

	#[test]
	fn a_watch_request_publishes_text_and_cursor() {
		let dir = scratch("watch");
		// SAFETY: the tests in this crate that read this variable take turns by
		// using a distinct directory name, and this is the only reader here.
		unsafe {
			std::env::set_var("CLAMKEYBOARD_ENTRY_DIR", &dir);
		}
		let mut session = Session::start(Request::new("Line 1", "one").watch(true)).expect("start");
		let request = std::fs::read_to_string(dir.join("request")).unwrap();
		assert!(request.contains("watch=1"));
		assert!(request.contains("cursor=end"));

		std::fs::write(dir.join("live"), "id=wrong\ntext=nope\n").unwrap();
		assert_eq!(session.poll(), None);
		std::fs::write(
			dir.join("live"),
			format!("id={}\ntext=one!\ncursor=3\n", session.id),
		)
		.unwrap();
		assert_eq!(
			session.poll(),
			Some(Event::Text {
				text: String::from("one!"),
				cursor: 3
			})
		);

		session.set_text("two", 1);
		let field = std::fs::read_to_string(dir.join("field")).unwrap();
		assert!(field.contains("text=two"));
		assert!(field.contains("cursor=1"));

		std::fs::write(
			dir.join("response"),
			format!("id={}\nstatus=ok\ntext=two\n", session.id),
		)
		.unwrap();
		assert_eq!(
			session.poll(),
			Some(Event::Done {
				ok: true,
				text: String::from("two")
			})
		);
		assert_eq!(session.poll(), None);

		drop(session);
		unsafe {
			std::env::remove_var("CLAMKEYBOARD_ENTRY_DIR");
		}
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn a_backspace_at_the_start_is_consumed_once() {
		let dir = scratch("backspace");
		let session = Session {
			id: String::from("mine"),
			dir: dir.clone(),
			multiline: false,
			seen: None,
			done: false,
		};
		assert!(!session.take_backspace());
		std::fs::write(dir.join("backspace"), "id=someone-else\n").unwrap();
		assert!(!session.take_backspace());
		std::fs::write(dir.join("backspace"), "id=mine\n").unwrap();
		assert!(session.take_backspace());
		assert!(!session.take_backspace());
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn a_multiline_request_escapes_its_newlines() {
		let dir = scratch("multiline");
		// SAFETY: same as above: the tests here use distinct directories.
		unsafe {
			std::env::set_var("CLAMKEYBOARD_ENTRY_DIR", &dir);
		}
		let mut session =
			Session::start(Request::new("Doc", "one").watch(true).multiline(true)).expect("start");
		let request = std::fs::read_to_string(dir.join("request")).unwrap();
		assert!(request.contains("multiline=1"));

		std::fs::write(
			dir.join("live"),
			format!("id={}\ntext=one\\ntwo\ncursor=4\n", session.id),
		)
		.unwrap();
		assert_eq!(
			session.poll(),
			Some(Event::Text {
				text: String::from("one\ntwo"),
				cursor: 4
			})
		);

		session.set_text("a\\b", 0);
		let field = std::fs::read_to_string(dir.join("field")).unwrap();
		assert!(field.contains("text=a\\\\b"));

		drop(session);
		unsafe {
			std::env::remove_var("CLAMKEYBOARD_ENTRY_DIR");
		}
		let _ = std::fs::remove_dir_all(&dir);
	}
}
