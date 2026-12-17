//! The parts every self-contained settings applet needs.
//!
//! A compiled-UI applet creates its own windows and owns its Slint state; what
//! it still shares with the others is the session plumbing: the `applet-ready`
//! marker the session waits on, the compositor action socket it announces,
//! and a pad reader whose hotplug probe stays off the UI thread.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use clam_applet::actions::{Event as ActionEvent, Listener};

/// Where the session and the applets exchange their markers.
pub fn app_manager_dir() -> PathBuf {
	std::env::var_os("CLAM_APP_MANAGER_DIR")
		.filter(|value| !value.is_empty())
		.map(PathBuf::from)
		.unwrap_or_else(|| {
			std::env::var_os("XDG_RUNTIME_DIR")
				.filter(|value| !value.is_empty())
				.map(|dir| PathBuf::from(dir).join("clam-app-manager"))
				.unwrap_or_else(|| PathBuf::from("/tmp/clam-app-manager"))
		})
}

fn ready_path() -> PathBuf {
	app_manager_dir().join("applet-ready")
}

/// Tell the session that the applet's windows exist.
pub fn mark_ready() {
	let path = ready_path();
	if let Some(parent) = path.parent() {
		let _ = std::fs::create_dir_all(parent);
	}
	let _ = std::fs::write(&path, format!("{}\n", std::process::id()));
}

/// Remove the marker as the applet goes away; the session then brings the
/// Home Menu back.
pub fn clear_ready() {
	// A newer applet may have replaced this one and written its own pid; only
	// remove the marker when it is still ours.
	let path = ready_path();
	let ours = std::fs::read_to_string(&path)
		.ok()
		.is_some_and(|text| text.trim() == std::process::id().to_string());
	if ours {
		let dir = app_manager_dir();
		let _ = std::fs::remove_file(dir.join("applet-splash-name"));
		let _ = std::fs::remove_file(dir.join("applet-splash-icon.rgba"));
		let tmp = dir.join(format!("applet-splash.tmp.{}", std::process::id()));
		if std::fs::write(&tmp, "restart\n").is_ok() {
			let _ = std::fs::rename(&tmp, dir.join("applet-splash"));
		}
		let _ = std::fs::remove_file(&path);
	}
}

/// The compositor's action socket.
fn actions_socket() -> PathBuf {
	std::env::var_os("CLAM_APPLET_ACTIONS")
		.filter(|value| !value.is_empty())
		.map(PathBuf::from)
		.unwrap_or_else(|| {
			std::env::var_os("XDG_RUNTIME_DIR")
				.filter(|value| !value.is_empty())
				.map(|dir| PathBuf::from(dir).join("ui-applet.sock"))
				.unwrap_or_else(|| PathBuf::from("/run/clam/ui-applet.sock"))
		})
}

/// The announced action socket, kept alive for the applet's lifetime.
pub struct Actions {
	_listener: Listener,
	events: Receiver<ActionEvent>,
}

impl Actions {
	pub fn start() -> Option<Self> {
		let (mut listener, events) = Listener::start(actions_socket())?;
		listener.announce();
		Some(Self {
			_listener: listener,
			events,
		})
	}

	/// The system actions that arrived since the last poll.
	pub fn poll(&mut self) -> Vec<String> {
		let mut actions = Vec::new();
		while let Ok(ActionEvent::Action(action)) = self.events.try_recv() {
			actions.push(action);
		}
		actions
	}
}

/// The pad plus the off-thread hotplug probe the shell uses.
pub struct PadInput {
	pad: clam_input::Pad,
	probe: Option<Receiver<Vec<clam_input::Probe>>>,
	probed_at: Instant,
}

impl PadInput {
	pub fn new() -> Self {
		Self {
			pad: clam_input::Pad::open(),
			probe: None,
			probed_at: Instant::now(),
		}
	}

	/// Button presses since the last poll, by the applet protocol's names.
	pub fn poll(&mut self) -> Vec<&'static str> {
		self.poll_events()
			.into_iter()
			.filter_map(|event| match event {
				Input::Button(name) => Some(name),
				Input::Axis(..) => None,
			})
			.collect()
	}

	/// Every pad event since the last poll: buttons by name and axes already
	/// scaled to -1..1. The browser needs the stick for scrolling.
	pub fn poll_events(&mut self) -> Vec<Input> {
		self.poll_probe();
		let mut events = Vec::new();
		for event in self.pad.poll() {
			match event {
				clam_input::Event::ButtonPressed(button) => {
					events.push(Input::Button(button.name()));
				}
				clam_input::Event::AxisChanged(axis, value) => {
					events.push(Input::Axis(axis.name(), value));
				}
				_ => {}
			}
		}
		events
	}

	fn poll_probe(&mut self) {
		if let Some(probe) = &self.probe {
			match probe.try_recv() {
				Ok(probes) => {
					self.probe = None;
					self.pad.adopt(probes);
				}
				Err(TryRecvError::Empty) => {}
				Err(TryRecvError::Disconnected) => self.probe = None,
			}
		}
		if self.probe.is_some() || self.probed_at.elapsed() < Duration::from_secs(2) {
			return;
		}
		self.probed_at = Instant::now();
		let known = self.pad.paths();
		let (sender, receiver) = mpsc::channel();
		std::thread::spawn(move || {
			let _ = sender.send(clam_input::Pad::probe(&known));
		});
		self.probe = Some(receiver);
	}
}

/// One pad event as the applet protocol names it.
pub enum Input {
	Button(&'static str),
	Axis(&'static str, f32),
}
