//! Shared gamepad input for ClamOS's UI processes.
//!
//! The session has one merged pad, `clam-inputd`'s uinput device. Every UI
//! process that can take the pad reads it through [`Pad`] instead of opening
//! gilrs, and they hand it over with the marker in [`grab`]. The pad is read
//! straight from evdev: the UI processes do not link a gamepad library, and the
//! shell and the keyboard see identical events, signs and names.
//!
//! Buttons are named by position, never by the letter printed on the case:
//! [`Button::South`] is the bottom button, [`Button::East`] the right one. The
//! applet protocol uses the same positions ([`Button::name`]).
//!
//! Axes keep the pad's own evdev signs: X positive is right and Y positive is
//! down, which is also SDL's, libretro's and the applet protocol's convention.
//! Nothing in the stack negates an axis; a client that wants up-positive flips
//! it itself.

mod grab;
mod pad;

pub use grab::{Grab, fresh as grab_fresh, marker_path as grab_marker_path};
pub use pad::{Pad, Probe};

/// A gamepad control, by position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
	South,
	East,
	North,
	West,
	C,
	Z,
	LeftTrigger,
	RightTrigger,
	LeftTrigger2,
	RightTrigger2,
	Select,
	Start,
	Mode,
	LeftThumb,
	RightThumb,
	DPadUp,
	DPadDown,
	DPadLeft,
	DPadRight,
	Unknown,
}

impl Button {
	/// The stable name of the button in an applet `input` event.
	pub fn name(self) -> &'static str {
		match self {
			Self::South => "south",
			Self::East => "east",
			Self::North => "north",
			Self::West => "west",
			Self::C => "c",
			Self::Z => "z",
			Self::LeftTrigger => "left-trigger",
			Self::RightTrigger => "right-trigger",
			Self::LeftTrigger2 => "left-trigger-2",
			Self::RightTrigger2 => "right-trigger-2",
			Self::Select => "select",
			Self::Start => "start",
			Self::Mode => "mode",
			Self::LeftThumb => "left-thumb",
			Self::RightThumb => "right-thumb",
			Self::DPadUp => "dpad-up",
			Self::DPadDown => "dpad-down",
			Self::DPadLeft => "dpad-left",
			Self::DPadRight => "dpad-right",
			Self::Unknown => "unknown",
		}
	}
}

/// An analog control.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
	LeftStickX,
	LeftStickY,
	RightStickX,
	RightStickY,
	LeftZ,
	RightZ,
	DPadX,
	DPadY,
	Unknown,
}

impl Axis {
	/// The stable name of the axis in an applet `input` event.
	pub fn name(self) -> &'static str {
		match self {
			Self::LeftStickX => "left-x",
			Self::LeftStickY => "left-y",
			Self::RightStickX => "right-x",
			Self::RightStickY => "right-y",
			Self::LeftZ => "left-trigger",
			Self::RightZ => "right-trigger",
			Self::DPadX => "dpad-x",
			Self::DPadY => "dpad-y",
			Self::Unknown => "unknown",
		}
	}
}

/// One pad event, with axes already scaled to -1..1 (Y down-positive).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
	ButtonPressed(Button),
	ButtonReleased(Button),
	AxisChanged(Axis, f32),
}

/// Converts left-stick axis reports into digital d-pad press/release pairs
/// with hysteresis so a held stick stays steady near the threshold.
#[derive(Clone, Copy, Debug, Default)]
pub struct StickDpad {
	x: Option<Button>,
	y: Option<Button>,
}

impl StickDpad {
	const PRESS_THRESHOLD: f32 = 0.55;
	const RELEASE_THRESHOLD: f32 = 0.4;

	/// Update the mirrored d-pad state for `axis` and return `(released, pressed)`.
	pub fn update(&mut self, axis: Axis, value: f32) -> (Option<Button>, Option<Button>) {
		let (slot, neg, pos) = match axis {
			Axis::LeftStickX => (&mut self.x, Button::DPadLeft, Button::DPadRight),
			Axis::LeftStickY => (&mut self.y, Button::DPadUp, Button::DPadDown),
			_ => return (None, None),
		};
		let wanted = match *slot {
			Some(held) if held == neg && value <= -Self::RELEASE_THRESHOLD => Some(neg),
			Some(held) if held == pos && value >= Self::RELEASE_THRESHOLD => Some(pos),
			_ if value <= -Self::PRESS_THRESHOLD => Some(neg),
			_ if value >= Self::PRESS_THRESHOLD => Some(pos),
			_ => None,
		};
		if wanted == *slot {
			return (None, None);
		}
		let released = slot.take();
		*slot = wanted;
		(released, wanted)
	}

	/// Release any held mirrored d-pad directions.
	pub fn clear(&mut self) -> [Option<Button>; 2] {
		[self.x.take(), self.y.take()]
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn stick_dpad_mirrors_axes_with_hysteresis() {
		let mut stick = StickDpad::default();
		assert_eq!(stick.update(Axis::LeftStickX, 0.3), (None, None));
		assert_eq!(
			stick.update(Axis::LeftStickX, 0.6),
			(None, Some(Button::DPadRight))
		);
		assert_eq!(stick.update(Axis::LeftStickX, 0.45), (None, None));
		assert_eq!(
			stick.update(Axis::LeftStickX, 0.35),
			(Some(Button::DPadRight), None)
		);
		assert_eq!(
			stick.update(Axis::LeftStickY, -0.7),
			(None, Some(Button::DPadUp))
		);
		assert_eq!(
			stick.update(Axis::LeftStickY, 0.7),
			(Some(Button::DPadUp), Some(Button::DPadDown))
		);
		assert_eq!(stick.clear(), [None, Some(Button::DPadDown)]);
	}
}
