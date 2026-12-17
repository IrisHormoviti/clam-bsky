//! The applet wire format: newline-delimited JSON, one object per line.
//!
//! The applet sends [`ClientMessage`]s and the shell answers [`ServerEvent`]s on
//! the same connection, like `clam-dialog`. Only the properties and callbacks a
//! surface's component declares are used; undeclared names are ignored.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const VERSION: u32 = 1;

/// Where a surface is drawn.
///
/// `top` and `bottom` are the fullscreen panels, `bottom-top` is a fullscreen
/// overlay on the bottom panel whose card sits at its top edge, `bottom-bar`
/// is a compact window at the top edge of the bottom panel, and `span`
/// maps an engine window across both panels. `top` and `span` are also the
/// roles an engine window takes with the `surface` op.
///
/// `embed` is not a window at all: the shell compiles the component and draws
/// it inside its own layout, in the named slot the surface requests.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Placement {
	#[default]
	Top,
	Bottom,
	BottomTop,
	BottomBar,
	Span,
	Embed(EmbedSlot),
}

impl Placement {
	/// The window title the shell gives a surface at this placement, so the
	/// compositor can put it in the matching role. An embedded surface has no
	/// window and therefore no role.
	pub fn window_role(&self) -> Option<&'static str> {
		match self {
			Placement::Top => Some("top"),
			Placement::Bottom => Some("bottom"),
			Placement::BottomTop => Some("bottom-top"),
			Placement::BottomBar => Some("bottom-bar"),
			Placement::Span => Some("span"),
			Placement::Embed(_) => None,
		}
	}

	/// The placement as the shell logs it.
	pub fn describe(&self) -> String {
		match self {
			Placement::Embed(embed) => format!("embed:{}", embed.slot),
			_ => self.window_role().unwrap_or_default().to_string(),
		}
	}
}

/// A slot in the shell's own layout that an applet UI can be drawn in.
///
/// The shell owns the slot's chrome; the applet's component fills the slot's
/// content area. A slot the shell shows as a popup (the `sheet`) also carries
/// the content height the shell expands to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmbedSlot {
	/// The slot name, in the shell's vocabulary: `sheet` (the action bar's
	/// expandable popup) or `overlay` (a full-panel layer above the shell).
	pub slot: String,
	/// The slot's content height in design units, without the action bar.
	/// Required for `sheet`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub height: Option<f32>,
}

impl EmbedSlot {
	pub fn new(slot: impl Into<String>) -> Self {
		Self {
			slot: slot.into(),
			height: None,
		}
	}

	/// Set the content height the slot opens to.
	pub fn with_height(mut self, height: f32) -> Self {
		self.height = Some(height);
		self
	}
}

/// One surface the applet wants on screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SurfaceRequest {
	/// The applet's own name for the surface; it is the `surface` field of the
	/// messages that drive it.
	pub name: String,
	/// The `.slint` file, resolved from the applet's own directory.
	pub ui: String,
	/// The exported component to create from that file. A `Window` for a
	/// window placement; a plain component for an `embed` placement.
	pub component: String,
	/// Where it goes.
	pub placement: Placement,
}

impl SurfaceRequest {
	pub fn new(
		name: impl Into<String>,
		ui: impl Into<String>,
		component: impl Into<String>,
		placement: Placement,
	) -> Self {
		Self {
			name: name.into(),
			ui: ui.into(),
			component: component.into(),
			placement,
		}
	}
}

/// A message from an applet to the shell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum ClientMessage {
	/// Create the applet's surfaces. Answered with `hosted` once the first one
	/// is on screen.
	Open { surfaces: Vec<SurfaceRequest> },
	/// Set a declared property on a surface.
	Set {
		surface: String,
		name: String,
		value: Value,
	},
	/// Call a declared callback or function on a surface.
	Invoke {
		surface: String,
		name: String,
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		args: Vec<Value>,
	},
	/// Change a surface's placement at runtime.
	Move {
		surface: String,
		placement: Placement,
	},
	/// Show or hide a window surface without destroying it, so a surface an
	/// applet does not need during another mode keeps its state and its place.
	/// An embedded surface is part of the shell's layout and cannot be hidden.
	Show { surface: String, visible: bool },
	/// Attach an engine window the applet spawned (mpv, WPE) to a role.
	Surface { name: String, placement: Placement },
	/// Start or reconfigure the 3D banner visualizer.
	Visualizer {
		mode: String,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		params: Option<Value>,
	},
	/// Feed the visualizer one compact frame of audio levels.
	Levels { bands: Vec<f32> },
	/// End the session; the shell tears the surfaces down.
	Close,
}

/// A message from the shell to an applet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum ServerEvent {
	/// The first surface is on screen.
	Hosted,
	/// A UI callback the user triggered.
	Callback {
		surface: String,
		name: String,
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		args: Vec<Value>,
	},
	/// A gamepad event the shell polled: either a digital button and its
	/// state, or an analog axis and its current value.
	Input {
		#[serde(default, skip_serializing_if = "Option::is_none")]
		button: Option<String>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		state: Option<String>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		axis: Option<String>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		value: Option<f64>,
	},
	/// The user dismissed the shell slot this surface fills (the applet's
	/// sheet was closed). The applet decides what that means: it can end the
	/// session or keep running.
	Dismissed { surface: String },
	/// The session ended.
	Closed,
	/// A host that still holds another applet. Current shells replace the open
	/// applet with the newly connected one instead, so this is only seen from
	/// an older host.
	Busy,
	/// A malformed message or a failed operation.
	Error { message: String },
}

impl ServerEvent {
	/// A digital button press or release.
	pub fn input_button(button: impl Into<String>, state: impl Into<String>) -> Self {
		Self::Input {
			button: Some(button.into()),
			state: Some(state.into()),
			axis: None,
			value: None,
		}
	}

	/// An analog axis's current value, in `-1.0..=1.0`. The names are
	/// `left-x`/`left-y`/`right-x`/`right-y`, `left-trigger`/`right-trigger`
	/// and `dpad-x`/`dpad-y`, with X right-positive and Y down-positive, the
	/// same convention as evdev, SDL and libretro. `clam-input` passes the
	/// pad's own signs, so an applet never flips an axis itself.
	pub fn input_axis(axis: impl Into<String>, value: f64) -> Self {
		Self::Input {
			button: None,
			state: None,
			axis: Some(axis.into()),
			value: Some(value),
		}
	}

	/// The user closed the shell slot this surface fills.
	pub fn dismissed(surface: impl Into<String>) -> Self {
		Self::Dismissed {
			surface: surface.into(),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::{ClientMessage, EmbedSlot, Placement, ServerEvent, SurfaceRequest, VERSION};
	use serde_json::{Value, json};

	#[test]
	fn open_carries_the_surfaces() {
		let message = ClientMessage::Open {
			surfaces: vec![
				SurfaceRequest::new("image", "viewer.slint", "ImageSurface", Placement::Top),
				SurfaceRequest::new("menu", "viewer.slint", "ImageMenu", Placement::BottomTop),
			],
		};
		let value = serde_json::to_value(&message).unwrap();
		assert_eq!(value["op"], json!("open"));
		assert_eq!(value["surfaces"][0]["placement"], json!("top"));
		assert_eq!(value["surfaces"][1]["placement"], json!("bottom-top"));
		assert_eq!(
			serde_json::from_value::<ClientMessage>(value).unwrap(),
			message
		);
	}

	#[test]
	fn an_embedded_surface_names_its_slot_and_height() {
		let message = ClientMessage::Open {
			surfaces: vec![SurfaceRequest::new(
				"menu",
				"viewer.slint",
				"ImageMenu",
				Placement::Embed(EmbedSlot::new("sheet").with_height(112.0)),
			)],
		};
		let value = serde_json::to_value(&message).unwrap();
		assert_eq!(
			value["surfaces"][0]["placement"],
			json!({"embed": {"slot": "sheet", "height": 112.0}})
		);
		assert_eq!(
			serde_json::from_value::<ClientMessage>(value).unwrap(),
			message
		);

		let bare = Placement::Embed(EmbedSlot::new("overlay"));
		assert_eq!(
			serde_json::to_value(&bare).unwrap(),
			json!({"embed": {"slot": "overlay"}})
		);
	}

	#[test]
	fn a_property_value_is_any_json() {
		let scalar = ClientMessage::Set {
			surface: String::from("image"),
			name: String::from("zoom"),
			value: json!(2.0),
		};
		let text = serde_json::to_string(&scalar).unwrap();
		assert_eq!(
			text,
			r#"{"op":"set","surface":"image","name":"zoom","value":2.0}"#
		);

		let object = ClientMessage::Set {
			surface: String::from("menu"),
			name: String::from("actions"),
			value: json!({"rotate": true}),
		};
		assert_eq!(
			serde_json::from_str::<ClientMessage>(&serde_json::to_string(&object).unwrap())
				.unwrap(),
			object
		);
	}

	#[test]
	fn invoke_omits_empty_args() {
		let message = ClientMessage::Invoke {
			surface: String::from("menu"),
			name: String::from("flash"),
			args: Vec::new(),
		};
		assert_eq!(
			serde_json::to_string(&message).unwrap(),
			r#"{"op":"invoke","surface":"menu","name":"flash"}"#
		);
		let with_args = ClientMessage::Invoke {
			surface: String::from("image"),
			name: String::from("pinched"),
			args: vec![Value::from(1.8)],
		};
		assert_eq!(
			serde_json::to_string(&with_args).unwrap(),
			r#"{"op":"invoke","surface":"image","name":"pinched","args":[1.8]}"#
		);
	}

	#[test]
	fn show_and_hide_round_trip() {
		let hidden = ClientMessage::Show {
			surface: String::from("chrome"),
			visible: false,
		};
		assert_eq!(
			serde_json::to_string(&hidden).unwrap(),
			r#"{"op":"show","surface":"chrome","visible":false}"#
		);
		assert_eq!(
			serde_json::from_str::<ClientMessage>(&serde_json::to_string(&hidden).unwrap())
				.unwrap(),
			hidden
		);
	}

	#[test]
	fn move_and_levels_round_trip() {
		let moved = ClientMessage::Move {
			surface: String::from("image"),
			placement: Placement::Bottom,
		};
		assert_eq!(
			serde_json::to_string(&moved).unwrap(),
			r#"{"op":"move","surface":"image","placement":"bottom"}"#
		);

		let levels = ClientMessage::Levels {
			bands: vec![0.2, 0.6, 0.9],
		};
		assert_eq!(
			serde_json::from_str::<ClientMessage>(&serde_json::to_string(&levels).unwrap())
				.unwrap(),
			levels
		);
	}

	#[test]
	fn visualizer_params_are_optional() {
		let bare = ClientMessage::Visualizer {
			mode: String::from("bars"),
			params: None,
		};
		assert_eq!(
			serde_json::to_string(&bare).unwrap(),
			r#"{"op":"visualizer","mode":"bars"}"#
		);
		let with_params = ClientMessage::Visualizer {
			mode: String::from("bars"),
			params: Some(json!({"palette": "accent"})),
		};
		assert_eq!(
			serde_json::from_str::<ClientMessage>(&serde_json::to_string(&with_params).unwrap())
				.unwrap(),
			with_params
		);
	}

	#[test]
	fn close_is_a_bare_op() {
		assert_eq!(
			serde_json::from_str::<ClientMessage>(r#"{"op":"close"}"#).unwrap(),
			ClientMessage::Close
		);
	}

	#[test]
	fn events_are_tagged_by_event() {
		assert_eq!(
			serde_json::from_str::<ServerEvent>(r#"{"event":"hosted"}"#).unwrap(),
			ServerEvent::Hosted
		);
		assert_eq!(
			serde_json::from_str::<ServerEvent>(r#"{"event":"busy"}"#).unwrap(),
			ServerEvent::Busy
		);
		assert_eq!(
			serde_json::from_str::<ServerEvent>(r#"{"event":"dismissed","surface":"menu"}"#)
				.unwrap(),
			ServerEvent::Dismissed {
				surface: String::from("menu"),
			}
		);
		assert_eq!(
			serde_json::from_str::<ServerEvent>(
				r#"{"event":"callback","surface":"menu","name":"rotate"}"#
			)
			.unwrap(),
			ServerEvent::Callback {
				surface: String::from("menu"),
				name: String::from("rotate"),
				args: Vec::new(),
			}
		);
		assert_eq!(
			serde_json::from_str::<ServerEvent>(
				r#"{"event":"callback","surface":"image","name":"pinched","args":[1.8]}"#
			)
			.unwrap(),
			ServerEvent::Callback {
				surface: String::from("image"),
				name: String::from("pinched"),
				args: vec![Value::from(1.8)],
			}
		);
	}

	#[test]
	fn input_carries_a_button_or_an_axis() {
		assert_eq!(
			serde_json::to_string(&ServerEvent::input_button("south", "down")).unwrap(),
			r#"{"event":"input","button":"south","state":"down"}"#
		);
		assert_eq!(
			serde_json::to_string(&ServerEvent::input_axis("left-x", -0.5)).unwrap(),
			r#"{"event":"input","axis":"left-x","value":-0.5}"#
		);
		let axis =
			serde_json::from_str::<ServerEvent>(r#"{"event":"input","axis":"left-y","value":1}"#)
				.unwrap();
		assert_eq!(
			axis,
			ServerEvent::Input {
				button: None,
				state: None,
				axis: Some(String::from("left-y")),
				value: Some(1.0),
			}
		);
	}

	#[test]
	fn version_is_exposed() {
		assert_eq!(VERSION, 1);
	}

	#[test]
	fn placements_name_their_window_roles() {
		assert_eq!(Placement::Top.window_role(), Some("top"));
		assert_eq!(Placement::BottomTop.window_role(), Some("bottom-top"));
		assert_eq!(
			Placement::Embed(EmbedSlot::new("sheet")).window_role(),
			None
		);
		assert_eq!(
			serde_json::to_value(Placement::Span).unwrap(),
			json!("span")
		);
	}
}
