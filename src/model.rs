use serde::{Deserialize, Serialize};
use serde_json::Value;
use unicode_segmentation::UnicodeSegmentation;

pub const MAX_POST_GRAPHEMES: usize = 300;
pub const MAX_GALLERY_IMAGES: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileCategory {
	Posts = 0,
	Replies = 1,
	Media = 2,
	Likes = 3,
}

impl ProfileCategory {
	pub fn from_index(index: usize) -> Self {
		match index {
			1 => Self::Replies,
			2 => Self::Media,
			3 => Self::Likes,
			_ => Self::Posts,
		}
	}

	pub fn label(self) -> &'static str {
		match self {
			Self::Posts => "Posts",
			Self::Replies => "Replies",
			Self::Media => "Media",
			Self::Likes => "Likes",
		}
	}
}

#[derive(Clone, Debug, Default)]
pub struct ProfileInfo {
	pub display_name: String,
	pub handle: String,
	pub avatar_url: String,
	pub banner_url: String,
	pub description: String,
	pub followers: i64,
	pub following: i64,
	pub posts_count: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PostImage {
	pub thumb: String,
	pub fullsize: String,
	pub alt: String,
	pub width: u32,
	pub height: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Post {
	pub author: String,
	pub handle: String,
	#[serde(default)]
	pub avatar_url: String,
	pub text: String,
	pub created: String,
	pub uri: String,
	pub cid: String,
	#[serde(default)]
	pub like_uri: String,
	#[serde(default)]
	pub thread_root_uri: String,
	#[serde(default)]
	pub thread_root_cid: String,
	#[serde(default)]
	pub repost_uri: String,
	pub likes: i64,
	pub reposts: i64,
	pub replies: i64,
	pub liked: bool,
	pub reposted: bool,
	#[serde(default)]
	pub images: Vec<PostImage>,
	#[serde(default)]
	pub video_playlist: String,
	#[serde(default)]
	pub video_thumb: String,
	#[serde(default)]
	pub video_width: u32,
	#[serde(default)]
	pub video_height: u32,
	#[serde(default)]
	pub gif_url: String,
	#[serde(default)]
	pub gif_width: u32,
	#[serde(default)]
	pub gif_height: u32,
	#[serde(default)]
	pub reply_depth: i32,
	#[serde(default)]
	pub is_focused_thread: bool,
}

#[derive(Clone, Debug)]
pub struct ReplyTarget {
	pub handle: String,
	pub uri: String,
	pub cid: String,
	pub root_uri: String,
	pub root_cid: String,
}

impl Post {
	pub fn from_value(item: &Value) -> Option<Self> {
		let post = item.get("post").unwrap_or(item);
		let author = post.get("author")?;
		let viewer = post.get("viewer");
		let record = post.get("record")?;
		let thread_root = record.get("reply").and_then(|reply| reply.get("root"));
		let images = extract_embed_images(post.get("embed"));
		let (video_playlist, video_thumb, video_width, video_height) =
			extract_embed_video(post.get("embed"));
		let (gif_url, gif_width, gif_height) = extract_embed_gif(post.get("embed"));
		Some(Self {
			author: author
				.get("displayName")
				.and_then(Value::as_str)
				.filter(|s| !s.trim().is_empty())
				.or_else(|| author.get("handle").and_then(Value::as_str))
				.unwrap_or("Bluesky user")
				.to_string(),
			handle: author.get("handle")?.as_str()?.to_string(),
			avatar_url: author
				.get("avatar")
				.and_then(Value::as_str)
				.unwrap_or_default()
				.to_string(),
			text: record
				.get("text")
				.and_then(Value::as_str)
				.unwrap_or_default()
				.to_string(),
			created: record
				.get("createdAt")
				.and_then(Value::as_str)
				.unwrap_or_default()
				.to_string(),
			uri: post.get("uri")?.as_str()?.to_string(),
			cid: post.get("cid")?.as_str()?.to_string(),
			like_uri: viewer
				.and_then(|v| v.get("like"))
				.and_then(Value::as_str)
				.unwrap_or_default()
				.to_string(),
			thread_root_uri: thread_root
				.and_then(|root| root.get("uri"))
				.and_then(Value::as_str)
				.unwrap_or_default()
				.to_string(),
			thread_root_cid: thread_root
				.and_then(|root| root.get("cid"))
				.and_then(Value::as_str)
				.unwrap_or_default()
				.to_string(),
			repost_uri: viewer
				.and_then(|v| v.get("repost"))
				.and_then(Value::as_str)
				.unwrap_or_default()
				.to_string(),
			likes: post.get("likeCount").and_then(Value::as_i64).unwrap_or(0),
			reposts: post.get("repostCount").and_then(Value::as_i64).unwrap_or(0),
			replies: post.get("replyCount").and_then(Value::as_i64).unwrap_or(0),
			liked: viewer
				.and_then(|v| v.get("like"))
				.and_then(Value::as_str)
				.is_some(),
			reposted: viewer
				.and_then(|v| v.get("repost"))
				.and_then(Value::as_str)
				.is_some(),
			images,
			video_playlist,
			video_thumb,
			video_width,
			video_height,
			gif_url,
			gif_width,
			gif_height,
			reply_depth: 0,
			is_focused_thread: false,
		})
	}

	pub fn reply_target(&self) -> ReplyTarget {
		ReplyTarget {
			handle: self.handle.clone(),
			uri: self.uri.clone(),
			cid: self.cid.clone(),
			root_uri: if self.thread_root_uri.is_empty() {
				self.uri.clone()
			} else {
				self.thread_root_uri.clone()
			},
			root_cid: if self.thread_root_cid.is_empty() {
				self.cid.clone()
			} else {
				self.thread_root_cid.clone()
			},
		}
	}
}

pub fn extract_embed_images(embed: Option<&Value>) -> Vec<PostImage> {
	let Some(embed) = embed else {
		return Vec::new();
	};
	if let Some(media) = embed.get("media") {
		let nested = extract_embed_images(Some(media));
		if !nested.is_empty() {
			return nested;
		}
	}
	let array = embed
		.get("images")
		.and_then(Value::as_array)
		.or_else(|| embed.get("items").and_then(Value::as_array));
	let Some(items) = array else {
		return Vec::new();
	};
	items
		.iter()
		.filter_map(|img| {
			let thumb = img
				.get("thumb")
				.or_else(|| img.get("thumbnail"))
				.or_else(|| img.get("fullsize"))
				.and_then(Value::as_str)?;
			let fullsize = img
				.get("fullsize")
				.and_then(Value::as_str)
				.unwrap_or(thumb);
			let alt = img
				.get("alt")
				.and_then(Value::as_str)
				.unwrap_or_default();
			let ratio = img.get("aspectRatio");
			let width = ratio
				.and_then(|r| r.get("width"))
				.and_then(Value::as_u64)
				.unwrap_or(0) as u32;
			let height = ratio
				.and_then(|r| r.get("height"))
				.and_then(Value::as_u64)
				.unwrap_or(0) as u32;
			Some(PostImage {
				thumb: thumb.to_string(),
				fullsize: fullsize.to_string(),
				alt: alt.to_string(),
				width,
				height,
			})
		})
		.collect()
}

pub fn extract_embed_video(embed: Option<&Value>) -> (String, String, u32, u32) {
	let Some(embed) = embed else {
		return (String::new(), String::new(), 0, 0);
	};
	if let Some(media) = embed.get("media") {
		let nested = extract_embed_video(Some(media));
		if !nested.0.is_empty() {
			return nested;
		}
	}
	let kind = embed.get("$type").and_then(Value::as_str).unwrap_or_default();
	let playlist = embed.get("playlist").and_then(Value::as_str).unwrap_or_default();
	if kind.contains("embed.video") || !playlist.is_empty() {
		let thumb = embed
			.get("thumbnail")
			.and_then(Value::as_str)
			.unwrap_or_default()
			.to_string();
		let ratio = embed.get("aspectRatio");
		let width = ratio
			.and_then(|r| r.get("width"))
			.and_then(Value::as_u64)
			.unwrap_or(16) as u32;
		let height = ratio
			.and_then(|r| r.get("height"))
			.and_then(Value::as_u64)
			.unwrap_or(9) as u32;
		return (playlist.to_string(), thumb, width, height);
	}
	(String::new(), String::new(), 0, 0)
}

pub fn extract_embed_gif(embed: Option<&Value>) -> (String, u32, u32) {
	let Some(embed) = embed else {
		return (String::new(), 0, 0);
	};
	if let Some(media) = embed.get("media") {
		let nested = extract_embed_gif(Some(media));
		if !nested.0.is_empty() {
			return nested;
		}
	}
	if let Some(ext) = embed.get("external") {
		let uri = ext.get("uri").and_then(Value::as_str).unwrap_or_default();
		let lower = uri.to_ascii_lowercase();
		if lower.contains(".gif") || lower.contains("media.tenor.com") || lower.contains("giphy.com") {
			let (w, h) = parse_query_dimensions(uri);
			return (uri.to_string(), w, h);
		}
	}
	(String::new(), 0, 0)
}

fn parse_query_dimensions(url: &str) -> (u32, u32) {
	let Some(query) = url.split('?').nth(1) else {
		return (0, 0);
	};
	let mut w = 0_u32;
	let mut h = 0_u32;
	for pair in query.split('&') {
		let mut parts = pair.splitn(2, '=');
		let k = parts.next().unwrap_or_default();
		let v = parts.next().unwrap_or_default();
		if k == "ww" || k == "w" {
			w = v.parse().unwrap_or(w);
		} else if k == "hh" || k == "h" {
			h = v.parse().unwrap_or(h);
		}
	}
	(w, h)
}

pub fn flatten_thread(thread: &Value) -> Vec<Post> {
	let mut parents = Vec::new();
	let mut cursor = thread.get("parent");
	while let Some(node) = cursor {
		if let Some(post) = Post::from_value(node) {
			parents.push(post);
		}
		cursor = node.get("parent");
	}
	parents.reverse();

	let mut out = parents;
	if let Some(mut main_post) = Post::from_value(thread) {
		main_post.is_focused_thread = true;
		out.push(main_post);
	}
	if let Some(replies) = thread.get("replies").and_then(Value::as_array) {
		for reply in replies {
			collect_replies(reply, 1, &mut out);
		}
	}
	out
}

fn collect_replies(node: &Value, depth: i32, out: &mut Vec<Post>) {
	let Some(mut post) = Post::from_value(node) else {
		return;
	};
	post.reply_depth = depth.min(3);
	out.push(post);
	if let Some(children) = node.get("replies").and_then(Value::as_array) {
		for child in children.iter().take(4) {
			collect_replies(child, depth + 1, out);
		}
	}
}

pub fn grapheme_count(text: &str) -> usize {
	text.graphemes(true).count()
}

pub fn media_height_for_post(post: &Post) -> f32 {
	let card_w = (464.0_f32 - (post.reply_depth as f32 * 14.0)).max(260.0);
	if !post.images.is_empty() {
		return match post.images.len() {
			1 => {
				let img = &post.images[0];
				aspect_box_height(card_w, img.width, img.height, 140.0, 340.0, 220.0)
			}
			2 => {
				let cell_w = (card_w - 8.0) * 0.5;
				let h0 = aspect_box_height(
					cell_w,
					post.images[0].width,
					post.images[0].height,
					120.0,
					240.0,
					170.0,
				);
				let h1 = aspect_box_height(
					cell_w,
					post.images[1].width,
					post.images[1].height,
					120.0,
					240.0,
					170.0,
				);
				h0.max(h1)
			}
			_ => 328.0,
		};
	}
	if !post.gif_url.is_empty() {
		return aspect_box_height(card_w, post.gif_width, post.gif_height, 140.0, 320.0, 220.0);
	}
	if !post.video_playlist.is_empty() {
		return aspect_box_height(
			card_w,
			post.video_width,
			post.video_height,
			140.0,
			320.0,
			220.0,
		);
	}
	0.0
}

fn aspect_box_height(width: f32, w: u32, h: u32, min_h: f32, max_h: f32, fallback_h: f32) -> f32 {
	if w > 0 && h > 0 {
		(width * (h as f32 / w as f32)).clamp(min_h, max_h)
	} else {
		fallback_h
	}
}

pub fn compute_card_height(post: &Post) -> f32 {
	let header = 64.0_f32;
	let footer = 52.0_f32;
	let text_height = estimate_text_height(&post.text);
	let media_height = media_height_for_post(post);
	let media_gap = if media_height > 0.0 { 10.0 } else { 0.0 };
	header + text_height + media_gap + media_height + footer
}

pub fn estimate_text_height(text: &str) -> f32 {
	if text.trim().is_empty() {
		return 10.0;
	}
	let chars_per_line = 38.0_f32;
	let mut lines = 0_usize;
	for paragraph in text.split('\n') {
		let count = paragraph.graphemes(true).count();
		if count == 0 {
			lines += 1;
		} else {
			lines += ((count as f32) / chars_per_line).ceil() as usize;
		}
	}
	let clamped = lines.clamp(1, 10);
	(clamped as f32) * 23.0 + 12.0
}

pub fn format_count(n: i64) -> String {
	if n >= 1_000_000 {
		format!("{:.1}M", n as f64 / 1_000_000.0)
	} else if n >= 1_000 {
		format!("{:.1}K", n as f64 / 1_000.0)
	} else {
		n.to_string()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn parses_legacy_images_and_4_plus_gallery() {
		let legacy = json!({
			"$type": "app.bsky.embed.images#view",
			"images": [
				{ "thumb": "https://cdn/t1.jpg", "fullsize": "https://cdn/f1.jpg", "alt": "one", "aspectRatio": { "width": 800, "height": 600 } },
				{ "thumb": "https://cdn/t2.jpg", "fullsize": "https://cdn/f2.jpg", "alt": "two" }
			]
		});
		let imgs = extract_embed_images(Some(&legacy));
		assert_eq!(imgs.len(), 2);
		assert_eq!(imgs[0].thumb, "https://cdn/t1.jpg");
		assert_eq!(imgs[0].width, 800);

		let gallery = json!({
			"$type": "app.bsky.embed.gallery#view",
			"items": [
				{ "$type": "app.bsky.embed.gallery#viewImage", "thumbnail": "https://cdn/g1.jpg", "fullsize": "https://cdn/gf1.jpg", "alt": "a", "aspectRatio": { "width": 100, "height": 100 } },
				{ "$type": "app.bsky.embed.gallery#viewImage", "thumbnail": "https://cdn/g2.jpg", "fullsize": "https://cdn/gf2.jpg", "alt": "b" },
				{ "$type": "app.bsky.embed.gallery#viewImage", "thumbnail": "https://cdn/g3.jpg", "fullsize": "https://cdn/gf3.jpg", "alt": "c" },
				{ "$type": "app.bsky.embed.gallery#viewImage", "thumbnail": "https://cdn/g4.jpg", "fullsize": "https://cdn/gf4.jpg", "alt": "d" },
				{ "$type": "app.bsky.embed.gallery#viewImage", "thumbnail": "https://cdn/g5.jpg", "fullsize": "https://cdn/gf5.jpg", "alt": "e" }
			]
		});
		let gimgs = extract_embed_images(Some(&gallery));
		assert_eq!(gimgs.len(), 5);
		assert_eq!(gimgs[4].thumb, "https://cdn/g5.jpg");
		assert_eq!(gimgs[4].fullsize, "https://cdn/gf5.jpg");
	}

	#[test]
	fn parses_record_with_media_gallery() {
		let rwm = json!({
			"$type": "app.bsky.embed.recordWithMedia#view",
			"media": {
				"$type": "app.bsky.embed.gallery#view",
				"items": [
					{ "thumbnail": "https://cdn/m1.jpg", "fullsize": "https://cdn/mf1.jpg", "alt": "media" }
				]
			}
		});
		let imgs = extract_embed_images(Some(&rwm));
		assert_eq!(imgs.len(), 1);
		assert_eq!(imgs[0].alt, "media");
	}

	#[test]
	fn flattens_thread_parents_and_replies() {
		let thread = json!({
			"parent": {
				"post": {
					"uri": "at://did:1/post/0",
					"cid": "cid0",
					"author": { "handle": "alice.bsky.social", "displayName": "Alice" },
					"record": { "text": "Parent post" }
				}
			},
			"post": {
				"uri": "at://did:1/post/1",
				"cid": "cid1",
				"author": { "handle": "bob.bsky.social", "displayName": "Bob" },
				"record": { "text": "Main post" }
			},
			"replies": [
				{
					"post": {
						"uri": "at://did:1/post/2",
						"cid": "cid2",
						"author": { "handle": "carol.bsky.social", "displayName": "Carol" },
						"record": { "text": "Reply 1" }
					}
				}
			]
		});
		let list = flatten_thread(&thread);
		assert_eq!(list.len(), 3);
		assert_eq!(list[0].text, "Parent post");
		assert!(!list[0].is_focused_thread);
		assert_eq!(list[1].text, "Main post");
		assert!(list[1].is_focused_thread);
		assert_eq!(list[2].text, "Reply 1");
		assert_eq!(list[2].reply_depth, 1);
	}

	#[test]
	fn counts_emoji_graphemes_correctly() {
		assert_eq!(grapheme_count("Hello 👨‍👩‍👧‍👦!"), 8);
	}
}
