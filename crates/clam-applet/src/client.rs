//! Blocking client for the shell's applet socket.
//!
//! A session is one conversation: `open` declares the surfaces and the same
//! connection stays open for every property, callback and move until `close`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::protocol::{ClientMessage, Placement, ServerEvent, SurfaceRequest};
use crate::socket::socket_path;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, thiserror::Error)]
pub enum AppletError {
	#[error("applet transport: {0}")]
	Io(#[from] std::io::Error),
	#[error("applet protocol: {0}")]
	Json(#[from] serde_json::Error),
	#[error("the shell is busy with another applet")]
	Busy,
	#[error("the shell is not running")]
	NotRunning,
	#[error("the applet session was closed")]
	Closed,
	#[error("applet error: {0}")]
	Shell(String),
}

pub struct AppletSession {
	writer: UnixStream,
	reader: BufReader<UnixStream>,
}

impl AppletSession {
	pub fn connect() -> Result<Self, AppletError> {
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
						AppletError::NotRunning
					} else {
						AppletError::Io(error)
					});
				}
			}
		};
		let reader = BufReader::new(stream.try_clone()?);
		Ok(Self {
			writer: stream,
			reader,
		})
	}

	/// Declare the surfaces and wait until the shell says the first is on
	/// screen.
	pub fn open(&mut self, surfaces: Vec<SurfaceRequest>) -> Result<(), AppletError> {
		self.send(&ClientMessage::Open { surfaces })?;
		loop {
			match self.wait()? {
				ServerEvent::Hosted => return Ok(()),
				ServerEvent::Busy => return Err(AppletError::Busy),
				ServerEvent::Closed => return Err(AppletError::Closed),
				ServerEvent::Error { message } => return Err(AppletError::Shell(message)),
				_ => {}
			}
		}
	}

	pub fn set(
		&mut self,
		surface: impl Into<String>,
		name: impl Into<String>,
		value: Value,
	) -> Result<(), AppletError> {
		self.send(&ClientMessage::Set {
			surface: surface.into(),
			name: name.into(),
			value,
		})
	}

	pub fn invoke(
		&mut self,
		surface: impl Into<String>,
		name: impl Into<String>,
		args: Vec<Value>,
	) -> Result<(), AppletError> {
		self.send(&ClientMessage::Invoke {
			surface: surface.into(),
			name: name.into(),
			args,
		})
	}

	pub fn move_surface(
		&mut self,
		surface: impl Into<String>,
		placement: Placement,
	) -> Result<(), AppletError> {
		self.send(&ClientMessage::Move {
			surface: surface.into(),
			placement,
		})
	}

	pub fn show_surface(
		&mut self,
		surface: impl Into<String>,
		visible: bool,
	) -> Result<(), AppletError> {
		self.send(&ClientMessage::Show {
			surface: surface.into(),
			visible,
		})
	}

	pub fn attach(
		&mut self,
		name: impl Into<String>,
		placement: Placement,
	) -> Result<(), AppletError> {
		self.send(&ClientMessage::Surface {
			name: name.into(),
			placement,
		})
	}

	pub fn visualizer(
		&mut self,
		mode: impl Into<String>,
		params: Option<Value>,
	) -> Result<(), AppletError> {
		self.send(&ClientMessage::Visualizer {
			mode: mode.into(),
			params,
		})
	}

	pub fn levels(&mut self, bands: Vec<f32>) -> Result<(), AppletError> {
		self.send(&ClientMessage::Levels { bands })
	}

	pub fn close(&mut self) -> Result<(), AppletError> {
		self.send(&ClientMessage::Close)
	}

	pub fn wait(&mut self) -> Result<ServerEvent, AppletError> {
		let mut line = String::new();
		loop {
			match self.reader.read_line(&mut line) {
				Ok(0) => return Err(AppletError::Closed),
				Ok(_) => return Ok(serde_json::from_str(line.trim_end())?),
				Err(error)
					if error.kind() == std::io::ErrorKind::WouldBlock
						|| error.kind() == std::io::ErrorKind::TimedOut => {}
				Err(error) => return Err(error.into()),
			}
		}
	}

	/// Bound how long [`Self::try_wait`] blocks, so an applet can animate
	/// between events.
	pub fn set_timeout(&self, timeout: Duration) -> Result<(), AppletError> {
		self.reader.get_ref().set_read_timeout(Some(timeout))?;
		Ok(())
	}

	/// Wait for the next event, returning `None` on the read timeout so the
	/// caller can keep drawing.
	pub fn try_wait(&mut self) -> Result<Option<ServerEvent>, AppletError> {
		let mut line = String::new();
		match self.reader.read_line(&mut line) {
			Ok(0) => Err(AppletError::Closed),
			Ok(_) => Ok(Some(serde_json::from_str(line.trim_end())?)),
			Err(error)
				if error.kind() == std::io::ErrorKind::WouldBlock
					|| error.kind() == std::io::ErrorKind::TimedOut =>
			{
				Ok(None)
			}
			Err(error) => Err(error.into()),
		}
	}

	fn send(&mut self, message: &ClientMessage) -> Result<(), AppletError> {
		let mut bytes = serde_json::to_vec(message)?;
		bytes.push(b'\n');
		self.writer.write_all(&bytes)?;
		self.writer.flush()?;
		Ok(())
	}
}

impl Drop for AppletSession {
	fn drop(&mut self) {
		let _ = self.close();
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::protocol::{ClientMessage, Placement, ServerEvent, SurfaceRequest};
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
			match &message {
				ClientMessage::Open { .. } => {
					seen.send(message).expect("record");
					writeln!(stream, r#"{{"event":"hosted"}}"#).expect("write");
					stream.flush().expect("flush");
				}
				ClientMessage::Close => {
					seen.send(message).expect("record");
					writeln!(stream, r#"{{"event":"closed"}}"#).expect("write");
					stream.flush().expect("flush");
					break;
				}
				_ => {
					seen.send(message).expect("record");
				}
			}
			line.clear();
		}
	}

	#[test]
	fn a_session_opens_sets_and_closes() {
		let _env = ENV.lock().unwrap();
		let root = std::env::temp_dir().join(format!("clam-applet-session-{}", std::process::id()));
		std::fs::create_dir_all(&root).expect("scratch dir");
		let socket = root.join("applet.sock");
		// SAFETY: the environment mutex makes this the only reader in the crate.
		unsafe {
			std::env::set_var("CLAM_APPLET_SOCKET", &socket);
		}

		let listener = UnixListener::bind(&socket).expect("bind");
		let (seen, messages) = mpsc::channel();
		let server = std::thread::spawn(move || serve(listener, seen));

		let mut session = AppletSession::connect().expect("connect");
		let surfaces = vec![SurfaceRequest::new(
			"image",
			"viewer.slint",
			"ImageSurface",
			Placement::Top,
		)];
		session.open(surfaces).expect("open");
		session.set("image", "zoom", Value::from(2.0)).expect("set");
		session
			.invoke("image", "rotate", Vec::new())
			.expect("invoke");
		session
			.move_surface("image", Placement::Bottom)
			.expect("move");
		session.close().expect("close");
		assert_eq!(session.wait().expect("closed"), ServerEvent::Closed);

		drop(session);
		server.join().expect("server");
		let seen: Vec<ClientMessage> = messages.try_iter().collect();
		assert!(matches!(seen[0], ClientMessage::Open { .. }));
		assert!(matches!(seen[1], ClientMessage::Set { .. }));
		assert!(matches!(seen[2], ClientMessage::Invoke { .. }));
		assert!(matches!(seen[3], ClientMessage::Move { .. }));
		assert_eq!(seen[4], ClientMessage::Close);

		unsafe {
			std::env::remove_var("CLAM_APPLET_SOCKET");
		}
		std::fs::remove_dir_all(&root).ok();
	}

	#[test]
	fn try_wait_returns_none_on_the_timeout() {
		let _env = ENV.lock().unwrap();
		let root = std::env::temp_dir().join(format!("clam-applet-timeout-{}", std::process::id()));
		std::fs::create_dir_all(&root).expect("scratch dir");
		let socket = root.join("applet.sock");
		unsafe {
			std::env::set_var("CLAM_APPLET_SOCKET", &socket);
		}
		let listener = UnixListener::bind(&socket).expect("bind");
		let server = std::thread::spawn(move || {
			let (stream, _) = listener.accept().expect("accept");
			std::thread::sleep(std::time::Duration::from_millis(300));
			drop(stream);
		});

		let mut session = AppletSession::connect().expect("connect");
		session
			.set_timeout(std::time::Duration::from_millis(30))
			.expect("timeout");
		let started = std::time::Instant::now();
		let event = session.try_wait().expect("try_wait");
		assert!(event.is_none(), "no event arrived");
		assert!(
			started.elapsed() < std::time::Duration::from_millis(200),
			"try_wait blocked past its timeout: {:?}",
			started.elapsed()
		);
		drop(session);
		let _ = server.join();
		unsafe {
			std::env::remove_var("CLAM_APPLET_SOCKET");
		}
		std::fs::remove_dir_all(&root).ok();
	}

	#[test]
	fn a_busy_host_is_not_a_transport_error() {
		let _env = ENV.lock().unwrap();
		let root = std::env::temp_dir().join(format!("clam-applet-busy-{}", std::process::id()));
		std::fs::create_dir_all(&root).expect("scratch dir");
		let socket = root.join("applet.sock");
		unsafe {
			std::env::set_var("CLAM_APPLET_SOCKET", &socket);
		}
		let listener = UnixListener::bind(&socket).expect("bind");
		let server = std::thread::spawn(move || {
			let (mut stream, _) = listener.accept().expect("accept");
			let mut reader = BufReader::new(stream.try_clone().expect("clone"));
			let mut line = String::new();
			reader.read_line(&mut line).expect("open");
			writeln!(stream, r#"{{"event":"busy"}}"#).expect("busy");
			stream.flush().expect("flush");
		});

		let mut session = AppletSession::connect().expect("connect");
		let result = session.open(Vec::new());
		assert!(matches!(result, Err(AppletError::Busy)));
		drop(session);
		server.join().expect("server");
		unsafe {
			std::env::remove_var("CLAM_APPLET_SOCKET");
		}
		std::fs::remove_dir_all(&root).ok();
	}
}
