use std::io::BufRead;
use std::process::ExitCode;

use clam_dialog::DialogSession;
use clam_dialog::client::DialogError;
use clam_dialog::protocol::{DialogAnswer, DialogOption, DialogRequest, ServerEvent};

fn main() -> ExitCode {
	match run() {
		Ok(()) => ExitCode::SUCCESS,
		Err(DialogError::Cancelled) => ExitCode::from(1),
		Err(error) => {
			eprintln!("clam-dialog: {error}");
			ExitCode::from(2)
		}
	}
}

fn run() -> Result<(), DialogError> {
	let args: Vec<String> = std::env::args().skip(1).collect();
	let Some(command) = args.first().map(String::as_str) else {
		usage();
		return Err(DialogError::Shell(String::from("missing command")));
	};
	let rest = &args[1..];
	match command {
		"message" => {
			let (text, options) = text_and_options(rest);
			let mut request = DialogRequest::message(text);
			if let Some(title) = option(&options, "title") {
				request = request.with_title(title);
			}
			if let Some(icon) = option(&options, "icon") {
				request = request.with_icon(icon);
			}
			let label = option(&options, "ok").unwrap_or("OK").to_string();
			request.answers.push(DialogAnswer::new("ok", label));
			let mut session = DialogSession::connect()?;
			let answer = session.ask(&request)?;
			println!("{answer}");
		}
		"question" => {
			let (text, options) = text_and_options(rest);
			let mut request = DialogRequest::question(text, answers(&options));
			if request.answers.is_empty() {
				request.answers = default_answers();
			}
			if let Some(cancel) = cancel(&options) {
				request = request.with_cancel(cancel);
			}
			if let Some(title) = option(&options, "title") {
				request = request.with_title(title);
			}
			if let Some(icon) = option(&options, "icon") {
				request = request.with_icon(icon);
			}
			if option(&options, "status").is_some() {
				request = request.with_status(true);
			}
			let mut session = DialogSession::connect()?;
			let answer = session.ask(&request)?;
			println!("{answer}");
		}
		"list" => {
			let (text, options) = text_and_options(rest);
			let choices = list_options(&options);
			if choices.is_empty() {
				return Err(DialogError::Shell(String::from(
					"list needs at least one --option id:label",
				)));
			}
			let mut request = DialogRequest::list(text, choices);
			if let Some(cancel) = cancel(&options) {
				request = request.with_cancel(cancel);
			}
			if let Some(title) = option(&options, "title") {
				request = request.with_title(title);
			}
			if let Some(icon) = option(&options, "icon") {
				request = request.with_icon(icon);
			}
			let mut session = DialogSession::connect()?;
			let answer = session.ask(&request)?;
			println!("{answer}");
		}
		"loading" => {
			let (text, options) = text_and_options(rest);
			let mut request = DialogRequest::loading(text);
			if let Some(title) = option(&options, "title") {
				request = request.with_title(title);
			}
			if let Some(icon) = option(&options, "icon") {
				request = request.with_icon(icon);
			}
			let mut session = DialogSession::connect()?;
			session.show(&request)?;
			for line in std::io::stdin().lock().lines() {
				let line = line?;
				if !line.is_empty() {
					session.update_text(line)?;
				}
			}
			session.close()?;
		}
		"timed" => {
			let (text, options) = text_and_options(rest);
			let duration = option(&options, "duration-ms")
				.and_then(|value| value.parse::<u64>().ok())
				.unwrap_or(1800);
			let mut request = DialogRequest::timed(text, duration);
			if let Some(title) = option(&options, "title") {
				request = request.with_title(title);
			}
			if let Some(icon) = option(&options, "icon") {
				request = request.with_icon(icon);
			}
			let mut session = DialogSession::connect()?;
			session.show(&request)?;
		}
		"input" => {
			let (text, options) = text_and_options(rest);
			let title = option(&options, "title")
				.map(str::to_string)
				.unwrap_or_else(|| text.clone());
			let mut request = DialogRequest::input(title);
			if option(&options, "secret").is_some() {
				request = request.with_secret(true);
			}
			if let Some(value) = option(&options, "value") {
				request = request.with_value(value);
			}
			if let Some(placeholder) = option(&options, "placeholder") {
				request = request.with_placeholder(placeholder);
			}
			if let Some(icon) = option(&options, "icon") {
				request = request.with_icon(icon);
			}
			let mut session = DialogSession::connect()?;
			let text = session.ask_input(&request)?;
			println!("{text}");
		}
		"config" => {
			let (path, _options) = text_and_options(rest);
			if path.is_empty() {
				return Err(DialogError::Shell(String::from(
					"config needs a file path",
				)));
			}
			let mut session = DialogSession::connect()?;
			session.show(&DialogRequest::config(path))?;
			// The host keeps the editor open; the session ends when the card
			// closes or the caller is cancelled.
			while let Ok(event) = session.wait() {
				match event {
					ServerEvent::Closed
					| ServerEvent::Cancelled
					| ServerEvent::Answer { .. } => break,
					_ => {}
				}
			}
		}
		"help" | "--help" | "-h" => usage(),
		other => {
			usage();
			return Err(DialogError::Shell(format!("unknown command: {other}")));
		}
	}
	Ok(())
}

fn usage() {
	eprintln!(
		"usage:
  clam-dialog message TEXT [--title T] [--icon I] [--ok LABEL]
  clam-dialog question TEXT --answer id:label ... [--cancel id:label]
  clam-dialog list TEXT --option id:label ... [--cancel id:label]
  clam-dialog loading TEXT [--title T] [--icon I]   (stdin lines update the text)
  clam-dialog timed TEXT --duration-ms N [--title T] [--icon I]
  clam-dialog input [TEXT] --title T [--secret] [--value V] [--placeholder P]
  clam-dialog config PATH"
	);
}

fn text_and_options(args: &[String]) -> (String, Vec<(String, String)>) {
	let mut text = String::new();
	let mut options = Vec::new();
	let mut index = 0;
	while index < args.len() {
		let argument = &args[index];
		if let Some(option) = argument.strip_prefix("--") {
			let (value, advance) = match args.get(index + 1) {
				Some(next) if !next.starts_with("--") => (next.clone(), 2),
				_ => (String::from("1"), 1),
			};
			options.push((option.to_string(), value));
			index += advance;
		} else {
			if text.is_empty() {
				text = argument.clone();
			}
			index += 1;
		}
	}
	(text, options)
}

fn option<'a>(options: &'a [(String, String)], name: &str) -> Option<&'a str> {
	options
		.iter()
		.find(|(key, _)| key == name)
		.map(|(_, value)| value.as_str())
}

fn option_values<'a>(options: &'a [(String, String)], name: &str) -> Vec<&'a str> {
	options
		.iter()
		.filter(|(key, _)| key == name)
		.map(|(_, value)| value.as_str())
		.collect()
}

fn answers(options: &[(String, String)]) -> Vec<DialogAnswer> {
	option_values(options, "answer")
		.into_iter()
		.filter_map(|value| {
			let (id, label) = value.split_once(':')?;
			Some(DialogAnswer::new(id.trim(), label.trim()))
		})
		.collect()
}

fn list_options(options: &[(String, String)]) -> Vec<DialogOption> {
	option_values(options, "option")
		.into_iter()
		.filter_map(|value| {
			let (id, label) = value.split_once(':')?;
			Some(DialogOption::new(id.trim(), label.trim()))
		})
		.collect()
}

fn cancel(options: &[(String, String)]) -> Option<DialogAnswer> {
	option_values(options, "cancel")
		.first()
		.and_then(|value| value.split_once(':'))
		.map(|(id, label)| DialogAnswer::new(id.trim(), label.trim()))
}

fn default_answers() -> Vec<DialogAnswer> {
	vec![
		DialogAnswer::new("ok", "OK"),
		DialogAnswer::new("cancel", "Cancel"),
	]
}
