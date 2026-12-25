//! Solves YouTube player JavaScript challenges (`sig` and `n`) with the
//! vendored `yt-dlp/ejs` solver, executed by an external JavaScript runtime.
//!
//! Deno is preferred because it runs the untrusted player code without any
//! filesystem, network or environment permissions. Node.js (with its
//! permission model when available) and Bun are supported as fallbacks.

use crate::auth::Auth;
use crate::error::{Error, Result};
use crate::innertube::ClientProfile;
use reqwest::header::USER_AGENT;
use reqwest::Client as HttpClient;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command as StdCommand, Stdio as StdStdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const YOUTUBE_ORIGIN: &str = "https://www.youtube.com";
const PLAYER_CACHE_TTL: Duration = Duration::from_secs(60 * 60);
const SOLVER_TIMEOUT: Duration = Duration::from_secs(90);

const MERIYAH_JS: &str = include_str!("assets/meriyah.cjs");
const ASTRING_JS: &str = include_str!("assets/astring.min.js");
const SOLVER_CORE_JS: &str = include_str!("assets/yt.solver.core.js");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeKind {
    Deno,
    Node,
    Bun,
}

#[derive(Debug, Clone)]
struct JsRuntime {
    kind: RuntimeKind,
    path: PathBuf,
    node_version: Option<(u32, u32)>,
}

static RUNTIME: OnceLock<Option<JsRuntime>> = OnceLock::new();

fn runtime() -> Option<&'static JsRuntime> {
    RUNTIME.get_or_init(detect_runtime).as_ref()
}

fn detect_runtime() -> Option<JsRuntime> {
    let candidates: Vec<String> = match std::env::var("YTDL_JS_RUNTIME") {
        Ok(value) if !value.trim().is_empty() => {
            let value = value.trim().to_string();
            if value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("off") {
                return None;
            }
            vec![value]
        }
        _ => vec!["deno".to_string(), "node".to_string(), "bun".to_string()],
    };

    for candidate in candidates {
        let kind = match candidate.to_ascii_lowercase() {
            value if value.contains("deno") => RuntimeKind::Deno,
            value if value.contains("node") || value == "nodejs" => RuntimeKind::Node,
            value if value.contains("bun") => RuntimeKind::Bun,
            _ => continue,
        };
        let Some(path) = resolve_executable(&candidate) else {
            continue;
        };
        let version = match kind {
            RuntimeKind::Node => node_version(&path),
            _ => None,
        };
        return Some(JsRuntime {
            kind,
            path,
            node_version: version,
        });
    }
    None
}

fn resolve_executable(name: &str) -> Option<PathBuf> {
    let path = PathBuf::from(name);
    if name.contains(std::path::MAIN_SEPARATOR) || path.is_absolute() {
        return executable_works(&path).then_some(path);
    }
    let env_path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&env_path) {
        let candidate = dir.join(name);
        if executable_works(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn executable_works(path: &PathBuf) -> bool {
    StdCommand::new(path)
        .arg("--version")
        .stdin(StdStdio::null())
        .stdout(StdStdio::null())
        .stderr(StdStdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn node_version(path: &PathBuf) -> Option<(u32, u32)> {
    let output = StdCommand::new(path).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut parts = text.trim().trim_start_matches('v').split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

fn solver_prefix() -> &'static str {
    static PREFIX: OnceLock<String> = OnceLock::new();
    PREFIX.get_or_init(|| {
        format!(
            "var lib = {{\n\
             meriyah: (function() {{ var exports = {{}};\n{MERIYAH_JS}\nreturn exports; }})(),\n\
             astring: (function() {{ var exports = {{}};\n{ASTRING_JS}\nreturn exports; }})(),\n\
             }};\n\
             function require(name) {{\n\
               const result = (lib && lib.lib ? lib.lib : lib)[name];\n\
               if (!result) throw new Error('Missing library: ' + name);\n\
               return result;\n\
             }}\n\
             {SOLVER_CORE_JS}\n"
        )
    })
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SolvedChallenges {
    pub sig: HashMap<String, String>,
    pub n: HashMap<String, String>,
}

#[derive(Debug)]
struct CachedPlayer {
    url: String,
    fetched_at: Instant,
    preprocessed: Option<String>,
    signature_timestamp: Option<u64>,
}

static PLAYER_CACHE: OnceLock<Mutex<HashMap<String, CachedPlayer>>> = OnceLock::new();

fn player_cache() -> &'static Mutex<HashMap<String, CachedPlayer>> {
    PLAYER_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn player_cache_prefix(profile: &ClientProfile, user_agent_override: Option<&str>) -> String {
    format!(
        "{}\0{}",
        profile.key,
        user_agent_override.unwrap_or(profile.user_agent)
    )
}

fn player_cache_key(
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    player_url: &str,
) -> String {
    format!(
        "{}\0{player_url}",
        player_cache_prefix(profile, user_agent_override)
    )
}

fn cached_entry_is_fresh(entry: &CachedPlayer) -> bool {
    entry.fetched_at.elapsed() < PLAYER_CACHE_TTL
}

/// Removes the cached player JavaScript/STS for a client profile.
///
/// Used to transparently retry a player request when YouTube asks the client
/// to reload the page (typically because the player or its `signatureTimestamp`
/// rotated).
pub(crate) fn invalidate_player_cache(profile: &ClientProfile, user_agent_override: Option<&str>) {
    let prefix = format!("{}\0", player_cache_prefix(profile, user_agent_override));
    if let Ok(mut cache) = player_cache().lock() {
        cache.retain(|key, _| !key.starts_with(&prefix));
    }
}

/// Returns the `signatureTimestamp` (`sts`) expected by TVHTML5 clients along
/// with the current player JavaScript URL.
///
/// The player URL is resolved from the TV page on every extraction: YouTube
/// serves several player builds in parallel and rotates them quickly. Reusing
/// a cached player URL for a long time silently produces signatures and `n`
/// solutions that googlevideo rejects with HTTP 403.
///
/// The player JavaScript and preprocessed solver are still cached, but keyed
/// by the resolved player URL so each build keeps its own cache entry.
pub(crate) async fn signature_timestamp(
    http: &HttpClient,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    auth: &Auth,
) -> Result<(u64, String)> {
    let prefix = player_cache_prefix(profile, user_agent_override);
    let player_url = match fetch_player_url(http, profile, user_agent_override, auth).await {
        Ok(url) => url,
        Err(error) => {
            // Keep working with a recently cached player if the TV page could
            // not be reached.
            let fallback = player_cache().lock().ok().and_then(|cache| {
                cache
                    .iter()
                    .filter(|(key, entry)| {
                        key.starts_with(&format!("{prefix}\0")) && cached_entry_is_fresh(entry)
                    })
                    .max_by_key(|(_, entry)| entry.fetched_at)
                    .and_then(|(_, entry)| {
                        entry
                            .signature_timestamp
                            .map(|sts| (sts, entry.url.clone()))
                    })
            });
            return fallback.ok_or(error);
        }
    };
    let cache_key = player_cache_key(profile, user_agent_override, &player_url);

    let cached_sts = {
        let cache = player_cache()
            .lock()
            .map_err(|_| Error::JsChallenge("player cache mutex poisoned".to_string()))?;
        cache
            .get(&cache_key)
            .filter(|entry| cached_entry_is_fresh(entry))
            .and_then(|entry| entry.signature_timestamp)
    };
    if let Some(sts) = cached_sts {
        return Ok((sts, player_url));
    }

    let player_js = fetch_player_js(http, profile, user_agent_override, &player_url).await?;
    let sts = extract_signature_timestamp(&player_js).ok_or_else(|| {
        Error::JsChallenge(format!(
            "could not find signatureTimestamp in player JavaScript from {player_url}"
        ))
    })?;

    if let Ok(mut cache) = player_cache().lock() {
        if let Some(entry) = cache
            .get_mut(&cache_key)
            .filter(|entry| cached_entry_is_fresh(entry))
        {
            entry.signature_timestamp = Some(sts);
        } else {
            cache.insert(
                cache_key,
                CachedPlayer {
                    url: player_url.clone(),
                    fetched_at: Instant::now(),
                    preprocessed: None,
                    signature_timestamp: Some(sts),
                },
            );
        }
    }
    Ok((sts, player_url))
}

/// Solves signature (`s`) and throttling (`n`) challenges for a player response.
pub(crate) async fn solve_challenges(
    http: &HttpClient,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    auth: &Auth,
    _video_id: &str,
    player_url_hint: Option<&str>,
    sig_challenges: &[String],
    n_challenges: &[String],
) -> Result<SolvedChallenges> {
    if sig_challenges.is_empty() && n_challenges.is_empty() {
        return Ok(SolvedChallenges::default());
    }

    let runtime = runtime().ok_or(Error::JsRuntimeNotFound)?;

    let mut cached = match player_url_hint {
        Some(player_url) => {
            let cache_key = player_cache_key(profile, user_agent_override, player_url);
            player_cache()
                .lock()
                .map_err(|_| Error::JsChallenge("player cache mutex poisoned".to_string()))?
                .get(&cache_key)
                .filter(|entry| cached_entry_is_fresh(entry))
                .map(|entry| (player_url.to_string(), entry.preprocessed.clone()))
        }
        None => None,
    };

    let mut attempts = 0;
    loop {
        attempts += 1;
        let (player_url, preprocessed) = match cached.take() {
            Some(entry) => entry,
            None => {
                let url = fetch_player_url(http, profile, user_agent_override, auth).await?;
                let cache_key = player_cache_key(profile, user_agent_override, &url);
                let preprocessed = player_cache()
                    .lock()
                    .map_err(|_| Error::JsChallenge("player cache mutex poisoned".to_string()))?
                    .get(&cache_key)
                    .filter(|entry| cached_entry_is_fresh(entry))
                    .and_then(|entry| entry.preprocessed.clone());
                (url, preprocessed)
            }
        };
        let cache_key = player_cache_key(profile, user_agent_override, &player_url);

        let mut requests = Vec::new();
        if !sig_challenges.is_empty() {
            requests.push(json!({
                "type": "sig",
                "challenges": sig_challenges,
            }));
        }
        if !n_challenges.is_empty() {
            requests.push(json!({
                "type": "n",
                "challenges": n_challenges,
            }));
        }

        let (input, player_js) = if let Some(preprocessed) = preprocessed.as_deref() {
            (
                json!({
                    "type": "preprocessed",
                    "preprocessed_player": preprocessed,
                    "requests": requests,
                }),
                None,
            )
        } else {
            let player_js =
                fetch_player_js(http, profile, user_agent_override, &player_url).await?;
            (
                json!({
                    "type": "player",
                    "player": player_js,
                    "requests": requests,
                    "output_preprocessed": true,
                }),
                Some(player_js),
            )
        };

        match run_solver(runtime, &input).await {
            Ok(output) => {
                let solved = parse_solver_output(
                    &output,
                    !sig_challenges.is_empty(),
                    !n_challenges.is_empty(),
                )?;
                let preprocessed = output
                    .preprocessed_player
                    .or_else(|| preprocessed.clone())
                    .or_else(|| {
                        // If the solver did not return a preprocessed player,
                        // cache the raw player under the same URL and let the
                        // next call preprocess it again from scratch.
                        player_js.map(|_| String::new())
                    })
                    .filter(|value| !value.is_empty());

                if let Ok(mut cache) = player_cache().lock() {
                    let signature_timestamp = cache
                        .get(&cache_key)
                        .filter(|entry| entry.url == player_url)
                        .and_then(|entry| entry.signature_timestamp);
                    cache.insert(
                        cache_key,
                        CachedPlayer {
                            url: player_url,
                            fetched_at: Instant::now(),
                            preprocessed,
                            signature_timestamp,
                        },
                    );
                }
                return Ok(solved);
            }
            Err(error) => {
                // A stale cached player URL/preprocessed script can fail after
                // YouTube rotates the player. Retry once from a fresh fetch.
                if preprocessed.is_some() && attempts == 1 {
                    if let Ok(mut cache) = player_cache().lock() {
                        cache.remove(&cache_key);
                    }
                    cached = None;
                    continue;
                }
                return Err(error);
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct SolverOutput {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    responses: Vec<SolverResponse>,
    #[serde(default)]
    preprocessed_player: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SolverResponse {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    data: HashMap<String, String>,
    #[serde(default)]
    error: Option<String>,
}

fn parse_solver_output(
    output: &SolverOutput,
    wants_sig: bool,
    wants_n: bool,
) -> Result<SolvedChallenges> {
    if output.kind == "error" {
        return Err(Error::JsChallenge(
            output
                .error
                .clone()
                .unwrap_or_else(|| "solver returned an error".to_string()),
        ));
    }
    if output.kind != "result" {
        return Err(Error::JsChallenge(format!(
            "unexpected solver output type {:?}",
            output.kind
        )));
    }

    let mut solved = SolvedChallenges::default();
    let mut targets = Vec::new();
    if wants_sig {
        targets.push(true);
    }
    if wants_n {
        targets.push(false);
    }
    for (response, is_sig) in output.responses.iter().zip(targets) {
        if response.kind == "error" {
            return Err(Error::JsChallenge(
                response
                    .error
                    .clone()
                    .unwrap_or_else(|| "failed to solve challenge".to_string()),
            ));
        }
        if response.kind != "result" {
            return Err(Error::JsChallenge(format!(
                "unexpected challenge response type {:?}",
                response.kind
            )));
        }
        let target = if is_sig {
            &mut solved.sig
        } else {
            &mut solved.n
        };
        for (challenge, result) in &response.data {
            target.insert(challenge.clone(), result.clone());
        }
    }
    Ok(solved)
}

async fn run_solver(runtime: &JsRuntime, input: &Value) -> Result<SolverOutput> {
    let input_json = serde_json::to_string(input)?;
    let script = format!(
        "{}console.log(JSON.stringify(jsc.default({input_json})));\n",
        solver_prefix()
    );

    let mut command = Command::new(&runtime.path);
    match runtime.kind {
        RuntimeKind::Deno => {
            command.args([
                "run",
                "--ext=js",
                "--no-code-cache",
                "--no-prompt",
                "--no-remote",
                "--no-lock",
                "--node-modules-dir=none",
                "--no-config",
                "--no-npm",
                "--cached-only",
                "-",
            ]);
        }
        RuntimeKind::Node => {
            if let Some((major, minor)) = runtime.node_version {
                if (major, minor) >= (23, 5) {
                    command.arg("--permission");
                } else if major >= 20 {
                    command.args(["--experimental-permission", "--no-warnings"]);
                }
            }
            command.arg("-");
        }
        RuntimeKind::Bun => {
            command.args([
                "--bun",
                "run",
                "--no-addons",
                "--prefer-offline",
                "--no-install",
                "-",
            ]);
        }
    }
    command
        .stdin(StdStdio::piped())
        .stdout(StdStdio::piped())
        .stderr(StdStdio::piped())
        .kill_on_drop(true);

    let mut child = command.spawn().map_err(|error| {
        Error::JsChallenge(format!(
            "failed to start {}: {error}",
            runtime.path.display()
        ))
    })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script.as_bytes())
            .await
            .map_err(|error| Error::JsChallenge(format!("failed to send script: {error}")))?;
        stdin
            .shutdown()
            .await
            .map_err(|error| Error::JsChallenge(format!("failed to close stdin: {error}")))?;
    }

    let output = tokio::time::timeout(SOLVER_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| Error::JsChallenge("JavaScript runtime timed out".to_string()))?
        .map_err(|error| Error::JsChallenge(format!("JavaScript runtime failed: {error}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Error::JsChallenge(format!(
            "JavaScript runtime exited with {}: {}",
            output.status,
            stderr.trim()
        )));
    }
    serde_json::from_slice(&output.stdout).map_err(|error| {
        let stdout = String::from_utf8_lossy(&output.stdout);
        Error::JsChallenge(format!(
            "invalid solver output ({error}): {}",
            stdout.chars().take(300).collect::<String>()
        ))
    })
}

async fn fetch_player_url(
    http: &HttpClient,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    auth: &Auth,
) -> Result<String> {
    let page_url = match profile.key {
        "tv_downgraded" | "tv" | "tv_samsung" => "https://www.youtube.com/tv",
        _ => "https://www.youtube.com",
    };
    let mut builder = http
        .get(page_url)
        .header(
            USER_AGENT,
            user_agent_override.unwrap_or(profile.user_agent),
        )
        .header(reqwest::header::CACHE_CONTROL, "no-cache");
    builder = auth.apply(builder, YOUTUBE_ORIGIN);
    let html = builder.send().await?.error_for_status()?.text().await?;

    let player_path = extract_player_path(&html).ok_or_else(|| {
        Error::JsChallenge(format!(
            "could not find the player JavaScript URL in {page_url}"
        ))
    })?;

    if profile.key == "tv_downgraded" {
        let player_id = player_path
            .split("/s/player/")
            .nth(1)
            .and_then(|rest| rest.split('/').next())
            .filter(|id| !id.is_empty())
            .ok_or_else(|| {
                Error::JsChallenge(format!("invalid player JavaScript URL {player_path:?}"))
            })?;
        return Ok(format!(
            "https://www.youtube.com/s/player/{player_id}/player_ias_tcl.vflset/en_US/base.js"
        ));
    }

    let normalized = player_path.replace("\\/", "/");
    if normalized.starts_with("https://") || normalized.starts_with("http://") {
        Ok(normalized)
    } else if normalized.starts_with('/') {
        Ok(format!("https://www.youtube.com{normalized}"))
    } else {
        Ok(format!("https://www.youtube.com/{normalized}"))
    }
}

fn extract_signature_timestamp(code: &str) -> Option<u64> {
    for key in ["signatureTimestamp", "sts"] {
        let mut search_from = 0;
        while let Some(offset) = code[search_from..].find(key) {
            let start = search_from + offset;
            let after_key = start + key.len();
            let bytes = code.as_bytes();
            if key == "sts"
                && start > 0
                && (bytes[start - 1].is_ascii_alphanumeric()
                    || bytes[start - 1] == b'_'
                    || bytes[start - 1] == b'$')
            {
                search_from = after_key;
                continue;
            }
            let mut index = after_key;
            if index < bytes.len() && (bytes[index] == b'"' || bytes[index] == b'\'') {
                index += 1;
            }
            while index < bytes.len() && bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            if index < bytes.len() && bytes[index] == b':' {
                index += 1;
                while index < bytes.len() && bytes[index].is_ascii_whitespace() {
                    index += 1;
                }
                let digits_start = index;
                while index < bytes.len() && bytes[index].is_ascii_digit() {
                    index += 1;
                }
                let digit_count = index - digits_start;
                if (5..=8).contains(&digit_count) {
                    if let Ok(value) = code[digits_start..index].parse::<u64>() {
                        return Some(value);
                    }
                }
            }
            search_from = after_key;
        }
    }
    None
}

fn extract_player_path(html: &str) -> Option<String> {
    if let Some(start) = html.find("/s/player/") {
        let rest = &html[start..];
        let end = rest
            .find(|c: char| c == '"' || c == '\'' || c.is_whitespace() || c == '<')
            .unwrap_or(rest.len());
        let candidate = rest[..end].trim_end_matches("\\/");
        if candidate.contains(".js") {
            return Some(candidate.to_string());
        }
    }
    if let Some(start) = html.find("\\/s\\/player\\/") {
        let rest = &html[start..];
        let end = rest
            .find(|c: char| c == '"' || c == '\'' || c.is_whitespace() || c == '<')
            .unwrap_or(rest.len());
        let candidate = rest[..end].trim_end_matches("\\/").replace("\\/", "/");
        if candidate.contains(".js") {
            return Some(candidate);
        }
    }
    None
}

async fn fetch_player_js(
    http: &HttpClient,
    profile: &ClientProfile,
    user_agent_override: Option<&str>,
    player_url: &str,
) -> Result<String> {
    let text = http
        .get(player_url)
        .header(
            USER_AGENT,
            user_agent_override.unwrap_or(profile.user_agent),
        )
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    if text.trim_start().starts_with('<') || text.len() < 1024 {
        return Err(Error::JsChallenge(format!(
            "unexpected response while downloading player JavaScript from {player_url}"
        )));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_player_path_from_ytcfg_like_html() {
        let html =
            r#"{"PLAYER_JS_URL":"\/s\/player\/1ba5f3ca\/player_ias_tcl.vflset\/en_US\/base.js"}"#;
        assert_eq!(
            extract_player_path(html).as_deref(),
            Some("/s/player/1ba5f3ca/player_ias_tcl.vflset/en_US/base.js")
        );
        let html = r#"<script>"/s/player/1ba5f3ca/tv-player-ias.vflset/tv-player-ias.js"</script>"#;
        assert_eq!(
            extract_player_path(html).as_deref(),
            Some("/s/player/1ba5f3ca/tv-player-ias.vflset/tv-player-ias.js")
        );
    }

    #[test]
    fn extracts_signature_timestamp_from_player_js() {
        assert_eq!(
            extract_signature_timestamp("var x={signatureTimestamp:20445123};"),
            Some(20_445_123)
        );
        assert_eq!(
            extract_signature_timestamp(r#"{"sts": 20445}"#),
            Some(20_445)
        );
        assert_eq!(extract_signature_timestamp("var status: 12345;"), None);
        assert_eq!(extract_signature_timestamp("var sts: 1234;"), None);
    }

    #[test]
    fn parses_solver_output_responses() {
        let output: SolverOutput = serde_json::from_str(
            r#"{
              "type": "result",
              "responses": [
                {"type": "result", "data": {"sigchallenge": "solvedsig"}},
                {"type": "result", "data": {"nchallenge": "solvedn"}}
              ]
            }"#,
        )
        .unwrap();
        let solved = parse_solver_output(&output, true, true).unwrap();
        assert_eq!(solved.sig.get("sigchallenge").unwrap(), "solvedsig");
        assert_eq!(solved.n.get("nchallenge").unwrap(), "solvedn");
    }
}
