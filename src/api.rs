use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use atrium_api::app::bsky::embed::defs::AspectRatioData;
use atrium_api::app::bsky::embed::images::{ImageData, MainData as ImagesMainData};
use atrium_api::app::bsky::feed::{
	get_author_feed, get_post_thread, get_timeline, like, post, repost, search_posts,
};
use atrium_api::com::atproto::repo::{create_record, strong_ref};
use atrium_api::types::string::{Cid, Datetime, Nsid, RecordKey};
use atrium_api::types::{LimitedNonZeroU8, LimitedU16, Union, Unknown};
use bsky_sdk::BskyAgent;
use bsky_sdk::agent::config::{Config, FileStore};
use bsky_sdk::record::Record;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::media::encode_upload_image;
use crate::model::{
	MAX_GALLERY_IMAGES, Post, ProfileCategory, ProfileInfo, ReplyTarget, flatten_thread,
};

pub enum Job {
	Resume,
	Login {
		identifier: String,
		password: Zeroizing<String>,
	},
	LoginFactor {
		identifier: String,
		password: Zeroizing<String>,
		token: String,
	},
	RefreshFeed(usize),
	LoadProfile {
		category: ProfileCategory,
	},
	LoadThread {
		uri: String,
	},
	Search {
		query: String,
	},
	Like {
		uri: String,
		cid: String,
		like_uri: String,
		liked: bool,
	},
	Repost {
		uri: String,
		cid: String,
		repost_uri: String,
		reposted: bool,
	},
	Publish {
		text: String,
		images: Vec<PathBuf>,
		reply_to: Option<ReplyTarget>,
	},
	SignOut,
}

#[derive(Clone, Copy)]
pub enum AuthFactorState {
	Required,
	Invalid,
}

enum JobError {
	AuthFactor(AuthFactorState),
	Message(String),
}

impl From<String> for JobError {
	fn from(message: String) -> Self {
		Self::Message(message)
	}
}

impl From<std::io::Error> for JobError {
	fn from(error: std::io::Error) -> Self {
		Self::Message(error.to_string())
	}
}

pub enum UpdateKind {
	Feed {
		posts: Vec<Post>,
		page: usize,
	},
	Profile {
		profile: ProfileInfo,
		posts: Vec<Post>,
		category: ProfileCategory,
	},
	Thread {
		uri: String,
		posts: Vec<Post>,
	},
	Search {
		query: String,
		posts: Vec<Post>,
	},
	LikeUpdated {
		uri: String,
		liked: bool,
		like_uri: String,
	},
	RepostUpdated {
		uri: String,
		reposted: bool,
		repost_uri: String,
	},
	Published {
		reply_uri: Option<String>,
	},
	SignedOut,
	NeedsLogin,
	Error,
}

pub struct Update {
	pub kind: UpdateKind,
	pub account: String,
	pub message: String,
	pub signed_in: bool,
	pub auth_factor: Option<AuthFactorState>,
}

pub struct Worker {
	jobs: Sender<Job>,
	pub updates: Receiver<Update>,
}

impl Worker {
	pub fn start() -> Self {
		let (jobs, incoming) = mpsc::channel();
		let (updates, results) = mpsc::channel();
		thread::Builder::new()
			.name("clam-bluesky-network".into())
			.spawn(move || {
				let runtime = match tokio::runtime::Builder::new_multi_thread()
					.enable_all()
					.build()
				{
					Ok(runtime) => runtime,
					Err(error) => {
						let _ = updates.send(Update {
							kind: UpdateKind::Error,
							account: String::new(),
							message: error.to_string(),
							signed_in: false,
							auth_factor: None,
						});
						return;
					}
				};
				let path = session_path();
				let mut agent: Option<BskyAgent> = None;
				let mut account = String::new();
				for job in incoming {
					let result = runtime.block_on(handle_job(&mut agent, &mut account, &path, job));
					if updates.send(result).is_err() {
						break;
					}
				}
			})
			.expect("start Bluesky network worker");
		Self {
			jobs,
			updates: results,
		}
	}

	pub fn send(&self, job: Job) {
		let _ = self.jobs.send(job);
	}
}

fn session_path() -> PathBuf {
	let data = std::env::var_os("XDG_DATA_HOME")
		.map(PathBuf::from)
		.or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
		.unwrap_or_else(|| PathBuf::from("/tmp"));
	data.join("clam/applets/bluesky/session.json")
}

fn login_error(message: String) -> JobError {
	if message.contains("AuthFactorTokenRequired") {
		JobError::AuthFactor(AuthFactorState::Required)
	} else if message.contains("AuthFactorTokenInvalid") || message.contains("InvalidToken") {
		JobError::AuthFactor(AuthFactorState::Invalid)
	} else {
		JobError::Message(message)
	}
}

async fn persist_session(agent: &BskyAgent, path: &Path) -> Result<(), JobError> {
	if let Some(parent) = path.parent() {
		fs::create_dir_all(parent)?;
	}
	let store = FileStore::new(path.to_string_lossy().to_string());
	agent
		.to_config()
		.await
		.save(&store)
		.await
		.map_err(|error| error.to_string())?;
	#[cfg(unix)]
	fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
	Ok(())
}

async fn complete_login(
	agent: &mut Option<BskyAgent>,
	account: &mut String,
	path: &Path,
	fresh: BskyAgent,
) -> Result<Update, JobError> {
	persist_session(&fresh, path).await?;
	let session = fresh
		.api
		.com
		.atproto
		.server
		.get_session()
		.await
		.map_err(|_| "Bluesky did not return a session".to_string())?;
	let handle = session.data.handle.to_string();
	*account = handle.clone();
	*agent = Some(fresh);
	let posts = load_feed(agent.as_ref().unwrap(), 0).await?;
	Ok(Update {
		kind: UpdateKind::Feed { posts, page: 0 },
		account: handle,
		message: "Your following feed".to_string(),
		signed_in: true,
		auth_factor: None,
	})
}

async fn handle_job(
	agent: &mut Option<BskyAgent>,
	account: &mut String,
	path: &PathBuf,
	job: Job,
) -> Update {
	let result: Result<Update, JobError> = async {
		match job {
			Job::Resume => {
				if !path.is_file() {
					return Ok(Update {
						kind: UpdateKind::NeedsLogin,
						account: String::new(),
						message: "Sign in to see your feed".to_string(),
						signed_in: false,
						auth_factor: None,
					});
				}
				let store = FileStore::new(path.to_string_lossy().to_string());
				let config = match Config::load(&store).await {
					Ok(config) => config,
					Err(_) => {
						return Ok(Update {
							kind: UpdateKind::NeedsLogin,
							account: String::new(),
							message: "Saved session could not be read".to_string(),
							signed_in: false,
							auth_factor: None,
						});
					}
				};
				let restored = match BskyAgent::builder().config(config).build().await {
					Ok(restored) => restored,
					Err(_) => {
						return Ok(Update {
							kind: UpdateKind::NeedsLogin,
							account: String::new(),
							message: "Saved Bluesky session has expired".to_string(),
							signed_in: false,
							auth_factor: None,
						});
					}
				};
				let session = match restored.api.com.atproto.server.get_session().await {
					Ok(session) => session,
					Err(_) => {
						return Ok(Update {
							kind: UpdateKind::NeedsLogin,
							account: String::new(),
							message: "Saved Bluesky session has expired".to_string(),
							signed_in: false,
							auth_factor: None,
						});
					}
				};
				let handle = session.data.handle.to_string();
				*account = handle.clone();
				*agent = Some(restored);
				let posts = load_feed(agent.as_ref().unwrap(), 0).await?;
				Ok(Update {
					kind: UpdateKind::Feed { posts, page: 0 },
					account: handle,
					message: "Your following feed".to_string(),
					signed_in: true,
					auth_factor: None,
				})
			}
			Job::Login {
				identifier,
				password,
			} => {
				let fresh = BskyAgent::builder()
					.build()
					.await
					.map_err(|error| error.to_string())?;
				fresh
					.login(&identifier, password.as_str())
					.await
					.map_err(|error| login_error(error.to_string()))?;
				complete_login(agent, account, path, fresh).await
			}
			Job::LoginFactor {
				identifier,
				password,
				token,
			} => {
				let fresh = BskyAgent::builder()
					.build()
					.await
					.map_err(|error| error.to_string())?;
				let session = fresh
					.api
					.com
					.atproto
					.server
					.create_session(
						atrium_api::com::atproto::server::create_session::InputData {
							allow_takendown: None,
							auth_factor_token: Some(token),
							identifier,
							password: password.to_string(),
						}
						.into(),
					)
					.await
					.map_err(|error| login_error(error.to_string()))?;
				fresh
					.resume_session(session)
					.await
					.map_err(|error| error.to_string())?;
				complete_login(agent, account, path, fresh).await
			}
			Job::RefreshFeed(page) => {
				let current = agent
					.as_ref()
					.ok_or_else(|| "Sign in to see your feed".to_string())?;
				let posts = load_feed(current, page).await?;
				let message = match page {
					1 => "Latest notifications",
					_ => "Your following feed",
				};
				Ok(Update {
					kind: UpdateKind::Feed { posts, page },
					account: account.clone(),
					message: message.to_string(),
					signed_in: true,
					auth_factor: None,
				})
			}
			Job::LoadProfile { category } => {
				let current = agent
					.as_ref()
					.ok_or_else(|| "Sign in to see your profile".to_string())?;
				let (profile, posts) = load_profile(current, category).await?;
				Ok(Update {
					kind: UpdateKind::Profile {
						profile,
						posts,
						category,
					},
					account: account.clone(),
					message: format!("Profile · {}", category.label()),
					signed_in: true,
					auth_factor: None,
				})
			}
			Job::LoadThread { uri } => {
				let current = agent
					.as_ref()
					.ok_or_else(|| "Sign in to view replies".to_string())?;
				let response = current
					.api
					.app
					.bsky
					.feed
					.get_post_thread(
						get_post_thread::ParametersData {
							depth: LimitedU16::<1000>::try_from(6).ok(),
							parent_height: LimitedU16::<1000>::try_from(4).ok(),
							uri: uri.clone(),
						}
						.into(),
					)
					.await
					.map_err(|error| error.to_string())?;
				let thread_val =
					serde_json::to_value(response.data.thread).map_err(|e| e.to_string())?;
				let posts = flatten_thread(&thread_val);
				Ok(Update {
					kind: UpdateKind::Thread { uri, posts },
					account: account.clone(),
					message: "Post thread".to_string(),
					signed_in: true,
					auth_factor: None,
				})
			}
			Job::Search { query } => {
				let current = agent
					.as_ref()
					.ok_or_else(|| "Sign in to search Bluesky".to_string())?;
				let posts = search_feed(current, &query).await?;
				let count = posts.len();
				Ok(Update {
					kind: UpdateKind::Search {
						query: query.clone(),
						posts,
					},
					account: account.clone(),
					message: format!("{count} results for \"{query}\""),
					signed_in: true,
					auth_factor: None,
				})
			}
			Job::Like {
				uri,
				cid,
				like_uri,
				liked,
			} => {
				let current = agent
					.as_ref()
					.ok_or_else(|| "Sign in before liking posts".to_string())?;
				let (new_liked, new_like_uri) = if liked {
					let key = like_uri.rsplit('/').next().unwrap_or_default();
					let key = RecordKey::new(key.to_string()).map_err(|error| error.to_string())?;
					like::Record::delete(current, key)
						.await
						.map_err(|error| error.to_string())?;
					(false, String::new())
				} else {
					let subject = strong_ref::MainData {
						cid: cid.parse::<Cid>().map_err(|error| error.to_string())?,
						uri: uri.clone(),
					};
					let created = like::RecordData {
						created_at: Datetime::now(),
						subject: subject.into(),
						via: None,
					}
					.create(current)
					.await
					.map_err(|error| error.to_string())?;
					(true, created.data.uri)
				};
				Ok(Update {
					kind: UpdateKind::LikeUpdated {
						uri,
						liked: new_liked,
						like_uri: new_like_uri,
					},
					account: account.clone(),
					message: if new_liked {
						"Liked post".to_string()
					} else {
						"Removed like".to_string()
					},
					signed_in: true,
					auth_factor: None,
				})
			}
			Job::Repost {
				uri,
				cid,
				repost_uri,
				reposted,
			} => {
				let current = agent
					.as_ref()
					.ok_or_else(|| "Sign in before reposting".to_string())?;
				let (new_reposted, new_repost_uri) = if reposted {
					let key = repost_uri.rsplit('/').next().unwrap_or_default();
					let key = RecordKey::new(key.to_string()).map_err(|error| error.to_string())?;
					repost::Record::delete(current, key)
						.await
						.map_err(|error| error.to_string())?;
					(false, String::new())
				} else {
					let subject = strong_ref::MainData {
						cid: cid.parse::<Cid>().map_err(|error| error.to_string())?,
						uri: uri.clone(),
					};
					let created = repost::RecordData {
						created_at: Datetime::now(),
						subject: subject.into(),
						via: None,
					}
					.create(current)
					.await
					.map_err(|error| error.to_string())?;
					(true, created.data.uri)
				};
				Ok(Update {
					kind: UpdateKind::RepostUpdated {
						uri,
						reposted: new_reposted,
						repost_uri: new_repost_uri,
					},
					account: account.clone(),
					message: if new_reposted {
						"Reposted".to_string()
					} else {
						"Removed repost".to_string()
					},
					signed_in: true,
					auth_factor: None,
				})
			}
			Job::Publish {
				text,
				images,
				reply_to,
			} => {
				let current = agent
					.as_ref()
					.ok_or_else(|| "Sign in before posting".to_string())?;
				publish_post(current, &text, &images, reply_to.as_ref()).await?;
				Ok(Update {
					kind: UpdateKind::Published {
						reply_uri: reply_to.map(|r| r.uri),
					},
					account: account.clone(),
					message: "Post published".to_string(),
					signed_in: true,
					auth_factor: None,
				})
			}
			Job::SignOut => {
				*agent = None;
				account.clear();
				let _ = fs::remove_file(path);
				Ok(Update {
					kind: UpdateKind::SignedOut,
					account: String::new(),
					message: "Signed out".to_string(),
					signed_in: false,
					auth_factor: None,
				})
			}
		}
	}
	.await;

	match result {
		Ok(update) => update,
		Err(error) => {
			let (message, auth_factor) = match error {
				JobError::AuthFactor(AuthFactorState::Required) => (
					"A verification code was sent to your email".to_string(),
					Some(AuthFactorState::Required),
				),
				JobError::AuthFactor(AuthFactorState::Invalid) => (
					"That code was not accepted. Check your latest email".to_string(),
					Some(AuthFactorState::Invalid),
				),
				JobError::Message(message) => (message, None),
			};
			Update {
				kind: UpdateKind::Error,
				account: account.clone(),
				message,
				signed_in: agent.is_some(),
				auth_factor,
			}
		}
	}
}

async fn load_feed(agent: &BskyAgent, page: usize) -> Result<Vec<Post>, String> {
	match page {
		1 => {
			let response = agent
				.api
				.app
				.bsky
				.notification
				.list_notifications(
					atrium_api::app::bsky::notification::list_notifications::ParametersData {
						cursor: None,
						limit: LimitedNonZeroU8::<100>::try_from(40).ok(),
						priority: None,
						reasons: None,
						seen_at: None,
					}
					.into(),
				)
				.await
				.map_err(|error| error.to_string())?;
			let rows = serde_json::to_value(response.data.notifications)
				.map_err(|error| error.to_string())?;
			Ok(rows
				.as_array()
				.into_iter()
				.flatten()
				.filter_map(|item| {
					let author = item.get("author")?;
					let reason = item
						.get("reason")
						.and_then(Value::as_str)
						.unwrap_or("interacted");
					let fallback_text = match reason {
						"like" => "Liked your post",
						"repost" => "Reposted your post",
						"follow" => "Followed you",
						"reply" => "Replied to your post",
						"mention" => "Mentioned you",
						"quote" => "Quoted your post",
						_ => "Interacted with your post",
					};
					let subject_uri = item
						.get("reasonSubject")
						.and_then(Value::as_str)
						.or_else(|| item.get("uri").and_then(Value::as_str))
						.unwrap_or_default();
					Some(Post {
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
						text: item
							.get("record")
							.and_then(|record| record.get("text"))
							.and_then(Value::as_str)
							.filter(|s| !s.trim().is_empty())
							.unwrap_or(fallback_text)
							.to_string(),
						created: item
							.get("indexedAt")
							.and_then(Value::as_str)
							.unwrap_or_default()
							.to_string(),
						uri: if matches!(reason, "reply" | "mention" | "quote") {
							item.get("uri")
								.and_then(Value::as_str)
								.unwrap_or(subject_uri)
								.to_string()
						} else {
							subject_uri.to_string()
						},
						cid: item
							.get("cid")
							.and_then(Value::as_str)
							.unwrap_or_default()
							.to_string(),
						..Post::default()
					})
				})
				.collect())
		}
		_ => {
			let response = agent
				.api
				.app
				.bsky
				.feed
				.get_timeline(
					get_timeline::ParametersData {
						algorithm: None,
						cursor: None,
						limit: LimitedNonZeroU8::<100>::try_from(40).ok(),
					}
					.into(),
				)
				.await
				.map_err(|error| error.to_string())?;
			let rows =
				serde_json::to_value(response.data.feed).map_err(|error| error.to_string())?;
			Ok(rows
				.as_array()
				.into_iter()
				.flatten()
				.filter_map(Post::from_value)
				.collect())
		}
	}
}

async fn search_feed(agent: &BskyAgent, query: &str) -> Result<Vec<Post>, String> {
	let response = agent
		.api
		.app
		.bsky
		.feed
		.search_posts(
			search_posts::ParametersData {
				author: None,
				cursor: None,
				domain: None,
				lang: None,
				limit: LimitedNonZeroU8::<100>::try_from(40).ok(),
				mentions: None,
				q: query.to_string(),
				since: None,
				sort: None,
				tag: None,
				until: None,
				url: None,
			}
			.into(),
		)
		.await
		.map_err(|error| error.to_string())?;
	let rows = serde_json::to_value(response.data.posts).map_err(|error| error.to_string())?;
	let Some(items) = rows.as_array() else {
		return Ok(Vec::new());
	};
	Ok(items.iter().filter_map(Post::from_value).collect())
}

async fn load_profile(
	agent: &BskyAgent,
	category: ProfileCategory,
) -> Result<(ProfileInfo, Vec<Post>), String> {
	let session = agent
		.api
		.com
		.atproto
		.server
		.get_session()
		.await
		.map_err(|_| "Sign in to see your profile".to_string())?;
	let did = session.data.did;

	let profile_resp = agent
		.api
		.app
		.bsky
		.actor
		.get_profile(
			atrium_api::app::bsky::actor::get_profile::ParametersData {
				actor: did.clone().into(),
			}
			.into(),
		)
		.await
		.map_err(|error| error.to_string())?;
	let p = profile_resp.data;
	let profile = ProfileInfo {
		display_name: p
			.display_name
			.filter(|s| !s.trim().is_empty())
			.unwrap_or_else(|| p.handle.to_string()),
		handle: p.handle.to_string(),
		avatar_url: p.avatar.unwrap_or_default(),
		banner_url: p.banner.unwrap_or_default(),
		description: p.description.unwrap_or_default(),
		followers: p.followers_count.unwrap_or(0),
		following: p.follows_count.unwrap_or(0),
		posts_count: p.posts_count.unwrap_or(0),
	};

	let rows = match category {
		ProfileCategory::Likes => {
			let response = agent
				.api
				.app
				.bsky
				.feed
				.get_actor_likes(
					atrium_api::app::bsky::feed::get_actor_likes::ParametersData {
						actor: did.into(),
						cursor: None,
						limit: LimitedNonZeroU8::<100>::try_from(40).ok(),
					}
					.into(),
				)
				.await
				.map_err(|error| error.to_string())?;
			serde_json::to_value(response.data.feed).map_err(|error| error.to_string())?
		}
		_ => {
			let filter = match category {
				ProfileCategory::Posts => "posts_no_replies",
				ProfileCategory::Replies => "posts_with_replies",
				ProfileCategory::Media => "posts_with_media",
				ProfileCategory::Likes => unreachable!(),
			};
			let response = agent
				.api
				.app
				.bsky
				.feed
				.get_author_feed(
					get_author_feed::ParametersData {
						actor: did.into(),
						cursor: None,
						filter: Some(filter.to_string()),
						include_pins: Some(matches!(category, ProfileCategory::Posts)),
						limit: LimitedNonZeroU8::<100>::try_from(40).ok(),
					}
					.into(),
				)
				.await
				.map_err(|error| error.to_string())?;
			serde_json::to_value(response.data.feed).map_err(|error| error.to_string())?
		}
	};

	let posts = rows
		.as_array()
		.into_iter()
		.flatten()
		.filter_map(Post::from_value)
		.collect();
	Ok((profile, posts))
}

async fn publish_post(
	agent: &BskyAgent,
	text: &str,
	images: &[PathBuf],
	reply_to: Option<&ReplyTarget>,
) -> Result<(), String> {
	let rich = bsky_sdk::rich_text::RichText::new_with_detect_facets(text)
		.await
		.map_err(|error| error.to_string())?;
	let reply = if let Some(target) = reply_to {
		let parent = strong_ref::MainData {
			cid: target
				.cid
				.parse::<Cid>()
				.map_err(|error| error.to_string())?,
			uri: target.uri.clone(),
		}
		.into();
		let root = strong_ref::MainData {
			cid: target
				.root_cid
				.parse::<Cid>()
				.map_err(|error| error.to_string())?,
			uri: target.root_uri.clone(),
		}
		.into();
		Some(post::ReplyRefData { parent, root }.into())
	} else {
		None
	};

	let capped: Vec<&PathBuf> = images.iter().take(MAX_GALLERY_IMAGES).collect();
	if capped.len() > 4 {
		let session = agent
			.api
			.com
			.atproto
			.server
			.get_session()
			.await
			.map_err(|_| "Sign in before posting".to_string())?;
		let mut gallery_items = Vec::with_capacity(capped.len());
		for path in capped {
			let (bytes, w, h) = encode_upload_image(path)?;
			let uploaded = agent
				.api
				.com
				.atproto
				.repo
				.upload_blob(bytes)
				.await
				.map_err(|error| format!("Image upload failed: {error}"))?;
			let blob_val = serde_json::to_value(uploaded.data.blob)
				.map_err(|error| error.to_string())?;
			gallery_items.push(json!({
				"$type": "app.bsky.embed.gallery#image",
				"image": blob_val,
				"alt": "",
				"aspectRatio": { "width": w.max(1), "height": h.max(1) }
			}));
		}
		let mut record_map = serde_json::Map::new();
		record_map.insert("$type".into(), json!("app.bsky.feed.post"));
		record_map.insert("text".into(), json!(rich.text));
		record_map.insert(
			"createdAt".into(),
			serde_json::to_value(Datetime::now()).map_err(|e| e.to_string())?,
		);
		if let Some(facets) = rich.facets {
			record_map.insert(
				"facets".into(),
				serde_json::to_value(facets).map_err(|e| e.to_string())?,
			);
		}
		if let Some(reply_ref) = reply {
			record_map.insert(
				"reply".into(),
				serde_json::to_value(reply_ref).map_err(|e| e.to_string())?,
			);
		}
		record_map.insert(
			"embed".into(),
			json!({
				"$type": "app.bsky.embed.gallery",
				"items": gallery_items
			}),
		);
		let record: Unknown = serde_json::from_value(Value::Object(record_map))
			.map_err(|error| error.to_string())?;
		let collection: Nsid = "app.bsky.feed.post"
			.parse()
			.map_err(|error: &'static str| error.to_string())?;
		agent
			.api
			.com
			.atproto
			.repo
			.create_record(
				create_record::InputData {
					collection,
					record,
					repo: session.data.did.into(),
					rkey: None,
					swap_commit: None,
					validate: Some(false),
				}
				.into(),
			)
			.await
			.map_err(|error| error.to_string())?;
		return Ok(());
	}

	let embed = if !capped.is_empty() {
		let mut uploaded_images = Vec::with_capacity(capped.len());
		for path in capped {
			let (bytes, w, h) = encode_upload_image(path)?;
			let uploaded = agent
				.api
				.com
				.atproto
				.repo
				.upload_blob(bytes)
				.await
				.map_err(|error| format!("Image upload failed: {error}"))?;
			let aspect_ratio = match (
				std::num::NonZeroU64::new(w as u64),
				std::num::NonZeroU64::new(h as u64),
			) {
				(Some(width), Some(height)) => Some(AspectRatioData { height, width }.into()),
				_ => None,
			};
			uploaded_images.push(
				ImageData {
					alt: String::new(),
					aspect_ratio,
					image: uploaded.data.blob,
				}
				.into(),
			);
		}
		Some(Union::Refs(post::RecordEmbedRefs::AppBskyEmbedImagesMain(
			Box::new(ImagesMainData { images: uploaded_images }.into()),
		)))
	} else {
		None
	};

	let data = post::RecordData {
		created_at: Datetime::now(),
		embed,
		entities: None,
		facets: rich.facets,
		labels: None,
		langs: None,
		reply,
		tags: None,
		text: rich.text,
	};
	data.create(agent)
		.await
		.map_err(|error| error.to_string())?;
	Ok(())
}
