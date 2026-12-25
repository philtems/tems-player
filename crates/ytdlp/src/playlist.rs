use crate::auth::Auth;
use crate::error::{Error, Result};
use crate::innertube::{browse_json, client_object, ClientProfile};
use reqwest::Client as HttpClient;
use serde_json::{json, Value};
use std::collections::HashSet;

/// A single entry in a YouTube playlist.
#[derive(Debug, Clone)]
pub struct PlaylistItem {
    pub video_id: String,
    pub title: String,
    pub author: Option<String>,
    pub channel_id: Option<String>,
    pub duration_seconds: Option<u64>,
    /// 1-based position in the playlist when YouTube provides it.
    pub index: Option<u64>,
    pub view_count: Option<u64>,
    pub thumbnail_url: Option<String>,
    pub is_playable: Option<bool>,
}

impl PlaylistItem {
    /// Canonical watch URL, usable with [`crate::Client::video_info`] or for a
    /// later download.
    pub fn watch_url(&self) -> String {
        format!("https://www.youtube.com/watch?v={}", self.video_id)
    }
}

/// Metadata and entries of a YouTube playlist.
#[derive(Debug, Clone)]
pub struct PlaylistInfo {
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub channel_id: Option<String>,
    pub description: Option<String>,
    /// Video count announced by YouTube (may be larger than `items.len()` if
    /// unavailable entries were skipped or if a limit was requested).
    pub video_count: Option<u64>,
    pub view_count: Option<u64>,
    pub thumbnail_url: Option<String>,
    pub items: Vec<PlaylistItem>,
    /// Entries returned by YouTube that had no usable video id (for example
    /// deleted/private videos).
    pub skipped_items: usize,
    /// InnerTube client profile that successfully extracted the playlist.
    pub client: String,
}

impl PlaylistInfo {
    pub fn item_by_video_id(&self, video_id: &str) -> Option<&PlaylistItem> {
        self.items.iter().find(|item| item.video_id == video_id)
    }

    pub fn video_ids(&self) -> impl Iterator<Item = &str> {
        self.items.iter().map(|item| item.video_id.as_str())
    }
}

#[derive(Debug, Clone)]
struct Continuation {
    token: String,
    click_tracking_params: Option<String>,
}

struct ContinuationPage {
    items: Vec<PlaylistItem>,
    continuation: Option<Continuation>,
}

pub(crate) async fn extract_playlist(
    http: &HttpClient,
    playlist_id: &str,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    auth: &Auth,
    max_items: Option<usize>,
) -> Result<PlaylistInfo> {
    let seed_body = json!({
        "context": { "client": client_object(profile) },
        "browseId": format!("VL{playlist_id}"),
    });
    let seed_response =
        browse_json(http, profile, user_agent_override, None, auth, &seed_body).await?;
    let mut visitor_data = extract_visitor_data(&seed_response).map(str::to_string);

    let header = seed_response.pointer("/header/playlistHeaderRenderer");
    let metadata_renderer = seed_response.pointer("/metadata/playlistMetadataRenderer");
    let microformat = seed_response.pointer("/microformat/microformatDataRenderer");
    let playlist_renderer = find_key_recursive(&seed_response, "playlistVideoListRenderer");

    if header.is_none() && metadata_renderer.is_none() && playlist_renderer.is_none() {
        let reason = extract_alert_reason(&seed_response)
            .unwrap_or_else(|| "playlist data not found".to_string());
        return Err(Error::PlaylistUnavailable {
            playlist_id: playlist_id.to_string(),
            reason,
        });
    }

    let title = header
        .and_then(|value| value.get("title"))
        .and_then(text_from_value)
        .or_else(|| {
            metadata_renderer
                .and_then(|value| value.get("title"))
                .and_then(text_from_value)
        })
        .or_else(|| {
            microformat
                .and_then(|value| value.get("title"))
                .and_then(text_from_value)
        })
        .unwrap_or_else(|| playlist_id.to_string());

    let author = header
        .and_then(|value| value.get("ownerText"))
        .and_then(text_from_value)
        .or_else(|| {
            microformat
                .and_then(|value| value.get("ownerChannelName"))
                .and_then(Value::as_str)
                .map(str::to_string)
        });

    let channel_id = header.and_then(channel_id_from_header).or_else(|| {
        microformat
            .and_then(|value| value.get("externalChannelId"))
            .and_then(Value::as_str)
            .map(str::to_string)
    });

    let description = header
        .and_then(|value| value.get("description"))
        .and_then(text_from_value)
        .or_else(|| {
            metadata_renderer
                .and_then(|value| value.get("description"))
                .and_then(text_from_value)
        })
        .or_else(|| {
            microformat
                .and_then(|value| value.get("description"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .filter(|value| !value.is_empty());

    let video_count = header.and_then(|value| {
        value
            .get("numVideosText")
            .and_then(text_from_value)
            .or_else(|| {
                value
                    .get("stats")
                    .and_then(|stats| stats.get(0))
                    .and_then(text_from_value)
            })
            .or_else(|| {
                value
                    .get("briefStats")
                    .and_then(|stats| stats.get(0))
                    .and_then(text_from_value)
            })
            .and_then(|text| parse_count_text(&text))
    });

    let view_count = header.and_then(|value| {
        value
            .get("viewCountText")
            .and_then(text_from_value)
            .and_then(|text| parse_count_text(&text))
    });

    let mut thumbnail_url = header
        .and_then(|value| {
            value
                .pointer("/playlistHeaderBanner/heroPlaylistThumbnailRenderer/thumbnail")
                .and_then(thumbnails_url)
                .or_else(|| value.get("thumbnail").and_then(thumbnails_url))
        })
        .or_else(|| {
            microformat
                .and_then(|value| value.get("thumbnail"))
                .and_then(thumbnails_url)
        });

    let mut items = Vec::new();
    let mut skipped_items = 0usize;
    let mut continuation = None;

    if let Some(renderer) = playlist_renderer {
        if let Some(entries) = renderer.get("contents").and_then(Value::as_array) {
            items.extend(parse_entries(entries, &mut skipped_items));
        }
        continuation = extract_continuation(renderer);
    }

    if thumbnail_url.is_none() {
        thumbnail_url = items.first().and_then(|item| item.thumbnail_url.clone());
    }

    let mut seen_continuations = HashSet::new();
    while let Some(current) = continuation.take() {
        if max_items.is_some_and(|limit| items.len() >= limit) {
            break;
        }
        if !seen_continuations.insert(current.token.clone()) {
            break;
        }

        let mut body = json!({
            "context": { "client": client_object(profile) },
            "continuation": current.token,
        });
        if let Some(click_tracking_params) = current.click_tracking_params.as_deref() {
            body["clickTracking"] = json!({ "clickTrackingParams": click_tracking_params });
        }

        let response = browse_json(
            http,
            profile,
            user_agent_override,
            visitor_data.as_deref(),
            auth,
            &body,
        )
        .await?;
        if let Some(visitor) = extract_visitor_data(&response) {
            visitor_data = Some(visitor.to_string());
        }

        let page = parse_continuation_page(&response, &mut skipped_items);
        items.extend(page.items);
        continuation = page.continuation;
    }

    if let Some(limit) = max_items {
        items.truncate(limit);
    }

    Ok(PlaylistInfo {
        id: playlist_id.to_string(),
        title,
        author,
        channel_id,
        description,
        video_count,
        view_count,
        thumbnail_url,
        items,
        skipped_items,
        client: profile.key.to_string(),
    })
}

fn parse_continuation_page(response: &Value, skipped: &mut usize) -> ContinuationPage {
    let container = response
        .pointer("/continuationContents/playlistVideoListContinuation")
        .or_else(|| find_key_recursive(response, "playlistVideoListContinuation"));

    if let Some(container) = container {
        let items = container
            .get("contents")
            .and_then(Value::as_array)
            .map(|entries| parse_entries(entries, skipped))
            .unwrap_or_default();
        let continuation = extract_continuation(container);
        return ContinuationPage {
            items,
            continuation,
        };
    }

    if let Some(entries) = find_continuation_items_action(response) {
        let items = parse_entries(entries, skipped);
        let continuation = extract_continuation_from_items(entries);
        return ContinuationPage {
            items,
            continuation,
        };
    }

    ContinuationPage {
        items: Vec::new(),
        continuation: None,
    }
}

fn parse_entries(entries: &[Value], skipped: &mut usize) -> Vec<PlaylistItem> {
    let mut items = Vec::new();
    for entry in entries {
        parse_entry_into(entry, &mut items, skipped);
    }
    items
}

/// Parses one playlist entry, unwrapping the wrappers used by the different
/// YouTube web clients (`richItemRenderer`, `itemSectionRenderer`, ...).
fn parse_entry_into(entry: &Value, items: &mut Vec<PlaylistItem>, skipped: &mut usize) {
    if let Some(renderer) = entry
        .get("playlistVideoRenderer")
        .or_else(|| entry.get("playlistPanelVideoRenderer"))
    {
        match parse_item_renderer(renderer) {
            Some(item) => items.push(item),
            None => *skipped += 1,
        }
        return;
    }
    if let Some(renderer) = entry.get("lockupViewModel") {
        match parse_lockup_view_model(renderer) {
            Some(item) => items.push(item),
            None => *skipped += 1,
        }
        return;
    }
    if let Some(renderer) = entry.get("richItemRenderer") {
        if let Some(content) = renderer.get("content") {
            parse_entry_into(content, items, skipped);
        }
        return;
    }
    if let Some(renderer) = entry.get("itemSectionRenderer") {
        if let Some(contents) = renderer.get("contents").and_then(Value::as_array) {
            for content in contents {
                parse_entry_into(content, items, skipped);
            }
        }
        return;
    }
    for key in ["videoRenderer", "gridVideoRenderer", "reelItemRenderer"] {
        if let Some(renderer) = entry.get(key) {
            match parse_video_renderer(renderer) {
                Some(item) => items.push(item),
                None => *skipped += 1,
            }
            return;
        }
    }
    // Continuation markers are not playlist entries.  Unknown wrappers are
    // ignored as well so that future extra sections do not count as skipped
    // tracks.
}

/// Parses the newer `lockupViewModel` entry returned by recent YouTube web
/// playlist pages.
fn parse_lockup_view_model(renderer: &Value) -> Option<PlaylistItem> {
    let video_id = renderer
        .get("contentId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .or_else(|| {
            renderer
                .pointer("/rendererContext/commandContext/onTap/innertubeCommand/watchEndpoint/videoId")
                .and_then(Value::as_str)
        })
        .or_else(|| {
            find_key_recursive(renderer, "watchEndpoint")
                .and_then(|endpoint| endpoint.get("videoId"))
                .and_then(Value::as_str)
        })?;
    if video_id.is_empty() {
        return None;
    }

    let metadata = renderer.pointer("/metadata/lockupMetadataViewModel");
    let title = metadata
        .and_then(|value| {
            value
                .pointer("/title/content")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| value.get("title").and_then(text_from_value))
        })
        .or_else(|| renderer.get("title").and_then(text_from_value))
        .unwrap_or_else(|| video_id.to_string());

    let mut parts = Vec::new();
    if let Some(rows) = metadata
        .and_then(|value| value.pointer("/metadata/contentMetadataViewModel/metadataRows"))
        .and_then(Value::as_array)
    {
        for row in rows {
            if let Some(metadata_parts) = row.get("metadataParts").and_then(Value::as_array) {
                for part in metadata_parts {
                    let text = part
                        .get("text")
                        .and_then(text_from_value)
                        .or_else(|| part.get("content").and_then(text_from_value));
                    if let Some(text) = text {
                        let text = text.trim();
                        if !text.is_empty() {
                            parts.push(text.to_string());
                        }
                    }
                }
            }
        }
    }

    let duration_seconds = parts.iter().find_map(|part| parse_duration_text(part));
    let author = parts
        .iter()
        .find(|part| {
            let lower = part.to_ascii_lowercase();
            parse_duration_text(part).is_none()
                && !lower.contains("view")
                && !lower.contains("year")
                && !lower.contains("ago")
                && !lower.contains("month")
                && !lower.contains("week")
                && !lower.contains("day")
                && !lower.contains("hour")
                && !lower.contains("minute")
        })
        .cloned();
    let channel_id = None;
    let thumbnail_url = renderer
        .pointer("/contentImage/thumbnailViewModel/image")
        .and_then(image_url)
        .or_else(|| {
            find_key_recursive(renderer, "thumbnailViewModel")
                .and_then(|value| value.get("image"))
                .and_then(image_url)
        });

    Some(PlaylistItem {
        video_id: video_id.to_string(),
        title,
        author,
        channel_id,
        duration_seconds,
        index: None,
        view_count: None,
        thumbnail_url,
        is_playable: None,
    })
}

fn image_url(image: &Value) -> Option<String> {
    if let Some(url) = image.get("url").and_then(Value::as_str) {
        if !url.is_empty() {
            return Some(url.to_string());
        }
    }
    for key in ["sources", "thumbnails"] {
        if let Some(sources) = image.get(key).and_then(Value::as_array) {
            if let Some(url) = sources
                .iter()
                .max_by_key(|entry| {
                    let width = entry.get("width").and_then(value_to_u64).unwrap_or(0);
                    let height = entry.get("height").and_then(value_to_u64).unwrap_or(0);
                    width * height
                })
                .and_then(|entry| entry.get("url").and_then(Value::as_str))
                .filter(|url| !url.is_empty())
            {
                return Some(url.to_string());
            }
        }
    }
    None
}

fn parse_video_renderer(renderer: &Value) -> Option<PlaylistItem> {
    let video_id = renderer.get("videoId").and_then(Value::as_str)?;
    if video_id.is_empty() {
        return None;
    }
    let title = renderer
        .get("title")
        .and_then(text_from_value)
        .unwrap_or_else(|| video_id.to_string());
    let byline = renderer
        .get("shortBylineText")
        .or_else(|| renderer.get("ownerText"))
        .or_else(|| renderer.get("longBylineText"));
    let author = byline.and_then(text_from_value);
    let channel_id = byline.and_then(channel_id_from_byline);
    let duration_seconds = renderer
        .get("lengthSeconds")
        .and_then(value_to_u64)
        .or_else(|| {
            renderer
                .get("lengthText")
                .and_then(text_from_value)
                .and_then(|text| parse_duration_text(&text))
        });
    let index = renderer
        .get("index")
        .and_then(text_from_value)
        .and_then(|text| text.trim().parse::<u64>().ok())
        .or_else(|| renderer.get("index").and_then(value_to_u64));
    let view_count = renderer
        .get("viewCountText")
        .or_else(|| renderer.get("shortViewCountText"))
        .and_then(text_from_value)
        .and_then(|text| parse_count_text(&text));
    let thumbnail_url = renderer.get("thumbnail").and_then(thumbnails_url);
    let is_playable = renderer.get("isPlayable").and_then(Value::as_bool);

    Some(PlaylistItem {
        video_id: video_id.to_string(),
        title,
        author,
        channel_id,
        duration_seconds,
        index,
        view_count,
        thumbnail_url,
        is_playable,
    })
}

fn parse_item_renderer(renderer: &Value) -> Option<PlaylistItem> {
    let video_id = renderer
        .get("videoId")
        .and_then(Value::as_str)
        .or_else(|| {
            renderer
                .pointer("/navigationEndpoint/watchEndpoint/videoId")
                .and_then(Value::as_str)
        })?;
    if video_id.is_empty() {
        return None;
    }

    let title = renderer
        .get("title")
        .and_then(text_from_value)
        .unwrap_or_else(|| video_id.to_string());
    let byline = renderer
        .get("shortBylineText")
        .or_else(|| renderer.get("ownerText"));
    let author = byline.and_then(text_from_value);
    let channel_id = byline.and_then(channel_id_from_byline);
    let duration_seconds = renderer
        .get("lengthSeconds")
        .and_then(value_to_u64)
        .or_else(|| {
            renderer
                .get("lengthText")
                .and_then(text_from_value)
                .and_then(|text| parse_duration_text(&text))
        });
    let index = renderer
        .get("index")
        .and_then(text_from_value)
        .and_then(|text| text.trim().parse::<u64>().ok());
    let view_count = renderer
        .get("viewCountText")
        .and_then(text_from_value)
        .or_else(|| renderer.get("videoInfo").and_then(text_from_value))
        .and_then(|text| parse_count_text(&text));
    let thumbnail_url = renderer.get("thumbnail").and_then(thumbnails_url);
    let is_playable = renderer.get("isPlayable").and_then(Value::as_bool);

    Some(PlaylistItem {
        video_id: video_id.to_string(),
        title,
        author,
        channel_id,
        duration_seconds,
        index,
        view_count,
        thumbnail_url,
        is_playable,
    })
}

fn channel_id_from_header(header: &Value) -> Option<String> {
    header
        .get("ownerText")
        .and_then(channel_id_from_byline)
        .or_else(|| {
            header
                .pointer("/ownerEndpoint/browseEndpoint/browseId")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
}

fn channel_id_from_byline(value: &Value) -> Option<String> {
    if let Some(runs) = value.get("runs").and_then(Value::as_array) {
        for run in runs {
            if let Some(id) = run
                .pointer("/navigationEndpoint/browseEndpoint/browseId")
                .and_then(Value::as_str)
            {
                if !id.is_empty() {
                    return Some(id.to_string());
                }
            }
        }
    }
    value
        .pointer("/navigationEndpoint/browseEndpoint/browseId")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn thumbnails_url(thumbnail: &Value) -> Option<String> {
    let thumbnails = thumbnail.get("thumbnails")?.as_array()?;
    thumbnails
        .iter()
        .max_by_key(|entry| {
            let width = entry.get("width").and_then(Value::as_u64).unwrap_or(0);
            let height = entry.get("height").and_then(Value::as_u64).unwrap_or(0);
            width * height
        })
        .and_then(|entry| entry.get("url").and_then(Value::as_str))
        .map(str::to_string)
}

fn extract_continuation(container: &Value) -> Option<Continuation> {
    if let Some(continuations) = container.get("continuations").and_then(Value::as_array) {
        for entry in continuations {
            if let Some(continuation) = parse_continuation_data(entry) {
                return Some(continuation);
            }
        }
    }
    if let Some(contents) = container.get("contents").and_then(Value::as_array) {
        if let Some(continuation) = extract_continuation_from_items(contents) {
            return Some(continuation);
        }
    }
    None
}

fn extract_continuation_from_items(items: &[Value]) -> Option<Continuation> {
    for item in items {
        if item.get("continuationItemRenderer").is_some()
            || item.get("continuationItemViewModel").is_some()
        {
            if let Some(continuation) = find_continuation_command(item) {
                return Some(continuation);
            }
        }
    }
    None
}

fn parse_continuation_data(entry: &Value) -> Option<Continuation> {
    for key in ["nextContinuationData", "reloadContinuationData"] {
        if let Some(data) = entry.get(key) {
            if let Some(token) = data.get("continuation").and_then(Value::as_str) {
                if !token.is_empty() {
                    return Some(Continuation {
                        token: token.to_string(),
                        click_tracking_params: data
                            .get("clickTrackingParams")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    });
                }
            }
        }
    }
    if let Some(token) = entry.get("continuation").and_then(Value::as_str) {
        if !token.is_empty() {
            return Some(Continuation {
                token: token.to_string(),
                click_tracking_params: entry
                    .get("clickTrackingParams")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }
    }
    None
}

fn find_continuation_command(value: &Value) -> Option<Continuation> {
    if let Some(object) = value.as_object() {
        if let Some(command) = object.get("continuationCommand") {
            if let Some(token) = command.get("token").and_then(Value::as_str) {
                if !token.is_empty() {
                    return Some(Continuation {
                        token: token.to_string(),
                        click_tracking_params: command
                            .get("clickTrackingParams")
                            .and_then(Value::as_str)
                            .or_else(|| object.get("clickTrackingParams").and_then(Value::as_str))
                            .map(str::to_string),
                    });
                }
            }
        }
        for child in object.values() {
            if let Some(found) = find_continuation_command(child) {
                return Some(found);
            }
        }
    } else if let Some(array) = value.as_array() {
        for child in array {
            if let Some(found) = find_continuation_command(child) {
                return Some(found);
            }
        }
    }
    None
}

fn find_continuation_items_action(response: &Value) -> Option<&Vec<Value>> {
    for key in [
        "appendContinuationItemsAction",
        "reloadContinuationItemsCommand",
    ] {
        if let Some(action) = find_key_recursive(response, key) {
            if let Some(items) = action.get("continuationItems").and_then(Value::as_array) {
                return Some(items);
            }
        }
    }
    None
}

fn find_key_recursive<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    if let Some(object) = value.as_object() {
        if let Some(found) = object.get(key) {
            return Some(found);
        }
        for child in object.values() {
            if let Some(found) = find_key_recursive(child, key) {
                return Some(found);
            }
        }
    } else if let Some(array) = value.as_array() {
        for child in array {
            if let Some(found) = find_key_recursive(child, key) {
                return Some(found);
            }
        }
    }
    None
}

fn extract_visitor_data(response: &Value) -> Option<&str> {
    response
        .pointer("/responseContext/visitorData")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

fn extract_alert_reason(response: &Value) -> Option<String> {
    let alerts = response.get("alerts")?.as_array()?;
    for alert in alerts {
        if let Some(text) = find_text_in_value(alert) {
            return Some(text);
        }
    }
    None
}

fn find_text_in_value(value: &Value) -> Option<String> {
    if let Some(object) = value.as_object() {
        if let Some(text) = object.get("text").and_then(text_from_value) {
            if !text.trim().is_empty() {
                return Some(text);
            }
        }
        for child in object.values() {
            if let Some(found) = find_text_in_value(child) {
                return Some(found);
            }
        }
    } else if let Some(array) = value.as_array() {
        for child in array {
            if let Some(found) = find_text_in_value(child) {
                return Some(found);
            }
        }
    }
    None
}

fn text_from_value(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.to_string());
    }
    if let Some(array) = value.as_array() {
        let text: String = array.iter().filter_map(text_from_value).collect();
        if !text.is_empty() {
            return Some(text);
        }
        return None;
    }
    if let Some(object) = value.as_object() {
        if let Some(text) = object.get("simpleText").and_then(Value::as_str) {
            return Some(text.to_string());
        }
        if let Some(runs) = object.get("runs") {
            return text_from_value(runs);
        }
        if let Some(text) = object.get("text") {
            return text_from_value(text);
        }
        if let Some(content) = object.get("content").and_then(Value::as_str) {
            return Some(content.to_string());
        }
    }
    None
}

fn value_to_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64().or_else(|| {
            number
                .as_f64()
                .filter(|value| *value >= 0.0)
                .map(|value| value as u64)
        }),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn parse_duration_text(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.contains(':') {
        let mut total = 0u64;
        for part in text.split(':') {
            let part = part.trim().parse::<u64>().ok()?;
            total = total.checked_mul(60)?.checked_add(part)?;
        }
        Some(total)
    } else {
        text.parse::<u64>().ok()
    }
}

fn parse_count_text(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.to_ascii_lowercase().starts_with("no ") {
        return Some(0);
    }
    let bytes = trimmed.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() && !bytes[start].is_ascii_digit() {
        start += 1;
    }
    if start >= bytes.len() {
        return None;
    }
    let mut end = start;
    while end < bytes.len()
        && (bytes[end].is_ascii_digit() || bytes[end] == b',' || bytes[end] == b'.')
    {
        end += 1;
    }
    let raw_number: String = trimmed[start..end].chars().filter(|c| *c != ',').collect();
    let value: f64 = raw_number.parse().ok()?;

    let mut suffix_at = end;
    while suffix_at < bytes.len() && bytes[suffix_at].is_ascii_whitespace() {
        suffix_at += 1;
    }
    let multiplier = if suffix_at < bytes.len() {
        match bytes[suffix_at].to_ascii_uppercase() {
            b'K' => 1_000.0,
            b'M' => 1_000_000.0,
            b'B' => 1_000_000_000.0,
            _ => 1.0,
        }
    } else {
        1.0
    };
    Some((value * multiplier).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_counts_and_durations() {
        assert_eq!(parse_count_text("182 videos"), Some(182));
        assert_eq!(parse_count_text("1,234 views"), Some(1234));
        assert_eq!(
            parse_count_text("789M views • 3 years ago"),
            Some(789_000_000)
        );
        assert_eq!(parse_count_text("1.2K views"), Some(1200));
        assert_eq!(parse_count_text("No views"), Some(0));
        assert_eq!(parse_count_text("abc"), None);

        assert_eq!(parse_duration_text("3:55"), Some(235));
        assert_eq!(parse_duration_text("1:02:03"), Some(3723));
        assert_eq!(parse_duration_text("45"), Some(45));
        assert_eq!(parse_duration_text("n/a"), None);
    }

    #[test]
    fn parses_text_shapes() {
        assert_eq!(text_from_value(&json!("hello")), Some("hello".into()));
        assert_eq!(
            text_from_value(&json!({"simpleText": "hello"})),
            Some("hello".into())
        );
        assert_eq!(
            text_from_value(&json!({"runs": [{"text": "182"}, {"text": " videos"}]})),
            Some("182 videos".into())
        );
        assert_eq!(
            text_from_value(&json!([{"runs": [{"text": "1"}]},{"runs":[{"text":" videos"}]}])),
            Some("1 videos".into())
        );
    }

    #[test]
    fn parses_seed_and_continuation_pages() {
        let seed = json!({
            "header": {
                "playlistHeaderRenderer": {
                    "title": {"runs": [{"text": "Ma playlist"}]},
                    "numVideosText": {"runs": [{"text": "2"}, {"text": " videos"}]},
                    "ownerText": {"runs": [{
                        "text": "Auteur",
                        "navigationEndpoint": {"browseEndpoint": {"browseId": "UC123"}}
                    }]},
                    "viewCountText": {"runs": [{"text": "No views"}]},
                    "playlistHeaderBanner": {
                        "heroPlaylistThumbnailRenderer": {
                            "thumbnail": {"thumbnails": [
                                {"url": "https://i.ytimg.com/small.jpg", "width": 320, "height": 180},
                                {"url": "https://i.ytimg.com/big.jpg", "width": 1280, "height": 720}
                            ]}
                        }
                    }
                }
            },
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "playlistVideoListRenderer": {
                                            "contents": [
                                                {
                                                    "playlistVideoRenderer": {
                                                        "videoId": "aaaaaaaaaaa",
                                                        "title": {"runs": [{"text": "Vidéo 1"}]},
                                                        "shortBylineText": {"runs": [{
                                                            "text": "Chaîne 1",
                                                            "navigationEndpoint": {"browseEndpoint": {"browseId": "UCAAA"}}
                                                        }]},
                                                        "lengthSeconds": "235",
                                                        "index": {"runs": [{"text": "1"}]},
                                                        "isPlayable": true,
                                                        "videoInfo": {"runs": [{"text": "789M views"}, {"text": " • 3 years ago"}]},
                                                        "thumbnail": {"thumbnails": [
                                                            {"url": "https://i.ytimg.com/a.jpg", "width": 320, "height": 180}
                                                        ]}
                                                    }
                                                },
                                                {
                                                    "playlistVideoRenderer": {
                                                        "videoId": "bbbbbbbbbbb",
                                                        "title": {"runs": [{"text": "Vidéo 2"}]},
                                                        "shortBylineText": {"runs": [{"text": "Chaîne 2"}]},
                                                        "lengthText": {"runs": [{"text": "1:02:03"}]},
                                                        "index": {"runs": [{"text": "2"}]}
                                                    }
                                                },
                                                {
                                                    "playlistVideoRenderer": {
                                                        "title": {"runs": [{"text": "Deleted video"}]}
                                                    }
                                                }
                                            ],
                                            "continuations": [{
                                                "nextContinuationData": {
                                                    "continuation": "token-1",
                                                    "clickTrackingParams": "ctp-1"
                                                }
                                            }]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            },
            "responseContext": {"visitorData": "visitor-1"}
        });

        let header = seed.pointer("/header/playlistHeaderRenderer");
        assert_eq!(
            header
                .and_then(|h| h.get("title"))
                .and_then(text_from_value),
            Some("Ma playlist".into())
        );
        let renderer = find_key_recursive(&seed, "playlistVideoListRenderer").unwrap();
        let mut skipped = 0;
        let items = parse_entries(
            renderer.get("contents").and_then(Value::as_array).unwrap(),
            &mut skipped,
        );
        assert_eq!(items.len(), 2);
        assert_eq!(skipped, 1);
        assert_eq!(items[0].video_id, "aaaaaaaaaaa");
        assert_eq!(items[0].title, "Vidéo 1");
        assert_eq!(items[0].author.as_deref(), Some("Chaîne 1"));
        assert_eq!(items[0].channel_id.as_deref(), Some("UCAAA"));
        assert_eq!(items[0].duration_seconds, Some(235));
        assert_eq!(items[0].index, Some(1));
        assert_eq!(items[0].view_count, Some(789_000_000));
        assert_eq!(
            items[0].thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/a.jpg")
        );
        assert_eq!(items[0].is_playable, Some(true));
        assert_eq!(items[1].duration_seconds, Some(3723));
        assert_eq!(
            items[1].watch_url(),
            "https://www.youtube.com/watch?v=bbbbbbbbbbb"
        );

        let continuation = extract_continuation(renderer).unwrap();
        assert_eq!(continuation.token, "token-1");
        assert_eq!(continuation.click_tracking_params.as_deref(), Some("ctp-1"));

        assert_eq!(
            channel_id_from_header(header.unwrap()).as_deref(),
            Some("UC123")
        );

        let continuation_response = json!({
            "responseContext": {"visitorData": "visitor-2"},
            "continuationContents": {
                "playlistVideoListContinuation": {
                    "contents": [{
                        "playlistVideoRenderer": {
                            "videoId": "ccccccccccc",
                            "title": {"runs": [{"text": "Vidéo 3"}]},
                            "lengthText": {"runs": [{"text": "0:45"}]},
                            "index": {"runs": [{"text": "3"}]}
                        }
                    }],
                    "continuations": [{
                        "nextContinuationData": {"continuation": "token-2"}
                    }]
                }
            }
        });
        let page = parse_continuation_page(&continuation_response, &mut skipped);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].video_id, "ccccccccccc");
        assert_eq!(page.continuation.unwrap().token, "token-2");
        assert_eq!(
            extract_visitor_data(&continuation_response),
            Some("visitor-2")
        );
    }

    #[test]
    fn parses_append_continuation_action() {
        let response = json!({
            "onResponseReceivedActions": [{
                "appendContinuationItemsAction": {
                    "continuationItems": [
                        {
                            "playlistVideoRenderer": {
                                "videoId": "ddddddddddd",
                                "title": {"runs": [{"text": "Vidéo 4"}]}
                            }
                        },
                        {
                            "continuationItemRenderer": {
                                "continuationEndpoint": {
                                    "clickTrackingParams": "ctp-action",
                                    "continuationCommand": {"token": "token-action"}
                                }
                            }
                        }
                    ]
                }
            }]
        });
        let mut skipped = 0;
        let page = parse_continuation_page(&response, &mut skipped);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].video_id, "ddddddddddd");
        let continuation = page.continuation.unwrap();
        assert_eq!(continuation.token, "token-action");
        assert_eq!(
            continuation.click_tracking_params.as_deref(),
            Some("ctp-action")
        );
    }

    #[test]
    fn parses_modern_lockup_and_rich_item_playlist_entries() {
        let entries = vec![
            json!({
                "richItemRenderer": {
                    "content": {
                        "lockupViewModel": {
                            "contentId": "eeeeeeeeeee",
                            "contentImage": {
                                "thumbnailViewModel": {
                                    "image": {
                                        "sources": [
                                            {"url": "https://i.ytimg.com/small.jpg", "width": 320, "height": 180},
                                            {"url": "https://i.ytimg.com/big.jpg", "width": 1280, "height": 720}
                                        ]
                                    }
                                }
                            },
                            "metadata": {
                                "lockupMetadataViewModel": {
                                    "title": {"content": "Morceau moderne"},
                                    "metadata": {
                                        "contentMetadataViewModel": {
                                            "metadataRows": [{
                                                "metadataParts": [
                                                    {"text": {"content": "Artiste moderne"}},
                                                    {"text": {"content": "3:21"}}
                                                ]
                                            }]
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }),
            json!({
                "videoRenderer": {
                    "videoId": "fffffffffff",
                    "title": {"runs": [{"text": "Ancien renderer"}]},
                    "ownerText": {"runs": [{"text": "Autre artiste"}]},
                    "lengthText": {"simpleText": "4:05"},
                    "index": {"simpleText": "2"}
                }
            }),
            json!({"continuationItemRenderer": {}})
        ];
        let mut skipped = 0;
        let items = parse_entries(&entries, &mut skipped);
        assert_eq!(items.len(), 2);
        assert_eq!(skipped, 0);
        assert_eq!(items[0].video_id, "eeeeeeeeeee");
        assert_eq!(items[0].title, "Morceau moderne");
        assert_eq!(items[0].author.as_deref(), Some("Artiste moderne"));
        assert_eq!(items[0].duration_seconds, Some(201));
        assert_eq!(
            items[0].thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/big.jpg")
        );
        assert_eq!(items[1].video_id, "fffffffffff");
        assert_eq!(items[1].title, "Ancien renderer");
        assert_eq!(items[1].author.as_deref(), Some("Autre artiste"));
        assert_eq!(items[1].duration_seconds, Some(245));
        assert_eq!(items[1].index, Some(2));
    }

}
