//! The compositor's action socket for the current UI process.
//!
//! The compositor owns the system keys and sends `{"action":"..."}` lines to
//! whichever process is drawing the UI: the Home Menu, or an applet host. Each
//! process binds its own socket and writes its path to a marker file; the
//! compositor reads the marker and falls back to its configured socket when
//! nobody announced.
//!
//! The marker carries the owner's pid as well as its socket, so a host that
//! exited without cleaning up cannot swallow a Return press: a dead pid means
//! the compositor uses the fallback.

use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

/// One action, as the compositor sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
	Action(String),
}

/// A UI process's action socket, announced while it owns the screen.
pub struct Listener {
	socket: PathBuf,
	owner: PathBuf,
	announced: bool,
}

impl Listener {
	/// Bind `socket` and start reading actions.
	pub fn start(socket: PathBuf) -> Option<(Self, Receiver<Event>)> {
		Self::start_at(socket, owner_path())
	}

	fn start_at(socket: PathBuf, owner: PathBuf) -> Option<(Self, Receiver<Event>)> {
		if let Some(parent) = socket.parent() {
			let _ = std::fs::create_dir_all(parent);
		}
		let _ = std::fs::remove_file(&socket);
		let listener = UnixListener::bind(&socket).ok()?;
		let _ = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600));
		let (events, receiver) = mpsc::channel();
		thread::Builder::new()
			.name("clam-actions".into())
			.spawn(move || accept_loop(listener, events))
			.ok()?;
		eprintln!("clam-ui: action socket at {}", socket.display());
		Some((
			Self {
				socket,
				owner,
				announced: false,
			},
			receiver,
		))
	}

	/// Take over the compositor's actions. Called when this process starts
	/// drawing the UI, and again if the marker is lost.
	pub fn announce(&mut self) {
		if let Some(parent) = self.owner.parent() {
			let _ = std::fs::create_dir_all(parent);
		}
		let temporary = self.owner.with_extension("tmp");
		let text = format!("{}\n{}\n", std::process::id(), self.socket.display());
		if std::fs::write(&temporary, text).is_ok()
			&& std::fs::rename(&temporary, &self.owner).is_ok()
		{
			self.announced = true;
		}
	}

	/// Keep the marker ours while nobody else lives on screen. A marker owned
	/// by a live process is left alone, so a resident Home Menu does not steal
	/// the actions from an applet host.
	pub fn ensure_owner(&mut self) {
		if self.announced && owner_is_alive(&self.owner, &self.socket) {
			return;
		}
		self.announced = false;
		if let Some((pid, path)) = read_owner(&self.owner)
			&& path != self.socket
			&& pid_alive(pid)
		{
			return;
		}
		self.announce();
	}

	/// Give the actions back without dropping the socket.
	pub fn release_owner(&mut self) {
		if !self.announced {
			return;
		}
		self.announced = false;
		if owner_points_to(&self.owner, &self.socket) {
			let _ = std::fs::remove_file(&self.owner);
		}
	}

	pub fn socket(&self) -> &Path {
		&self.socket
	}
}

impl Drop for Listener {
	fn drop(&mut self) {
		self.release_owner();
		let _ = std::fs::remove_file(&self.socket);
	}
}

/// Where the owner marker lives. `CLAM_UI_OWNER` overrides it for a test.
pub fn owner_path() -> PathBuf {
	std::env::var_os("CLAM_UI_OWNER")
		.filter(|value| !value.is_empty())
		.map(PathBuf::from)
		.unwrap_or_else(|| {
			std::env::var_os("XDG_RUNTIME_DIR")
				.filter(|value| !value.is_empty())
				.map(|dir| PathBuf::from(dir).join("ui-owner"))
				.unwrap_or_else(|| PathBuf::from("/run/clam/ui-owner"))
		})
}

/// Whether the marker is ours and our pid is alive.
fn owner_is_alive(owner: &Path, socket: &Path) -> bool {
	let Some((pid, path)) = read_owner(owner) else {
		return false;
	};
	path == socket && pid_alive(pid)
}

/// Whether `socket` is the process the compositor is talking to right now.
pub fn is_owner(socket: &Path) -> bool {
	let Some((pid, path)) = read_owner(&owner_path()) else {
		return false;
	};
	path == socket && pid == std::process::id() as i32 && pid_alive(pid)
}

/// Whether the marker names our socket (whether or not the pid is alive).
fn owner_points_to(owner: &Path, socket: &Path) -> bool {
	read_owner(owner).is_some_and(|(_, path)| path == socket)
}

fn read_owner(owner: &Path) -> Option<(i32, PathBuf)> {
	let text = std::fs::read_to_string(owner).ok()?;
	let mut lines = text.lines();
	let pid = lines.next()?.trim().parse().ok()?;
	let path = PathBuf::from(lines.next()?.trim());
	(!path.as_os_str().is_empty()).then_some((pid, path))
}

fn pid_alive(pid: i32) -> bool {
	pid > 1 && unsafe { libc::kill(pid, 0) } == 0
}

fn accept_loop(listener: UnixListener, events: Sender<Event>) {
	for stream in listener.incoming() {
		let Ok(stream) = stream else {
			continue;
		};
		let events = events.clone();
		thread::Builder::new()
			.name("clam-action".into())
			.spawn(move || read_actions(stream, events))
			.ok();
	}
}

fn read_actions(stream: std::os::unix::net::UnixStream, events: Sender<Event>) {
	let reader = BufReader::new(stream);
	for line in reader.lines() {
		let Ok(line) = line else {
			break;
		};
		let line = line.trim();
		if line.is_empty() {
			continue;
		}
		let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
			continue;
		};
		let Some(action) = value.get("action").and_then(|value| value.as_str()) else {
			continue;
		};
		if events.send(Event::Action(action.to_string())).is_err() {
			break;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::io::Write;
	use std::time::Duration;

	fn temporary(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!("clam-actions-{}-{name}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).unwrap();
		dir
	}

	#[test]
	fn a_framed_action_arrives_as_an_event() {
		let dir = temporary("event");
		let socket = dir.join("ui.sock");
		let owner = dir.join("ui-owner");

		let (mut listener, events) =
			Listener::start_at(socket.clone(), owner.clone()).expect("bind");
		listener.announce();
		assert!(owner.is_file());

		let mut stream = std::os::unix::net::UnixStream::connect(&socket).unwrap();
		stream.write_all(b"{\"action\":\"return\"}\n").unwrap();
		assert_eq!(
			events.recv_timeout(Duration::from_secs(5)).unwrap(),
			Event::Action(String::from("return"))
		);
		drop(listener);
		assert!(!owner.is_file());
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn a_dead_owner_is_replaced_and_a_live_one_is_not() {
		let dir = temporary("dead");
		let socket = dir.join("ui.sock");
		let owner = dir.join("ui-owner");
		let (mut listener, _events) =
			Listener::start_at(socket.clone(), owner.clone()).expect("bind");

		listener.announce();
		assert_eq!(read_owner(&owner).unwrap().0, std::process::id() as i32);

		// A dead pid must not block the marker from being rewritten.
		std::fs::write(&owner, format!("999999\n{}\n", socket.display())).unwrap();
		listener.ensure_owner();
		assert_eq!(read_owner(&owner).unwrap().0, std::process::id() as i32);

		// A live owner is left alone.
		let other = dir.join("other.sock");
		std::fs::write(
			&owner,
			format!("{}\n{}\n", std::process::id(), other.display()),
		)
		.unwrap();
		listener.ensure_owner();
		assert_eq!(read_owner(&owner).unwrap().1, other);

		let _ = std::fs::remove_dir_all(&dir);
	}
}
