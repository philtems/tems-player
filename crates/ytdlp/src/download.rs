use crate::error::{Error, Result};
use crate::model::Format;
use futures_util::StreamExt;
use reqwest::header::RANGE;
use reqwest::{Response, StatusCode};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

/// Number of extra attempts when YouTube's media servers transiently reject a
/// freshly extracted stream URL.
const DOWNLOAD_RETRIES: usize = 4;
const DOWNLOAD_RETRY_BASE_DELAY: Duration = Duration::from_millis(200);

fn is_transient_download_status(status: StatusCode) -> bool {
    status == StatusCode::FORBIDDEN
        || status == StatusCode::REQUEST_TIMEOUT
        || status == StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
}

/// Sends the media download request, retrying briefly on transient failures.
///
/// YouTube's `googlevideo` edge servers can answer HTTP 403 for a short moment
/// right after a stream URL is issued (most noticeably when the player cache
/// makes extraction much faster than the first request).  The very same URL
/// starts working again a few hundred milliseconds later, so retrying with a
/// short backoff avoids failing a track that would otherwise play fine.
async fn send_download_request(http: &reqwest::Client, format: &Format) -> Result<Response> {
    let mut last_status = None;
    for attempt in 0..=DOWNLOAD_RETRIES {
        let response = match http
            .get(&format.url)
            .header(RANGE, "bytes=0-")
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                if let Some(status) = last_status {
                    return Err(Error::DownloadStatus {
                        status,
                        url: format.url.clone(),
                    });
                }
                return Err(error.into());
            }
        };
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        if !is_transient_download_status(status) || attempt == DOWNLOAD_RETRIES {
            return Err(Error::DownloadStatus {
                status: status.as_u16(),
                url: format.url.clone(),
            });
        }
        last_status = Some(status.as_u16());
        let delay = DOWNLOAD_RETRY_BASE_DELAY * (1u32 << attempt);
        tokio::time::sleep(delay).await;
    }
    Err(Error::DownloadStatus {
        status: last_status.unwrap_or(403),
        url: format.url.clone(),
    })
}

/// Progress snapshot passed to the download callback.
#[derive(Debug, Clone, Copy)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub elapsed: Duration,
}

impl DownloadProgress {
    /// Completion ratio in `[0.0, 1.0]`, when the total size is known.
    pub fn fraction(&self) -> Option<f64> {
        self.total_bytes
            .filter(|total| *total > 0)
            .map(|total| (self.downloaded_bytes as f64 / total as f64).clamp(0.0, 1.0))
    }

    /// Average download speed since the beginning, in bytes per second.
    pub fn bytes_per_second(&self) -> Option<f64> {
        let seconds = self.elapsed.as_secs_f64();
        if seconds > 0.0 {
            Some(self.downloaded_bytes as f64 / seconds)
        } else {
            None
        }
    }
}

/// Information returned once a stream has been fully downloaded.
#[derive(Debug, Clone, Copy)]
pub struct DownloadSummary {
    pub bytes_written: u64,
    pub elapsed: Duration,
}

pub(crate) async fn download_format<F>(
    http: &reqwest::Client,
    format: &Format,
    path: impl AsRef<Path>,
    mut on_progress: F,
) -> Result<DownloadSummary>
where
    F: FnMut(DownloadProgress),
{
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent).await?;
        }
    }

    // Without an explicit Range request YouTube throttles adaptive streams to
    // a few tens of KiB/s.  `bytes=0-` makes the edge server stream at full
    // speed while still returning the whole file.
    let response = send_download_request(http, format).await?;

    let total_bytes = response.content_length().or(format.content_length);
    let start = Instant::now();
    let mut downloaded_bytes = 0u64;
    let mut file = tokio::fs::File::create(path).await?;
    let mut stream = response.bytes_stream();

    on_progress(DownloadProgress {
        downloaded_bytes: 0,
        total_bytes,
        elapsed: Duration::ZERO,
    });

    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        file.write_all(&chunk).await?;
        downloaded_bytes += chunk.len() as u64;
        on_progress(DownloadProgress {
            downloaded_bytes,
            total_bytes,
            elapsed: start.elapsed(),
        });
    }

    file.flush().await?;
    let elapsed = start.elapsed();

    Ok(DownloadSummary {
        bytes_written: downloaded_bytes,
        elapsed,
    })
}

/// Downloads a single format into memory without writing to disk.
pub(crate) async fn download_format_bytes(
    http: &reqwest::Client,
    format: &Format,
) -> Result<Vec<u8>> {
    // See `download_format`: Range avoids YouTube's low-bandwidth throttling
    // of adaptive audio/video streams.
    let response = send_download_request(http, format).await?;

    let capacity = response
        .content_length()
        .or(format.content_length)
        .map(|length| length as usize)
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity.min(64 * 1024 * 1024));
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        bytes.extend_from_slice(&chunk?);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn test_format(url: String) -> Format {
        Format {
            itag: 18,
            url,
            mime_type: "video/mp4".to_string(),
            container: "mp4".to_string(),
            ext: "mp4".to_string(),
            codecs: None,
            video_codec: Some("avc1".to_string()),
            audio_codec: Some("mp4a".to_string()),
            width: None,
            height: None,
            fps: None,
            quality: None,
            quality_label: None,
            bitrate: None,
            average_bitrate: None,
            content_length: Some(5),
            audio_quality: None,
            audio_channels: None,
            audio_sample_rate: None,
            approx_duration_ms: None,
            is_drc: false,
            audio_language: None,
            audio_track_name: None,
            client: "test".to_string(),
        }
    }

    #[tokio::test]
    async fn downloads_stream_and_reports_progress() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![0u8; 1024];
            let read = socket.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..read]);
            assert!(
                request.to_ascii_lowercase().contains("range: bytes=0-"),
                "missing Range header: {request}"
            );
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
                )
                .await
                .unwrap();
        });

        let path = std::env::temp_dir().join(format!(
            "ytdl-download-test-{}-{}.bin",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let http = reqwest::Client::new();
        let format = test_format(format!("http://{address}/video"));
        let mut progress = Vec::new();
        let summary = download_format(&http, &format, &path, |snapshot| {
            progress.push((snapshot.downloaded_bytes, snapshot.total_bytes));
        })
        .await
        .unwrap();
        server.await.unwrap();

        assert_eq!(summary.bytes_written, 5);
        assert_eq!(tokio::fs::read(&path).await.unwrap(), b"hello");
        assert_eq!(progress.first(), Some(&(0, Some(5))));
        assert_eq!(progress.last(), Some(&(5, Some(5))));
        let _ = tokio::fs::remove_file(&path).await;
    }

    #[tokio::test]
    async fn reports_http_error_status() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![0u8; 1024];
            let _ = socket.read(&mut request).await.unwrap();
            socket
                .write_all(
                    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
        });

        let path = std::env::temp_dir().join(format!(
            "ytdl-download-test-{}-{}.bin",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let http = reqwest::Client::new();
        let format = test_format(format!("http://{address}/video"));
        let error = download_format(&http, &format, &path, |_| {})
            .await
            .unwrap_err();
        server.await.unwrap();
        match error {
            Error::DownloadStatus { status, .. } => assert_eq!(status, 403),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[tokio::test]
    async fn retries_transient_forbidden_responses() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for attempt in 0..3 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = vec![0u8; 1024];
                let _ = socket.read(&mut request).await.unwrap();
                let response = if attempt < 2 {
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello"
                };
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });

        let http = reqwest::Client::new();
        let format = test_format(format!("http://{address}/video"));
        let bytes = download_format_bytes(&http, &format).await.unwrap();
        server.await.unwrap();
        assert_eq!(bytes, b"hello");
    }
}
