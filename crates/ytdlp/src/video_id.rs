use crate::error::{Error, Result};
use url::Url;

/// Returns true if `id` looks like a YouTube video id (11 chars, ASCII
/// alphanumeric plus `-` and `_`).
pub fn is_valid_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Extracts a YouTube video id from a URL or accepts a raw 11-character id.
///
/// Supported URL forms include `watch?v=...`, `youtu.be/...`, `/shorts/...`,
/// `/embed/...`, `/live/...` and `/v/...`.
pub fn parse_video_id(input: &str) -> Result<String> {
    let input = input.trim();
    if input.is_empty() {
        return Err(Error::VideoIdNotFound(input.to_string()));
    }

    if is_valid_video_id(input) {
        return Ok(input.to_string());
    }

    let normalized = if input.starts_with("http://") || input.starts_with("https://") {
        input.to_string()
    } else if input.contains("youtube.com") || input.contains("youtu.be") {
        format!("https://{input}")
    } else {
        return Err(Error::VideoIdNotFound(input.to_string()));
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
        return Err(Error::VideoIdNotFound(input.to_string()));
    }

    let candidate = if is_short_host {
        url.path_segments()
            .and_then(|mut segments| segments.next())
            .map(str::to_string)
    } else if url.path() == "/watch" {
        url.query_pairs()
            .find(|(key, _)| key == "v")
            .map(|(_, value)| value.into_owned())
    } else {
        let mut segments = url.path_segments().into_iter().flatten();
        match (segments.next(), segments.next()) {
            (Some("shorts" | "embed" | "live" | "v" | "e"), Some(id)) => Some(id.to_string()),
            _ => None,
        }
    };

    match candidate {
        Some(id) if is_valid_video_id(&id) => Ok(id),
        _ => Err(Error::VideoIdNotFound(input.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_common_url_forms() {
        let cases = [
            "dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=10s",
            "https://youtube.com/watch?v=dQw4w9WgXcQ",
            "https://m.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://youtu.be/dQw4w9WgXcQ?si=abc",
            "youtu.be/dQw4w9WgXcQ",
            "https://www.youtube.com/shorts/dQw4w9WgXcQ",
            "https://www.youtube.com/embed/dQw4w9WgXcQ",
            "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ",
            "https://www.youtube.com/live/dQw4w9WgXcQ",
        ];
        for case in cases {
            assert_eq!(parse_video_id(case).unwrap(), "dQw4w9WgXcQ", "case: {case}");
        }
    }

    #[test]
    fn rejects_invalid_inputs() {
        for case in [
            "",
            "https://example.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/channel/UCuAXFkgsw1L7xaCfnd5JJOw",
            "not a video",
        ] {
            assert!(parse_video_id(case).is_err(), "case: {case}");
        }
    }
}
