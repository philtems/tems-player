use crate::error::{Error, Result};
use url::Url;

const PLAYLIST_PREFIXES: &[&str] = &[
    "PL", "LL", "EC", "UU", "FL", "RD", "UL", "TL", "PU", "OLAK5uy_",
];

/// Returns true if `id` looks like a YouTube playlist id.
pub fn is_valid_playlist_id(id: &str) -> bool {
    if matches!(id, "RDMM" | "WL" | "LL" | "LM") {
        return true;
    }
    PLAYLIST_PREFIXES.iter().any(|prefix| {
        id.strip_prefix(prefix).is_some_and(|rest| {
            rest.len() >= 10
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    })
}

fn normalize_playlist_id(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if is_valid_playlist_id(raw) {
        return Some(raw.to_string());
    }
    // InnerTube browse ids prefix playlist ids with "VL"; accept that form too.
    if let Some(rest) = raw.strip_prefix("VL") {
        if is_valid_playlist_id(rest) {
            return Some(rest.to_string());
        }
    }
    None
}

/// Extracts a YouTube playlist id from a URL or accepts a raw playlist id.
///
/// Supported URL forms include `/playlist?list=...`, `/watch?v=...&list=...`,
/// `youtu.be/...?list=...` and `/browse/VL...`.
pub fn parse_playlist_id(input: &str) -> Result<String> {
    let input = input.trim();
    if input.is_empty() {
        return Err(Error::PlaylistIdNotFound(input.to_string()));
    }

    if let Some(id) = normalize_playlist_id(input) {
        return Ok(id);
    }

    let normalized = if input.starts_with("http://") || input.starts_with("https://") {
        input.to_string()
    } else if input.contains("youtube.com") || input.contains("youtu.be") {
        format!("https://{input}")
    } else {
        return Err(Error::PlaylistIdNotFound(input.to_string()));
    };

    let url = Url::parse(&normalized).map_err(|_| Error::InvalidUrl(input.to_string()))?;
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let is_short_host = host == "youtu.be" || host == "www.youtu.be";
    let is_youtube_host = matches!(
        host.as_str(),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com"
    ) || host.ends_with(".youtube.com")
        || host == "youtube-nocookie.com"
        || host.ends_with(".youtube-nocookie.com");

    if !is_short_host && !is_youtube_host {
        return Err(Error::PlaylistIdNotFound(input.to_string()));
    }

    if let Some((_, value)) = url.query_pairs().find(|(key, _)| key == "list") {
        if let Some(id) = normalize_playlist_id(&value) {
            return Ok(id);
        }
    }

    if let Some(playlist) = url
        .path_segments()
        .into_iter()
        .flatten()
        .find(|segment| normalize_playlist_id(segment).is_some())
    {
        if let Some(id) = normalize_playlist_id(playlist) {
            return Ok(id);
        }
    }

    Err(Error::PlaylistIdNotFound(input.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_common_playlist_inputs() {
        let cases = [
            "PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
            "VLPLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
            "https://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
            "https://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI&si=abc",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
            "https://youtu.be/dQw4w9WgXcQ?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
            "https://music.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
            "https://www.youtube.com/browse/VLPLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
            "youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
            "UUuAXFkgsw1L7xaCfnd5JJOw",
            "RDdQw4w9WgXcQ",
            "RDMM",
            "WL",
        ];
        for case in cases {
            assert!(parse_playlist_id(case).is_ok(), "case: {case}");
        }
        assert_eq!(
            parse_playlist_id(
                "https://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"
            )
            .unwrap(),
            "PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"
        );
    }

    #[test]
    fn rejects_video_urls_and_invalid_ids() {
        for case in [
            "",
            "dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/playlist?list=short",
            "https://example.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
            "not a playlist",
        ] {
            assert!(parse_playlist_id(case).is_err(), "case: {case}");
        }
    }
}
