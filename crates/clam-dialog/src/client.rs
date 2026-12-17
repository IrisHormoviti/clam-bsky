//! Blocking client for the shell's dialog socket.
//!
//! A session is one conversation: `show` opens or replaces the dialog and the
//! same connection stays open for the next view. Closing the session removes
//! its marker and lets the compositor freeze the shell again after a guest.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::protocol::{ClientMessage, DialogRequest, DialogUpdate, ServerEvent};
use crate::socket::{host_pid_path, session_marker_path, shell_pid_path, socket_path};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, thiserror::Error)]
pub enum DialogError {
	#[error("dialog transport: {0}")]
	Io(#[from] std::io::Error),
	#[error("dialog protocol: {0}")]
	Json(#[from] serde_json::Error),
	#[error("the shell is busy with another dialog")]
	Busy,
	#[error("the shell is not running")]
	NotRunning,
	#[error("the dialog was closed")]
	Closed,
	#[error("the dialog was cancelled")]
	Cancelled,
	#[error("dialog error: {0}")]
	Shell(String),
}

pub struct DialogSession {
	writer: UnixStream,
	reader: BufReader<UnixStream>,
	marker: SessionMarker,
}

impl DialogSession {
	pub fn connect() -> Result<Self, DialogError> {
		let marker = SessionMarker::create();
		wake_shell();
		ensure_host();
		let path = socket_path();
		let deadline = Instant::now() + CONNECT_TIMEOUT;
		let stream = loop {
			match UnixStream::connect(&path) {
				Ok(stream) => break stream,
				Err(error) if Instant::now() < deadline => {
					let _ = error;
					std::thread::sleep(Duration::from_millis(100));
				}
				Err(error) => {
					return Err(if error.kind() == std::io::ErrorKind::NotFound {
						DialogError::NotRunning
					} else {
						DialogError::Io(error)
					});
				}
			}
		};
		let reader = BufReader::new(stream.try_clone()?);
		Ok(Self {
			writer: stream,
			reader,
			marker,
		})
	}

	/// Send a view and wait until the shell says it is on screen.
	pub fn show(&mut self, request: &DialogRequest) -> Result<(), DialogError> {
		self.send(&ClientMessage::Show(request.clone()))?;
		loop {
			match self.wait()? {
				ServerEvent::Shown => return Ok(()),
				ServerEvent::Busy => return Err(DialogError::Busy),
				ServerEvent::Closed => return Err(DialogError::Closed),
				ServerEvent::Error { message } => return Err(DialogError::Shell(message)),
				_ => {}
			}
		}
	}

	pub fn update(&mut self, update: DialogUpdate) -> Result<(), DialogError> {
		self.send(&ClientMessage::Update(update))
	}

	pub fn update_text(&mut self, text: impl Into<String>) -> Result<(), DialogError> {
		self.update(DialogUpdate {
			text: Some(text.into()),
			..DialogUpdate::default()
		})
	}

	pub fn close(&mut self) -> Result<(), DialogError> {
		self.send(&ClientMessage::Close)
	}

	pub fn wait(&mut self) -> Result<ServerEvent, DialogError> {
		let mut line = String::new();
		let read = self.reader.read_line(&mut line)?;
		if read == 0 {
			return Err(DialogError::Closed);
		}
		Ok(serde_json::from_str(line.trim_end())?)
	}

	/// Show a question/list/message and return the chosen answer id.
	pub fn ask(&mut self, request: &DialogRequest) -> Result<String, DialogError> {
		self.show(request)?;
		loop {
			match self.wait()? {
				ServerEvent::Answer { id, .. } => return Ok(id),
				ServerEvent::Cancelled => return Err(DialogError::Cancelled),
				ServerEvent::Closed => return Err(DialogError::Closed),
				ServerEvent::Error { message } => return Err(DialogError::Shell(message)),
				_ => {}
			}
		}
	}

	/// Show a number picker and return the field values on OK.
	pub fn ask_number(&mut self, request: &DialogRequest) -> Result<Vec<i64>, DialogError> {
		self.show(request)?;
		loop {
			match self.wait()? {
				ServerEvent::Answer { values, .. } => return Ok(values),
				ServerEvent::Cancelled => return Err(DialogError::Cancelled),
				ServerEvent::Closed => return Err(DialogError::Closed),
				ServerEvent::Error { message } => return Err(DialogError::Shell(message)),
				_ => {}
			}
		}
	}

	/// Show the keyboard input dialog and return the entered text.
	pub fn ask_input(&mut self, request: &DialogRequest) -> Result<String, DialogError> {
		self.show(request)?;
		loop {
			match self.wait()? {
				ServerEvent::Input { text } => return Ok(text),
				ServerEvent::Cancelled => return Err(DialogError::Cancelled),
				ServerEvent::Closed => return Err(DialogError::Closed),
				ServerEvent::Error { message } => return Err(DialogError::Shell(message)),
				_ => {}
			}
		}
	}

	fn send(&mut self, message: &ClientMessage) -> Result<(), DialogError> {
		let mut bytes = serde_json::to_vec(message)?;
		bytes.push(b'\n');
		self.writer.write_all(&bytes)?;
		self.writer.flush()?;
		Ok(())
	}
}

impl Drop for DialogSession {
	fn drop(&mut self) {
		let _ = self.close();
		self.marker.remove();
	}
}

struct SessionMarker {
	path: PathBuf,
	pid: u32,
}

impl SessionMarker {
	fn create() -> Self {
		let path = session_marker_path();
		let pid = std::process::id();
		let stamp = SystemTime::now()
			.duration_since(UNIX_EPOCH)
			.map(|elapsed| elapsed.as_nanos())
			.unwrap_or(0);
		if let Some(parent) = path.parent() {
			let _ = std::fs::create_dir_all(parent);
		}
		let temporary = path.with_extension(format!("tmp.{pid}"));
		if std::fs::write(&temporary, format!("{pid}\n{stamp}\n")).is_ok() {
			let _ = std::fs::rename(&temporary, &path);
		}
		Self { path, pid }
	}

	fn remove(&self) {
		let Ok(content) = std::fs::read_to_string(&self.path) else {
			return;
		};
		if content
			.lines()
			.next()
			.is_some_and(|line| line.trim() == self.pid.to_string())
		{
			let _ = std::fs::remove_file(&self.path);
		}
	}
}

/// Resume a shell that the compositor stopped for a guest. Harmless when the
/// shell is already running.
pub fn wake_shell() {
	let Ok(pid) = std::fs::read_to_string(shell_pid_path()) else {
		return;
	};
	let Ok(pid) = pid.trim().parse::<i32>() else {
		return;
	};
	if pid <= 1 {
		return;
	}
	let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
	if !comm.trim().contains("clam-shell") {
		return;
	}
	unsafe {
		libc::kill(pid, libc::SIGCONT);
	}
}

/// Start the dialog host when nobody is serving the dialog socket.
///
/// The host is a small on-demand process that draws the same `DialogScreen`
/// the Home Menu does; the launcher sets up its environment. If the host is
/// already running, this does nothing and the caller's connect loop talks to
/// it.
fn ensure_host() {
	if host_alive() {
		return;
	}
	let launcher = std::env::var_os("CLAM_DIALOG_HOST_BIN")
		.filter(|value| !value.is_empty())
		.unwrap_or_else(|| "/usr/bin/clam-shell".into());
	let launcher = std::path::PathBuf::from(launcher);
	if !launcher.is_file() {
		return;
	}
	let log = host_log_path();
	if let Some(parent) = log.parent() {
		let _ = std::fs::create_dir_all(parent);
	}
	let log = std::fs::OpenOptions::new()
		.create(true)
		.append(true)
		.open(&log)
		.ok();
	let mut command = std::process::Command::new(launcher);
	command.arg("--dialog-host");
	// The launcher is the Home Menu by default; a dialog host is a library
	// applet and gets the small slice. It is the shell's dialog window, not an
	// applet or guest launched by the caller, so drop the caller's launch
	// markers: the compositor must keep it above applets and guests.
	command.env("CLAM_CGROUP_ROLE", "libapplet");
	for key in [
		"CLAM_APPLET",
		"CLAM_APPLET_GUEST",
		"CLAM_APPLET_NAME",
		"CLAM_APPLET_ITEM",
		"CLAM_GUEST",
		"CLAM_SPAN_OUTPUTS",
		"CLAM_WINDOW_ORDER",
		"CLAM_SUSPENDABLE",
		"CLAM_SAVESTATE",
		"CLAM_LOAD_STATE",
		"CLAM_MEMORY",
		"CLAM_NEAREST",
		"HISHELL_APP_ITEM",
		"HISHELL_APP_NAME",
	] {
		command.env_remove(key);
	}
	command.stdin(std::process::Stdio::null());
	match log {
		Some(file) => match file.try_clone() {
			Ok(error) => {
				command.stdout(std::process::Stdio::from(file));
				command.stderr(std::process::Stdio::from(error));
			}
			Err(_) => {
				command.stdout(std::process::Stdio::from(file));
			}
		},
		None => {
			command.stdout(std::process::Stdio::null());
			command.stderr(std::process::Stdio::null());
		}
	}
	let _ = command.spawn();
}

/// Whether the recorded host is still a dialog host.
fn host_alive() -> bool {
	let Ok(text) = std::fs::read_to_string(host_pid_path()) else {
		return false;
	};
	let Ok(pid) = text.trim().parse::<i32>() else {
		return false;
	};
	if pid <= 1 {
		return false;
	}
	let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
		return false;
	};
	cmdline
		.split(|byte| *byte == 0)
		.any(|argument| argument == b"--dialog-host")
}

fn host_log_path() -> std::path::PathBuf {
	let dir = std::env::var_os("CLAM_LOG_DIR")
		.filter(|value| !value.is_empty())
		.map(std::path::PathBuf::from)
		.unwrap_or_else(|| std::path::PathBuf::from("/state/var/log"));
	if dir.is_dir() {
		dir.join("clam-dialog-host.log")
	} else {
		std::env::temp_dir().join("clam-dialog-host.log")
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::protocol::DialogAnswer;
	use std::io::{BufRead, BufReader, Write};
	use std::os::unix::net::UnixListener;
	use std::sync::Mutex;
	use std::sync::mpsc;

	/// The socket paths live in the environment, so these tests take turns.
	static ENV: Mutex<()> = Mutex::new(());

	fn serve(listener: UnixListener, seen: mpsc::Sender<ClientMessage>) {
		let (mut stream, _) = listener.accept().expect("a client connects");
		let mut reader = BufReader::new(stream.try_clone().expect("clone the stream"));
		let mut line = String::new();
		while reader.read_line(&mut line).expect("read a message") > 0 {
			let message: ClientMessage = serde_json::from_str(line.trim_end()).expect("parse");
			seen.send(message.clone()).expect("record");
			match message {
				ClientMessage::Show(_) => {
					writeln!(stream, r#"{{"event":"shown"}}"#).expect("write");
					stream.flush().expect("flush");
				}
				ClientMessage::Update(_) => {}
				ClientMessage::Close => {
					writeln!(stream, r#"{{"event":"closed"}}"#).expect("write");
					stream.flush().expect("flush");
					break;
				}
			}
			line.clear();
		}
	}

	#[test]
	fn a_session_shows_updates_and_closes() {
		let _env = ENV.lock().unwrap();
		let root = std::env::temp_dir().join(format!("clam-dialog-session-{}", std::process::id()));
		std::fs::create_dir_all(&root).expect("scratch dir");
		let socket = root.join("dialog.sock");
		let pid = root.join("shell.pid");
		let manager = root.join("manager");
		std::fs::write(&pid, b"").expect("empty pid");
		// SAFETY: this is the only test in the crate that reads these paths, and
		// it removes them again before returning.
		unsafe {
			std::env::set_var("CLAM_DIALOG_SOCKET", &socket);
			std::env::set_var("CLAM_SHELL_PID", &pid);
			std::env::set_var("CLAM_APP_MANAGER_DIR", &manager);
		}

		let listener = UnixListener::bind(&socket).expect("bind");
		let (seen, messages) = mpsc::channel();
		let server = std::thread::spawn(move || serve(listener, seen));

		let mut session = DialogSession::connect().expect("connect");
		assert!(session_marker_path().is_file(), "the marker is written");
		let request = DialogRequest::question("Forget?", vec![DialogAnswer::new("yes", "Yes")]);
		session.show(&request).expect("show");
		session.update_text("Updated").expect("update");
		session.close().expect("close");
		assert_eq!(session.wait().expect("closed"), ServerEvent::Closed);

		drop(session);
		server.join().expect("server");
		let seen: Vec<ClientMessage> = messages.try_iter().collect();
		assert!(matches!(seen[0], ClientMessage::Show(_)));
		assert!(matches!(seen[1], ClientMessage::Update(_)));
		assert_eq!(seen[2], ClientMessage::Close);
		assert!(!session_marker_path().exists(), "the marker is removed");

		unsafe {
			std::env::remove_var("CLAM_DIALOG_SOCKET");
			std::env::remove_var("CLAM_SHELL_PID");
			std::env::remove_var("CLAM_APP_MANAGER_DIR");
		}
		std::fs::remove_dir_all(&root).ok();
	}

	#[test]
	fn a_cancelled_question_is_not_a_transport_error() {
		let _env = ENV.lock().unwrap();
		let root = std::env::temp_dir().join(format!("clam-dialog-cancel-{}", std::process::id()));
		std::fs::create_dir_all(&root).expect("scratch dir");
		let socket = root.join("dialog.sock");
		unsafe {
			std::env::set_var("CLAM_DIALOG_SOCKET", &socket);
			std::env::set_var("CLAM_APP_MANAGER_DIR", root.join("manager"));
		}
		let listener = UnixListener::bind(&socket).expect("bind");
		let server = std::thread::spawn(move || {
			let (mut stream, _) = listener.accept().expect("accept");
			let mut reader = BufReader::new(stream.try_clone().expect("clone"));
			let mut line = String::new();
			reader.read_line(&mut line).expect("show");
			writeln!(stream, r#"{{"event":"shown"}}"#).expect("shown");
			writeln!(stream, r#"{{"event":"cancelled"}}"#).expect("cancelled");
			stream.flush().expect("flush");
		});

		let mut session = DialogSession::connect().expect("connect");
		let request = DialogRequest::question("Forget?", vec![DialogAnswer::new("yes", "Yes")]);
		assert!(matches!(session.ask(&request), Err(DialogError::Cancelled)));
		drop(session);
		server.join().expect("server");
		unsafe {
			std::env::remove_var("CLAM_DIALOG_SOCKET");
			std::env::remove_var("CLAM_APP_MANAGER_DIR");
		}
		std::fs::remove_dir_all(&root).ok();
	}
}
