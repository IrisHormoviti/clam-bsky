//! The merged gamepad, read straight from evdev.
//!
//! Buttons are matched by code rather than by device, so there is nothing to
//! identify and a pad that appears later is picked up by [`Pad::rescan`]. The
//! kernel exposes the controls on more than one node, which is exactly why
//! `clam-inputd` merges them; reading every event device and filtering the
//! codes keeps that merge transparent.

use std::io::{ErrorKind, Read};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use rustix::fs::{Mode, OFlags, open};
use rustix::io::read;

use crate::{Axis, Button, Event};

const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;

/// The size of a `struct input_event` (a 64-bit timeval, then type, code and
/// value) where this runs.
const EVENT_BYTES: usize = 24;

const BTN_SOUTH: u16 = 0x130;
const BTN_EAST: u16 = 0x131;
const BTN_C: u16 = 0x132;
const BTN_NORTH: u16 = 0x133;
const BTN_WEST: u16 = 0x134;
const BTN_Z: u16 = 0x135;
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_TL2: u16 = 0x138;
const BTN_TR2: u16 = 0x139;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;

const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

/// The device ranges live in one array indexed by the ABS code.
const ABS_CODES: usize = 0x12;

pub struct Pad {
	sources: Vec<Source>,
	socket: Option<PadSocket>,
}

struct PadSocket {
	stream: UnixStream,
	buffer: Vec<u8>,
	state: SourceState,
}

impl PadSocket {
	fn connect() -> Option<Self> {
		let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
		let path = PathBuf::from(runtime).join("clam-pad.sock");
		let stream = UnixStream::connect(path).ok()?;
		stream.set_nonblocking(true).ok()?;
		let mut ranges = [(0, 0); ABS_CODES];
		ranges[ABS_X as usize] = (-32768, 32767);
		ranges[ABS_Y as usize] = (-32768, 32767);
		ranges[ABS_RX as usize] = (-32768, 32767);
		ranges[ABS_RY as usize] = (-32768, 32767);
		ranges[ABS_HAT0X as usize] = (-1, 1);
		ranges[ABS_HAT0Y as usize] = (-1, 1);
		Some(Self {
			stream,
			buffer: Vec::new(),
			state: SourceState {
				ranges,
				hat: (0, 0),
				synthetic: None,
				dpad_keys: false,
			},
		})
	}
}

/// A device identified by [`Pad::probe`], ready to be adopted.
pub struct Probe {
	path: PathBuf,
	file: std::fs::File,
	ranges: [(i32, i32); ABS_CODES],
}

struct SourceState {
	ranges: [(i32, i32); ABS_CODES],
	/// The d-pad's last hat values, so a pad that reports the d-pad only as a
	/// hat moves once per push.
	hat: (i32, i32),
	/// A d-pad press synthesised from the hat, which must be released even if
	/// the device later starts sending real `BTN_DPAD_*` keys.
	synthetic: Option<Button>,
	/// The device has sent a d-pad key at least once, so its hat is the same
	/// press and must not be reported again.
	dpad_keys: bool,
}

struct Source {
	path: PathBuf,
	file: std::fs::File,
	state: SourceState,
}

impl Pad {
	/// Open every event device there is. The buttons are filtered by code, so
	/// the touchscreen, the volume keys and a keyboard contribute nothing.
	pub fn open() -> Self {
		let mut pad = Self {
			sources: Vec::new(),
			socket: PadSocket::connect(),
		};
		pad.rescan();
		pad
	}

	/// The devices this pad already reads.
	pub fn paths(&self) -> Vec<PathBuf> {
		self.sources.iter().map(|source| source.path.clone()).collect()
	}

	/// The file descriptors to wait on.
	pub fn fds(&self) -> Vec<BorrowedFd<'_>> {
		let mut fds: Vec<BorrowedFd<'_>> = self
			.sources
			.iter()
			.map(|source| std::os::fd::AsFd::as_fd(&source.file))
			.collect();
		if let Some(socket) = &self.socket {
			fds.push(socket.stream.as_fd());
		}
		fds
	}

	/// Add event devices that have appeared since the last look.
	pub fn rescan(&mut self) {
		if self.socket.is_none() {
			self.socket = PadSocket::connect();
		}
		let known: Vec<PathBuf> = self.sources.iter().map(|source| source.path.clone()).collect();
		let probes = Self::probe(&known);
		self.adopt(probes);
	}

	/// Open and identify the event devices that are not in `known`.
	///
	/// This is the expensive half of a rescan: opening every candidate and
	/// reading its capabilities can block on a slow device for a long time.
	/// Callers that draw keep it on a helper thread and hand the result to
	/// [`Self::adopt`], so a hotplug never stalls a frame.
	pub fn probe(known: &[PathBuf]) -> Vec<Probe> {
		let mut probes = Vec::new();
		for path in input_paths() {
			if known.iter().any(|known| known == &path) {
				continue;
			}
			let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
			if let Ok(owned) = open(&path, flags, Mode::empty()) {
				let file = std::fs::File::from(owned);
				// The merged pad `clam-inputd` makes for games (SDL reads
				// it) is not the UI's source: the shell reads the raw
				// button and stick nodes directly, so a stuck or duplicated
				// virtual axis cannot shadow the hardware.
				if device_name(&file).as_deref() == Some(MERGED_PAD_NAME) {
					continue;
				}
				if !is_pad(&file) {
					continue;
				}
				let mut ranges = [(0, 0); ABS_CODES];
				for (code, range) in ranges.iter_mut().enumerate() {
					*range = read_range(&file, code as u16);
				}
				probes.push(Probe {
					path,
					file,
					ranges,
				});
			}
		}
		probes
	}

	/// Take the devices a [`Self::probe`] found.
	pub fn adopt(&mut self, probes: Vec<Probe>) {
		for probe in probes {
			if self
				.sources
				.iter()
				.any(|source| source.path == probe.path)
			{
				continue;
			}
			eprintln!("clam-input: reading the pad from {}", probe.path.display());
			self.sources.push(Source {
				path: probe.path,
				file: probe.file,
				state: SourceState {
					ranges: probe.ranges,
					hat: (0, 0),
					synthetic: None,
					dpad_keys: false,
				},
			});
		}
	}

	/// Drain every pending event.
	pub fn poll(&mut self) -> Vec<Event> {
		let mut output = Vec::new();
		let mut buffer = [0u8; EVENT_BYTES * 64];
		let mut dead: Vec<PathBuf> = Vec::new();
		for source in &mut self.sources {
			let mut batch: Vec<(u16, u16, i32)> = Vec::new();
			loop {
				let count = match read(&source.file, &mut buffer) {
					Ok(count) => count,
					Err(error) => {
						// A device that has gone away reads as an error rather
						// than as nothing to read. Drop it: event numbers are
						// reused, so the next scan has to be able to take the
						// path again.
						if error != rustix::io::Errno::WOULDBLOCK
							&& error != rustix::io::Errno::INTR
						{
							dead.push(source.path.clone());
						}
						break;
					}
				};
				if count == 0 {
					break;
				}
				for event in buffer[..count].as_chunks::<EVENT_BYTES>().0 {
					let kind = u16::from_ne_bytes([event[16], event[17]]);
					let code = u16::from_ne_bytes([event[18], event[19]]);
					let value = i32::from_ne_bytes([event[20], event[21], event[22], event[23]]);
					batch.push((kind, code, value));
				}
			}
			source.state.process_batch(&batch, &mut output);
		}
		if let Some(socket) = self.socket.as_mut() {
			let mut batch: Vec<(u16, u16, i32)> = Vec::new();
			let mut chunk = [0u8; 1024];
			let mut disconnected = false;
			loop {
				match socket.stream.read(&mut chunk) {
					Ok(0) => {
						disconnected = true;
						break;
					}
					Ok(n) => socket.buffer.extend_from_slice(&chunk[..n]),
					Err(err) if err.kind() == ErrorKind::WouldBlock => break,
					Err(err) if err.kind() == ErrorKind::Interrupted => continue,
					Err(_) => {
						disconnected = true;
						break;
					}
				}
			}
			while let Some(pos) = socket.buffer.iter().position(|b| *b == b'\n') {
				let line = socket.buffer.drain(..=pos).collect::<Vec<u8>>();
				if let Ok(text) = std::str::from_utf8(&line) {
					let mut parts = text.split_whitespace();
					let Some(kind) = parts.next() else {
						continue;
					};
					let (Some(code), Some(value)) = (
						parts.next().and_then(|v| v.parse::<u16>().ok()),
						parts.next().and_then(|v| v.parse::<i32>().ok()),
					) else {
						continue;
					};
					match kind {
						"button" => batch.push((EV_KEY, code, value)),
						"axis" => batch.push((EV_ABS, code, value)),
						_ => {}
					}
				}
			}
			if !batch.is_empty() {
				socket.state.process_batch(&batch, &mut output);
			}
			if disconnected {
				self.socket = None;
			}
		}
		for path in &dead {
			eprintln!("clam-input: {} went away", path.display());
		}
		self.sources.retain(|source| !dead.contains(&source.path));
		output
	}
}

impl SourceState {
	fn process_batch(&mut self, batch: &[(u16, u16, i32)], output: &mut Vec<Event>) {
		let dpad_pressed = batch
			.iter()
			.any(|&(kind, code, value)| kind == EV_KEY && value != 0 && is_dpad(code));
		if dpad_pressed {
			self.dpad_keys = true;
			self.release_synthetic(output);
		}
		for &(kind, code, value) in batch {
			match kind {
				EV_KEY => {
					let Some(button) = map_button(code) else {
						continue;
					};
					match value {
						1 => output.push(Event::ButtonPressed(button)),
						0 => output.push(Event::ButtonReleased(button)),
						_ => {}
					}
				}
				EV_ABS => {
					let Some(axis) = map_axis(code) else {
						continue;
					};
					let value = axis_value(self.ranges[code as usize], value);
					output.push(Event::AxisChanged(axis, value));
					if matches!(axis, Axis::DPadX | Axis::DPadY) {
						self.hat(axis, value, output);
					}
				}
				_ => {}
			}
		}
	}

	/// Track the hat and, on a pad without d-pad keys, turn it into presses so
	/// the consumers see one kind of event for the d-pad.
	fn hat(&mut self, axis: Axis, value: f32, output: &mut Vec<Event>) {
		let index = usize::from(axis == Axis::DPadY);
		let last = if index == 0 { self.hat.0 } else { self.hat.1 };
		let current = value as i32;
		if index == 0 {
			self.hat.0 = current;
		} else {
			self.hat.1 = current;
		}
		if self.dpad_keys {
			self.release_synthetic(output);
			return;
		}
		let wanted = (current != 0).then(|| hat_button(axis, value)).flatten();
		if wanted == self.synthetic {
			return;
		}
		if let Some(button) = self.synthetic.take() {
			output.push(Event::ButtonReleased(button));
		}
		if current != 0 && last == 0 {
			if let Some(button) = wanted {
				output.push(Event::ButtonPressed(button));
				self.synthetic = Some(button);
			}
		}
	}

	fn release_synthetic(&mut self, output: &mut Vec<Event>) {
		if let Some(button) = self.synthetic.take() {
			output.push(Event::ButtonReleased(button));
		}
	}
}

fn hat_button(axis: Axis, value: f32) -> Option<Button> {
	if value == 0.0 {
		return None;
	}
	match (axis, value < 0.0) {
		(Axis::DPadX, true) => Some(Button::DPadLeft),
		(Axis::DPadX, false) => Some(Button::DPadRight),
		(Axis::DPadY, true) => Some(Button::DPadUp),
		(Axis::DPadY, false) => Some(Button::DPadDown),
		_ => None,
	}
}

fn is_dpad(code: u16) -> bool {
	matches!(
		code,
		BTN_DPAD_UP | BTN_DPAD_DOWN | BTN_DPAD_LEFT | BTN_DPAD_RIGHT
	)
}

fn map_button(code: u16) -> Option<Button> {
	Some(match code {
		BTN_SOUTH => Button::South,
		BTN_EAST => Button::East,
		BTN_NORTH => Button::North,
		BTN_WEST => Button::West,
		BTN_C => Button::C,
		BTN_Z => Button::Z,
		BTN_TL => Button::LeftTrigger,
		BTN_TR => Button::RightTrigger,
		BTN_TL2 => Button::LeftTrigger2,
		BTN_TR2 => Button::RightTrigger2,
		BTN_SELECT => Button::Select,
		BTN_START => Button::Start,
		BTN_MODE => Button::Mode,
		BTN_THUMBL => Button::LeftThumb,
		BTN_THUMBR => Button::RightThumb,
		BTN_DPAD_UP => Button::DPadUp,
		BTN_DPAD_DOWN => Button::DPadDown,
		BTN_DPAD_LEFT => Button::DPadLeft,
		BTN_DPAD_RIGHT => Button::DPadRight,
		_ => return None,
	})
}

fn map_axis(code: u16) -> Option<Axis> {
	Some(match code {
		ABS_X => Axis::LeftStickX,
		ABS_Y => Axis::LeftStickY,
		ABS_Z => Axis::LeftZ,
		ABS_RX => Axis::RightStickX,
		ABS_RY => Axis::RightStickY,
		ABS_RZ => Axis::RightZ,
		ABS_HAT0X => Axis::DPadX,
		ABS_HAT0Y => Axis::DPadY,
		_ => return None,
	})
}

/// Scale an axis from its device range to -1..1. The sign is left alone: the
/// pad, SDL and libretro all use down-positive Y.
fn axis_value((minimum, maximum): (i32, i32), value: i32) -> f32 {
	if maximum <= minimum {
		return 0.0;
	}
	let position = (value - minimum) as f32 / (maximum - minimum) as f32;
	(position * 2.0 - 1.0).clamp(-1.0, 1.0)
}

#[repr(C)]
struct AbsInfo {
	value: i32,
	minimum: i32,
	maximum: i32,
	fuzz: i32,
	flat: i32,
	resolution: i32,
}

/// `EVIOCGABS(abs)` from `asm-generic/ioctl.h`.
const fn eviocgabs(abs: u16) -> libc::c_ulong {
	const READ: libc::c_ulong = 2;
	const SIZE: libc::c_ulong = std::mem::size_of::<AbsInfo>() as libc::c_ulong;
	(READ << 30) | (SIZE << 16) | ((b'E' as libc::c_ulong) << 8) | (0x40 + abs as libc::c_ulong)
}

/// `EVIOCGBIT(ev, len)` from `asm-generic/ioctl.h`.
const fn eviocgbit(ev: u16, len: usize) -> libc::c_ulong {
	const READ: libc::c_ulong = 2;
	(READ << 30)
		| ((len as libc::c_ulong) << 16)
		| ((b'E' as libc::c_ulong) << 8)
		| (0x20 + ev as libc::c_ulong)
}

/// The virtual pad `clam-inputd` creates for games. The UI reads the real
/// devices instead, so this one is skipped.
const MERGED_PAD_NAME: &str = "ClamOS Gamepad";

/// The event device's name, when it reports one.
fn device_name(file: &std::fs::File) -> Option<String> {
	use std::os::fd::AsRawFd;
	let mut name = [0u8; 64];
	let rc = unsafe {
		libc::ioctl(
			file.as_raw_fd(),
			eviocgname(name.len()) as _,
			name.as_mut_ptr().cast::<libc::c_void>(),
		)
	};
	if rc < 0 {
		return None;
	}
	let end = name.iter().position(|byte| *byte == 0).unwrap_or(name.len());
	String::from_utf8(name[..end].to_vec()).ok()
}

/// `EVIOCGNAME(len)` from `asm-generic/ioctl.h`.
const fn eviocgname(len: usize) -> libc::c_ulong {
	const READ: libc::c_ulong = 2;
	(READ << 30) | ((len as libc::c_ulong) << 16) | ((b'E' as libc::c_ulong) << 8) | 0x06
}

/// The event device's capability bits for `kind`, if it reports them.
fn capability_bits(file: &std::fs::File, kind: u16) -> Option<[u64; 8]> {
	use std::os::fd::AsRawFd;
	let mut bits = [0u64; 8];
	let rc = unsafe {
		libc::ioctl(
			file.as_raw_fd(),
			eviocgbit(kind, bits.len() * 8) as _,
			bits.as_mut_ptr().cast::<libc::c_void>(),
		)
	};
	(rc >= 0).then_some(bits)
}

fn bit_is_set(bits: &[u64], code: u16) -> bool {
	let word = (code / 64) as usize;
	let bit = code % 64;
	bits.get(word).is_some_and(|word| word & (1u64 << bit) != 0)
}

/// Whether the device is part of the pad.
///
/// The buttons and the analog stick are separate evdev nodes on this
/// hardware: the stick has `ABS_X`/`ABS_Y` and no buttons at all, so a
/// button-only test would leave the stick unread. A touchscreen also reports
/// those axes, so its `INPUT_PROP_DIRECT` property and multitouch axes keep it
/// out.
fn is_pad(file: &std::fs::File) -> bool {
	const INPUT_PROP_DIRECT: u64 = 1 << 1;
	const ABS_MT_POSITION_X: u16 = 0x35;
	use std::os::fd::AsRawFd;
	if capability_bits(file, EV_KEY).is_some_and(|bits| {
		[BTN_SOUTH, BTN_EAST, BTN_NORTH, BTN_WEST]
			.into_iter()
			.any(|code| bit_is_set(&bits, code))
	}) {
		return true;
	}
	let mut props = [0u64; 1];
	let rc = unsafe {
		libc::ioctl(
			file.as_raw_fd(),
			eviocgprop(props.len() * 8) as _,
			props.as_mut_ptr().cast::<libc::c_void>(),
		)
	};
	if rc >= 0 && props[0] & INPUT_PROP_DIRECT != 0 {
		return false;
	}
	capability_bits(file, EV_ABS).is_some_and(|bits| {
		bit_is_set(&bits, ABS_X)
			&& bit_is_set(&bits, ABS_Y)
			&& !bit_is_set(&bits, ABS_MT_POSITION_X)
	})
}

/// `EVIOCGPROP(len)` from `asm-generic/ioctl.h`.
const fn eviocgprop(len: usize) -> libc::c_ulong {
	const READ: libc::c_ulong = 2;
	(READ << 30) | ((len as libc::c_ulong) << 16) | ((b'E' as libc::c_ulong) << 8)
}

fn read_range(file: &std::fs::File, code: u16) -> (i32, i32) {
	use std::os::fd::AsRawFd;
	let mut info = AbsInfo {
		value: 0,
		minimum: 0,
		maximum: 0,
		fuzz: 0,
		flat: 0,
		resolution: 0,
	};
	let rc = unsafe {
		libc::ioctl(
			file.as_raw_fd(),
			eviocgabs(code) as _,
			(&mut info as *mut AbsInfo).cast::<libc::c_void>(),
		)
	};
	if rc == 0 {
		(info.minimum, info.maximum)
	} else {
		(0, 0)
	}
}

/// Every event device, in a stable order.
fn input_paths() -> Vec<PathBuf> {
	let Ok(entries) = std::fs::read_dir("/dev/input") else {
		return Vec::new();
	};
	let mut paths: Vec<PathBuf> = entries
		.flatten()
		.map(|entry| entry.path())
		.filter(|path| {
			path.file_name()
				.and_then(|name| name.to_str())
				.is_some_and(|name| name.starts_with("event"))
		})
		.collect();
	paths.sort();
	paths
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_sticks_scale_to_the_axis_range() {
		assert!(axis_value((-32768, 32767), 0).abs() < 0.001);
		assert_eq!(axis_value((-32768, 32767), -32768), -1.0);
		assert!(axis_value((-32768, 32767), 32767) > 0.99);
		assert_eq!(axis_value((0, 0), 5), 0.0);
	}

	#[test]
	fn a_hat_press_maps_to_a_position() {
		assert_eq!(hat_button(Axis::DPadX, -1.0), Some(Button::DPadLeft));
		assert_eq!(hat_button(Axis::DPadX, 1.0), Some(Button::DPadRight));
		assert_eq!(hat_button(Axis::DPadY, -1.0), Some(Button::DPadUp));
		assert_eq!(hat_button(Axis::DPadY, 1.0), Some(Button::DPadDown));
		assert_eq!(hat_button(Axis::DPadY, 0.0), None);
	}

	#[test]
	fn the_pad_keeps_the_evdev_buttons() {
		assert_eq!(map_button(BTN_SOUTH), Some(Button::South));
		assert_eq!(map_button(BTN_DPAD_LEFT), Some(Button::DPadLeft));
		assert_eq!(map_button(0x100), None);
	}
}
