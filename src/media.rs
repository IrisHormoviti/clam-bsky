use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use image::codecs::gif::GifDecoder;
use image::imageops::FilterType;
use image::{AnimationDecoder, GenericImageView, ImageFormat};

const MAX_UPLOAD_BYTES: usize = 1_900_000;
const MAX_UPLOAD_DIM: u32 = 2048;

pub struct DecodedImage {
	pub url: String,
	pub frames: Vec<(u32, u32, Vec<u8>, u32)>,
}

struct FetchJob {
	url: String,
	max_dim: u32,
	is_video: bool,
}

pub struct MediaCache {
	images: HashMap<String, slint::Image>,
	gifs: HashMap<String, Vec<(slint::Image, u32)>>,
	pending: HashSet<String>,
	jobs: Sender<FetchJob>,
	ready: Receiver<DecodedImage>,
}

impl MediaCache {
	pub fn start() -> Self {
		let (jobs, incoming) = mpsc::channel::<FetchJob>();
		let (ready_tx, ready) = mpsc::channel::<DecodedImage>();
		thread::Builder::new()
			.name("clam-bluesky-media".into())
			.spawn(move || {
				let runtime = match tokio::runtime::Builder::new_multi_thread()
					.worker_threads(2)
					.enable_all()
					.build()
				{
					Ok(rt) => rt,
					Err(_) => return,
				};
				let client = match reqwest::Client::builder()
					.timeout(std::time::Duration::from_secs(15))
					.build()
				{
					Ok(client) => client,
					Err(_) => return,
				};
				for job in incoming {
					let client = client.clone();
					let tx = ready_tx.clone();
					if job.is_video {
						runtime.spawn(async move {
							let url = job.url.clone();
							let decoded = tokio::task::spawn_blocking(move || {
								decode_video_with_ffmpeg(&url, job.max_dim)
							})
							.await
							.ok()
							.flatten();
							if let Some(frames) = decoded {
								let _ = tx.send(DecodedImage {
									url: job.url,
									frames,
								});
							}
						});
						continue;
					}
					runtime.spawn(async move {
						let Ok(resp) = client.get(&job.url).send().await else {
							return;
						};
						if !resp.status().is_success() {
							return;
						}
						let Ok(bytes) = resp.bytes().await else {
							return;
						};
						let decoded = tokio::task::spawn_blocking(move || {
							decode_bytes(&bytes, job.max_dim)
						})
						.await
						.ok()
						.flatten();
						if let Some(frames) = decoded {
							let _ = tx.send(DecodedImage {
								url: job.url,
								frames,
							});
						}
					});
				}
			})
			.expect("start Bluesky media worker");
		Self {
			images: HashMap::new(),
			gifs: HashMap::new(),
			pending: HashSet::new(),
			jobs,
			ready,
		}
	}

	pub fn request(&mut self, url: &str, max_dim: u32) {
		if url.is_empty() || self.images.contains_key(url) || self.pending.contains(url) {
			return;
		}
		self.pending.insert(url.to_string());
		let _ = self.jobs.send(FetchJob {
			url: url.to_string(),
			max_dim,
			is_video: false,
		});
	}

	#[allow(dead_code)]
	pub fn request_video(&mut self, url: &str, max_dim: u32) {
		if url.is_empty() || self.gifs.contains_key(url) || self.pending.contains(url) {
			return;
		}
		self.pending.insert(url.to_string());
		let _ = self.jobs.send(FetchJob {
			url: url.to_string(),
			max_dim,
			is_video: true,
		});
	}

	pub fn get(&self, url: &str) -> Option<slint::Image> {
		self.images.get(url).cloned()
	}

	pub fn get_gif_frame(&self, url: &str, elapsed_ms: u64) -> Option<slint::Image> {
		let frames = self.gifs.get(url)?;
		if frames.is_empty() {
			return None;
		}
		if frames.len() == 1 {
			return Some(frames[0].0.clone());
		}
		let total_ms: u64 = frames.iter().map(|(_, d)| u64::from(*d)).sum();
		if total_ms == 0 {
			return Some(frames[0].0.clone());
		}
		let mut target = elapsed_ms % total_ms;
		for (img, delay) in frames {
			let d = u64::from(*delay);
			if target < d {
				return Some(img.clone());
			}
			target -= d;
		}
		Some(frames[0].0.clone())
	}

	pub fn has_gifs(&self) -> bool {
		!self.gifs.is_empty()
	}

	pub fn poll(&mut self) -> bool {
		let mut changed = false;
		while let Ok(decoded) = self.ready.try_recv() {
			self.pending.remove(&decoded.url);
			let mut slint_frames = Vec::with_capacity(decoded.frames.len());
			for (w, h, rgba, delay) in decoded.frames {
				let buffer =
					slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&rgba, w, h);
				slint_frames.push((slint::Image::from_rgba8(buffer), delay));
			}
			if let Some((first, _)) = slint_frames.first() {
				self.images.insert(decoded.url.clone(), first.clone());
			}
			if slint_frames.len() > 1 {
				self.gifs.insert(decoded.url, slint_frames);
			}
			changed = true;
		}
		changed
	}
}

fn decode_video_with_ffmpeg(url: &str, max_dim: u32) -> Option<Vec<(u32, u32, Vec<u8>, u32)>> {
	let output = std::process::Command::new("ffmpeg")
		.args([
			"-loglevel",
			"error",
			"-i",
			url,
			"-vf",
			&format!("scale='min({max_dim},iw)':-2,fps=10"),
			"-t",
			"12",
			"-f",
			"gif",
			"-",
		])
		.output()
		.ok()?;
	if !output.status.success() || output.stdout.is_empty() {
		return None;
	}
	decode_bytes(&output.stdout, max_dim)
}

fn decode_bytes(bytes: &[u8], max_dim: u32) -> Option<Vec<(u32, u32, Vec<u8>, u32)>> {
	if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
		if let Ok(decoder) = GifDecoder::new(Cursor::new(bytes)) {
			if let Ok(raw_frames) = decoder.into_frames().collect_frames() {
				if !raw_frames.is_empty() {
					let step = (raw_frames.len() / 24).max(1);
					let mut out = Vec::new();
					for frame in raw_frames.into_iter().step_by(step).take(24) {
						let (num, den) = frame.delay().numer_denom_ms();
						let delay = if den == 0 { 100 } else { (num / den).max(60) } * step as u32;
						let dyn_img = image::DynamicImage::ImageRgba8(frame.into_buffer());
						let (w, h) = dyn_img.dimensions();
						let resized = if w > max_dim || h > max_dim {
							dyn_img.resize(max_dim, max_dim, FilterType::Triangle)
						} else {
							dyn_img
						};
						let rgba = resized.to_rgba8();
						let (rw, rh) = rgba.dimensions();
						out.push((rw, rh, rgba.into_raw(), delay));
					}
					if !out.is_empty() {
						return Some(out);
					}
				}
			}
		}
	}
	let img = image::load_from_memory(bytes).ok()?;
	let (w, h) = img.dimensions();
	let resized = if w > max_dim || h > max_dim {
		img.resize(max_dim, max_dim, FilterType::Triangle)
	} else {
		img
	};
	let rgba = resized.to_rgba8();
	let (rw, rh) = rgba.dimensions();
	Some(vec![(rw, rh, rgba.into_raw(), 100)])
}

pub fn load_local_preview(path: &Path, max_dim: u32) -> Option<slint::Image> {
	let bytes = std::fs::read(path).ok()?;
	let frames = decode_bytes(&bytes, max_dim)?;
	let (w, h, rgba, _) = frames.into_iter().next()?;
	let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&rgba, w, h);
	Some(slint::Image::from_rgba8(buffer))
}

pub fn encode_upload_image(path: &Path) -> Result<(Vec<u8>, u32, u32), String> {
	let raw = std::fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
	let img = image::load_from_memory(&raw)
		.map_err(|e| format!("Unsupported image {}: {e}", path.display()))?;
	let (w, h) = img.dimensions();
	if raw.len() <= MAX_UPLOAD_BYTES && w <= MAX_UPLOAD_DIM && h <= MAX_UPLOAD_DIM {
		return Ok((raw, w, h));
	}
	let resized = if w > MAX_UPLOAD_DIM || h > MAX_UPLOAD_DIM {
		img.resize(MAX_UPLOAD_DIM, MAX_UPLOAD_DIM, FilterType::Triangle)
	} else {
		img
	};
	let (rw, rh) = resized.dimensions();
	let mut buf = Cursor::new(Vec::new());
	resized
		.to_rgb8()
		.write_to(&mut buf, ImageFormat::Jpeg)
		.map_err(|e| format!("Cannot encode image: {e}"))?;
	Ok((buf.into_inner(), rw, rh))
}

pub fn list_local_images() -> Vec<PathBuf> {
	let home = std::env::var_os("HOME")
		.map(PathBuf::from)
		.unwrap_or_else(|| PathBuf::from("/home"));
	let roots = [
		home.join("Pictures"),
		home.join("Screenshots"),
		home.join("Shared"),
		home.join("Downloads"),
		home,
	];
	let mut seen = HashSet::new();
	let mut found = Vec::new();
	for root in roots {
		collect_images_in_dir(&root, 2, &mut seen, &mut found);
	}
	found.sort();
	found.truncate(60);
	found
}

fn collect_images_in_dir(
	dir: &Path,
	depth: usize,
	seen: &mut HashSet<PathBuf>,
	out: &mut Vec<PathBuf>,
) {
	let Ok(entries) = std::fs::read_dir(dir) else {
		return;
	};
	for entry in entries.flatten() {
		let path = entry.path();
		let name = entry.file_name();
		if name.to_string_lossy().starts_with('.') {
			continue;
		}
		if path.is_dir() {
			if depth > 0 {
				collect_images_in_dir(&path, depth - 1, seen, out);
			}
			continue;
		}
		if is_image_path(&path) && seen.insert(path.clone()) {
			out.push(path);
		}
	}
}

fn is_image_path(path: &Path) -> bool {
	let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
		return false;
	};
	matches!(
		ext.to_ascii_lowercase().as_str(),
		"png" | "jpg" | "jpeg" | "webp" | "gif"
	)
}
