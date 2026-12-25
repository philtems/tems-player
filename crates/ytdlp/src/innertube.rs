use crate::auth::Auth;
use crate::error::Result;
use crate::model::{parse_player_data, VideoInfo};
use reqwest::header::{ACCEPT, CONTENT_TYPE, ORIGIN, USER_AGENT};
use reqwest::{Client as HttpClient, RequestBuilder};
use serde_json::{json, Map, Value};
use std::collections::HashSet;

const PLAYER_URL: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";
const BROWSE_URL: &str = "https://www.youtube.com/youtubei/v1/browse?prettyPrint=false";
const MUSIC_SEARCH_URL: &str = "https://music.youtube.com/youtubei/v1/search?prettyPrint=false";
const MUSIC_BROWSE_URL: &str = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false";
const YOUTUBE_ORIGIN: &str = "https://www.youtube.com";
const MUSIC_ORIGIN: &str = "https://music.youtube.com";

/// Configuration of an InnerTube client used to call the YouTube API.
#[derive(Debug, Clone, Copy)]
pub struct ClientProfile {
    /// Short name used in logs and stored on formats.
    pub key: &'static str,
    /// `X-YouTube-Client-Name` header value.
    pub client_id: &'static str,
    pub client_name: &'static str,
    pub client_version: &'static str,
    pub user_agent: &'static str,
    pub device_make: Option<&'static str>,
    pub device_model: Option<&'static str>,
    pub os_name: Option<&'static str>,
    pub os_version: Option<&'static str>,
}

/// Unauthenticated clients that currently return direct media URLs for
/// public videos without requiring a PO Token or a JS player challenge.
///
/// These clients do not support cookies: sending a logged-in session to them
/// makes the InnerTube `player` endpoint return `400 Bad Request`. Use
/// [`AUTHENTICATED_PROFILES`] when [`Auth`] contains session cookies.
pub const PROFILES: &[ClientProfile] = &[
    ClientProfile {
        key: "visionos",
        client_id: "101",
        client_name: "VISIONOS",
        client_version: "1.02",
        user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
        device_make: Some("Apple"),
        device_model: Some("RealityDevice17,1"),
        os_name: Some("visionOS"),
        os_version: Some("26.5.23O471"),
    },
    ClientProfile {
        key: "ios_producer",
        client_id: "92",
        client_name: "IOS_PRODUCER",
        client_version: "0.147.945",
        user_agent: "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
        device_make: Some("Apple"),
        device_model: Some("iPhone16,2"),
        os_name: Some("iPhone"),
        os_version: Some("18.3.2.22D82"),
    },
];

/// Clients that support cookie / `SAPISIDHASH` authentication.
///
/// Used instead of [`PROFILES`] when the client is authenticated. Mirrors the
/// first authenticated default client of `yt-dlp` (`tv_downgraded`).
///
/// The `web` client is intentionally not used: its HTTPS media URLs now require
/// a GVS PO Token (`pot` query parameter). Without one, downloads fail with
/// HTTP 403 even when the signature and `n` challenges were solved. Letting
/// `web` succeed here would also prevent the fallback to the anonymous
/// profiles that still return directly downloadable URLs.
pub const AUTHENTICATED_PROFILES: &[ClientProfile] = &[ClientProfile {
    key: "tv_downgraded",
    client_id: "7",
    client_name: "TVHTML5",
    client_version: "5.20260707",
    user_agent: "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/Version",
    device_make: None,
    device_model: None,
    os_name: None,
    os_version: None,
}];

pub(crate) fn profiles_for(auth: &Auth) -> &'static [ClientProfile] {
    if auth.has_sapisid() {
        AUTHENTICATED_PROFILES
    } else {
        PROFILES
    }
}

/// InnerTube client profile for YouTube Music (`WEB_REMIX`).
///
/// It is used for the search endpoint only; media extraction keeps using
/// [`PROFILES`] or [`AUTHENTICATED_PROFILES`].
pub const MUSIC_PROFILE: ClientProfile = ClientProfile {
    key: "web_remix",
    client_id: "67",
    client_name: "WEB_REMIX",
    client_version: "1.20260707.12.00",
    user_agent: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36",
    device_make: None,
    device_model: None,
    os_name: None,
    os_version: None,
};

pub(crate) fn client_object(profile: &ClientProfile) -> Value {
    let mut client = Map::new();
    client.insert(
        "clientName".into(),
        Value::String(profile.client_name.into()),
    );
    client.insert(
        "clientVersion".into(),
        Value::String(profile.client_version.into()),
    );
    client.insert("hl".into(), Value::String("en".into()));
    if let Some(value) = profile.device_make {
        client.insert("deviceMake".into(), Value::String(value.into()));
    }
    if let Some(value) = profile.device_model {
        client.insert("deviceModel".into(), Value::String(value.into()));
    }
    if let Some(value) = profile.os_name {
        client.insert("osName".into(), Value::String(value.into()));
    }
    if let Some(value) = profile.os_version {
        client.insert("osVersion".into(), Value::String(value.into()));
    }
    Value::Object(client)
}

pub(crate) fn apply_api_headers(
    builder: RequestBuilder,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    visitor_data: Option<&str>,
    auth: &Auth,
    origin: &str,
) -> RequestBuilder {
    let mut builder = builder
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json")
        .header(
            USER_AGENT,
            user_agent_override.unwrap_or(profile.user_agent),
        )
        .header(ORIGIN, origin)
        .header("X-YouTube-Client-Name", profile.client_id)
        .header("X-YouTube-Client-Version", profile.client_version);
    if let Some(visitor_data) = visitor_data {
        builder = builder.header("X-Goog-Visitor-Id", visitor_data);
    }
    auth.apply(builder, origin)
}

pub(crate) async fn browse_json(
    http: &HttpClient,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    visitor_data: Option<&str>,
    auth: &Auth,
    body: &Value,
) -> Result<Value> {
    let response = apply_api_headers(
        http.post(BROWSE_URL),
        profile,
        user_agent_override,
        visitor_data,
        auth,
        YOUTUBE_ORIGIN,
    )
    .json(body)
    .send()
    .await?
    .error_for_status()?;
    let bytes = response.bytes().await?;
    Ok(serde_json::from_slice(&bytes)?)
}

async fn music_api_json(
    http: &HttpClient,
    url: &str,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    visitor_data: Option<&str>,
    auth: &Auth,
    body: &Value,
    continuation: Option<&str>,
) -> Result<Value> {
    let mut request = http.post(url);
    if let Some(token) = continuation {
        // Older YouTube Music continuation style passes the token as URL
        // parameters, while newer responses accept it in the JSON body. Send
        // both so either response format works.
        request = request.query(&[("ctoken", token), ("continuation", token)]);
    }
    let response = apply_api_headers(
        request,
        profile,
        user_agent_override,
        visitor_data,
        auth,
        MUSIC_ORIGIN,
    )
    .json(body)
    .send()
    .await?
    .error_for_status()?;
    let bytes = response.bytes().await?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub(crate) async fn music_search_json(
    http: &HttpClient,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    visitor_data: Option<&str>,
    auth: &Auth,
    body: &Value,
    continuation: Option<&str>,
) -> Result<Value> {
    music_api_json(
        http,
        MUSIC_SEARCH_URL,
        profile,
        user_agent_override,
        visitor_data,
        auth,
        body,
        continuation,
    )
    .await
}

pub(crate) async fn music_browse_json(
    http: &HttpClient,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    visitor_data: Option<&str>,
    auth: &Auth,
    body: &Value,
    continuation: Option<&str>,
) -> Result<Value> {
    music_api_json(
        http,
        MUSIC_BROWSE_URL,
        profile,
        user_agent_override,
        visitor_data,
        auth,
        body,
        continuation,
    )
    .await
}

pub(crate) async fn extract_video_info(
    http: &HttpClient,
    video_id: &str,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    auth: &Auth,
) -> Result<VideoInfo> {
    let mut refreshed = false;
    loop {
        // TVHTML5 clients validate `signatureTimestamp` against the player
        // JavaScript in use. A missing or stale value makes YouTube answer
        // `UNPLAYABLE: The page needs to be reloaded.` even when the video is
        // available.
        let signature_context = if needs_signature_timestamp(profile) {
            crate::jsc::signature_timestamp(http, profile, user_agent_override, auth)
                .await
                .ok()
        } else {
            None
        };
        let signature_timestamp = signature_context.as_ref().map(|(sts, _)| *sts);
        let player_url_hint = signature_context.as_ref().map(|(_, url)| url.as_str());

        let mut playback_context = Map::new();
        playback_context.insert(
            "html5Preference".into(),
            Value::String("HTML5_PREF_WANTS".into()),
        );
        if let Some(sts) = signature_timestamp {
            playback_context.insert("signatureTimestamp".into(), json!(sts));
        }

        let body = json!({
            "context": { "client": client_object(profile) },
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
            "playbackContext": {
                "contentPlaybackContext": Value::Object(playback_context)
            }
        });

        let response = apply_api_headers(
            http.post(PLAYER_URL),
            profile,
            user_agent_override,
            None,
            auth,
            YOUTUBE_ORIGIN,
        )
        .json(&body)
        .send()
        .await?
        .error_for_status()?;

        let bytes = response.bytes().await?;
        let parsed = match parse_player_data(&bytes, video_id, profile.key) {
            Ok(parsed) => parsed,
            Err(error) if !refreshed && is_page_reload_error(&error) => {
                // The cached player URL / signatureTimestamp can become stale
                // when YouTube rotates its player. Drop the cache and replay
                // the request once with a freshly fetched player.
                refreshed = true;
                crate::jsc::invalidate_player_cache(profile, user_agent_override);
                continue;
            }
            Err(error) => return Err(error),
        };

        let mut sig_challenges = Vec::new();
        let mut n_challenges = Vec::new();
        let mut seen_sig = HashSet::new();
        let mut seen_n = HashSet::new();
        for candidate in &parsed.candidates {
            if let Some(challenge) = candidate.encrypted_signature() {
                if seen_sig.insert(challenge.to_string()) {
                    sig_challenges.push(challenge.to_string());
                }
            }
            if let Some(challenge) = candidate.n_challenge() {
                if seen_n.insert(challenge.clone()) {
                    n_challenges.push(challenge);
                }
            }
        }

        let solved = if sig_challenges.is_empty() && n_challenges.is_empty() {
            crate::jsc::SolvedChallenges::default()
        } else {
            crate::jsc::solve_challenges(
                http,
                profile,
                user_agent_override,
                auth,
                video_id,
                player_url_hint,
                &sig_challenges,
                &n_challenges,
            )
            .await?
        };
        return parsed.finalize_solved(&solved.sig, &solved.n);
    }
}

fn needs_signature_timestamp(profile: &ClientProfile) -> bool {
    profile.client_name == "TVHTML5" || profile.client_name == "TVHTML5_SIMPLY"
}

fn is_page_reload_error(error: &crate::error::Error) -> bool {
    matches!(
        error,
        crate::error::Error::Unplayable { reason, .. }
            if reason.to_ascii_lowercase().contains("page needs to be reloaded")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_distinct_and_complete() {
        for profiles in [PROFILES, AUTHENTICATED_PROFILES] {
            assert!(!profiles.is_empty());
            let mut keys: Vec<_> = profiles.iter().map(|profile| profile.key).collect();
            keys.sort_unstable();
            keys.dedup();
            assert_eq!(keys.len(), profiles.len());
            for profile in profiles {
                assert!(!profile.client_id.is_empty());
                assert!(!profile.client_version.is_empty());
                assert!(!profile.user_agent.is_empty());
            }
        }
    }

    #[test]
    fn does_not_use_po_token_requiring_web_client_when_authenticated() {
        assert!(AUTHENTICATED_PROFILES
            .iter()
            .all(|profile| profile.key != "web"));
    }

    #[test]
    fn detects_page_reload_errors() {
        let error = crate::error::Error::Unplayable {
            status: "UNPLAYABLE".to_string(),
            reason: "The page needs to be reloaded.".to_string(),
        };
        assert!(is_page_reload_error(&error));
        assert!(!is_page_reload_error(&crate::error::Error::Unplayable {
            status: "UNPLAYABLE".to_string(),
            reason: "Video unavailable".to_string(),
        }));
    }

    #[test]
    fn selects_cookie_capable_profiles_when_authenticated() {
        assert_eq!(
            profiles_for(&Auth::default()).first().unwrap().key,
            PROFILES.first().unwrap().key
        );
        let auth = Auth::from_cookie_header("SAPISID=abc123");
        assert_eq!(
            profiles_for(&auth).first().unwrap().key,
            AUTHENTICATED_PROFILES.first().unwrap().key
        );
    }
}
