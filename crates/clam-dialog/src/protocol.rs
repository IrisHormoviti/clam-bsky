use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DialogKind {
	#[default]
	Message,
	Question,
	List,
	Loading,
	Timed,
	Input,
	Number,
	Crash,
	/// The generic config editor, a persistent sheet the host owns.
	Config,
}

/// One column of a number dialog: a label, the value and its range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogField {
	pub label: String,
	pub value: i64,
	#[serde(default)]
	pub minimum: i64,
	#[serde(default)]
	pub maximum: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogAnswer {
	pub id: String,
	pub label: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub glyph: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogOption {
	pub id: String,
	pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogRequest {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub v: Option<u32>,
	pub kind: DialogKind,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub title: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub text: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub icon: Option<String>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub answers: Vec<DialogAnswer>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub options: Vec<DialogOption>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub fields: Vec<DialogField>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub cancel: Option<DialogAnswer>,
	#[serde(
		default,
		rename = "duration-ms",
		skip_serializing_if = "Option::is_none"
	)]
	pub duration_ms: Option<u64>,
	#[serde(default, skip_serializing_if = "is_false")]
	pub secret: bool,
	/// Show the session's clock, battery and radio above the card.
	#[serde(default, skip_serializing_if = "is_false")]
	pub status: bool,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub value: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub placeholder: Option<String>,
	/// The file a config editor session edits.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub path: Option<String>,
}

fn is_false(value: &bool) -> bool {
	!*value
}

impl DialogRequest {
	fn base(kind: DialogKind) -> Self {
		Self {
			v: Some(VERSION),
			kind,
			..Self::default()
		}
	}

	pub fn message(text: impl Into<String>) -> Self {
		Self {
			text: Some(text.into()),
			..Self::base(DialogKind::Message)
		}
	}

	pub fn crash(title: impl Into<String>, text: impl Into<String>) -> Self {
		Self {
			title: Some(title.into()),
			text: Some(text.into()),
			..Self::base(DialogKind::Crash)
		}
	}

	pub fn question(text: impl Into<String>, answers: Vec<DialogAnswer>) -> Self {
		Self {
			text: Some(text.into()),
			answers,
			..Self::base(DialogKind::Question)
		}
	}

	pub fn list(text: impl Into<String>, options: Vec<DialogOption>) -> Self {
		Self {
			text: Some(text.into()),
			options,
			..Self::base(DialogKind::List)
		}
	}

	pub fn number(title: impl Into<String>, fields: Vec<DialogField>) -> Self {
		Self {
			title: Some(title.into()),
			fields,
			..Self::base(DialogKind::Number)
		}
	}

	pub fn loading(text: impl Into<String>) -> Self {
		Self {
			text: Some(text.into()),
			..Self::base(DialogKind::Loading)
		}
	}

	pub fn timed(text: impl Into<String>, duration_ms: u64) -> Self {
		Self {
			text: Some(text.into()),
			duration_ms: Some(duration_ms),
			..Self::base(DialogKind::Timed)
		}
	}

	pub fn input(title: impl Into<String>) -> Self {
		Self {
			title: Some(title.into()),
			..Self::base(DialogKind::Input)
		}
	}

	/// Open the config editor on `path`. The host owns the schema and the
	/// write; the caller only names the file.
	pub fn config(path: impl Into<String>) -> Self {
		Self {
			path: Some(path.into()),
			..Self::base(DialogKind::Config)
		}
	}

	pub fn with_title(mut self, title: impl Into<String>) -> Self {
		self.title = Some(title.into());
		self
	}

	pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
		self.icon = Some(icon.into());
		self
	}

	pub fn with_status(mut self, status: bool) -> Self {
		self.status = status;
		self
	}

	pub fn with_cancel(mut self, answer: DialogAnswer) -> Self {
		self.cancel = Some(answer);
		self
	}

	pub fn with_secret(mut self, secret: bool) -> Self {
		self.secret = secret;
		self
	}

	pub fn with_value(mut self, value: impl Into<String>) -> Self {
		self.value = Some(value.into());
		self
	}

	pub fn with_placeholder(mut self, placeholder: impl Into<String>) -> Self {
		self.placeholder = Some(placeholder.into());
		self
	}
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogUpdate {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub text: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub title: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub icon: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum ClientMessage {
	Show(DialogRequest),
	Update(DialogUpdate),
	Close,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum ServerEvent {
	Shown,
	Answer {
		id: String,
		/// A number dialog's answer carries the field values.
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		values: Vec<i64>,
	},
	Cancelled,
	Input {
		text: String,
	},
	Closed,
	Busy,
	Error {
		message: String,
	},
}

impl DialogAnswer {
	pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
		Self {
			id: id.into(),
			label: label.into(),
			glyph: None,
		}
	}

	pub fn glyph(mut self, glyph: impl Into<String>) -> Self {
		self.glyph = Some(glyph.into());
		self
	}
}

impl DialogOption {
	pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
		Self {
			id: id.into(),
			label: label.into(),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::{
		ClientMessage, DialogAnswer, DialogKind, DialogOption, DialogRequest, DialogUpdate,
		ServerEvent, VERSION,
	};

	#[test]
	fn a_question_round_trips_with_its_answers() {
		let request = DialogRequest::question(
			"Forget Home?",
			vec![
				DialogAnswer::new("forget", "Forget").glyph("delete"),
				DialogAnswer::new("cancel", "Cancel"),
			],
		)
		.with_title("Home")
		.with_cancel(DialogAnswer::new("cancel", "Cancel"));

		let text = serde_json::to_string(&request).unwrap();
		assert!(text.contains("\"v\":1"));
		assert!(text.contains("\"kind\":\"question\""));
		assert_eq!(
			serde_json::from_str::<DialogRequest>(&text).unwrap(),
			request
		);
	}

	#[test]
	fn a_timed_request_carries_its_duration() {
		let request = DialogRequest::timed("Connected", 1800);
		let text = serde_json::to_string(&request).unwrap();
		assert!(text.contains("\"kind\":\"timed\""));
		assert!(text.contains("\"duration-ms\":1800"));
		assert_eq!(
			serde_json::from_str::<DialogRequest>(&text).unwrap(),
			request
		);
	}

	#[test]
	fn empty_fields_and_false_flags_are_omitted() {
		let request = DialogRequest::list("Wi-Fi", vec![DialogOption::new("scan", "Scan")]);
		let text = serde_json::to_string(&request).unwrap();
		for absent in [
			"title",
			"icon",
			"answers",
			"cancel",
			"duration-ms",
			"secret",
			"value",
			"path",
		] {
			assert!(
				!text.contains(&format!("\"{absent}\"")),
				"{absent} in {text}"
			);
		}
		assert!(text.contains("\"options\":[{\"id\":\"scan\",\"label\":\"Scan\"}]"));
		assert_eq!(request.kind, DialogKind::List);
		assert_eq!(request.v, Some(VERSION));

		let empty = DialogRequest::default();
		assert_eq!(empty.kind, DialogKind::Message);
		assert_eq!(
			serde_json::from_str::<DialogRequest>(r#"{"kind":"message"}"#).unwrap(),
			DialogRequest::default()
		);
	}

	#[test]
	fn a_config_request_names_the_file_to_edit() {
		let request = DialogRequest::config("/home/.config/emulation/cores/gambatte.cfg");
		let text = serde_json::to_string(&request).unwrap();
		assert!(text.contains("\"kind\":\"config\""));
		assert!(text.contains("\"path\":\"/home/.config/emulation/cores/gambatte.cfg\""));
		assert_eq!(
			serde_json::from_str::<DialogRequest>(&text).unwrap(),
			request
		);
	}

	#[test]
	fn an_input_request_keeps_the_value_and_a_masked_field() {
		let request = DialogRequest::input("Password for Home")
			.with_secret(true)
			.with_value("hunter2")
			.with_placeholder("Password");
		let text = serde_json::to_string(&request).unwrap();
		assert!(text.contains("\"secret\":true"));
		assert!(text.contains("\"value\":\"hunter2\""));
		assert_eq!(
			serde_json::from_str::<DialogRequest>(&text).unwrap(),
			request
		);
	}

	#[test]
	fn messages_are_tagged_by_operation() {
		let show =
			serde_json::to_string(&ClientMessage::Show(DialogRequest::message("Hi"))).unwrap();
		assert!(show.starts_with("{\"op\":\"show\""));
		assert_eq!(
			serde_json::from_str::<ClientMessage>(r#"{"op":"close"}"#).unwrap(),
			ClientMessage::Close
		);
		let update = ClientMessage::Update(DialogUpdate {
			text: Some("Connecting".to_string()),
			..DialogUpdate::default()
		});
		let text = serde_json::to_string(&update).unwrap();
		assert_eq!(text, "{\"op\":\"update\",\"text\":\"Connecting\"}");
	}

	#[test]
	fn events_are_tagged_by_event() {
		assert_eq!(
			serde_json::from_str::<ServerEvent>(r#"{"event":"answer","id":"ok"}"#).unwrap(),
			ServerEvent::Answer {
				id: "ok".to_string(),
				values: Vec::new()
			}
		);
		assert_eq!(
			serde_json::from_str::<ServerEvent>(r#"{"event":"input","text":"abc"}"#).unwrap(),
			ServerEvent::Input {
				text: "abc".to_string()
			}
		);
		assert_eq!(
			serde_json::from_str::<ServerEvent>(r#"{"event":"busy"}"#).unwrap(),
			ServerEvent::Busy
		);
	}
}
