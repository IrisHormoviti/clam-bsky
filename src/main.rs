mod api;
mod media;
mod model;

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use clam_applet::keyboard::{self, Cursor, Event as KeyboardEvent, Request as KeyboardRequest};
use clam_settings::compiled::{self, Actions, Input, PadInput};
use clam_settings::dialogs::{Dialogs, ShellDialogs};
use slint::{ComponentHandle, ModelRc, VecModel};
use zeroize::Zeroizing;

use crate::api::{AuthFactorState, Job, UpdateKind, Worker};
use crate::media::{MediaCache, list_local_images, load_local_preview};
use crate::model::{
	MAX_GALLERY_IMAGES, MAX_POST_GRAPHEMES, Post, PostImage, ProfileCategory, ProfileInfo,
	ReplyTarget, compute_card_height, estimate_text_height, format_count, grapheme_count,
	media_height_for_post,
};

slint::include_modules!();

const PACKAGE: &str = "bluesky";
const DEADZONE: f64 = 0.28;
const SCROLL_STEP: f32 = 42.0;
const CARD_GAP: f32 = 12.0;

struct Icons {
	home: slint::Image,
	mentions: slint::Image,
	search: slint::Image,
	profile: slint::Image,
	compose: slint::Image,
	avatar: slint::Image,
	like: slint::Image,
	repost: slint::Image,
	reply: slint::Image,
	back: slint::Image,
	next: slint::Image,
	close: slint::Image,
	image: slint::Image,
	sign_out: slint::Image,
	play: slint::Image,
}

impl Icons {
	fn load() -> Self {
		Self {
			home: load_icon("icons/go-home.svg").unwrap_or_default(),
			mentions: load_icon("icons/notifications.svg").unwrap_or_default(),
			search: load_icon("icons/system-search.svg").unwrap_or_default(),
			profile: load_icon("icons/user-identity.svg").unwrap_or_default(),
			compose: load_icon("icons/document-edit.svg").unwrap_or_default(),
			avatar: load_icon("icons/user-identity.svg").unwrap_or_default(),
			like: load_icon("icons/heart.svg").unwrap_or_default(),
			repost: load_icon("icons/repost.svg").unwrap_or_default(),
			reply: load_icon("icons/mail-reply-sender.svg").unwrap_or_default(),
			back: load_icon("icons/go-previous.svg").unwrap_or_default(),
			next: load_icon("icons/go-next.svg").unwrap_or_default(),
			close: load_icon("icons/button-x.svg").unwrap_or_default(),
			image: load_icon("icons/insert-image.svg").unwrap_or_default(),
			sign_out: load_icon("icons/system-log-out.svg").unwrap_or_default(),
			play: load_icon("icons/media-playback-start.svg").unwrap_or_default(),
		}
	}
}

struct PendingLogin {
	identifier: String,
	password: Zeroizing<String>,
}

struct SavedFeed {
	posts: Vec<Post>,
	status: String,
	page: usize,
	profile_category: ProfileCategory,
}

struct ComposeState {
	text: String,
	caret: usize,
	reply_to: Option<ReplyTarget>,
	photos: Vec<(PathBuf, String, slint::Image)>,
	keyboard: Option<keyboard::Session>,
}

struct LightboxState {
	images: Vec<PostImage>,
	index: usize,
}

struct App {
	ui: BlueskySurface,
	worker: Worker,
	media: MediaCache,
	posts: Vec<Post>,
	card_bounds: Vec<(f32, f32)>,
	profile: ProfileInfo,
	profile_category: ProfileCategory,
	saved_feed: Option<SavedFeed>,
	thread_uri: Option<String>,
	compose: Option<ComposeState>,
	lightbox: Option<LightboxState>,
	account: String,
	status: String,
	search_query: String,
	page: usize,
	cursor: usize,
	focus_visible: bool,
	quit: bool,
	dirty: bool,
	initial_prompt_shown: bool,
	pending_login: Option<PendingLogin>,
	started_at: Instant,
	last_gif_tick: Instant,
}

impl App {
	fn apply_icons(&self, icons: &Icons) {
		self.ui.set_home_icon(icons.home.clone());
		self.ui.set_mentions_icon(icons.mentions.clone());
		self.ui.set_search_icon(icons.search.clone());
		self.ui.set_profile_icon(icons.profile.clone());
		self.ui.set_compose_icon(icons.compose.clone());
		self.ui.set_avatar_icon(icons.avatar.clone());
		self.ui.set_like_icon(icons.like.clone());
		self.ui.set_repost_icon(icons.repost.clone());
		self.ui.set_reply_icon(icons.reply.clone());
		self.ui.set_back_icon(icons.back.clone());
		self.ui.set_next_icon(icons.next.clone());
		self.ui.set_close_icon(icons.close.clone());
		self.ui.set_image_icon(icons.image.clone());
		self.ui.set_sign_out_icon(icons.sign_out.clone());
		self.ui.set_play_icon(icons.play.clone());
	}

	fn request_media_for_posts(&mut self) {
		if !self.profile.avatar_url.is_empty() {
			self.media.request(&self.profile.avatar_url, 128);
		}
		if !self.profile.banner_url.is_empty() {
			self.media.request(&self.profile.banner_url, 512);
		}
		for post in &self.posts {
			if !post.avatar_url.is_empty() {
				self.media.request(&post.avatar_url, 96);
			}
			for img in post.images.iter().take(4) {
				self.media.request(&img.thumb, 480);
			}
			if !post.video_thumb.is_empty() {
				self.media.request(&post.video_thumb, 480);
			}
			if !post.gif_url.is_empty() {
				self.media.request(&post.gif_url, 480);
			}
		}
		if let Some(lb) = &self.lightbox {
			if let Some(img) = lb.images.get(lb.index) {
				self.media.request(&img.fullsize, 1024);
			}
		}
	}

	fn present(&mut self) {
		self.request_media_for_posts();

		let elapsed_ms = self.started_at.elapsed().as_millis() as u64;
		let mut y = 0.0_f32;
		self.card_bounds.clear();
		let mut ui_posts = Vec::with_capacity(self.posts.len());
		for post in &self.posts {
			let text_h = estimate_text_height(&post.text);
			let media_h = media_height_for_post(post);
			let card_h = compute_card_height(post);
			self.card_bounds.push((y, y + card_h));

			let avatar = self.media.get(&post.avatar_url);
			let has_avatar = avatar.is_some();
			let has_gif = !post.gif_url.is_empty();
			let has_video = !post.video_playlist.is_empty();
			let img_at = |i: usize| -> slint::Image {
				post.images
					.get(i)
					.and_then(|img| self.media.get(&img.thumb))
					.unwrap_or_default()
			};
			let primary_media = if has_gif {
				self.media
					.get_gif_frame(&post.gif_url, elapsed_ms)
					.or_else(|| self.media.get(&post.gif_url))
					.unwrap_or_default()
			} else if has_video {
				self.media.get(&post.video_thumb).unwrap_or_default()
			} else {
				img_at(0)
			};

			ui_posts.push(FeedPost {
				author: post.author.as_str().into(),
				handle: post.handle.as_str().into(),
				text: post.text.as_str().into(),
				created: post.created.as_str().into(),
				uri: post.uri.as_str().into(),
				cid: post.cid.as_str().into(),
				likes: post.likes as i32,
				reposts: post.reposts as i32,
				replies: post.replies as i32,
				liked: post.liked,
				reposted: post.reposted,
				avatar: avatar.unwrap_or_default(),
				has_avatar,
				image_count: post.images.len() as i32,
				has_video,
				has_gif,
				media_height: media_h,
				img0: primary_media,
				img1: img_at(1),
				img2: img_at(2),
				img3: img_at(3),
				reply_depth: post.reply_depth,
				is_focused_thread: post.is_focused_thread,
				card_y: y,
				card_height: card_h,
				text_height: text_h,
			});
			y += card_h + CARD_GAP;
		}

		self.ui.set_posts(ModelRc::new(VecModel::from(ui_posts)));
		self.ui.set_total_content_height(y);
		self.ui.set_account(self.account.as_str().into());
		self.ui.set_status(self.status.as_str().into());
		self.ui.set_search_query(self.search_query.as_str().into());
		self.ui.set_page(self.page as i32);
		self.ui.set_profile_category(self.profile_category as i32);
		self.ui.set_in_thread(self.thread_uri.is_some());
		self.ui.set_cursor(self.cursor as i32);
		self.ui.set_focus_visible(self.focus_visible);

		let prof_avatar = self.media.get(&self.profile.avatar_url);
		let prof_has_avatar = prof_avatar.is_some();
		let prof_banner = self.media.get(&self.profile.banner_url);
		let prof_has_banner = prof_banner.is_some();
		self.ui.set_profile(ProfileData {
			display_name: self.profile.display_name.as_str().into(),
			handle: self.profile.handle.as_str().into(),
			bio: self.profile.description.as_str().into(),
			followers: format_count(self.profile.followers).into(),
			following: format_count(self.profile.following).into(),
			posts_count: format_count(self.profile.posts_count).into(),
			avatar: prof_avatar.unwrap_or_default(),
			has_avatar: prof_has_avatar,
			banner: prof_banner.unwrap_or_default(),
			has_banner: prof_has_banner,
		});

		if let Some(compose) = &self.compose {
			self.ui.set_composing(true);
			self.ui.set_keyboard_open(compose.keyboard.is_some());
			self.ui.set_compose_reply_to(
				compose
					.reply_to
					.as_ref()
					.map(|r| r.handle.as_str())
					.unwrap_or_default()
					.into(),
			);
			self.ui.set_compose_text(compose.text.as_str().into());
			let mut at = compose.caret.min(compose.text.len());
			while !compose.text.is_char_boundary(at) {
				at -= 1;
			}
			self.ui.set_compose_before(compose.text[..at].into());
			self.ui.set_compose_after(compose.text[at..].into());
			let remaining = MAX_POST_GRAPHEMES as i32 - grapheme_count(&compose.text) as i32;
			self.ui.set_compose_remaining(remaining);
			let photos: Vec<DraftPhoto> = compose
				.photos
				.iter()
				.map(|(_, name, thumb)| DraftPhoto {
					name: name.as_str().into(),
					thumb: thumb.clone(),
				})
				.collect();
			self.ui
				.set_compose_photos(ModelRc::new(VecModel::from(photos)));
		} else {
			self.ui.set_composing(false);
			self.ui.set_keyboard_open(false);
		}

		if let Some(lb) = &self.lightbox {
			self.ui.set_lightbox_open(true);
			self.ui.set_lightbox_index(lb.index as i32);
			self.ui.set_lightbox_total(lb.images.len() as i32);
			if let Some(img) = lb.images.get(lb.index) {
				let image = if img.fullsize.to_ascii_lowercase().contains(".gif")
					|| img.fullsize.to_ascii_lowercase().contains("tenor.com")
					|| img.fullsize.to_ascii_lowercase().contains("giphy.com")
				{
					self.media
						.get_gif_frame(&img.fullsize, elapsed_ms)
						.or_else(|| self.media.get(&img.fullsize))
						.unwrap_or_default()
				} else {
					self.media
						.get(&img.fullsize)
						.or_else(|| self.media.get(&img.thumb))
						.unwrap_or_default()
				};
				let size = image.size();
				let nat_w = if size.width > 0 {
					size.width as f32
				} else if img.width > 0 {
					img.width as f32
				} else {
					1.0
				};
				let nat_h = if size.height > 0 {
					size.height as f32
				} else if img.height > 0 {
					img.height as f32
				} else {
					1.0
				};
				self.ui.set_lightbox_width(nat_w);
				self.ui.set_lightbox_height(nat_h);
				self.ui.set_lightbox_image(image);
				self.ui.set_lightbox_alt(img.alt.as_str().into());
			}
		} else {
			self.ui.set_lightbox_open(false);
		}

		self.dirty = false;
	}

	fn prompt_initial_login(&mut self) {
		if self.initial_prompt_shown {
			return;
		}
		self.initial_prompt_shown = true;
		let Ok(mut dialogs) = ShellDialogs::open() else {
			return;
		};
		let answers = vec![
			("later".to_string(), "Later".to_string()),
			("sign-in".to_string(), "Sign in".to_string()),
		];
		if matches!(
			dialogs.question(
				"Welcome to Bluesky!\nSign in with your handle or email and password (or App Password) to see your feed.",
				&answers,
			),
			Ok(Some(choice)) if choice == "sign-in"
		) {
			drop(dialogs);
			self.login();
		}
	}

	fn login(&mut self) {
		let Ok(mut dialogs) = ShellDialogs::open() else {
			self.status = "The system keyboard is unavailable".to_string();
			return;
		};
		let identifier = match dialogs.input(
			"Bluesky handle or email",
			false,
			"",
			"name.bsky.social",
		) {
			Ok(Some(value)) if !value.trim().is_empty() => value.trim().to_string(),
			_ => return,
		};
		let password = match dialogs.input(
			"Bluesky password or App Password",
			true,
			"",
			"Account or App Password",
		) {
			Ok(Some(value)) if !value.trim().is_empty() => value,
			_ => return,
		};
		let password = Zeroizing::new(password);
		self.pending_login = Some(PendingLogin {
			identifier: identifier.clone(),
			password: password.clone(),
		});
		self.worker.send(Job::Login {
			identifier,
			password,
		});
		self.status = "Signing in…".to_string();
		self.dirty = true;
	}

	fn request_auth_factor(&mut self, invalid: bool) {
		let Some(pending) = self.pending_login.as_ref() else {
			self.status = "Sign in again to continue".to_string();
			return;
		};
		let identifier = pending.identifier.clone();
		let password = pending.password.clone();
		let Ok(mut dialogs) = ShellDialogs::open() else {
			self.pending_login = None;
			self.status = "The system keyboard is unavailable".to_string();
			return;
		};
		let prompt = if invalid {
			"That code did not work. Enter the latest code from your email"
		} else {
			"Enter the code sent to your email"
		};
		match dialogs.input("Bluesky email verification", false, "", prompt) {
			Ok(Some(token)) if !token.trim().is_empty() => {
				self.worker.send(Job::LoginFactor {
					identifier,
					password,
					token: token.trim().to_string(),
				});
				self.status = "Verifying email code…".to_string();
			}
			Ok(_) => {
				self.pending_login = None;
				self.status = "Sign-in cancelled".to_string();
			}
			Err(error) => {
				self.pending_login = None;
				self.status = error;
			}
		}
		self.dirty = true;
	}

	fn sign_out(&mut self) {
		let Ok(mut dialogs) = ShellDialogs::open() else {
			return;
		};
		let answers = vec![
			("cancel".to_string(), "Cancel".to_string()),
			("sign-out".to_string(), "Sign out".to_string()),
		];
		if matches!(dialogs.question("Sign out of Bluesky?", &answers), Ok(Some(choice)) if choice == "sign-out")
		{
			self.worker.send(Job::SignOut);
			self.status = "Signing out…".to_string();
			self.dirty = true;
		}
	}

	fn select_page(&mut self, page: usize) {
		self.page = page.min(3);
		self.thread_uri = None;
		self.saved_feed = None;
		self.cursor = self.page;
		self.ui.invoke_scroll_to(0.0);
		if self.account.is_empty() {
			self.login();
		} else if self.page == 3 {
			self.worker.send(Job::LoadProfile {
				category: self.profile_category,
			});
			self.status = "Loading profile…".to_string();
		} else if self.page == 2 {
			if self.search_query.is_empty() {
				self.posts.clear();
				self.status = "Tap search bar to find posts".to_string();
			} else {
				self.worker.send(Job::Search {
					query: self.search_query.clone(),
				});
				self.status = format!("Searching \"{}\"…", self.search_query);
			}
		} else {
			self.worker.send(Job::RefreshFeed(self.page));
			self.status = "Loading…".to_string();
		}
		self.dirty = true;
	}

	fn prompt_search(&mut self) {
		let Ok(mut dialogs) = ShellDialogs::open() else {
			return;
		};
		if let Ok(Some(query)) =
			dialogs.input("Search Bluesky posts", false, &self.search_query, "Search")
		{
			let trimmed = query.trim().to_string();
			if !trimmed.is_empty() {
				self.search_query = trimmed.clone();
				self.ui.invoke_scroll_to(0.0);
				self.worker.send(Job::Search {
					query: trimmed.clone(),
				});
				self.status = format!("Searching \"{trimmed}\"…");
				self.dirty = true;
			}
		}
	}

	fn select_profile_category(&mut self, index: usize) {
		let category = ProfileCategory::from_index(index);
		if self.profile_category == category && self.page == 3 {
			return;
		}
		self.profile_category = category;
		self.ui.invoke_scroll_to(0.0);
		self.worker.send(Job::LoadProfile { category });
		self.status = format!("Loading {}…", category.label());
		self.dirty = true;
	}

	fn open_thread(&mut self, index: usize) {
		let Some(post) = self.posts.get(index) else {
			return;
		};
		if post.uri.is_empty() || !post.uri.starts_with("at://") {
			return;
		}
		let uri = post.uri.clone();
		if self.thread_uri.is_none() {
			self.saved_feed = Some(SavedFeed {
				posts: self.posts.clone(),
				status: self.status.clone(),
				page: self.page,
				profile_category: self.profile_category,
			});
		}
		self.thread_uri = Some(uri.clone());
		self.status = "Loading replies…".to_string();
		self.ui.invoke_scroll_to(0.0);
		self.worker.send(Job::LoadThread { uri });
		self.dirty = true;
	}

	fn close_thread(&mut self) {
		self.thread_uri = None;
		if let Some(saved) = self.saved_feed.take() {
			self.posts = saved.posts;
			self.status = saved.status;
			self.page = saved.page;
			self.profile_category = saved.profile_category;
		}
		self.ui.invoke_scroll_to(0.0);
		self.dirty = true;
	}

	fn open_compose(&mut self, reply_to: Option<ReplyTarget>) {
		if self.account.is_empty() {
			self.login();
			return;
		}
		self.compose = Some(ComposeState {
			text: String::new(),
			caret: 0,
			reply_to,
			photos: Vec::new(),
			keyboard: None,
		});
		self.dirty = true;
	}

	fn compose_open_keyboard(&mut self) {
		let Some(compose) = self.compose.as_mut() else {
			return;
		};
		if compose.keyboard.is_some() {
			return;
		}
		let title = match &compose.reply_to {
			Some(target) => format!("Reply to @{}", target.handle),
			None => "New post".to_string(),
		};
		let request = KeyboardRequest::new(title, compose.text.clone())
			.cursor(Cursor::End)
			.watch(true)
			.multiline(true);
		match keyboard::Session::start(request) {
			Some(session) => {
				compose.caret = compose.text.len();
				compose.keyboard = Some(session);
				self.ui.set_window_title("clam-applet-top".into());
				self.dirty = true;
			}
			None => {
				self.status = "The system keyboard is unavailable".to_string();
				self.dirty = true;
			}
		}
	}

	fn poll_compose_keyboard(&mut self) {
		let mut finished = false;
		let mut changed = false;
		if let Some(compose) = self.compose.as_mut() {
			while let Some(event) = compose.keyboard.as_mut().and_then(|kb| kb.poll()) {
				changed = true;
				match event {
					KeyboardEvent::Text { text, cursor } => {
						compose.text = text;
						compose.caret = cursor.min(compose.text.len());
					}
					KeyboardEvent::Done { ok, text } => {
						if ok {
							compose.text = text;
							compose.caret = compose.text.len();
						}
						compose.keyboard = None;
						finished = true;
						break;
					}
				}
			}
		}
		if finished {
			self.ui.set_window_title("clam-applet-span".into());
		}
		if changed || finished {
			self.dirty = true;
		}
	}

	fn compose_add_photo(&mut self) {
		let Some(compose) = self.compose.as_ref() else {
			return;
		};
		if compose.photos.len() >= MAX_GALLERY_IMAGES {
			return;
		}
		let files = list_local_images();
		let Ok(mut dialogs) = ShellDialogs::open() else {
			return;
		};
		if files.is_empty() {
			let _ = dialogs.message(
				"No images found in Pictures, Screenshots, Shared, or Downloads.",
			);
			return;
		}
		let options: Vec<(String, String)> = files
			.iter()
			.enumerate()
			.map(|(i, p)| {
				let label = p
					.file_name()
					.map(|n| n.to_string_lossy().into_owned())
					.unwrap_or_else(|| p.display().to_string());
				(i.to_string(), label)
			})
			.collect();
		if let Ok(Some(choice)) = dialogs.list("Choose a photo to attach", &options, "Cancel") {
			if let Ok(idx) = choice.parse::<usize>() {
				if let Some(path) = files.get(idx) {
					let name = path
						.file_name()
						.map(|n| n.to_string_lossy().into_owned())
						.unwrap_or_else(|| "photo".to_string());
					let thumb = load_local_preview(path, 160).unwrap_or_default();
					if let Some(compose) = self.compose.as_mut() {
						compose.photos.push((path.clone(), name, thumb));
						self.dirty = true;
					}
				}
			}
		}
	}

	fn compose_remove_photo(&mut self, index: usize) {
		if let Some(compose) = self.compose.as_mut() {
			if index < compose.photos.len() {
				compose.photos.remove(index);
				self.dirty = true;
			}
		}
	}

	fn compose_cancel(&mut self) {
		self.compose = None;
		self.ui.set_window_title("clam-applet-span".into());
		self.dirty = true;
	}

	fn compose_submit(&mut self) {
		let Some(compose) = self.compose.as_ref() else {
			return;
		};
		let text = compose.text.trim().to_string();
		if text.is_empty() && compose.photos.is_empty() {
			if let Ok(mut dialogs) = ShellDialogs::open() {
				let _ = dialogs.message("Write something or attach a photo before posting.");
			}
			return;
		}
		if grapheme_count(&text) > MAX_POST_GRAPHEMES {
			if let Ok(mut dialogs) = ShellDialogs::open() {
				let _ = dialogs.message("Posts cannot exceed 300 characters.");
			}
			return;
		}
		let images: Vec<PathBuf> = compose.photos.iter().map(|(p, _, _)| p.clone()).collect();
		let reply_to = compose.reply_to.clone();
		self.compose = None;
		self.ui.set_window_title("clam-applet-span".into());
		self.status = if images.is_empty() {
			"Posting…".to_string()
		} else {
			format!("Uploading {} photo(s)…", images.len())
		};
		self.worker.send(Job::Publish {
			text,
			images,
			reply_to,
		});
		self.dirty = true;
	}

	fn open_lightbox(&mut self, post_index: usize, img_index: usize) {
		let Some(post) = self.posts.get(post_index) else {
			return;
		};
		if post.images.is_empty() {
			return;
		}
		let idx = img_index.min(post.images.len() - 1);
		self.lightbox = Some(LightboxState {
			images: post.images.clone(),
			index: idx,
		});
		self.ui.set_lightbox_zoom(100);
		self.ui.set_lightbox_rotation(0.0);
		self.ui.set_lightbox_on_bottom(false);
		self.dirty = true;
	}

	fn open_gif_lightbox(&mut self, post_index: usize) {
		let Some(post) = self.posts.get(post_index) else {
			return;
		};
		if post.gif_url.is_empty() {
			return;
		}
		self.lightbox = Some(LightboxState {
			images: vec![PostImage {
				thumb: post.gif_url.clone(),
				fullsize: post.gif_url.clone(),
				alt: "Animated GIF".to_string(),
				width: post.gif_width,
				height: post.gif_height,
			}],
			index: 0,
		});
		self.ui.set_lightbox_zoom(100);
		self.ui.set_lightbox_rotation(0.0);
		self.ui.set_lightbox_on_bottom(false);
		self.dirty = true;
	}

	fn open_video(&mut self, post_index: usize) {
		let Some(post) = self.posts.get(post_index) else {
			return;
		};
		let rkey = post.uri.rsplit('/').next().unwrap_or_default();
		let web_url = if !post.handle.is_empty() && !rkey.is_empty() {
			format!("https://bsky.app/profile/{}/post/{rkey}", post.handle)
		} else {
			post.video_playlist.clone()
		};
		if Command::new("mpv")
			.arg("--fs")
			.arg(&post.video_playlist)
			.spawn()
			.is_ok()
		{
			self.status = "Playing video…".to_string();
			self.dirty = true;
			return;
		}
		if Command::new("clam-browser").arg(&web_url).spawn().is_ok() {
			self.status = "Opening video in browser…".to_string();
			self.dirty = true;
			return;
		}
		if let Ok(mut dialogs) = ShellDialogs::open() {
			let _ = dialogs.message(&format!("Video post:\n{web_url}"));
		}
	}

	fn lightbox_step(&mut self, delta: isize) {
		let Some(lb) = self.lightbox.as_mut() else {
			return;
		};
		if lb.images.is_empty() {
			return;
		}
		let len = lb.images.len() as isize;
		lb.index = ((lb.index as isize + delta).rem_euclid(len)) as usize;
		self.dirty = true;
	}

	fn post_action(&mut self, index: usize, action: usize) {
		let Some(post) = self.posts.get(index).cloned() else {
			return;
		};
		match action {
			0 => {
				self.worker.send(Job::Like {
					uri: post.uri,
					cid: post.cid,
					like_uri: post.like_uri,
					liked: post.liked,
				});
				self.status = "Updating like…".to_string();
			}
			1 => {
				self.worker.send(Job::Repost {
					uri: post.uri,
					cid: post.cid,
					repost_uri: post.repost_uri,
					reposted: post.reposted,
				});
				self.status = "Updating repost…".to_string();
			}
			2 => {
				self.open_compose(Some(post.reply_target()));
			}
			_ => {}
		}
		self.dirty = true;
	}

	fn tap_post_at(&mut self, content_x: f32, content_y: f32) {
		if content_y < 0.0 {
			return;
		}
		for (i, &(top, bottom)) in self.card_bounds.iter().enumerate() {
			if content_y >= top && content_y <= bottom {
				let Some(post) = self.posts.get(i) else {
					return;
				};
				let text_h = estimate_text_height(&post.text);
				let media_h = media_height_for_post(post);
				let media_top = top + 71.0 + text_h;
				let media_bottom = media_top + media_h;
				if media_h > 0.0 && content_y >= media_top && content_y <= media_bottom {
					if !post.video_playlist.is_empty() {
						self.open_video(i);
						return;
					}
					if !post.gif_url.is_empty() {
						self.open_gif_lightbox(i);
						return;
					}
					if !post.images.is_empty() {
						let img_idx = match post.images.len() {
							1 => 0,
							2 => usize::from(content_x >= 256.0),
							3 => {
								if content_x < 256.0 {
									0
								} else if content_y < media_top + media_h * 0.5 {
									1
								} else {
									2
								}
							}
							_ => {
								let col = usize::from(content_x >= 256.0);
								let row = usize::from(content_y >= media_top + media_h * 0.5);
								(row * 2 + col).min(post.images.len() - 1)
							}
						};
						self.open_lightbox(i, img_idx);
						return;
					}
				}
				self.open_thread(i);
				return;
			}
		}
	}

	fn focus_post(&mut self, index: usize) {
		if self.posts.is_empty() {
			return;
		}
		let index = index.min(self.posts.len() - 1);
		self.cursor = index + 5;
		if let Some(&(top, _)) = self.card_bounds.get(index) {
			let top_off = if self.thread_uri.is_some() {
				54.0
			} else if self.page == 3 && !self.account.is_empty() {
				100.0
			} else if self.page == 2 {
				54.0
			} else {
				0.0
			};
			self.ui.invoke_glide_to(top_off + top);
		}
		self.dirty = true;
	}

	fn activate(&mut self) {
		match self.cursor {
			0..=3 if self.account.is_empty() => self.login(),
			0..=3 => self.select_page(self.cursor),
			4 => self.open_compose(None),
			index => {
				let post = index - 5;
				if post < self.posts.len() {
					self.open_thread(post);
				}
			}
		}
	}

	fn input(&mut self, button: &str) {
		if self.lightbox.is_some() {
			match button {
				"dpad-left" | "l" => self.lightbox_step(-1),
				"dpad-right" | "r" => self.lightbox_step(1),
				"south" | "east" => {
					self.lightbox = None;
					self.dirty = true;
				}
				_ => {}
			}
			return;
		}
		if let Some(compose) = &self.compose {
			if compose.keyboard.is_some() {
				return;
			}
			match button {
				"south" => self.compose_cancel(),
				"east" => self.compose_open_keyboard(),
				"north" => self.compose_add_photo(),
				"start" => self.compose_submit(),
				_ => {}
			}
			return;
		}

		self.focus_visible = true;
		match button {
			"dpad-up" if self.cursor == 5 => self.cursor = self.page,
			"dpad-up" if self.cursor > 5 => self.focus_post(self.cursor - 6),
			"dpad-down" if self.cursor >= 5 => self.focus_post(self.cursor - 4),
			"dpad-up" => self.cursor = self.cursor.saturating_sub(1),
			"dpad-down" => {
				self.cursor = (self.cursor + 1).min(self.posts.len() + 4);
				if self.cursor >= 5 {
					self.focus_post(self.cursor - 5);
				}
			}
			"dpad-left" if self.cursor <= 3 => self.cursor = self.cursor.saturating_sub(1),
			"dpad-right" if self.cursor <= 3 => self.cursor = (self.cursor + 1).min(3),
			"east" => self.activate(),
			"south" if self.thread_uri.is_some() => self.close_thread(),
			"south" if self.cursor >= 5 => self.cursor = self.page,
			"south" if self.page != 0 => self.select_page(0),
			"north" if self.cursor >= 5 => self.post_action(self.cursor - 5, 1),
			"west" => self.open_compose(None),
			"start" => {
				if let Some(uri) = self.thread_uri.clone() {
					self.worker.send(Job::LoadThread { uri });
				} else if self.page == 3 {
					self.worker.send(Job::LoadProfile {
						category: self.profile_category,
					});
				} else if self.page == 2 && !self.search_query.is_empty() {
					self.worker.send(Job::Search {
						query: self.search_query.clone(),
					});
				} else {
					self.worker.send(Job::RefreshFeed(self.page));
				}
				self.status = "Refreshing…".to_string();
			}
			_ => {}
		}
		self.dirty = true;
	}

	fn axis(&mut self, name: &str, value: f64) {
		if self.lightbox.is_some() || self.compose.is_some() {
			return;
		}
		if name == "left-y" && value.abs() > DEADZONE {
			self.focus_visible = true;
			let delta = (value as f32) * SCROLL_STEP;
			self.ui.invoke_scroll_by(delta);
		}
	}

	fn idle_updates(&mut self) -> bool {
		let mut changed = false;
		if self.media.poll() {
			changed = true;
		}
		while let Ok(update) = self.worker.updates.try_recv() {
			changed = true;
			if let Some(factor) = update.auth_factor {
				self.status = update.message;
				self.request_auth_factor(matches!(factor, AuthFactorState::Invalid));
				continue;
			}
			let was_logging_in = self.pending_login.is_some();
			self.pending_login = None;
			if !update.account.is_empty() || !update.signed_in {
				self.account = update.account;
			}
			self.status = update.message.clone();

			match update.kind {
				UpdateKind::NeedsLogin => {
					self.posts.clear();
					self.page = 0;
					self.prompt_initial_login();
				}
				UpdateKind::SignedOut => {
					self.posts.clear();
					self.profile = ProfileInfo::default();
					self.thread_uri = None;
					self.saved_feed = None;
					self.page = 0;
					self.ui.invoke_scroll_to(0.0);
				}
				UpdateKind::Feed { posts, page } => {
					if self.thread_uri.is_none() && self.page == page {
						self.posts = posts;
					}
				}
				UpdateKind::Profile {
					profile,
					posts,
					category,
				} => {
					self.profile = profile;
					if self.thread_uri.is_none() && self.page == 3 && self.profile_category == category {
						self.posts = posts;
					}
				}
				UpdateKind::Thread { uri, posts } => {
					if self.thread_uri.as_deref() == Some(uri.as_str()) {
						self.posts = posts;
					}
				}
				UpdateKind::Search { query, posts } => {
					if self.thread_uri.is_none() && self.page == 2 && self.search_query == query {
						self.posts = posts;
					}
				}
				UpdateKind::LikeUpdated {
					uri,
					liked,
					like_uri,
				} => {
					for post in &mut self.posts {
						if post.uri == uri {
							if post.liked != liked {
								post.likes += if liked { 1 } else { -1 };
								post.likes = post.likes.max(0);
							}
							post.liked = liked;
							post.like_uri = like_uri.clone();
						}
					}
				}
				UpdateKind::RepostUpdated {
					uri,
					reposted,
					repost_uri,
				} => {
					for post in &mut self.posts {
						if post.uri == uri {
							if post.reposted != reposted {
								post.reposts += if reposted { 1 } else { -1 };
								post.reposts = post.reposts.max(0);
							}
							post.reposted = reposted;
							post.repost_uri = repost_uri.clone();
						}
					}
				}
				UpdateKind::Published { reply_uri } => {
					if let Some(uri) = self.thread_uri.clone().or(reply_uri) {
						if self.thread_uri.is_some() {
							self.worker.send(Job::LoadThread { uri });
						} else if self.page == 3 {
							self.worker.send(Job::LoadProfile {
								category: self.profile_category,
							});
						} else {
							self.worker.send(Job::RefreshFeed(self.page));
						}
					} else if self.page == 3 {
						self.worker.send(Job::LoadProfile {
							category: self.profile_category,
						});
					} else {
						self.worker.send(Job::RefreshFeed(self.page));
					}
				}
				UpdateKind::Error => {
					if was_logging_in && !update.signed_in {
						if let Ok(mut dialogs) = ShellDialogs::open() {
							let answers = vec![
								("cancel".to_string(), "Cancel".to_string()),
								("retry".to_string(), "Try again".to_string()),
							];
							let prompt = format!("Sign-in failed:\n{}", update.message);
							if matches!(dialogs.question(&prompt, &answers), Ok(Some(c)) if c == "retry")
							{
								drop(dialogs);
								self.login();
							}
						}
					}
				}
			}
		}
		changed
	}
}

fn load_icon(file: &str) -> Option<slint::Image> {
	let path = clam_applet::package_path(PACKAGE, file)?;
	let data = std::fs::read(&path).ok()?;
	let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).ok()?;
	let size = tree.size().to_int_size();
	let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height())?;
	resvg::render(
		&tree,
		resvg::tiny_skia::Transform::default(),
		&mut pixmap.as_mut(),
	);
	let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
		pixmap.data(),
		size.width(),
		size.height(),
	);
	Some(slint::Image::from_rgba8_premultiplied(buffer))
}

fn main() {
	let ui = match BlueskySurface::new() {
		Ok(ui) => ui,
		Err(error) => {
			eprintln!("clam-bluesky: {error}");
			std::process::exit(1);
		}
	};
	clam_settings::apply_shell_theme!(&ui);
	let icons = Icons::load();
	let worker = Worker::start();
	let media = MediaCache::start();
	worker.send(Job::Resume);

	let app = Rc::new(RefCell::new(App {
		ui,
		worker,
		media,
		posts: Vec::new(),
		card_bounds: Vec::new(),
		profile: ProfileInfo::default(),
		profile_category: ProfileCategory::Posts,
		saved_feed: None,
		thread_uri: None,
		compose: None,
		lightbox: None,
		account: String::new(),
		status: "Connecting to Bluesky…".to_string(),
		search_query: String::new(),
		page: 0,
		cursor: 0,
		focus_visible: false,
		quit: false,
		dirty: true,
		initial_prompt_shown: false,
		pending_login: None,
		started_at: Instant::now(),
		last_gif_tick: Instant::now(),
	}));
	app.borrow().apply_icons(&icons);

	compiled::mark_ready();
	let Some(mut actions) = Actions::start() else {
		eprintln!("clam-bluesky: cannot bind the action socket");
		std::process::exit(1);
	};
	let mut pad = PadInput::new();

	{
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_selected(move |index| {
			if let Some(app) = weak.upgrade() {
				let mut app = app.borrow_mut();
				app.focus_visible = false;
				app.select_page(index.max(0) as usize);
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_select_profile_category(move |index| {
			if let Some(app) = weak.upgrade() {
				let mut app = app.borrow_mut();
				app.focus_visible = false;
				app.select_profile_category(index.max(0) as usize);
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_back(move || {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut().close_thread();
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_sign_out(move || {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut().sign_out();
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_search_prompt(move || {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut().prompt_search();
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_primary_action(move || {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut().open_compose(None);
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_action(move |index, act| {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut()
					.post_action(index.max(0) as usize, act.max(0) as usize);
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_tap_post(move |x, y| {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut().tap_post_at(x, y);
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_lightbox_prev(move || {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut().lightbox_step(-1);
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_lightbox_next(move || {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut().lightbox_step(1);
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_lightbox_close(move || {
			if let Some(app) = weak.upgrade() {
				let mut app = app.borrow_mut();
				app.lightbox = None;
				app.dirty = true;
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_compose_edit_text(move || {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut().compose_open_keyboard();
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_compose_add_photo(move || {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut().compose_add_photo();
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_compose_remove_photo(move |idx| {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut().compose_remove_photo(idx.max(0) as usize);
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_compose_cancel(move || {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut().compose_cancel();
			}
		});
		let weak = Rc::downgrade(&app);
		app.borrow().ui.on_compose_submit(move || {
			if let Some(app) = weak.upgrade() {
				app.borrow_mut().compose_submit();
			}
		});
	}

	let timer = slint::Timer::default();
	let weak = Rc::downgrade(&app);
	timer.start(
		slint::TimerMode::Repeated,
		Duration::from_millis(13),
		move || {
			let Some(app) = weak.upgrade() else {
				return;
			};
			let mut app = app.borrow_mut();
			for action in actions.poll() {
				if matches!(action.as_str(), "return" | "applet-quit" | "back" | "quit") {
					app.quit = true;
				}
			}
			for event in pad.poll_events() {
				match event {
					Input::Button(button) => app.input(button),
					Input::Axis(axis, value) => app.axis(axis, f64::from(value)),
				}
			}
			app.poll_compose_keyboard();
			if app.media.has_gifs() && app.last_gif_tick.elapsed() >= Duration::from_millis(80) {
				app.last_gif_tick = Instant::now();
				app.dirty = true;
			}
			if app.idle_updates() {
				app.dirty = true;
			}
			if app.dirty {
				app.present();
			}
			if app.quit {
				slint::quit_event_loop().ok();
			}
		},
	);

	app.borrow().ui.show().ok();
	app.borrow_mut().present();
	let _ = slint::run_event_loop();
	compiled::clear_ready();
}
