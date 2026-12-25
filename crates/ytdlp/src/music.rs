use crate::auth::Auth;
use crate::error::{Error, Result};
use crate::innertube::{client_object, music_browse_json, ClientProfile};
use crate::search::{
    collect_runs, extract_continuation_token, extract_visitor_data, find_key_recursive,
    item_thumbnail_url, parse_duration_text, responsive_video_id, text_from_value, ParsedRuns,
};
use reqwest::Client as HttpClient;
use serde_json::{json, Value};
use std::collections::HashSet;

/// Summary of a YouTube Music album returned by an artist discography.
#[derive(Debug, Clone)]
pub struct AlbumSummary {
    pub browse_id: String,
    pub title: String,
    pub artists: Vec<String>,
    /// `Album`, `Single`, `EP`, ... when YouTube indicates it.
    pub album_type: Option<String>,
    pub year: Option<u32>,
    pub thumbnail_url: Option<String>,
}

/// A single track in an album tracklist, in album order.
#[derive(Debug, Clone)]
pub struct AlbumTrack {
    pub video_id: String,
    /// Track number when provided by YouTube (1-based).
    pub index: Option<u64>,
    pub title: String,
    pub artists: Vec<String>,
    pub duration_seconds: Option<u64>,
    pub thumbnail_url: Option<String>,
}

impl AlbumTrack {
    pub fn watch_url(&self) -> String {
        format!("https://www.youtube.com/watch?v={}", self.video_id)
    }
}

/// Album metadata and ordered tracklist.
#[derive(Debug, Clone)]
pub struct AlbumInfo {
    pub browse_id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album_type: Option<String>,
    pub year: Option<u32>,
    pub track_count: Option<u64>,
    pub duration_seconds: Option<u64>,
    pub thumbnail_url: Option<String>,
    pub description: Option<String>,
    pub tracks: Vec<AlbumTrack>,
    pub skipped_tracks: usize,
    /// InnerTube client profile that produced the album.
    pub client: String,
}

/// All albums of an artist (from the artist's Albums shelf).
#[derive(Debug, Clone)]
pub struct ArtistAlbums {
    pub artist_browse_id: String,
    pub artist_name: Option<String>,
    pub albums: Vec<AlbumSummary>,
    pub skipped_albums: usize,
    /// InnerTube client profile that produced the list.
    pub client: String,
}

impl ArtistAlbums {
    pub fn album_by_browse_id(&self, browse_id: &str) -> Option<&AlbumSummary> {
        self.albums
            .iter()
            .find(|album| album.browse_id == browse_id)
    }
}

pub(crate) fn normalize_artist_browse_id(input: &str) -> Option<String> {
    let value = input.trim();
    if value.starts_with("UC") {
        return Some(value.to_string());
    }
    if let Some(rest) = value.strip_prefix("MPLA") {
        if !rest.is_empty() {
            return Some(rest.to_string());
        }
    }
    let url = url::Url::parse(value).ok()?;
    let segments: Vec<_> = url.path_segments()?.collect();
    for pair in segments.windows(2) {
        if !matches!(pair[0], "browse" | "channel") {
            continue;
        }
        let segment = pair[1];
        if segment.starts_with("UC") {
            return Some(segment.to_string());
        }
        if let Some(rest) = segment.strip_prefix("MPLA") {
            if !rest.is_empty() {
                return Some(rest.to_string());
            }
        }
    }
    None
}

pub(crate) fn parse_album_browse_id(input: &str) -> Option<String> {
    let value = input.trim();
    if value.starts_with("MPRE") {
        return Some(value.to_string());
    }
    let url = url::Url::parse(value).ok()?;
    let segments: Vec<_> = url.path_segments()?.collect();
    for pair in segments.windows(2) {
        if pair[0] == "browse" && pair[1].starts_with("MPRE") {
            return Some(pair[1].to_string());
        }
    }
    segments
        .last()
        .filter(|segment| segment.starts_with("MPRE"))
        .map(|segment| (*segment).to_string())
}

struct ArtistPage {
    name: Option<String>,
    initial_albums: Vec<AlbumSummary>,
    params: Option<String>,
    list_browse_id: Option<String>,
    skipped_albums: usize,
}

pub(crate) async fn fetch_artist_albums(
    http: &HttpClient,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    auth: &Auth,
    artist_browse_id: &str,
    max_items: Option<usize>,
) -> Result<ArtistAlbums> {
    let channel_id = artist_browse_id
        .strip_prefix("MPLA")
        .unwrap_or(artist_browse_id)
        .to_string();
    let body = json!({
        "context": { "client": client_object(profile) },
        "browseId": channel_id,
    });
    let response =
        music_browse_json(http, profile, user_agent_override, None, auth, &body, None).await?;
    let mut visitor_data = extract_visitor_data(&response).map(str::to_string);
    let page = parse_artist_page(&response, &channel_id)?;
    let artist_name = page.name;
    let mut skipped_albums = page.skipped_albums;
    let mut albums = Vec::new();
    let mut seen = HashSet::new();

    if let (Some(params), Some(list_browse_id)) = (&page.params, &page.list_browse_id) {
        let list_id = list_browse_id.as_str();
        let body = json!({
            "context": { "client": client_object(profile) },
            "browseId": list_id,
            "params": params,
        });
        let response = music_browse_json(
            http,
            profile,
            user_agent_override,
            visitor_data.as_deref(),
            auth,
            &body,
            None,
        )
        .await?;
        if let Some(visitor) = extract_visitor_data(&response) {
            visitor_data = Some(visitor.to_string());
        }
        let mut skipped_page = 0usize;
        let mut continuation = parse_album_list_response(
            &response,
            artist_name.as_deref(),
            &mut seen,
            &mut albums,
            &mut skipped_page,
        );
        skipped_albums += skipped_page;

        let mut scheduled = HashSet::new();
        while let Some(token) = continuation.take() {
            if max_items.is_some_and(|limit| albums.len() >= limit) {
                break;
            }
            if !scheduled.insert(token.clone()) {
                break;
            }
            let body = json!({
                "context": { "client": client_object(profile) },
                "browseId": list_id,
                "params": params,
                "continuation": token,
            });
            let response = music_browse_json(
                http,
                profile,
                user_agent_override,
                visitor_data.as_deref(),
                auth,
                &body,
                Some(&token),
            )
            .await?;
            if let Some(visitor) = extract_visitor_data(&response) {
                visitor_data = Some(visitor.to_string());
            }
            let mut skipped_page = 0usize;
            continuation = parse_album_list_response(
                &response,
                artist_name.as_deref(),
                &mut seen,
                &mut albums,
                &mut skipped_page,
            );
            skipped_albums += skipped_page;
        }
    }

    if albums.is_empty() {
        for mut album in page.initial_albums {
            if album.artists.is_empty() {
                if let Some(name) = &artist_name {
                    album.artists.push(name.clone());
                }
            }
            if seen.insert(album.browse_id.clone()) {
                albums.push(album);
            }
        }
    }

    if let Some(limit) = max_items {
        albums.truncate(limit);
    }

    Ok(ArtistAlbums {
        artist_browse_id: channel_id,
        artist_name,
        albums,
        skipped_albums,
        client: profile.key.to_string(),
    })
}

fn parse_artist_page(response: &Value, artist_id: &str) -> Result<ArtistPage> {
    let header = find_artist_header(response);
    let sections = find_artist_sections(response);
    if header.is_none() && sections.is_none() {
        let reason =
            extract_alert_reason(response).unwrap_or_else(|| "artist data not found".to_string());
        return Err(Error::ArtistUnavailable {
            artist_id: artist_id.to_string(),
            reason,
        });
    }

    let name = header
        .and_then(|header| header.get("title"))
        .and_then(text_from_value)
        .map(|title| title.trim().to_string())
        .filter(|title| !title.is_empty());

    let mut initial_albums = Vec::new();
    let mut seen = HashSet::new();
    let mut skipped_albums = 0usize;
    let mut params = None;
    let mut list_browse_id = None;

    if let Some(sections) = sections {
        if let Some(shelf) = find_artist_album_shelf(sections) {
            let (browse_id, shelf_params) = shelf_album_endpoint(shelf);
            list_browse_id = browse_id;
            params = shelf_params;
            if let Some(entries) = shelf.get("contents").and_then(Value::as_array) {
                parse_album_entries(
                    entries,
                    name.as_deref(),
                    &mut seen,
                    &mut initial_albums,
                    &mut skipped_albums,
                );
            }
        }
    }

    Ok(ArtistPage {
        name,
        initial_albums,
        params,
        list_browse_id,
        skipped_albums,
    })
}

fn find_artist_header(response: &Value) -> Option<&Value> {
    for key in [
        "musicImmersiveHeaderRenderer",
        "musicVisualHeaderRenderer",
        "musicHeaderRenderer",
        "musicResponsiveHeaderRenderer",
    ] {
        if let Some(header) = response.pointer(&format!("/header/{key}")) {
            return Some(header);
        }
    }
    for key in [
        "musicImmersiveHeaderRenderer",
        "musicVisualHeaderRenderer",
        "musicHeaderRenderer",
    ] {
        if let Some(header) = find_key_recursive(response, key) {
            return Some(header);
        }
    }
    None
}

fn find_artist_sections(response: &Value) -> Option<&Vec<Value>> {
    response
        .pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .or_else(|| {
            response.pointer(
                "/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents",
            )
        })
        .and_then(Value::as_array)
}

fn find_artist_album_shelf(sections: &[Value]) -> Option<&Value> {
    let mut fallback = None;
    for section in sections {
        let (shelf, title) = if let Some(carousel) = section.get("musicCarouselShelfRenderer") {
            let title = carousel
                .pointer("/header/musicCarouselShelfBasicHeaderRenderer/title")
                .and_then(text_from_value);
            (carousel, title)
        } else if let Some(shelf) = section.get("musicShelfRenderer") {
            (shelf, shelf.get("title").and_then(text_from_value))
        } else {
            continue;
        };
        let Some(title) = title else {
            continue;
        };
        let lower = title.trim().to_ascii_lowercase();
        if lower == "albums" {
            return Some(shelf);
        }
        if fallback.is_none() && lower.contains("album") && !lower.contains("live") {
            fallback = Some(shelf);
        }
    }
    fallback
}

fn shelf_album_endpoint(shelf: &Value) -> (Option<String>, Option<String>) {
    let endpoints = [
        shelf.pointer(
            "/header/musicCarouselShelfBasicHeaderRenderer/title/runs/0/navigationEndpoint/browseEndpoint",
        ),
        shelf.pointer("/title/runs/0/navigationEndpoint/browseEndpoint"),
        shelf.pointer("/navigationEndpoint/browseEndpoint"),
        shelf.pointer("/bottomEndpoint/browseEndpoint"),
    ];
    for endpoint in endpoints.into_iter().flatten() {
        let browse_id = endpoint
            .get("browseId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        let params = endpoint
            .get("params")
            .and_then(Value::as_str)
            .filter(|params| !params.is_empty())
            .map(str::to_string);
        if browse_id.is_some() || params.is_some() {
            return (browse_id, params);
        }
    }
    (None, None)
}

fn parse_album_list_response(
    response: &Value,
    artist_name: Option<&str>,
    seen: &mut HashSet<String>,
    albums: &mut Vec<AlbumSummary>,
    skipped: &mut usize,
) -> Option<String> {
    if let Some(container) = find_album_list_container(response) {
        let entries = album_list_entries(container);
        parse_album_entries(entries, artist_name, seen, albums, skipped);
        return extract_continuation_token(container);
    }

    if let Some(container) = find_key_recursive(response, "gridContinuation") {
        let entries = container
            .get("items")
            .and_then(Value::as_array)
            .or_else(|| container.get("contents").and_then(Value::as_array));
        if let Some(entries) = entries {
            parse_album_entries(entries, artist_name, seen, albums, skipped);
        }
        return extract_continuation_token(container);
    }

    let mut token = None;
    for key in ["onResponseReceivedActions", "onResponseReceivedCommands"] {
        let Some(actions) = response.get(key).and_then(Value::as_array) else {
            continue;
        };
        for action in actions {
            for action_key in [
                "appendContinuationItemsAction",
                "reloadContinuationItemsCommand",
            ] {
                let Some(action) = action.get(action_key) else {
                    continue;
                };
                if let Some(entries) = action.get("continuationItems").and_then(Value::as_array) {
                    parse_album_entries(entries, artist_name, seen, albums, skipped);
                }
                if token.is_none() {
                    token = extract_continuation_token(action);
                }
            }
        }
    }
    token
}

fn find_album_list_container(response: &Value) -> Option<&Value> {
    let sections = response
        .pointer(
            "/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents",
        )
        .or_else(|| {
            response.pointer(
                "/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents",
            )
        })
        .and_then(Value::as_array);
    if let Some(sections) = sections {
        for section in sections {
            if let Some(grid) = section.get("gridRenderer") {
                return Some(grid);
            }
            if let Some(carousel) = section.get("musicCarouselShelfRenderer") {
                if carousel.get("contents").and_then(Value::as_array).is_some() {
                    return Some(carousel);
                }
            }
            if let Some(shelf) = section.get("musicShelfRenderer") {
                if shelf.get("contents").and_then(Value::as_array).is_some() {
                    return Some(shelf);
                }
            }
        }
    }
    if let Some(grid) = find_key_recursive(response, "gridRenderer") {
        return Some(grid);
    }
    find_key_recursive(response, "musicCarouselShelfRenderer")
        .or_else(|| find_key_recursive(response, "musicShelfRenderer"))
}

fn album_list_entries(container: &Value) -> &[Value] {
    container
        .get("items")
        .and_then(Value::as_array)
        .or_else(|| container.get("contents").and_then(Value::as_array))
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn parse_album_entries(
    entries: &[Value],
    artist_name: Option<&str>,
    seen: &mut HashSet<String>,
    albums: &mut Vec<AlbumSummary>,
    skipped: &mut usize,
) {
    for entry in entries {
        let parsed = if let Some(renderer) = entry.get("musicTwoRowItemRenderer") {
            Some(parse_album_two_row(renderer))
        } else {
            entry
                .get("musicResponsiveListItemRenderer")
                .map(parse_album_responsive)
        };

        let Some(parsed) = parsed else {
            continue;
        };
        let Some(mut album) = parsed else {
            *skipped += 1;
            continue;
        };
        if album.artists.is_empty() {
            if let Some(name) = artist_name {
                album.artists.push(name.to_string());
            }
        }
        if seen.insert(album.browse_id.clone()) {
            albums.push(album);
        }
    }
}

fn parse_album_two_row(renderer: &Value) -> Option<AlbumSummary> {
    let title = renderer
        .get("title")
        .and_then(text_from_value)
        .map(|title| title.trim().to_string())
        .filter(|title| !title.is_empty())?;
    let browse_id = renderer
        .pointer("/title/runs/0/navigationEndpoint/browseEndpoint/browseId")
        .or_else(|| renderer.pointer("/navigationEndpoint/browseEndpoint/browseId"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string)?;

    let mut parsed = ParsedRuns::default();
    let runs = renderer.pointer("/subtitle/runs");
    collect_runs(runs, &mut parsed);
    let album_type = album_type_from_runs(runs);

    Some(AlbumSummary {
        browse_id,
        title,
        artists: parsed.artists,
        album_type,
        year: parsed.year,
        thumbnail_url: item_thumbnail_url(renderer),
    })
}

fn parse_album_responsive(renderer: &Value) -> Option<AlbumSummary> {
    let title = flex_column_text(renderer, 0)
        .and_then(text_from_value)
        .map(|title| title.trim().to_string())
        .filter(|title| !title.is_empty())?;
    let browse_id = renderer
        .pointer("/navigationEndpoint/browseEndpoint/browseId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string)?;

    let mut parsed = ParsedRuns::default();
    let mut album_type = None;
    if let Some(columns) = renderer.get("flexColumns").and_then(Value::as_array) {
        for index in 1..columns.len() {
            if let Some(text) = flex_column_text(renderer, index) {
                let runs = text.get("runs");
                collect_runs(runs, &mut parsed);
                if album_type.is_none() {
                    album_type = album_type_from_runs(runs);
                }
            }
        }
    }

    Some(AlbumSummary {
        browse_id,
        title,
        artists: parsed.artists,
        album_type,
        year: parsed.year,
        thumbnail_url: item_thumbnail_url(renderer),
    })
}

fn album_type_from_runs(runs: Option<&Value>) -> Option<String> {
    let runs = runs?.as_array()?;
    for run in runs {
        let text = run.get("text").and_then(Value::as_str)?.trim();
        let lower = text.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "album" | "single" | "ep" | "live" | "compilation" | "soundtrack"
        ) {
            return Some(text.to_string());
        }
    }
    None
}

#[derive(Debug)]
struct AlbumHeaderData {
    title: String,
    artists: Vec<String>,
    album_type: Option<String>,
    year: Option<u32>,
    thumbnail_url: Option<String>,
    description: Option<String>,
    track_count: Option<u64>,
}

pub(crate) async fn fetch_album_info(
    http: &HttpClient,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    auth: &Auth,
    album_browse_id: &str,
) -> Result<AlbumInfo> {
    let body = json!({
        "context": { "client": client_object(profile) },
        "browseId": album_browse_id,
    });
    let response =
        music_browse_json(http, profile, user_agent_override, None, auth, &body, None).await?;
    let mut visitor_data = extract_visitor_data(&response).map(str::to_string);
    let header = parse_album_header(&response, album_browse_id)?;

    let mut tracks = Vec::new();
    let mut skipped_tracks = 0usize;
    let mut continuation = None;
    if let Some(shelf) = find_track_shelf(&response) {
        if let Some(entries) = shelf.get("contents").and_then(Value::as_array) {
            parse_track_entries(
                entries,
                &header.artists,
                header.thumbnail_url.as_deref(),
                &mut tracks,
                &mut skipped_tracks,
            );
        }
        continuation = extract_continuation_token(shelf);
    }

    let mut scheduled = HashSet::new();
    while let Some(token) = continuation.take() {
        if !scheduled.insert(token.clone()) {
            break;
        }
        let body = json!({
            "context": { "client": client_object(profile) },
            "browseId": album_browse_id,
            "continuation": token,
        });
        let response = music_browse_json(
            http,
            profile,
            user_agent_override,
            visitor_data.as_deref(),
            auth,
            &body,
            Some(&token),
        )
        .await?;
        if let Some(visitor) = extract_visitor_data(&response) {
            visitor_data = Some(visitor.to_string());
        }
        continuation = parse_track_continuation(
            &response,
            &header.artists,
            header.thumbnail_url.as_deref(),
            &mut tracks,
            &mut skipped_tracks,
        );
    }

    let duration_seconds = sum_track_durations(&tracks);
    let track_count = header
        .track_count
        .or_else(|| (!tracks.is_empty()).then_some(tracks.len() as u64));

    Ok(AlbumInfo {
        browse_id: album_browse_id.to_string(),
        title: header.title,
        artists: header.artists,
        album_type: header.album_type,
        year: header.year,
        track_count,
        duration_seconds,
        thumbnail_url: header.thumbnail_url,
        description: header.description,
        tracks,
        skipped_tracks,
        client: profile.key.to_string(),
    })
}

fn parse_album_header(response: &Value, album_id: &str) -> Result<AlbumHeaderData> {
    let header = response
        .pointer(
            "/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicResponsiveHeaderRenderer",
        )
        .or_else(|| response.pointer("/header/musicDetailHeaderRenderer"))
        .or_else(|| response.pointer("/header/musicResponsiveHeaderRenderer"))
        .or_else(|| find_key_recursive(response, "musicResponsiveHeaderRenderer"))
        .or_else(|| find_key_recursive(response, "musicDetailHeaderRenderer"));

    let Some(header) = header else {
        let reason =
            extract_alert_reason(response).unwrap_or_else(|| "album data not found".to_string());
        return Err(Error::AlbumUnavailable {
            album_id: album_id.to_string(),
            reason,
        });
    };

    let title = header
        .get("title")
        .and_then(text_from_value)
        .map(|title| title.trim().to_string())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| album_id.to_string());
    let album_type = header
        .pointer("/subtitle/runs/0/text")
        .and_then(Value::as_str)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());

    let mut strapline = ParsedRuns::default();
    if let Some(runs) = header.pointer("/straplineTextOne/runs") {
        collect_runs(Some(runs), &mut strapline);
    }
    let mut subtitle = ParsedRuns::default();
    if let Some(runs) = header.pointer("/subtitle/runs") {
        collect_runs(Some(runs), &mut subtitle);
    }
    let artists = if strapline.artists.is_empty() {
        subtitle.artists
    } else {
        strapline.artists
    };
    let year = strapline.year.or(subtitle.year);

    let description = header
        .pointer("/description/musicDescriptionShelfRenderer/description")
        .and_then(text_from_value)
        .or_else(|| {
            header
                .pointer("/description/runs/0/text")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    let thumbnail_url = item_thumbnail_url(header);

    let track_count = header
        .pointer("/secondSubtitle/runs")
        .and_then(Value::as_array)
        .filter(|runs| runs.len() > 1)
        .and_then(|runs| runs.first())
        .and_then(text_from_value)
        .and_then(|text| parse_count_digits(&text));

    Ok(AlbumHeaderData {
        title,
        artists,
        album_type,
        year,
        thumbnail_url,
        description,
        track_count,
    })
}

fn find_track_shelf(response: &Value) -> Option<&Value> {
    if let Some(sections) = response
        .pointer("/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents")
        .and_then(Value::as_array)
    {
        for section in sections {
            if let Some(shelf) = section
                .get("musicShelfRenderer")
                .or_else(|| section.get("musicPlaylistShelfRenderer"))
            {
                if shelf_has_mrlir(shelf) {
                    return Some(shelf);
                }
            }
            if let Some(contents) = section
                .get("itemSectionRenderer")
                .and_then(|section| section.get("contents"))
                .and_then(Value::as_array)
            {
                for entry in contents {
                    if let Some(shelf) = entry
                        .get("musicShelfRenderer")
                        .or_else(|| entry.get("musicPlaylistShelfRenderer"))
                    {
                        if shelf_has_mrlir(shelf) {
                            return Some(shelf);
                        }
                    }
                }
            }
        }
    }
    find_shelf_with_mrlir(response)
}

fn shelf_has_mrlir(shelf: &Value) -> bool {
    shelf
        .get("contents")
        .and_then(Value::as_array)
        .is_some_and(|entries| {
            entries
                .iter()
                .any(|entry| entry.get("musicResponsiveListItemRenderer").is_some())
        })
}

fn find_shelf_with_mrlir(value: &Value) -> Option<&Value> {
    if let Some(object) = value.as_object() {
        for key in ["musicShelfRenderer", "musicPlaylistShelfRenderer"] {
            if let Some(shelf) = object.get(key) {
                if shelf_has_mrlir(shelf) {
                    return Some(shelf);
                }
            }
        }
        for child in object.values() {
            if let Some(found) = find_shelf_with_mrlir(child) {
                return Some(found);
            }
        }
    } else if let Some(array) = value.as_array() {
        for child in array {
            if let Some(found) = find_shelf_with_mrlir(child) {
                return Some(found);
            }
        }
    }
    None
}

fn parse_track_continuation(
    response: &Value,
    album_artists: &[String],
    album_thumbnail: Option<&str>,
    tracks: &mut Vec<AlbumTrack>,
    skipped: &mut usize,
) -> Option<String> {
    if let Some(container) = find_key_recursive(response, "musicShelfContinuation")
        .or_else(|| find_key_recursive(response, "musicPlaylistShelfContinuation"))
    {
        if let Some(entries) = container.get("contents").and_then(Value::as_array) {
            parse_track_entries(entries, album_artists, album_thumbnail, tracks, skipped);
        }
        return extract_continuation_token(container);
    }

    let mut token = None;
    for key in ["onResponseReceivedActions", "onResponseReceivedCommands"] {
        let Some(actions) = response.get(key).and_then(Value::as_array) else {
            continue;
        };
        for action in actions {
            for action_key in [
                "appendContinuationItemsAction",
                "reloadContinuationItemsCommand",
            ] {
                let Some(action) = action.get(action_key) else {
                    continue;
                };
                if let Some(entries) = action.get("continuationItems").and_then(Value::as_array) {
                    parse_track_entries(entries, album_artists, album_thumbnail, tracks, skipped);
                }
                if token.is_none() {
                    token = extract_continuation_token(action);
                }
            }
        }
    }
    token
}

fn parse_track_entries(
    entries: &[Value],
    album_artists: &[String],
    album_thumbnail: Option<&str>,
    tracks: &mut Vec<AlbumTrack>,
    skipped: &mut usize,
) {
    for entry in entries {
        let Some(renderer) = entry.get("musicResponsiveListItemRenderer") else {
            continue;
        };
        match parse_album_track(renderer, album_artists, album_thumbnail) {
            Some(track) => tracks.push(track),
            None => *skipped += 1,
        }
    }
}

fn parse_album_track(
    renderer: &Value,
    album_artists: &[String],
    album_thumbnail: Option<&str>,
) -> Option<AlbumTrack> {
    let title = flex_column_text(renderer, 0)
        .and_then(text_from_value)
        .map(|title| title.trim().to_string())
        .filter(|title| !title.is_empty())?;
    let video_id = responsive_video_id(renderer)?;

    let mut parsed = ParsedRuns::default();
    if let Some(columns) = renderer.get("flexColumns").and_then(Value::as_array) {
        for index in 1..columns.len() {
            if let Some(text) = flex_column_text(renderer, index) {
                collect_runs(text.get("runs"), &mut parsed);
            }
        }
    }
    if let Some(columns) = renderer.get("fixedColumns").and_then(Value::as_array) {
        for column in columns {
            let Some(text) = column
                .get("musicResponsiveListItemFixedColumnRenderer")
                .and_then(|fixed| fixed.get("text"))
            else {
                continue;
            };
            if text.get("runs").is_some() {
                collect_runs(text.get("runs"), &mut parsed);
            } else if let Some(simple) = text.get("simpleText").and_then(Value::as_str) {
                if let Some(duration) = parse_duration_text(simple) {
                    parsed.duration_seconds.get_or_insert(duration);
                }
            }
        }
    }

    let index = renderer
        .get("index")
        .and_then(text_from_value)
        .and_then(|text| text.trim().parse::<u64>().ok());
    let artists = if parsed.artists.is_empty() {
        album_artists.to_vec()
    } else {
        parsed.artists
    };
    let thumbnail_url =
        item_thumbnail_url(renderer).or_else(|| album_thumbnail.map(str::to_string));

    Some(AlbumTrack {
        video_id,
        index,
        title,
        artists,
        duration_seconds: parsed.duration_seconds,
        thumbnail_url,
    })
}

fn flex_column_text(renderer: &Value, index: usize) -> Option<&Value> {
    renderer
        .get("flexColumns")?
        .as_array()?
        .get(index)?
        .get("musicResponsiveListItemFlexColumnRenderer")?
        .get("text")
}

fn parse_count_digits(text: &str) -> Option<u64> {
    let digits: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

fn sum_track_durations(tracks: &[AlbumTrack]) -> Option<u64> {
    let mut total = 0u64;
    let mut found = false;
    for track in tracks {
        if let Some(duration) = track.duration_seconds {
            total = total.saturating_add(duration);
            found = true;
        }
    }
    found.then_some(total)
}

fn extract_alert_reason(response: &Value) -> Option<String> {
    if let Some(message) = response.pointer("/error/message").and_then(Value::as_str) {
        if !message.trim().is_empty() {
            return Some(message.to_string());
        }
    }
    let alerts = response.get("alerts")?.as_array()?;
    for alert in alerts {
        if let Some(text) = find_text_in_value(alert) {
            if !text.trim().is_empty() {
                return Some(text);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn artist_page_response() -> Value {
        json!({
            "header": {
                "musicImmersiveHeaderRenderer": {
                    "title": {"runs": [{"text": "Pink Floyd"}]}
                }
            },
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicCarouselShelfRenderer": {
                                            "header": {
                                                "musicCarouselShelfBasicHeaderRenderer": {
                                                    "title": {
                                                        "runs": [{
                                                            "text": "Albums",
                                                            "navigationEndpoint": {
                                                                "browseEndpoint": {
                                                                    "browseId": "UCY2qt3dw2TQJxvBrDiYGHdQ",
                                                                    "params": "artist-albums-params"
                                                                }
                                                            }
                                                        }]
                                                    }
                                                }
                                            },
                                            "contents": [
                                                {
                                                    "musicTwoRowItemRenderer": {
                                                        "title": {
                                                            "runs": [{
                                                                "text": "The Dark Side of the Moon",
                                                                "navigationEndpoint": {
                                                                    "browseEndpoint": {"browseId": "MPREb_dsotm"}
                                                                }
                                                            }]
                                                        },
                                                        "subtitle": {
                                                            "runs": [
                                                                {"text": "Album"},
                                                                {"text": " • "},
                                                                {"text": "1973"}
                                                            ]
                                                        },
                                                        "thumbnailRenderer": {
                                                            "musicThumbnailRenderer": {
                                                                "thumbnail": {"thumbnails": [{
                                                                    "url": "https://i.ytimg.com/dsotm.jpg",
                                                                    "width": 120,
                                                                    "height": 120
                                                                }]}
                                                            }
                                                        }
                                                    }
                                                },
                                                {
                                                    "musicTwoRowItemRenderer": {
                                                        "title": {
                                                            "runs": [{
                                                                "text": "The Wall",
                                                                "navigationEndpoint": {
                                                                    "browseEndpoint": {"browseId": "MPREb_wall"}
                                                                }
                                                            }]
                                                        },
                                                        "subtitle": {
                                                            "runs": [
                                                                {"text": "Album"},
                                                                {"text": " • "},
                                                                {"text": "1979"}
                                                            ]
                                                        }
                                                    }
                                                }
                                            ]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        })
    }

    fn album_list_grid_response() -> Value {
        json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "gridRenderer": {
                                            "items": [
                                                {
                                                    "musicTwoRowItemRenderer": {
                                                        "title": {
                                                            "runs": [{
                                                                "text": "The Dark Side of the Moon",
                                                                "navigationEndpoint": {
                                                                    "browseEndpoint": {"browseId": "MPREb_dsotm"}
                                                                }
                                                            }]
                                                        },
                                                        "subtitle": {
                                                            "runs": [
                                                                {"text": "Pink Floyd", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCY2qt3dw2TQJxvBrDiYGHdQ"}}},
                                                                {"text": " • "},
                                                                {"text": "Album"},
                                                                {"text": " • "},
                                                                {"text": "1973"}
                                                            ]
                                                        },
                                                        "thumbnailRenderer": {
                                                            "musicThumbnailRenderer": {
                                                                "thumbnail": {"thumbnails": [{
                                                                    "url": "https://i.ytimg.com/dsotm.jpg",
                                                                    "width": 120,
                                                                    "height": 120
                                                                }]}
                                                            }
                                                        }
                                                    }
                                                },
                                                {
                                                    "musicTwoRowItemRenderer": {
                                                        "title": {
                                                            "runs": [{
                                                                "text": "The Wall",
                                                                "navigationEndpoint": {
                                                                    "browseEndpoint": {"browseId": "MPREb_wall"}
                                                                }
                                                            }]
                                                        },
                                                        "subtitle": {
                                                            "runs": [
                                                                {"text": "Pink Floyd", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCY2qt3dw2TQJxvBrDiYGHdQ"}}},
                                                                {"text": " • "},
                                                                {"text": "Album"},
                                                                {"text": " • "},
                                                                {"text": "1979"}
                                                            ]
                                                        }
                                                    }
                                                }
                                            ],
                                            "continuations": [{
                                                "nextContinuationData": {"continuation": "grid-next"}
                                            }]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        })
    }

    fn album_page_response() -> Value {
        json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicResponsiveHeaderRenderer": {
                                            "title": {"runs": [{"text": "The Dark Side of the Moon"}]},
                                            "subtitle": {"runs": [
                                                {"text": "Album"},
                                                {"text": " • "},
                                                {"text": "1973"}
                                            ]},
                                            "straplineTextOne": {"runs": [{
                                                "text": "Pink Floyd",
                                                "navigationEndpoint": {"browseEndpoint": {"browseId": "UCY2qt3dw2TQJxvBrDiYGHdQ"}}
                                            }]},
                                            "secondSubtitle": {"runs": [
                                                {"text": "10 songs"},
                                                {"text": " • "},
                                                {"text": "43 minutes"}
                                            ]},
                                            "thumbnail": {
                                                "musicThumbnailRenderer": {
                                                    "thumbnail": {"thumbnails": [
                                                        {"url": "https://i.ytimg.com/small.jpg", "width": 120, "height": 120},
                                                        {"url": "https://i.ytimg.com/big.jpg", "width": 400, "height": 400}
                                                    ]}
                                                }
                                            },
                                            "description": {
                                                "musicDescriptionShelfRenderer": {
                                                    "description": {"runs": [{"text": "Classic album"}]}
                                                }
                                            }
                                        }
                                    }]
                                }
                            }
                        }
                    }],
                    "secondaryContents": {
                        "sectionListRenderer": {
                            "contents": [{
                                "musicShelfRenderer": {
                                    "contents": [
                                        {
                                            "musicResponsiveListItemRenderer": {
                                                "index": {"runs": [{"text": "1"}]},
                                                "playlistItemData": {"videoId": "aaaaaaaaaaa"},
                                                "flexColumns": [
                                                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Speak to Me"}]}}},
                                                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                                                        {"text": "Pink Floyd", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCY2qt3dw2TQJxvBrDiYGHdQ"}}}
                                                    ]}}}
                                                ],
                                                "fixedColumns": [{
                                                    "musicResponsiveListItemFixedColumnRenderer": {
                                                        "text": {"runs": [{"text": "1:30"}]}
                                                    }
                                                }],
                                                "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [
                                                    {"url": "https://i.ytimg.com/track1.jpg", "width": 60, "height": 60}
                                                ]}}}
                                            }
                                        },
                                        {
                                            "musicResponsiveListItemRenderer": {
                                                "index": {"runs": [{"text": "2"}]},
                                                "playlistItemData": {"videoId": "bbbbbbbbbbb"},
                                                "flexColumns": [
                                                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Breathe"}]}}},
                                                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                                                        {"text": "Pink Floyd", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCY2qt3dw2TQJxvBrDiYGHdQ"}}}
                                                    ]}}}
                                                ],
                                                "fixedColumns": [{
                                                    "musicResponsiveListItemFixedColumnRenderer": {
                                                        "text": {"runs": [{"text": "2:43"}]}
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "continuationItemRenderer": {
                                                "continuationEndpoint": {
                                                    "continuationCommand": {"token": "tracks-next"}
                                                }
                                            }
                                        }
                                    ],
                                    "continuations": [{
                                        "nextContinuationData": {"continuation": "tracks-next-old"}
                                    }]
                                }
                            }]
                        }
                    }
                }
            }
        })
    }

    #[test]
    fn parses_artist_page_and_album_shelf() {
        let response = artist_page_response();
        let page = parse_artist_page(&response, "UCY2qt3dw2TQJxvBrDiYGHdQ").unwrap();
        assert_eq!(page.name.as_deref(), Some("Pink Floyd"));
        assert_eq!(page.params.as_deref(), Some("artist-albums-params"));
        assert_eq!(
            page.list_browse_id.as_deref(),
            Some("UCY2qt3dw2TQJxvBrDiYGHdQ")
        );
        assert_eq!(page.initial_albums.len(), 2);
        assert_eq!(page.initial_albums[0].browse_id, "MPREb_dsotm");
        assert_eq!(page.initial_albums[0].title, "The Dark Side of the Moon");
        assert_eq!(page.initial_albums[0].album_type.as_deref(), Some("Album"));
        assert_eq!(page.initial_albums[0].year, Some(1973));
        assert_eq!(
            page.initial_albums[0].thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/dsotm.jpg")
        );
        assert_eq!(page.initial_albums[1].browse_id, "MPREb_wall");
        assert_eq!(page.initial_albums[1].year, Some(1979));
    }

    #[test]
    fn parses_album_list_pages_and_continuation() {
        let response = album_list_grid_response();
        let mut seen = HashSet::new();
        let mut albums = Vec::new();
        let mut skipped = 0;
        let continuation = parse_album_list_response(
            &response,
            Some("Pink Floyd"),
            &mut seen,
            &mut albums,
            &mut skipped,
        );
        assert_eq!(skipped, 0);
        assert_eq!(continuation.as_deref(), Some("grid-next"));
        assert_eq!(albums.len(), 2);
        assert_eq!(albums[0].artists, vec!["Pink Floyd"]);
        assert_eq!(albums[0].year, Some(1973));
        assert_eq!(albums[1].artists, vec!["Pink Floyd"]);
        assert_eq!(albums[1].year, Some(1979));

        let continuation_response = json!({
            "continuationContents": {
                "gridContinuation": {
                    "items": [{
                        "musicTwoRowItemRenderer": {
                            "title": {
                                "runs": [{
                                    "text": "Animals",
                                    "navigationEndpoint": {
                                        "browseEndpoint": {"browseId": "MPREb_animals"}
                                    }
                                }]
                            },
                            "subtitle": {"runs": [
                                {"text": "Album"},
                                {"text": " • "},
                                {"text": "1977"}
                            ]}
                        }
                    }]
                }
            }
        });
        let continuation = parse_album_list_response(
            &continuation_response,
            Some("Pink Floyd"),
            &mut seen,
            &mut albums,
            &mut skipped,
        );
        assert!(continuation.is_none());
        assert_eq!(albums.len(), 3);
        assert_eq!(albums[2].browse_id, "MPREb_animals");
        assert_eq!(albums[2].title, "Animals");
        assert_eq!(albums[2].artists, vec!["Pink Floyd"]);
        assert_eq!(albums[2].year, Some(1977));
    }

    #[test]
    fn parses_album_header_and_ordered_tracks() {
        let response = album_page_response();
        let header = parse_album_header(&response, "MPREb_dsotm").unwrap();
        assert_eq!(header.title, "The Dark Side of the Moon");
        assert_eq!(header.artists, vec!["Pink Floyd"]);
        assert_eq!(header.album_type.as_deref(), Some("Album"));
        assert_eq!(header.year, Some(1973));
        assert_eq!(header.track_count, Some(10));
        assert_eq!(header.description.as_deref(), Some("Classic album"));
        assert_eq!(
            header.thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/big.jpg")
        );

        let shelf = find_track_shelf(&response).unwrap();
        let mut tracks = Vec::new();
        let mut skipped = 0;
        parse_track_entries(
            shelf.get("contents").and_then(Value::as_array).unwrap(),
            &header.artists,
            header.thumbnail_url.as_deref(),
            &mut tracks,
            &mut skipped,
        );
        assert_eq!(skipped, 0);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].video_id, "aaaaaaaaaaa");
        assert_eq!(tracks[0].index, Some(1));
        assert_eq!(tracks[0].title, "Speak to Me");
        assert_eq!(tracks[0].duration_seconds, Some(90));
        assert_eq!(tracks[0].artists, vec!["Pink Floyd"]);
        assert_eq!(
            tracks[0].watch_url(),
            "https://www.youtube.com/watch?v=aaaaaaaaaaa"
        );
        assert_eq!(tracks[1].index, Some(2));
        assert_eq!(tracks[1].title, "Breathe");
        assert_eq!(tracks[1].duration_seconds, Some(163));

        let continuation_response = json!({
            "continuationContents": {
                "musicShelfContinuation": {
                    "contents": [{
                        "musicResponsiveListItemRenderer": {
                            "index": {"runs": [{"text": "3"}]},
                            "playlistItemData": {"videoId": "ccccccccccc"},
                            "flexColumns": [
                                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Time"}]}}},
                                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Pink Floyd"}]}}}
                            ],
                            "fixedColumns": [{
                                "musicResponsiveListItemFixedColumnRenderer": {
                                    "text": {"simpleText": "6:53"}
                                }
                            }]
                        }
                    }],
                    "continuations": [{
                        "nextContinuationData": {"continuation": "tracks-next-2"}
                    }]
                }
            }
        });
        let mut skipped_cont = 0;
        let next = parse_track_continuation(
            &continuation_response,
            &header.artists,
            header.thumbnail_url.as_deref(),
            &mut tracks,
            &mut skipped_cont,
        );
        assert_eq!(skipped_cont, 0);
        assert_eq!(next.as_deref(), Some("tracks-next-2"));
        assert_eq!(tracks.len(), 3);
        assert_eq!(tracks[2].index, Some(3));
        assert_eq!(tracks[2].title, "Time");
        assert_eq!(tracks[2].duration_seconds, Some(413));
        assert_eq!(tracks[2].artists, vec!["Pink Floyd"]);
        assert_eq!(
            tracks[2].thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/big.jpg")
        );
        assert_eq!(sum_track_durations(&tracks), Some(666));
    }

    #[test]
    fn parses_ids_and_urls() {
        assert_eq!(
            normalize_artist_browse_id("UCY2qt3dw2TQJxvBrDiYGHdQ").as_deref(),
            Some("UCY2qt3dw2TQJxvBrDiYGHdQ")
        );
        assert_eq!(
            normalize_artist_browse_id(
                "https://music.youtube.com/channel/UCY2qt3dw2TQJxvBrDiYGHdQ"
            )
            .as_deref(),
            Some("UCY2qt3dw2TQJxvBrDiYGHdQ")
        );
        assert_eq!(normalize_artist_browse_id("Pink Floyd"), None);

        assert_eq!(
            parse_album_browse_id("MPREb_dsotm").as_deref(),
            Some("MPREb_dsotm")
        );
        assert_eq!(
            parse_album_browse_id("https://music.youtube.com/browse/MPREb_dsotm").as_deref(),
            Some("MPREb_dsotm")
        );
        assert_eq!(parse_album_browse_id("Pink Floyd"), None);

        let albums = ArtistAlbums {
            artist_browse_id: "UC1".to_string(),
            artist_name: Some("Pink Floyd".to_string()),
            albums: vec![AlbumSummary {
                browse_id: "MPREb_dsotm".to_string(),
                title: "The Dark Side of the Moon".to_string(),
                artists: vec!["Pink Floyd".to_string()],
                album_type: Some("Album".to_string()),
                year: Some(1973),
                thumbnail_url: None,
            }],
            skipped_albums: 0,
            client: "web_remix".to_string(),
        };
        assert!(albums.album_by_browse_id("MPREb_dsotm").is_some());
    }

    #[test]
    fn parses_missing_album_reason() {
        let response = json!({
            "alerts": [{"alertRenderer": {"text": {"runs": [{"text": "Album unavailable"}]}}}]
        });
        let error = parse_album_header(&response, "MPREb_missing").unwrap_err();
        match error {
            Error::AlbumUnavailable { reason, .. } => {
                assert!(reason.contains("Album unavailable"));
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
}
