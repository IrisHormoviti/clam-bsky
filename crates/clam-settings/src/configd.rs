//! `clam-configd` as a command line: the applets' one door to the settings.
//!
//! The daemon owns the files; an applet only runs its commands and reads the
//! reports. The daemon's own explanation (name too long, day out of range, …)
//! is the error the applet shows, so nothing here rewords it.

use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const READ_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const SYNC_TIMEOUT: Duration = Duration::from_secs(15);

fn run_with_timeout(mut command: Command, timeout: Duration) -> Result<Output, String> {
	command
		.stdin(Stdio::null())
		.stdout(Stdio::piped())
		.stderr(Stdio::piped());
	let mut child = command.spawn().map_err(|error| error.to_string())?;
	let stdout_handle = child.stdout.take().map(|mut pipe| {
		std::thread::spawn(move || {
			let mut buf = Vec::new();
			let _ = pipe.read_to_end(&mut buf);
			buf
		})
	});
	let stderr_handle = child.stderr.take().map(|mut pipe| {
		std::thread::spawn(move || {
			let mut buf = Vec::new();
			let _ = pipe.read_to_end(&mut buf);
			buf
		})
	});
	let deadline = Instant::now() + timeout;
	let status = loop {
		match child.try_wait().map_err(|error| error.to_string())? {
			Some(status) => break status,
			None if Instant::now() >= deadline => {
				let _ = child.kill();
				let _ = child.wait();
				if let Some(handle) = stdout_handle {
					let _ = handle.join();
				}
				if let Some(handle) = stderr_handle {
					let _ = handle.join();
				}
				return Err(String::from("Timed out waiting for settings daemon"));
			}
			None => std::thread::sleep(Duration::from_millis(20)),
		}
	};
	let stdout = stdout_handle
		.and_then(|handle| handle.join().ok())
		.unwrap_or_default();
	let stderr = stderr_handle
		.and_then(|handle| handle.join().ok())
		.unwrap_or_default();
	Ok(Output {
		status,
		stdout,
		stderr,
	})
}

/// Run a read-only command and return its standard output, or `None` when the
/// daemon is not there or refuses.
pub fn read(args: &[&str]) -> Option<String> {
	let mut command = Command::new("clam-configd");
	command.args(args);
	let output = run_with_timeout(command, READ_TIMEOUT).ok()?;
	output
		.status
		.success()
		.then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Run a write. A failure is the daemon's message, without its prefix.
pub fn write(args: &[&str]) -> Result<(), String> {
	let timeout = if args.contains(&"sync-now") {
		SYNC_TIMEOUT
	} else {
		WRITE_TIMEOUT
	};
	let mut command = Command::new("clam-configd");
	command.args(args);
	let output = run_with_timeout(command, timeout)?;
	if output.status.success() {
		return Ok(());
	}
	let text = String::from_utf8_lossy(&output.stderr);
	Err(text
		.trim()
		.strip_prefix("clam-configd: ")
		.unwrap_or(text.trim())
		.to_string())
}
