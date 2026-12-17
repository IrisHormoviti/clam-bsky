//! The [`Dialogs`] implementation: one shell session per conversation.
//!
//! The shell owns the panels and the card, so every view here is a request on
//! the dialog socket. A dismissed view is an answer like any other: a question
//! or a list returns `None` when the user cancels, and a transport error is the
//! only thing that fails the flow.

use clam_dialog::{
	DialogAnswer, DialogError, DialogField, DialogOption, DialogRequest, DialogSession,
};

/// The dialog views an applet flow needs. IDs are the shell's: `cancel` closes
/// a question or list, an input yields its text or nothing.
pub trait Dialogs {
	fn message(&mut self, text: &str) -> Result<(), String>;
	fn question(
		&mut self,
		text: &str,
		answers: &[(String, String)],
	) -> Result<Option<String>, String>;
	fn list(
		&mut self,
		text: &str,
		options: &[(String, String)],
		cancel: &str,
	) -> Result<Option<String>, String>;
	fn loading(&mut self, text: &str) -> Result<(), String>;
	fn update(&mut self, text: &str) -> Result<(), String>;
	fn timed(&mut self, text: &str, duration_ms: u64) -> Result<(), String>;
	fn input(
		&mut self,
		title: &str,
		secret: bool,
		value: &str,
		placeholder: &str,
	) -> Result<Option<String>, String>;
	/// A number picker: one column per field, the values back on OK.
	fn number(&mut self, title: &str, fields: &[DialogField]) -> Result<Option<Vec<i64>>, String>;
	fn close(&mut self) -> Result<(), String>;
}

pub struct ShellDialogs {
	session: DialogSession,
}

impl ShellDialogs {
	pub fn open() -> Result<Self, String> {
		DialogSession::connect()
			.map(|session| Self { session })
			.map_err(|error| error.to_string())
	}
}

impl Dialogs for ShellDialogs {
	fn message(&mut self, text: &str) -> Result<(), String> {
		let mut request = DialogRequest::message(text);
		request.answers.push(DialogAnswer::new("ok", "OK"));
		match self.session.ask(&request) {
			Ok(_) | Err(DialogError::Cancelled) => Ok(()),
			Err(error) => Err(error.to_string()),
		}
	}

	fn question(
		&mut self,
		text: &str,
		answers: &[(String, String)],
	) -> Result<Option<String>, String> {
		let answers = answers
			.iter()
			.map(|(id, label)| DialogAnswer::new(id, label))
			.collect();
		let request = DialogRequest::question(text, answers);
		match self.session.ask(&request) {
			Ok(id) => Ok(Some(id)),
			Err(DialogError::Cancelled) => Ok(None),
			Err(error) => Err(error.to_string()),
		}
	}

	fn list(
		&mut self,
		text: &str,
		options: &[(String, String)],
		cancel: &str,
	) -> Result<Option<String>, String> {
		let options = options
			.iter()
			.map(|(id, label)| DialogOption::new(id, label))
			.collect();
		let request =
			DialogRequest::list(text, options).with_cancel(DialogAnswer::new("cancel", cancel));
		match self.session.ask(&request) {
			Ok(id) => Ok(Some(id)),
			Err(DialogError::Cancelled) => Ok(None),
			Err(error) => Err(error.to_string()),
		}
	}

	fn loading(&mut self, text: &str) -> Result<(), String> {
		self.session
			.show(&DialogRequest::loading(text))
			.map_err(|error| error.to_string())
	}

	fn update(&mut self, text: &str) -> Result<(), String> {
		self.session
			.update_text(text)
			.map_err(|error| error.to_string())
	}

	fn timed(&mut self, text: &str, duration_ms: u64) -> Result<(), String> {
		self.session
			.show(&DialogRequest::timed(text, duration_ms))
			.map_err(|error| error.to_string())
	}

	fn input(
		&mut self,
		title: &str,
		secret: bool,
		value: &str,
		placeholder: &str,
	) -> Result<Option<String>, String> {
		let request = DialogRequest::input(title)
			.with_secret(secret)
			.with_value(value)
			.with_placeholder(placeholder);
		match self.session.ask_input(&request) {
			Ok(text) => Ok(Some(text)),
			Err(DialogError::Cancelled) => Ok(None),
			Err(error) => Err(error.to_string()),
		}
	}

	fn number(&mut self, title: &str, fields: &[DialogField]) -> Result<Option<Vec<i64>>, String> {
		let request = DialogRequest::number(title, fields.to_vec());
		match self.session.ask_number(&request) {
			Ok(values) => Ok(Some(values)),
			Err(DialogError::Cancelled) => Ok(None),
			Err(error) => Err(error.to_string()),
		}
	}

	fn close(&mut self) -> Result<(), String> {
		self.session.close().map_err(|error| error.to_string())
	}
}
