use crate::auth::Auth;
use crate::error::Result;
use crate::innertube::{client_object, music_search_json, ClientProfile};
use reqwest::Client as HttpClient;
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::fmt;

/// Kind of an item returned by a mixed YouTube Music search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SearchKind {
    Song,
    Video,
    Album,
    Artist,
    Playlist,
    Other,
}

impl SearchKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            SearchKind::Song => "song",
            SearchKind::Video => "video",
            SearchKind::Album => "album",
            SearchKind::Artist => "artist",
            SearchKind::Playlist => "playlist",
            SearchKind::Other => "other",
        }
    }
}

impl fmt::Display for SearchKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A single result returned by a mixed YouTube Music search.
#[derive(Debug, Clone)]
pub struct SearchItem {
    /// Classification inferred from the result shelf, subtitle and ids.
    pub kind: SearchKind,
    pub title: String,
    /// Present for songs and videos, usable with [`crate::Client::video_info`].
    pub video_id: Option<String>,
    /// Album/artist/playlist browse id, usable with the YouTube Music browse endpoint.
    pub browse_id: Option<String>,
    /// Primary and featured artists when YouTube provides them.
    pub artists: Vec<String>,
    /// Album name for songs (when provided).
    pub album: Option<String>,
    pub duration_seconds: Option<u64>,
    /// Release year for albums/songs when provided.
    pub year: Option<u32>,
    pub thumbnail_url: Option<String>,
}

impl SearchItem {
    /// Canonical watch URL when the item has a video id.
    pub fn watch_url(&self) -> Option<String> {
        self.video_id
            .as_ref()
            .map(|id| format!("https://www.youtube.com/watch?v={id}"))
    }

    /// YouTube Music browse URL when the item has a browse id.
    pub fn browse_url(&self) -> Option<String> {
        self.browse_id
            .as_ref()
            .map(|id| format!("https://music.youtube.com/browse/{id}"))
    }
}

/// Continuation token for one result shelf of a mixed search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchContinuation {
    pub token: String,
    /// Kind of the shelf this token belongs to, when it could be inferred.
    pub kind: Option<SearchKind>,
}

/// Results of a mixed YouTube Music search.
#[derive(Debug, Clone)]
pub struct SearchResults {
    pub query: String,
    pub items: Vec<SearchItem>,
    /// Continuation tokens for the result shelves (one per shelf/kind).
    pub continuations: Vec<SearchContinuation>,
    /// Items recognized as search results but missing a usable title.
    pub skipped_items: usize,
    /// InnerTube client profile that produced the results.
    pub client: String,
}

impl SearchResults {
    /// Iterates over items of a given kind (client-side filtering).
    pub fn filter(&self, kind: SearchKind) -> impl Iterator<Item = &SearchItem> {
        self.items.iter().filter(move |item| item.kind == kind)
    }

    pub fn songs(&self) -> impl Iterator<Item = &SearchItem> {
        self.filter(SearchKind::Song)
    }

    pub fn videos(&self) -> impl Iterator<Item = &SearchItem> {
        self.filter(SearchKind::Video)
    }

    pub fn albums(&self) -> impl Iterator<Item = &SearchItem> {
        self.filter(SearchKind::Album)
    }

    pub fn artists(&self) -> impl Iterator<Item = &SearchItem> {
        self.filter(SearchKind::Artist)
    }

    pub fn playlists(&self) -> impl Iterator<Item = &SearchItem> {
        self.filter(SearchKind::Playlist)
    }
}

pub(crate) async fn search_music(
    http: &HttpClient,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    auth: &Auth,
    query: &str,
    max_items: Option<usize>,
    filter: Option<SearchKind>,
) -> Result<SearchResults> {
    let body = json!({
        "context": { "client": client_object(profile) },
        "query": query,
    });
    let response =
        music_search_json(http, profile, user_agent_override, None, auth, &body, None).await?;
    let mut visitor_data = extract_visitor_data(&response).map(str::to_string);
    let mut skipped_items = 0usize;
    let page = parse_search_page(&response, &mut skipped_items, None);

    let mut items = Vec::new();
    let mut seen_items = HashSet::new();
    push_filtered(&mut items, &mut seen_items, page.items, filter);

    let should_follow = max_items.is_some() || filter.is_some();
    let mut queue = VecDeque::new();
    let mut scheduled = HashSet::new();
    for continuation in page.continuations {
        if filter.is_some_and(|kind| continuation.kind != Some(kind)) {
            continue;
        }
        if scheduled.insert(continuation.token.clone()) {
            queue.push_back(continuation);
        }
    }

    // `search()` (no limit and no filter) only returns the first mixed page.
    // If a shelf has a continuation token, follow it like the web UI does.
    if should_follow {
        while let Some(continuation) = queue.pop_front() {
            if max_items.is_some_and(|limit| items.len() >= limit) {
                break;
            }

            let kind_hint = filter.or(continuation.kind);
            let body = json!({
                "context": { "client": client_object(profile) },
                "query": query,
                "continuation": continuation.token,
            });
            let response = music_search_json(
                http,
                profile,
                user_agent_override,
                visitor_data.as_deref(),
                auth,
                &body,
                Some(&continuation.token),
            )
            .await?;
            if let Some(visitor) = extract_visitor_data(&response) {
                visitor_data = Some(visitor.to_string());
            }

            let page = parse_search_page(&response, &mut skipped_items, kind_hint);
            push_filtered(&mut items, &mut seen_items, page.items, filter);
            for next in page.continuations {
                if filter.is_some_and(|kind| next.kind != Some(kind)) {
                    continue;
                }
                if scheduled.insert(next.token.clone()) {
                    queue.push_back(next);
                }
            }
        }
    }

    // The mixed search response has no real pagination and only returns a few
    // items per shelf (e.g. 4 albums). When a kind filter is requested and
    // more items are needed, fall back to the same server-side filter `params`
    // used by the web UI's type tabs. Classification and filtering stay on the
    // client side; only the request hint lets YouTube return more of that shelf.
    if let Some(kind) = filter {
        let needs_more = max_items.is_none_or(|limit| items.len() < limit);
        if needs_more {
            if let Some(params) = search_filter_params(kind) {
                queue.clear();
                let body = json!({
                    "context": { "client": client_object(profile) },
                    "query": query,
                    "params": params,
                });
                let response = music_search_json(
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

                let page = parse_search_page(&response, &mut skipped_items, Some(kind));
                push_filtered(&mut items, &mut seen_items, page.items, filter);

                let mut filtered_queue = VecDeque::new();
                let mut filtered_scheduled = HashSet::new();
                for continuation in page.continuations {
                    if continuation.kind != Some(kind) {
                        continue;
                    }
                    if filtered_scheduled.insert(continuation.token.clone()) {
                        filtered_queue.push_back(continuation);
                    }
                }

                while let Some(continuation) = filtered_queue.pop_front() {
                    if max_items.is_some_and(|limit| items.len() >= limit) {
                        break;
                    }
                    let body = json!({
                        "context": { "client": client_object(profile) },
                        "query": query,
                        "params": params,
                        "continuation": continuation.token,
                    });
                    let response = music_search_json(
                        http,
                        profile,
                        user_agent_override,
                        visitor_data.as_deref(),
                        auth,
                        &body,
                        Some(&continuation.token),
                    )
                    .await?;
                    if let Some(visitor) = extract_visitor_data(&response) {
                        visitor_data = Some(visitor.to_string());
                    }

                    let page = parse_search_page(&response, &mut skipped_items, Some(kind));
                    push_filtered(&mut items, &mut seen_items, page.items, filter);
                    for next in page.continuations {
                        if next.kind != Some(kind) {
                            continue;
                        }
                        if filtered_scheduled.insert(next.token.clone()) {
                            filtered_queue.push_back(next);
                        }
                    }
                }
                queue = filtered_queue;
            }
        }
    }

    if let Some(limit) = max_items {
        items.truncate(limit);
    }

    Ok(SearchResults {
        query: query.to_string(),
        items,
        continuations: queue.into_iter().collect(),
        skipped_items,
        client: profile.key.to_string(),
    })
}

fn search_filter_params(kind: SearchKind) -> Option<&'static str> {
    match kind {
        SearchKind::Song => Some("EgWKAQIIAWoMEA4QChADEAQQCRAF"),
        SearchKind::Video => Some("EgWKAQIQAWoMEA4QChADEAQQCRAF"),
        SearchKind::Album => Some("EgWKAQIYAWoMEA4QChADEAQQCRAF"),
        SearchKind::Artist => Some("EgWKAQIgAWoMEA4QChADEAQQCRAF"),
        SearchKind::Playlist => Some("Eg-KAQwIABAAGAAgACgBMABqChAEEAMQCRAFEAo"),
        SearchKind::Other => None,
    }
}

fn push_filtered(
    items: &mut Vec<SearchItem>,
    seen: &mut HashSet<String>,
    new_items: Vec<SearchItem>,
    filter: Option<SearchKind>,
) {
    for item in new_items {
        if filter.is_some_and(|kind| item.kind != kind) {
            continue;
        }
        if seen.insert(item_key(&item)) {
            items.push(item);
        }
    }
}

fn item_key(item: &SearchItem) -> String {
    if let Some(video_id) = &item.video_id {
        format!("v:{video_id}")
    } else if let Some(browse_id) = &item.browse_id {
        format!("b:{browse_id}")
    } else {
        format!("t:{}:{}", item.kind.as_str(), item.title.to_lowercase())
    }
}

struct SearchPage {
    items: Vec<SearchItem>,
    continuations: Vec<SearchContinuation>,
}

fn parse_search_page(
    response: &Value,
    skipped: &mut usize,
    kind_hint: Option<SearchKind>,
) -> SearchPage {
    let mut items = Vec::new();
    let mut continuations = Vec::new();
    let mut scheduled = HashSet::new();

    if let Some(sections) = find_section_list_contents(response) {
        for section in sections {
            parse_section(
                section,
                kind_hint,
                &mut items,
                &mut continuations,
                &mut scheduled,
                skipped,
            );
        }
    }

    if items.is_empty() {
        if let Some(container) = find_key_recursive(response, "sectionListContinuation") {
            if let Some(sections) = container.get("contents").and_then(Value::as_array) {
                for section in sections {
                    parse_section(
                        section,
                        kind_hint,
                        &mut items,
                        &mut continuations,
                        &mut scheduled,
                        skipped,
                    );
                }
            }
            if let Some(token) = extract_continuation_token(container) {
                push_continuation(&mut continuations, &mut scheduled, token, kind_hint);
            }
        } else if let Some(container) = find_key_recursive(response, "musicShelfContinuation") {
            if let Some(entries) = container.get("contents").and_then(Value::as_array) {
                parse_entries(
                    entries,
                    kind_hint,
                    &mut items,
                    &mut continuations,
                    &mut scheduled,
                    skipped,
                );
            }
            if let Some(token) = extract_continuation_token(container) {
                push_continuation(&mut continuations, &mut scheduled, token, kind_hint);
            }
        }
    }

    if items.is_empty() {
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
                    if let Some(entries) = action.get("continuationItems").and_then(Value::as_array)
                    {
                        parse_entries(
                            entries,
                            kind_hint,
                            &mut items,
                            &mut continuations,
                            &mut scheduled,
                            skipped,
                        );
                    }
                    if let Some(token) = extract_continuation_token(action) {
                        push_continuation(&mut continuations, &mut scheduled, token, kind_hint);
                    }
                }
            }
        }
    }

    SearchPage {
        items,
        continuations,
    }
}

fn push_continuation(
    continuations: &mut Vec<SearchContinuation>,
    scheduled: &mut HashSet<String>,
    token: String,
    kind: Option<SearchKind>,
) {
    if scheduled.insert(token.clone()) {
        continuations.push(SearchContinuation { token, kind });
    }
}

fn find_section_list_contents(response: &Value) -> Option<&Vec<Value>> {
    response
        .pointer(
            "/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents",
        )
        .or_else(|| response.pointer("/contents/sectionListRenderer/contents"))
        .or_else(|| {
            find_key_recursive(response, "sectionListRenderer").and_then(|r| r.get("contents"))
        })
        .and_then(Value::as_array)
}

fn parse_section(
    section: &Value,
    fallback_kind: Option<SearchKind>,
    items: &mut Vec<SearchItem>,
    continuations: &mut Vec<SearchContinuation>,
    scheduled: &mut HashSet<String>,
    skipped: &mut usize,
) {
    if let Some(shelf) = section.get("musicShelfRenderer") {
        let shelf_kind = shelf
            .get("title")
            .and_then(text_from_value)
            .as_deref()
            .and_then(kind_from_category)
            .or(fallback_kind);
        if let Some(entries) = shelf.get("contents").and_then(Value::as_array) {
            parse_entries(
                entries,
                shelf_kind,
                items,
                continuations,
                scheduled,
                skipped,
            );
        }
        if let Some(token) = extract_continuation_token(shelf) {
            push_continuation(continuations, scheduled, token, shelf_kind);
        }
        return;
    }

    if let Some(carousel) = section.get("musicCarouselShelfRenderer") {
        let shelf_kind = carousel
            .pointer("/header/musicCarouselShelfBasicHeaderRenderer/title")
            .and_then(text_from_value)
            .as_deref()
            .and_then(kind_from_category)
            .or(fallback_kind);
        if let Some(entries) = carousel.get("contents").and_then(Value::as_array) {
            parse_entries(
                entries,
                shelf_kind,
                items,
                continuations,
                scheduled,
                skipped,
            );
        }
        if let Some(token) = extract_continuation_token(carousel) {
            push_continuation(continuations, scheduled, token, shelf_kind);
        }
        return;
    }

    if let Some(card) = section.get("musicCardShelfRenderer") {
        match parse_card_shelf(card) {
            Some(item) => items.push(item),
            None => *skipped += 1,
        }
        if let Some(entries) = card.get("contents").and_then(Value::as_array) {
            parse_entries(
                entries,
                fallback_kind,
                items,
                continuations,
                scheduled,
                skipped,
            );
        }
        if let Some(token) = extract_continuation_token(card) {
            push_continuation(continuations, scheduled, token, fallback_kind);
        }
        return;
    }

    if let Some(item_section) = section.get("itemSectionRenderer") {
        if let Some(entries) = item_section.get("contents").and_then(Value::as_array) {
            parse_entries(
                entries,
                fallback_kind,
                items,
                continuations,
                scheduled,
                skipped,
            );
        }
        if let Some(token) = extract_continuation_token(item_section) {
            push_continuation(continuations, scheduled, token, fallback_kind);
        }
    }
}

fn parse_entries(
    entries: &[Value],
    shelf_kind: Option<SearchKind>,
    items: &mut Vec<SearchItem>,
    continuations: &mut Vec<SearchContinuation>,
    scheduled: &mut HashSet<String>,
    skipped: &mut usize,
) {
    for entry in entries {
        if entry.get("musicShelfRenderer").is_some()
            || entry.get("musicCarouselShelfRenderer").is_some()
            || entry.get("musicCardShelfRenderer").is_some()
            || entry.get("itemSectionRenderer").is_some()
        {
            parse_section(entry, shelf_kind, items, continuations, scheduled, skipped);
            continue;
        }

        if let Some(renderer) = entry.get("musicResponsiveListItemRenderer") {
            match parse_responsive_list_item(renderer, shelf_kind) {
                Some(item) => items.push(item),
                None => *skipped += 1,
            }
            continue;
        }

        if let Some(renderer) = entry.get("musicTwoRowItemRenderer") {
            match parse_two_row_item(renderer, shelf_kind) {
                Some(item) => items.push(item),
                None => *skipped += 1,
            }
        }
    }
}

fn parse_responsive_list_item(
    renderer: &Value,
    shelf_kind: Option<SearchKind>,
) -> Option<SearchItem> {
    let title = flex_column_text(renderer, 0)
        .and_then(text_from_value)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())?;

    let mut parsed = ParsedRuns::default();
    if let Some(text) = flex_column_text(renderer, 1) {
        collect_runs(text.get("runs"), &mut parsed);
    }
    if let Some(text) = flex_column_text(renderer, 2) {
        collect_runs(text.get("runs"), &mut parsed);
    }
    if let Some(fixed) = renderer
        .get("fixedColumns")
        .and_then(Value::as_array)
        .and_then(|columns| columns.first())
        .and_then(|column| column.get("musicResponsiveListItemFixedColumnRenderer"))
        .and_then(|fixed| fixed.get("text"))
    {
        collect_runs(fixed.get("runs"), &mut parsed);
    }

    let raw_video_id = responsive_video_id(renderer);
    let browse_id = renderer
        .pointer("/navigationEndpoint/browseEndpoint/browseId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let video_type = find_music_video_type(renderer);
    let kind = infer_kind(
        shelf_kind,
        parsed.kind_hint,
        browse_id.as_deref(),
        raw_video_id.is_some(),
        video_type,
    );
    let video_id = if matches!(kind, SearchKind::Song | SearchKind::Video) {
        raw_video_id
    } else {
        None
    };

    Some(SearchItem {
        kind,
        title,
        video_id,
        browse_id: if matches!(kind, SearchKind::Song | SearchKind::Video) {
            None
        } else {
            browse_id
        },
        artists: parsed.artists,
        album: parsed.album,
        duration_seconds: parsed.duration_seconds,
        year: parsed.year,
        thumbnail_url: item_thumbnail_url(renderer),
    })
}

fn parse_two_row_item(renderer: &Value, shelf_kind: Option<SearchKind>) -> Option<SearchItem> {
    let title = renderer
        .get("title")
        .and_then(text_from_value)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())?;

    let mut parsed = ParsedRuns::default();
    if let Some(runs) = renderer.pointer("/subtitle/runs") {
        collect_runs(Some(runs), &mut parsed);
    }

    let raw_video_id = renderer
        .pointer("/navigationEndpoint/watchEndpoint/videoId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let browse_id = renderer
        .pointer("/navigationEndpoint/browseEndpoint/browseId")
        .or_else(|| renderer.pointer("/title/runs/0/navigationEndpoint/browseEndpoint/browseId"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let video_type = find_music_video_type(renderer);
    let kind = infer_kind(
        shelf_kind,
        parsed.kind_hint,
        browse_id.as_deref(),
        raw_video_id.is_some(),
        video_type,
    );
    let video_id = if matches!(kind, SearchKind::Song | SearchKind::Video) {
        raw_video_id
    } else {
        None
    };

    Some(SearchItem {
        kind,
        title,
        video_id,
        browse_id: if matches!(kind, SearchKind::Song | SearchKind::Video) {
            None
        } else {
            browse_id
        },
        artists: parsed.artists,
        album: parsed.album,
        duration_seconds: parsed.duration_seconds,
        year: parsed.year,
        thumbnail_url: item_thumbnail_url(renderer),
    })
}

fn parse_card_shelf(renderer: &Value) -> Option<SearchItem> {
    let title = renderer
        .get("title")
        .and_then(text_from_value)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())?;

    let mut parsed = ParsedRuns::default();
    if let Some(runs) = renderer.pointer("/subtitle/runs") {
        collect_runs(Some(runs), &mut parsed);
    }

    let raw_video_id = renderer
        .pointer("/onTap/watchEndpoint/videoId")
        .or_else(|| renderer.pointer("/navigationEndpoint/watchEndpoint/videoId"))
        .or_else(|| renderer.pointer("/title/runs/0/navigationEndpoint/watchEndpoint/videoId"))
        .or_else(|| {
            renderer.pointer("/playButton/buttonRenderer/navigationEndpoint/watchEndpoint/videoId")
        })
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let browse_id = renderer
        .pointer("/title/runs/0/navigationEndpoint/browseEndpoint/browseId")
        .or_else(|| renderer.pointer("/navigationEndpoint/browseEndpoint/browseId"))
        .or_else(|| renderer.pointer("/onTap/browseEndpoint/browseId"))
        .or_else(|| renderer.pointer("/titleNavigationEndpoint/browseEndpoint/browseId"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let video_type = find_music_video_type(renderer);
    let kind = infer_kind(
        None,
        parsed.kind_hint,
        browse_id.as_deref(),
        raw_video_id.is_some(),
        video_type,
    );
    let video_id = if matches!(kind, SearchKind::Song | SearchKind::Video) {
        raw_video_id
    } else {
        None
    };

    Some(SearchItem {
        kind,
        title,
        video_id,
        browse_id: if matches!(kind, SearchKind::Song | SearchKind::Video) {
            None
        } else {
            browse_id
        },
        artists: parsed.artists,
        album: parsed.album,
        duration_seconds: parsed.duration_seconds,
        year: parsed.year,
        thumbnail_url: item_thumbnail_url(renderer),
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

pub(crate) fn responsive_video_id(renderer: &Value) -> Option<String> {
    renderer
        .pointer("/playlistItemData/videoId")
        .or_else(|| renderer.get("videoId"))
        .or_else(|| renderer.pointer("/navigationEndpoint/watchEndpoint/videoId"))
        .or_else(|| {
            renderer.pointer(
                "/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId",
            )
        })
        .or_else(|| find_key_recursive(renderer, "videoId"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

#[derive(Debug, Default)]
pub(crate) struct ParsedRuns {
    pub(crate) artists: Vec<String>,
    pub(crate) album: Option<String>,
    pub(crate) duration_seconds: Option<u64>,
    pub(crate) year: Option<u32>,
    pub(crate) kind_hint: Option<SearchKind>,
}

pub(crate) fn collect_runs(runs: Option<&Value>, parsed: &mut ParsedRuns) {
    let Some(runs) = runs.and_then(Value::as_array) else {
        return;
    };
    for run in runs {
        let Some(text) = run.get("text").and_then(Value::as_str) else {
            continue;
        };
        let text = text.trim();
        if text.is_empty() || is_separator(text) {
            continue;
        }

        let browse_id = run
            .pointer("/navigationEndpoint/browseEndpoint/browseId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());

        if let Some(kind) = label_kind(text) {
            parsed.kind_hint.get_or_insert(kind);
            continue;
        }

        if let Some(browse_id) = browse_id {
            if browse_id.starts_with("MPRE") {
                parsed.album.get_or_insert_with(|| text.to_string());
            } else if is_artist_browse_id(browse_id) {
                push_artist(&mut parsed.artists, text);
            } else if browse_id.starts_with("VL")
                || browse_id.starts_with("RD")
                || browse_id.starts_with("VM")
            {
                // Playlist link: no dedicated field in SearchItem.
            } else {
                push_artist(&mut parsed.artists, text);
            }
            continue;
        }

        if let Some(duration) = parse_duration_text(text) {
            parsed.duration_seconds.get_or_insert(duration);
            continue;
        }
        if let Some(year) = parse_year_text(text) {
            parsed.year.get_or_insert(year);
            continue;
        }
        if is_metric_text(text) {
            continue;
        }

        push_artist(&mut parsed.artists, text);
    }
}

fn push_artist(artists: &mut Vec<String>, name: &str) {
    if !artists.iter().any(|existing| existing == name) {
        artists.push(name.to_string());
    }
}

fn is_separator(text: &str) -> bool {
    matches!(text, "•" | "·" | "-" | "|" | "/" | ",")
}

fn label_kind(text: &str) -> Option<SearchKind> {
    match text.trim().trim_matches('.').to_ascii_lowercase().as_str() {
        "song" => Some(SearchKind::Song),
        "video" => Some(SearchKind::Video),
        "album" | "single" | "ep" => Some(SearchKind::Album),
        "artist" => Some(SearchKind::Artist),
        "playlist" | "public playlist" | "community playlist" | "featured playlist" => {
            Some(SearchKind::Playlist)
        }
        "profile" | "podcast" | "episode" | "station" => Some(SearchKind::Other),
        _ => None,
    }
}

fn kind_from_category(category: &str) -> Option<SearchKind> {
    let category = category.trim().to_ascii_lowercase();
    if category.contains("song") {
        Some(SearchKind::Song)
    } else if category.contains("video") {
        Some(SearchKind::Video)
    } else if category.contains("album")
        || category.contains("single")
        || category == "ep"
        || category == "eps"
        || category.ends_with(" eps")
    {
        Some(SearchKind::Album)
    } else if category.contains("artist") {
        Some(SearchKind::Artist)
    } else if category.contains("playlist") {
        Some(SearchKind::Playlist)
    } else if category.contains("profile")
        || category.contains("podcast")
        || category.contains("episode")
        || category.contains("station")
    {
        Some(SearchKind::Other)
    } else {
        None
    }
}

fn is_artist_browse_id(browse_id: &str) -> bool {
    browse_id.starts_with("UC") || browse_id.starts_with("MPLA") || browse_id.starts_with("MPAD")
}

fn infer_kind(
    shelf_kind: Option<SearchKind>,
    hint: Option<SearchKind>,
    browse_id: Option<&str>,
    has_video_id: bool,
    video_type: Option<&str>,
) -> SearchKind {
    if let Some(kind) = shelf_kind {
        return kind;
    }
    if let Some(hint) = hint {
        return hint;
    }
    if let Some(browse_id) = browse_id {
        if browse_id.starts_with("MPRE") {
            return SearchKind::Album;
        }
        if is_artist_browse_id(browse_id) {
            return SearchKind::Artist;
        }
        if browse_id.starts_with("VL") || browse_id.starts_with("RD") || browse_id.starts_with("VM")
        {
            return SearchKind::Playlist;
        }
    }
    if let Some(video_type) = video_type {
        if video_type == "MUSIC_VIDEO_TYPE_ATV" {
            return SearchKind::Song;
        }
        if video_type.starts_with("MUSIC_VIDEO_TYPE_") {
            return SearchKind::Video;
        }
    }
    if has_video_id {
        return SearchKind::Video;
    }
    SearchKind::Other
}

fn find_music_video_type(value: &Value) -> Option<&str> {
    if let Some(object) = value.as_object() {
        if let Some(video_type) = object.get("musicVideoType").and_then(Value::as_str) {
            return Some(video_type);
        }
        for child in object.values() {
            if let Some(found) = find_music_video_type(child) {
                return Some(found);
            }
        }
    } else if let Some(array) = value.as_array() {
        for child in array {
            if let Some(found) = find_music_video_type(child) {
                return Some(found);
            }
        }
    }
    None
}

pub(crate) fn item_thumbnail_url(value: &Value) -> Option<String> {
    for pointer in [
        "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
        "/thumbnail/croppedSquareThumbnailRenderer/thumbnail/thumbnails",
        "/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails",
        "/thumbnail/thumbnails",
    ] {
        if let Some(url) = value.pointer(pointer).and_then(thumbnails_url) {
            return Some(url);
        }
    }
    for key in ["musicThumbnailRenderer", "croppedSquareThumbnailRenderer"] {
        if let Some(renderer) = find_key_recursive(value, key) {
            if let Some(url) = renderer
                .pointer("/thumbnail/thumbnails")
                .and_then(thumbnails_url)
            {
                return Some(url);
            }
        }
    }
    None
}

pub(crate) fn thumbnails_url(thumbnails: &Value) -> Option<String> {
    thumbnails
        .as_array()?
        .iter()
        .max_by_key(|entry| {
            let width = entry.get("width").and_then(Value::as_u64).unwrap_or(0);
            let height = entry.get("height").and_then(Value::as_u64).unwrap_or(0);
            width * height
        })
        .and_then(|entry| entry.get("url").and_then(Value::as_str))
        .map(str::to_string)
}

pub(crate) fn extract_continuation_token(container: &Value) -> Option<String> {
    if let Some(continuations) = container.get("continuations").and_then(Value::as_array) {
        for entry in continuations {
            if let Some(token) = continuation_token_from_entry(entry) {
                return Some(token);
            }
        }
    }
    if let Some(contents) = container.get("contents").and_then(Value::as_array) {
        for entry in contents {
            if let Some(token) = continuation_token_from_entry(entry) {
                return Some(token);
            }
        }
    }
    continuation_token_from_entry(container)
}

fn continuation_token_from_entry(entry: &Value) -> Option<String> {
    for key in ["nextContinuationData", "reloadContinuationData"] {
        if let Some(token) = entry
            .pointer(&format!("/{key}/continuation"))
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
        {
            return Some(token.to_string());
        }
    }
    if let Some(token) = entry
        .get("continuation")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
    {
        return Some(token.to_string());
    }
    find_continuation_command(entry)
}

fn find_continuation_command(value: &Value) -> Option<String> {
    if let Some(object) = value.as_object() {
        if let Some(command) = object.get("continuationCommand") {
            if let Some(token) = command.get("token").and_then(Value::as_str) {
                if !token.is_empty() {
                    return Some(token.to_string());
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

pub(crate) fn find_key_recursive<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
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

pub(crate) fn extract_visitor_data(response: &Value) -> Option<&str> {
    response
        .pointer("/responseContext/visitorData")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

pub(crate) fn text_from_value(value: &Value) -> Option<String> {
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
    }
    None
}

pub(crate) fn parse_duration_text(text: &str) -> Option<u64> {
    let text = text.trim();
    if !text.contains(':') {
        return None;
    }
    let mut total = 0u64;
    for part in text.split(':') {
        let part = part.trim().parse::<u64>().ok()?;
        total = total.checked_mul(60)?.checked_add(part)?;
    }
    Some(total)
}

pub(crate) fn parse_year_text(text: &str) -> Option<u32> {
    let text = text.trim();
    if text.len() == 4 && text.chars().all(|c| c.is_ascii_digit()) {
        let year = text.parse::<u32>().ok()?;
        if (1900..=2100).contains(&year) {
            return Some(year);
        }
    }
    None
}

fn is_metric_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("no views")
        || lower.starts_with("no subscribers")
        || lower.starts_with("no listeners")
    {
        return true;
    }
    let starts_with_digit = lower.chars().next().is_some_and(|c| c.is_ascii_digit());
    starts_with_digit
        && (lower.contains(" view")
            || lower.contains(" subscriber")
            || lower.contains(" listener")
            || lower.contains(" monthly")
            || lower.contains(" play")
            || lower.contains(" song"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixed_search_response() -> Value {
        json!({
            "responseContext": {"visitorData": "visitor-1"},
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [
                                        {
                                            "musicCardShelfRenderer": {
                                                "title": {
                                                    "runs": [{
                                                        "text": "Wonderwall",
                                                        "navigationEndpoint": {
                                                            "browseEndpoint": {"browseId": "MPREb_top"}
                                                        }
                                                    }]
                                                },
                                                "subtitle": {
                                                    "runs": [
                                                        {"text": "Album"},
                                                        {"text": " • "},
                                                        {"text": "Oasis", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCmMUZbaYdNH0bEd1PAlAqsA"}}},
                                                        {"text": " • "},
                                                        {"text": "1995"}
                                                    ]
                                                },
                                                "thumbnail": {
                                                    "musicThumbnailRenderer": {
                                                        "thumbnail": {
                                                            "thumbnails": [
                                                                {"url": "https://i.ytimg.com/top-small.jpg", "width": 60, "height": 60},
                                                                {"url": "https://i.ytimg.com/top-big.jpg", "width": 400, "height": 400}
                                                            ]
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                        {
                                            "musicShelfRenderer": {
                                                "title": {"runs": [{"text": "Songs"}]},
                                                "contents": [
                                                    {
                                                        "musicResponsiveListItemRenderer": {
                                                            "playlistItemData": {"videoId": "ZrOKjDZOtkA"},
                                                            "flexColumns": [
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": {"runs": [{"text": "Wonderwall"}]}
                                                                    }
                                                                },
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": {
                                                                            "runs": [
                                                                                {"text": "Oasis", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCmMUZbaYdNH0bEd1PAlAqsA"}}},
                                                                                {"text": " • "},
                                                                                {"text": "(What's The Story) Morning Glory?", "navigationEndpoint": {"browseEndpoint": {"browseId": "MPREb_9nqEki4ZDpp"}}},
                                                                                {"text": " • "},
                                                                                {"text": "4:19"}
                                                                            ]
                                                                        }
                                                                    }
                                                                }
                                                            ],
                                                            "overlay": {
                                                                "musicItemThumbnailOverlayRenderer": {
                                                                    "content": {
                                                                        "musicPlayButtonRenderer": {
                                                                            "playNavigationEndpoint": {
                                                                                "watchEndpoint": {
                                                                                    "videoId": "ZrOKjDZOtkA",
                                                                                    "watchEndpointMusicSupportedConfigs": {
                                                                                        "watchEndpointMusicConfig": {
                                                                                            "musicVideoType": "MUSIC_VIDEO_TYPE_ATV"
                                                                                        }
                                                                                    }
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                            },
                                                            "thumbnail": {
                                                                "musicThumbnailRenderer": {
                                                                    "thumbnail": {
                                                                        "thumbnails": [
                                                                            {"url": "https://i.ytimg.com/song.jpg", "width": 226, "height": 226}
                                                                        ]
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    },
                                                    {
                                                        "continuationItemRenderer": {
                                                            "continuationEndpoint": {
                                                                "continuationCommand": {"token": "song-token"}
                                                            }
                                                        }
                                                    }
                                                ],
                                                "continuations": [{
                                                    "nextContinuationData": {"continuation": "shelf-token"}
                                                }]
                                            }
                                        },
                                        {
                                            "musicShelfRenderer": {
                                                "title": {"runs": [{"text": "Albums"}]},
                                                "contents": [
                                                    {
                                                        "musicResponsiveListItemRenderer": {
                                                            "flexColumns": [
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": {"runs": [{"text": "(What's The Story) Morning Glory?"}]}
                                                                    }
                                                                },
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": {
                                                                            "runs": [
                                                                                {"text": "Oasis", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCmMUZbaYdNH0bEd1PAlAqsA"}}},
                                                                                {"text": " • "},
                                                                                {"text": "Album"},
                                                                                {"text": " • "},
                                                                                {"text": "1995"}
                                                                            ]
                                                                        }
                                                                    }
                                                                }
                                                            ],
                                                            "navigationEndpoint": {
                                                                "browseEndpoint": {"browseId": "MPREb_IInSY5QXXrW"}
                                                            }
                                                        }
                                                    }
                                                ],
                                                "continuations": [{
                                                    "nextContinuationData": {"continuation": "albums-token"}
                                                }]
                                            }
                                        },
                                        {
                                            "musicShelfRenderer": {
                                                "title": {"runs": [{"text": "Artists"}]},
                                                "contents": [
                                                    {
                                                        "musicResponsiveListItemRenderer": {
                                                            "flexColumns": [
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": {"runs": [{"text": "Oasis"}]}
                                                                    }
                                                                },
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": {
                                                                            "runs": [
                                                                                {"text": "Artist"},
                                                                                {"text": " • "},
                                                                                {"text": "1.2M subscribers"}
                                                                            ]
                                                                        }
                                                                    }
                                                                }
                                                            ],
                                                            "navigationEndpoint": {
                                                                "browseEndpoint": {"browseId": "UCmMUZbaYdNH0bEd1PAlAqsA"}
                                                            }
                                                        }
                                                    }
                                                ]
                                            }
                                        },
                                        {
                                            "musicShelfRenderer": {
                                                "title": {"runs": [{"text": "Videos"}]},
                                                "contents": [
                                                    {
                                                        "musicResponsiveListItemRenderer": {
                                                            "playlistItemData": {"videoId": "bx1Bh8ZvH84"},
                                                            "flexColumns": [
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": {"runs": [{"text": "Wonderwall (Official Video)"}]}
                                                                    }
                                                                },
                                                                {
                                                                    "musicResponsiveListItemFlexColumnRenderer": {
                                                                        "text": {
                                                                            "runs": [
                                                                                {"text": "Oasis", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCmMUZbaYdNH0bEd1PAlAqsA"}}},
                                                                                {"text": " • "},
                                                                                {"text": "386M views"},
                                                                                {"text": " • "},
                                                                                {"text": "4:38"}
                                                                            ]
                                                                        }
                                                                    }
                                                                }
                                                            ]
                                                        }
                                                    }
                                                ]
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }]
                }
            }
        })
    }

    #[test]
    fn parses_mixed_search_response_and_classifies_items() {
        let response = mixed_search_response();
        let mut skipped = 0;
        let page = parse_search_page(&response, &mut skipped, None);
        assert_eq!(skipped, 0);
        assert_eq!(page.items.len(), 5);
        assert_eq!(
            page.continuations,
            vec![
                SearchContinuation {
                    token: "shelf-token".to_string(),
                    kind: Some(SearchKind::Song),
                },
                SearchContinuation {
                    token: "albums-token".to_string(),
                    kind: Some(SearchKind::Album),
                },
            ]
        );

        let top = &page.items[0];
        assert_eq!(top.kind, SearchKind::Album);
        assert_eq!(top.title, "Wonderwall");
        assert_eq!(top.browse_id.as_deref(), Some("MPREb_top"));
        assert_eq!(top.artists, vec!["Oasis"]);
        assert_eq!(top.year, Some(1995));
        assert_eq!(
            top.thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/top-big.jpg")
        );

        let song = &page.items[1];
        assert_eq!(song.kind, SearchKind::Song);
        assert_eq!(song.video_id.as_deref(), Some("ZrOKjDZOtkA"));
        assert_eq!(
            song.album.as_deref(),
            Some("(What's The Story) Morning Glory?")
        );
        assert_eq!(song.artists, vec!["Oasis"]);
        assert_eq!(song.duration_seconds, Some(259));
        assert_eq!(
            song.watch_url().as_deref(),
            Some("https://www.youtube.com/watch?v=ZrOKjDZOtkA")
        );
        assert_eq!(
            song.thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/song.jpg")
        );

        let album = &page.items[2];
        assert_eq!(album.kind, SearchKind::Album);
        assert_eq!(album.browse_id.as_deref(), Some("MPREb_IInSY5QXXrW"));
        assert_eq!(album.artists, vec!["Oasis"]);
        assert_eq!(album.year, Some(1995));
        assert!(album.video_id.is_none());
        assert_eq!(
            album.browse_url().as_deref(),
            Some("https://music.youtube.com/browse/MPREb_IInSY5QXXrW")
        );

        let artist = &page.items[3];
        assert_eq!(artist.kind, SearchKind::Artist);
        assert_eq!(artist.title, "Oasis");
        assert_eq!(
            artist.browse_id.as_deref(),
            Some("UCmMUZbaYdNH0bEd1PAlAqsA")
        );

        let video = &page.items[4];
        assert_eq!(video.kind, SearchKind::Video);
        assert_eq!(video.video_id.as_deref(), Some("bx1Bh8ZvH84"));
        assert_eq!(video.duration_seconds, Some(278));
        assert_eq!(video.artists, vec!["Oasis"]);
    }

    #[test]
    fn filters_results_client_side() {
        let response = mixed_search_response();
        let mut skipped = 0;
        let page = parse_search_page(&response, &mut skipped, None);
        let results = SearchResults {
            query: "wonderwall".to_string(),
            items: page.items,
            continuations: page.continuations,
            skipped_items: skipped,
            client: "web_remix".to_string(),
        };
        assert_eq!(results.songs().count(), 1);
        assert_eq!(results.albums().count(), 2);
        assert_eq!(results.artists().count(), 1);
        assert_eq!(results.videos().count(), 1);
        assert_eq!(results.playlists().count(), 0);
        assert_eq!(results.filter(SearchKind::Album).count(), 2);
    }

    #[test]
    fn parses_two_row_items_and_continuation_pages() {
        let two_row = json!({
            "musicShelfRenderer": {
                "title": {"runs": [{"text": "Albums"}]},
                "contents": [{
                    "musicTwoRowItemRenderer": {
                        "title": {"runs": [{"text": "Definitely Maybe"}]},
                        "subtitle": {
                            "runs": [
                                {"text": "Oasis", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCmMUZbaYdNH0bEd1PAlAqsA"}}},
                                {"text": " • "},
                                {"text": "Album"},
                                {"text": " • "},
                                {"text": "1994"}
                            ]
                        },
                        "navigationEndpoint": {"browseEndpoint": {"browseId": "MPREb_album"}},
                        "thumbnailRenderer": {
                            "musicThumbnailRenderer": {
                                "thumbnail": {"thumbnails": [
                                    {"url": "https://i.ytimg.com/album.jpg", "width": 120, "height": 120}
                                ]}
                            }
                        }
                    }
                }]
            }
        });
        let mut items = Vec::new();
        let mut continuations = Vec::new();
        let mut scheduled = HashSet::new();
        let mut skipped = 0;
        parse_section(
            &two_row,
            None,
            &mut items,
            &mut continuations,
            &mut scheduled,
            &mut skipped,
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, SearchKind::Album);
        assert_eq!(items[0].title, "Definitely Maybe");
        assert_eq!(items[0].artists, vec!["Oasis"]);
        assert_eq!(items[0].year, Some(1994));
        assert_eq!(items[0].browse_id.as_deref(), Some("MPREb_album"));

        let continuation_response = json!({
            "responseContext": {"visitorData": "visitor-2"},
            "continuationContents": {
                "musicShelfContinuation": {
                    "contents": [{
                        "musicResponsiveListItemRenderer": {
                            "playlistItemData": {"videoId": "ccccccccccc"},
                            "flexColumns": [
                                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Champagne Supernova"}]}}},
                                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                                    {"text": "Oasis", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCmMUZbaYdNH0bEd1PAlAqsA"}}},
                                    {"text": " • "},
                                    {"text": "7:27"}
                                ]}}}
                            ]
                        }
                    }],
                    "continuations": [{
                        "nextContinuationData": {"continuation": "token-2"}
                    }]
                }
            }
        });
        let mut skipped_cont = 0;
        let page = parse_search_page(
            &continuation_response,
            &mut skipped_cont,
            Some(SearchKind::Song),
        );
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].kind, SearchKind::Song);
        assert_eq!(page.items[0].video_id.as_deref(), Some("ccccccccccc"));
        assert_eq!(page.items[0].duration_seconds, Some(447));
        assert_eq!(
            page.continuations,
            vec![SearchContinuation {
                token: "token-2".to_string(),
                kind: Some(SearchKind::Song),
            }]
        );
        assert_eq!(
            extract_visitor_data(&continuation_response),
            Some("visitor-2")
        );
    }

    #[test]
    fn parses_filtered_search_response_with_fallback_kind() {
        let response = json!({
            "contents": {
                "sectionListRenderer": {
                    "contents": [{
                        "musicShelfRenderer": {
                            "contents": [{
                                "musicResponsiveListItemRenderer": {
                                    "flexColumns": [
                                        {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "The Wall"}]}}},
                                        {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                                            {"text": "Pink Floyd", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCY2qt3dw2TQJxvBrDiYGHdQ"}}},
                                            {"text": " • "},
                                            {"text": "Album"},
                                            {"text": " • "},
                                            {"text": "1979"}
                                        ]}}}
                                    ],
                                    "navigationEndpoint": {
                                        "browseEndpoint": {"browseId": "MPREb_wall"}
                                    }
                                }
                            }],
                            "continuations": [{
                                "nextContinuationData": {"continuation": "albums-next"}
                            }]
                        }
                    }]
                }
            }
        });
        let mut skipped = 0;
        let page = parse_search_page(&response, &mut skipped, Some(SearchKind::Album));
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].kind, SearchKind::Album);
        assert_eq!(page.items[0].title, "The Wall");
        assert_eq!(page.items[0].browse_id.as_deref(), Some("MPREb_wall"));
        assert_eq!(page.items[0].artists, vec!["Pink Floyd"]);
        assert_eq!(page.items[0].year, Some(1979));
        assert_eq!(
            page.continuations,
            vec![SearchContinuation {
                token: "albums-next".to_string(),
                kind: Some(SearchKind::Album),
            }]
        );
        assert!(search_filter_params(SearchKind::Album).is_some());
        assert!(search_filter_params(SearchKind::Artist).is_some());
        assert!(search_filter_params(SearchKind::Other).is_none());
    }

    #[test]
    fn parses_top_result_artist_and_song() {
        let artist_card = json!({
            "title": {"runs": [{"text": "Oasis"}]},
            "subtitle": {"runs": [
                {"text": "Artist"},
                {"text": " • "},
                {"text": "1.2M subscribers"}
            ]},
            "titleNavigationEndpoint": {
                "browseEndpoint": {"browseId": "UCmMUZbaYdNH0bEd1PAlAqsA"}
            }
        });
        let item = parse_card_shelf(&artist_card).unwrap();
        assert_eq!(item.kind, SearchKind::Artist);
        assert_eq!(item.title, "Oasis");
        assert_eq!(item.browse_id.as_deref(), Some("UCmMUZbaYdNH0bEd1PAlAqsA"));

        let song_card = json!({
            "title": {"runs": [{"text": "Wonderwall"}]},
            "subtitle": {"runs": [
                {"text": "Song"},
                {"text": " • "},
                {"text": "Oasis", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCmMUZbaYdNH0bEd1PAlAqsA"}}},
                {"text": " • "},
                {"text": "4:19"}
            ]},
            "onTap": {
                "watchEndpoint": {
                    "videoId": "ZrOKjDZOtkA",
                    "watchEndpointMusicSupportedConfigs": {
                        "watchEndpointMusicConfig": {"musicVideoType": "MUSIC_VIDEO_TYPE_ATV"}
                    }
                }
            }
        });
        let item = parse_card_shelf(&song_card).unwrap();
        assert_eq!(item.kind, SearchKind::Song);
        assert_eq!(item.video_id.as_deref(), Some("ZrOKjDZOtkA"));
        assert_eq!(item.artists, vec!["Oasis"]);
        assert_eq!(item.duration_seconds, Some(259));
    }

    #[test]
    fn parses_metadata_text_shapes() {
        assert_eq!(parse_duration_text("3:55"), Some(235));
        assert_eq!(parse_duration_text("1:02:03"), Some(3723));
        assert_eq!(parse_duration_text("1995"), None);
        assert_eq!(parse_year_text("1995"), Some(1995));
        assert_eq!(parse_year_text("3:55"), None);
        assert!(is_metric_text("386M views"));
        assert!(is_metric_text("1.2M subscribers"));
        assert!(is_metric_text("174 songs"));
        assert!(is_metric_text("No views"));
        assert!(!is_metric_text("50 Cent"));
        assert!(!is_metric_text("The View"));
        assert_eq!(kind_from_category("Episodes"), Some(SearchKind::Other));
        assert_eq!(label_kind("EP"), Some(SearchKind::Album));
        assert_eq!(label_kind("Playlist"), Some(SearchKind::Playlist));
        assert_eq!(
            kind_from_category("Community playlists"),
            Some(SearchKind::Playlist)
        );
        assert_eq!(kind_from_category("Songs"), Some(SearchKind::Song));
    }
}
