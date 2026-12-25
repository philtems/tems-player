//! Interactive YouTube login through an embedded system WebView.
//!
//! The function [`login_youtube`] opens a desktop window on the YouTube sign-in
//! page, waits for the user to finish the normal Google login flow, reads the
//! session cookies (including `HttpOnly` ones) from the WebView and returns an
//! [`ytdl::Auth`] that can be passed to [`ytdl::Client::with_auth`].
//!
//! This must be called on the application's main thread and blocks until the
//! user logs in, cancels, or the timeout expires. The core `ytdl` crate stays
//! free of GUI dependencies; the CLI can keep using `--cookies`.

use std::collections::HashSet;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::WindowBuilder;
use thiserror::Error;
use wry::WebViewBuilder;
use ytdl::Auth;

const YOUTUBE_URL: &str = "https://www.youtube.com/";
const DEFAULT_LOGIN_URL: &str = "https://www.youtube.com/signin";

/// Errors returned by the interactive login flow.
#[derive(Debug, Error)]
pub enum Error {
    #[error("window creation failed: {0}")]
    Window(String),

    #[error("webview error: {0}")]
    WebView(#[from] wry::Error),

    #[error("login cancelled by user")]
    Cancelled,

    #[error("login timed out")]
    Timeout,

    #[error("GTK container unavailable for the WebView")]
    MissingGtkContainer,

    #[error("event loop exited unexpectedly with code {0}")]
    EventLoop(i32),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Options for the embedded WebView login window.
#[derive(Debug, Clone)]
pub struct LoginOptions {
    /// Page opened when the window appears.
    pub initial_url: String,
    /// Window title.
    pub title: String,
    /// Window width in logical pixels.
    pub width: f64,
    /// Window height in logical pixels.
    pub height: f64,
    /// Maximum time to wait for a successful login (`None` disables timeout).
    pub timeout: Option<Duration>,
    /// Interval between cookie checks.
    pub poll_interval: Duration,
    /// Use an ephemeral WebView session.
    ///
    /// This is recommended because keeping the login browser session open can
    /// cause YouTube to rotate the exported cookies. The cookies are copied into
    /// the returned [`Auth`] before the WebView is closed.
    pub incognito: bool,
    /// Optional User-Agent override for the WebView.
    pub user_agent: Option<String>,
}

impl Default for LoginOptions {
    fn default() -> Self {
        Self {
            initial_url: DEFAULT_LOGIN_URL.to_string(),
            title: "Connexion YouTube".to_string(),
            width: 1024.0,
            height: 768.0,
            timeout: Some(Duration::from_secs(600)),
            poll_interval: Duration::from_millis(500),
            incognito: true,
            user_agent: None,
        }
    }
}

impl LoginOptions {
    pub fn with_initial_url(mut self, url: impl Into<String>) -> Self {
        self.initial_url = url.into();
        self
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn with_size(mut self, width: f64, height: f64) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    pub fn with_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_incognito(mut self, incognito: bool) -> Self {
        self.incognito = incognito;
        self
    }

    pub fn with_user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = Some(user_agent.into());
        self
    }
}

/// Opens the login window with default options.
///
/// Must be called on the main thread. Blocks until login succeeds, the user
/// closes the window, or the timeout expires.
pub fn login_youtube() -> Result<Auth> {
    login_youtube_with(LoginOptions::default())
}

enum UserEvent {
    Poll,
}

/// Opens the login window with custom options.
///
/// Must be called on the main thread. Blocks until login succeeds, the user
/// closes the window, or the timeout expires.
pub fn login_youtube_with(options: LoginOptions) -> Result<Auth> {
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let poll_interval = options.poll_interval;
    thread::spawn(move || loop {
        match stop_rx.recv_timeout(poll_interval) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if proxy.send_event(UserEvent::Poll).is_err() {
                    break;
                }
            }
            _ => break,
        }
    });

    let window = WindowBuilder::new()
        .with_title(&options.title)
        .with_inner_size(LogicalSize::new(options.width, options.height))
        .build(&event_loop)
        .map_err(|error| Error::Window(format!("{error:?}")))?;

    let mut builder = WebViewBuilder::new()
        .with_url(options.initial_url.clone())
        .with_incognito(options.incognito);
    if let Some(user_agent) = options.user_agent.as_deref() {
        builder = builder.with_user_agent(user_agent);
    }

    #[cfg(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    ))]
    let webview = builder.build(&window)?;

    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    )))]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window.default_vbox().ok_or(Error::MissingGtkContainer)?;
        builder.build_gtk(vbox)?
    };

    let start = Instant::now();
    let mut result: Option<Result<Auth>> = None;

    let exit_code = event_loop.run_return(|event, _, control_flow| {
        if matches!(
            event,
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            }
        ) {
            result = Some(Err(Error::Cancelled));
            *control_flow = ControlFlow::Exit;
            return;
        }

        if !matches!(event, Event::UserEvent(UserEvent::Poll)) {
            *control_flow = ControlFlow::Wait;
            return;
        }

        let now = Instant::now();
        if options
            .timeout
            .is_some_and(|timeout| now.duration_since(start) >= timeout)
        {
            result = Some(Err(Error::Timeout));
            *control_flow = ControlFlow::Exit;
            return;
        }

        // Check YouTube cookies directly instead of waiting for the WebView to
        // be on a youtube.com URL: the final redirect may still be on a Google
        // account page when the session cookies are already available.
        match webview.cookies_for_url(YOUTUBE_URL) {
            Ok(cookies) => {
                if let Some(auth) = auth_from_cookies(&cookies) {
                    result = Some(Ok(auth));
                    *control_flow = ControlFlow::Exit;
                    return;
                }
            }
            Err(error) => {
                result = Some(Err(error.into()));
                *control_flow = ControlFlow::Exit;
                return;
            }
        }

        *control_flow = ControlFlow::Wait;
    });

    drop(stop_tx);
    drop(webview);
    drop(window);

    match result {
        Some(result) => result,
        None => Err(Error::EventLoop(exit_code)),
    }
}

fn auth_from_cookies(cookies: &[wry::cookie::Cookie<'static>]) -> Option<Auth> {
    let header = build_cookie_header(cookies.iter().map(|cookie| (cookie.name(), cookie.value())));
    let auth = Auth::from_cookie_header(&header);
    auth.has_sapisid().then_some(auth)
}

fn build_cookie_header<'a, I>(pairs: I) -> String
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut seen = HashSet::new();
    let mut values = Vec::new();
    for (name, value) in pairs {
        if name.is_empty() || !seen.insert(name.to_string()) {
            continue;
        }
        values.push(format!("{name}={value}"));
    }
    values.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_auth_only_when_sapisid_is_present() {
        let with_sapisid = [
            wry::cookie::Cookie::new("SAPISID", "abc123"),
            wry::cookie::Cookie::new("__Secure-3PSID", "xyz"),
        ];
        let auth = auth_from_cookies(&with_sapisid).unwrap();
        assert!(auth.has_sapisid());

        let without_sapisid = [wry::cookie::Cookie::new("PREF", "hl=fr")];
        assert!(auth_from_cookies(&without_sapisid).is_none());
    }

    #[test]
    fn cookie_header_deduplicates_names() {
        let header = build_cookie_header([
            ("SAPISID", "first"),
            ("SAPISID", "second"),
            ("PREF", "hl=fr"),
        ]);
        assert_eq!(header, "SAPISID=first; PREF=hl=fr");
    }
}
