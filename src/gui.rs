use super::audio_output::{OutputDeviceInfo, OutputDeviceSelection};
use super::automix_mode::{self, AutoMixPlan, AutoMixSettings};
use super::cast::{CastCommand, CastDeviceInfo, CastEvent, CastSession};
use super::{
    build_gui_playlist, build_playlist, get_file_info, is_audio_file, is_playlist_file, parse_m3u,
    read_playlist_items, Args, EqualizerSettings, FileInfo, FilterChain, FilterKind,
    FilterSettings, PlaylistItem, RepeatMode,
};
use anyhow::Result;
use automix::{CurveType, SmartMixSearchMode, TrackFeatures};
use eframe::egui;
use radiobrowser::blocking::RadioBrowserAPI;
use rand::seq::SliceRandom;
use rand::thread_rng;
use rand::Rng;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Above this playlist size, text changes no longer trigger a full search on
/// every keystroke.  The user applies the search explicitly instead.
const LIVE_SEARCH_LIMIT: usize = 10_000;

/// Number of results fetched for a typed YouTube Music search.
const YOUTUBE_SEARCH_LIMIT: usize = 30;
/// Upper bound used when listing all songs of an artist through search.
const YOUTUBE_ARTIST_TRACKS_LIMIT: usize = 200;

/// Named font family used for text that must be rendered with a real bold
/// face.  egui's `RichText::strong` only changes the colour, so the Taste
/// window uses this family for the file name instead.
const BOLD_FONT_FAMILY: &str = "Bold";

/// Colours used by the two decisive Taste actions.  Both are dark enough to
/// keep white text readable, including on light backgrounds and when the
/// button is hovered or pressed.
const TASTE_LIKE_COLOR: egui::Color32 = egui::Color32::from_rgb(0x1B, 0x75, 0x3D);
const TASTE_DISLIKE_COLOR: egui::Color32 = egui::Color32::from_rgb(0xAB, 0x25, 0x2D);

/// Colour of the currently playing track title in the player panel.
const NOW_PLAYING_COLOR: egui::Color32 = egui::Color32::from_rgb(0x00, 0x00, 0x80);

/// Colour of the remaining-time field in the playback time counter.
const REMAINING_TIME_COLOR: egui::Color32 = egui::Color32::from_rgb(0xC0, 0x00, 0x00);

fn taste_action_button(text: &str, fill: egui::Color32) -> egui::Button<'_> {
    egui::Button::new(
        egui::RichText::new(text)
            .color(egui::Color32::WHITE)
            .family(egui::FontFamily::Name(BOLD_FONT_FAMILY.into())),
    )
    .fill(fill)
    .min_size(egui::vec2(120.0, 32.0))
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "DejaVuSans-Bold".to_owned(),
        egui::FontData::from_static(include_bytes!("../assets/DejaVuSans-Bold.ttf")),
    );
    fonts.families.insert(
        egui::FontFamily::Name(BOLD_FONT_FAMILY.into()),
        vec![
            "DejaVuSans-Bold".to_owned(),
            "Ubuntu-Light".to_owned(),
            "NotoEmoji-Regular".to_owned(),
            "emoji-icon-font".to_owned(),
        ],
    );
    ctx.set_fonts(fonts);
}

/// Collapses or expands the Taste window.  This is the same state that the
/// triangle in the window title bar uses.
fn set_taste_window_collapsed(ctx: &egui::Context, collapsed: bool) {
    let mut state = egui::containers::collapsing_header::CollapsingState::load_with_default_open(
        ctx,
        egui::Id::new("Taste").with("collapsing"),
        true,
    );
    state.set_open(!collapsed);
    state.store(ctx);
}

#[derive(Clone, Default, PartialEq)]
struct TasteSnapshot {
    /// A taste session is in progress (buffering, playing or paused).
    active: bool,
    /// The current preview is paused.
    paused: bool,
    /// A preview stream is actually running (false while buffering).
    playing: bool,
    /// Name of the track currently being previewed.
    track: Option<String>,
    /// Directory of the track currently being previewed.
    location: Option<String>,
    /// Seconds already played from the current preview.
    elapsed: f64,
    /// Requested preview length.
    duration: f64,
    /// Every queued track has been previewed.
    finished: bool,
    /// Number of tracks still waiting to be previewed.
    remaining: usize,
    error: Option<String>,
}

#[derive(Clone, PartialEq)]
struct AutoMixSnapshot {
    settings: AutoMixSettings,
    status: String,
}

impl Default for AutoMixSnapshot {
    fn default() -> Self {
        Self {
            settings: AutoMixSettings::default(),
            status: "Auto-mix is off. The regular No gap / Crossfade behavior is used."
                .to_string(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct QueueInfo {
    id: u64,
    name: Option<String>,
    len: usize,
    current: Option<usize>,
    playing: bool,
}

impl QueueInfo {
    fn label(&self) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| format!("Playlist {}", self.id + 1))
    }

    fn tab_label(&self) -> String {
        if self.playing {
            format!("▶ {}", self.label())
        } else {
            self.label()
        }
    }
}

#[derive(Clone)]
struct Snapshot {
    queues: Vec<QueueInfo>,
    active_queue: u64,
    playing_queue: Option<u64>,
    playing_track: Option<String>,
    playing_is_stream: bool,
    playlist: Arc<Vec<PlaylistItem>>,
    current: Option<usize>,
    upcoming: Option<usize>,
    upcoming_buffer: String,
    decode_status: String,
    position: f64,
    duration: f64,
    volume: f32,
    crossfade_seconds: f32,
    no_gap: bool,
    normalize: NormalizationMode,
    equalizer: EqualizerSettings,
    filter: FilterChain,
    paused: bool,
    shuffle: bool,
    repeat: RepeatMode,
    error: Option<String>,
    metadata: Option<String>,
    taste: TasteSnapshot,
    auto_mix: AutoMixSnapshot,
    casting_to: Option<String>,
    cast_error: Option<String>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            queues: vec![QueueInfo {
                id: 0,
                name: None,
                len: 0,
                current: None,
                playing: false,
            }],
            active_queue: 0,
            playing_queue: None,
            playing_track: None,
            playing_is_stream: false,
            playlist: Arc::new(Vec::new()),
            current: None,
            upcoming: None,
            upcoming_buffer: "Empty".to_string(),
            decode_status: "Previous: none · Current: none · Next: none".to_string(),
            position: 0.0,
            duration: 0.0,
            volume: 1.0,
            crossfade_seconds: 0.0,
            no_gap: true,
            normalize: NormalizationMode::Off,
            equalizer: EqualizerSettings::default(),
            filter: FilterChain::default(),
            paused: false,
            shuffle: false,
            repeat: RepeatMode::Off,
            error: None,
            metadata: None,
            taste: TasteSnapshot::default(),
            auto_mix: AutoMixSnapshot::default(),
            casting_to: None,
            cast_error: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum InsertMode {
    Replace,
    Append,
    Prepend,
    AfterCurrent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum NormalizationMode {
    #[default]
    Off,
    Target,
    BoostOnly,
    Max,
}

impl NormalizationMode {
    fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }
}

enum Command {
    Add(u64, Vec<PlaylistItem>, InsertMode, bool),
    Remove(u64, usize),
    RemoveMany(u64, Vec<usize>),
    Clear(u64),
    Move(u64, usize, usize),
    /// Move a group of tracks (original indices, in playlist order) onto the
    /// row at `target`. `primary` is the row actually grabbed, which decides
    /// whether the group lands before or after the target when moving down.
    MoveMany(u64, Vec<usize>, usize, usize),
    MoveAfterCurrent(u64, usize),
    MoveAfterCurrentMany(u64, Vec<usize>),
    AddAfterCurrent(u64, Vec<PlaylistItem>),
    MoveToQueue {
        from: u64,
        to: u64,
        indices: Vec<usize>,
    },
    CopyToQueue {
        from: u64,
        to: u64,
        indices: Vec<usize>,
    },
    Deduplicate(u64),
    NewQueue,
    CloseQueue(u64),
    RenameQueue(u64, Option<String>),
    SetActiveQueue(u64),
    Play(u64, usize),
    TogglePause,
    Stop,
    Next,
    Previous,
    Seek(f64),
    Volume(f32),
    Crossfade(f32),
    NoGap(bool),
    AutoMix(AutoMixSettings),
    Normalize(NormalizationMode),
    Equalizer(EqualizerSettings),
    Filter(FilterChain),
    OutputDevice(Option<OutputDeviceSelection>),
    CastDevice(Option<CastDeviceInfo>),
    SoundfontChanged,
    Shuffle,
    Repeat,
    Quit,
    GoTo(u64, usize),
    TasteStart {
        source: u64,
        destination: u64,
        duration: f64,
        fade: f64,
        looping: bool,
    },
    TasteTogglePause,
    TasteStop,
    TasteSetLoop(bool),
    TasteNext {
        dislike: bool,
    },
}

/// Commands that alter the queue or take over playback.  When one of them is
/// sent while the Taste window is open, the window closes and the taste
/// session stops first.
fn command_closes_taste(command: &Command) -> bool {
    matches!(
        command,
        Command::Add(..)
            | Command::Remove(..)
            | Command::RemoveMany(..)
            | Command::Clear(..)
            | Command::Move(..)
            | Command::MoveMany(..)
            | Command::MoveAfterCurrent(..)
            | Command::MoveAfterCurrentMany(..)
            | Command::AddAfterCurrent(..)
            | Command::MoveToQueue { .. }
            | Command::CopyToQueue { .. }
            | Command::Deduplicate(..)
            | Command::CloseQueue(..)
            | Command::Play(..)
            | Command::GoTo(..)
            | Command::Next
            | Command::Previous
            | Command::Stop
            | Command::CastDevice(..)
    )
}

fn initial_autoplay_requested(args: &Args) -> bool {
    !args.files.is_empty() || !args.directory.is_empty() || !args.m3u.is_empty()
}

pub fn run(args: Args) -> Result<()> {
    let playlist = build_gui_playlist(&args)?;
    let autoplay = initial_autoplay_requested(&args);
    let (tx, rx) = mpsc::channel();
    let (updates_tx, updates_rx) = mpsc::channel();
    let (info_tx, info_rx) = mpsc::channel();
    let (radio_browser_tx, radio_browser_rx) = mpsc::channel();
    let (notice_tx, notice_rx) = mpsc::channel();
    let (remote_browser_tx, remote_browser_updates) = mpsc::channel();

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "TeMS-Player",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::light());
            install_fonts(&cc.egui_ctx);
            let repaint_signal = cc.egui_ctx.clone();
            thread::spawn(move || {
                playback_worker(playlist, autoplay, rx, updates_tx, repaint_signal)
            });
            Ok(Box::new(PlayerApp::new(
                tx,
                updates_rx,
                info_tx,
                info_rx,
                radio_browser_rx,
                radio_browser_tx,
                remote_browser_updates,
                remote_browser_tx,
                notice_tx,
                notice_rx,
            )))
        }),
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
}

#[derive(Clone)]
struct PlaylistDrag {
    indices: Vec<usize>,
    primary: usize,
}

struct PlayerApp {
    tx: mpsc::Sender<Command>,
    updates: mpsc::Receiver<Snapshot>,
    info_tx: mpsc::Sender<Result<FileInfo, String>>,
    info_updates: mpsc::Receiver<Result<FileInfo, String>>,
    info_open: bool,
    info: Option<Result<FileInfo, String>>,
    state: Snapshot,
    selected: HashSet<usize>,
    selection_anchor: Option<usize>,
    search: String,
    search_refine: String,
    search_applied: String,
    search_refine_applied: String,
    search_paths_only: bool,
    search_case_sensitive: bool,
    search_results: Vec<usize>,
    search_results_dirty: bool,
    follow: bool,
    scroll_to_current: bool,
    /// Last known geometry of the playlist scroll area, used to auto-scroll
    /// while a row is being dragged near its top or bottom edge.
    playlist_scroll_rect: Option<egui::Rect>,
    playlist_scroll_offset: f32,
    playlist_scroll_max: f32,
    about_open: bool,
    codecs_open: bool,
    features_open: bool,
    /// Reveals the hidden Belgium and France playlists in the Web radios menu.
    radio_hidden_playlists_visible: bool,
    output_device_open: bool,
    equalizer_open: bool,
    auto_mix_open: bool,
    filter_open: bool,
    filter_edit_index: usize,
    filters_help_open: bool,
    filters_reference_open: bool,
    shortcuts_open: bool,
    taste_open: bool,
    taste_duration: u32,
    taste_fade: u32,
    taste_looping: bool,
    taste_source: Option<u64>,
    taste_destination: Option<u64>,
    rename_queue: Option<(u64, String)>,
    url_dialog_open: bool,
    url_input: String,
    url_user: String,
    url_password: String,
    remote_browser_open: bool,
    remote_browser_location: String,
    remote_browser_entries: Vec<super::source::RemoteEntry>,
    remote_browser_selected: HashSet<usize>,
    remote_browser_loading: bool,
    remote_browser_error: Option<String>,
    remote_browser_search: String,
    remote_browser_search_applied: String,
    remote_browser_refine: String,
    remote_browser_refine_applied: String,
    remote_browser_paths_only: bool,
    remote_browser_case_sensitive: bool,
    remote_browser_updates: mpsc::Receiver<Result<Vec<super::source::RemoteEntry>, String>>,
    remote_browser_tx: mpsc::Sender<Result<Vec<super::source::RemoteEntry>, String>>,
    playlist_browser_open: bool,
    playlist_browser_items: Vec<PlaylistItem>,
    /// Indices of the items currently displayed in the browser.  Recomputing
    /// this list on every frame used to dominate the GUI's CPU time on large
    /// playlists (and was much worse while a search was active), so it is
    /// cached and only rebuilt when the filter changes.
    playlist_browser_results: Vec<usize>,
    playlist_browser_results_dirty: bool,
    playlist_browser_selected: HashSet<usize>,
    playlist_browser_search: String,
    playlist_browser_search_applied: String,
    playlist_browser_refine: String,
    playlist_browser_refine_applied: String,
    playlist_browser_paths_only: bool,
    playlist_browser_case_sensitive: bool,
    radio_browser_open: bool,
    radio_browser_continent: String,
    radio_browser_country: String,
    radio_browser_language: String,
    radio_browser_query: String,
    radio_browser_countries: Vec<(String, String)>,
    radio_browser_languages: Vec<String>,
    radio_browser_loading: bool,
    radio_browser_status: Option<String>,
    radio_browser_results: Vec<PlaylistItem>,
    radio_browser_updates: mpsc::Receiver<RadioBrowserUpdate>,
    radio_browser_tx: mpsc::Sender<RadioBrowserUpdate>,
    youtube_open: bool,
    youtube_query: String,
    youtube_search_mode: YoutubeSearchMode,
    youtube_view: YoutubeView,
    youtube_history: Vec<YoutubeView>,
    youtube_loading: bool,
    youtube_status: Option<String>,
    youtube_request_id: u64,
    youtube_search_results: Option<ytdl::SearchResults>,
    youtube_artist_albums: Option<ytdl::ArtistAlbums>,
    youtube_album_info: Option<ytdl::AlbumInfo>,
    youtube_artist_tracks: Option<Vec<ytdl::SearchItem>>,
    youtube_selected_tracks: HashSet<String>,
    youtube_destination: Option<u64>,
    youtube_auth: Option<super::youtube::YoutubeAuthInfo>,
    youtube_sign_in_requested: bool,
    youtube_sign_out_requested: bool,
    youtube_updates: mpsc::Receiver<YoutubeUpdate>,
    youtube_tx: mpsc::Sender<YoutubeUpdate>,
    notice: Option<String>,
    notice_updates: mpsc::Receiver<String>,
    notice_tx: mpsc::Sender<String>,
    /// Output devices discovered on the default host, shown in the Audio output window.
    output_devices: Vec<OutputDeviceInfo>,
    /// Device selected for this session; `None` follows the system default.
    output_device: Option<OutputDeviceSelection>,
    output_devices_loaded: bool,
    output_devices_loading: bool,
    output_devices_rx: mpsc::Receiver<Vec<OutputDeviceInfo>>,
    output_devices_tx: mpsc::Sender<Vec<OutputDeviceInfo>>,
    /// Google Cast receivers (Chromecast, Android TV, ...) found on the LAN.
    cast_devices: Vec<CastDeviceInfo>,
    cast_device: Option<CastDeviceInfo>,
    cast_devices_loaded: bool,
    cast_devices_loading: bool,
    cast_devices_rx: mpsc::Receiver<Vec<CastDeviceInfo>>,
    cast_devices_tx: mpsc::Sender<Vec<CastDeviceInfo>>,
    /// SoundFont 2 file used for MIDI playback; `None` uses the automatic
    /// search paths.  The bank itself lives in `tracker_support`.
    soundfont_path: Option<PathBuf>,
    soundfont_loading: bool,
    soundfont_updates: mpsc::Receiver<Result<PathBuf, String>>,
    soundfont_tx: mpsc::Sender<Result<PathBuf, String>>,
    position_updated_at: Instant,
    /// Last directory used by a local file, folder or playlist chooser.  This
    /// is only kept in memory for the current session: it lets the next
    /// dialog start where the user left off without writing anything to disk.
    last_local_dir: Option<PathBuf>,
    /// Last remote location (URL) opened or browsed, used to prefill the URL
    /// dialog.  Also session-only.
    last_remote_location: String,
}

enum RadioBrowserUpdate {
    Filters {
        countries: Vec<(String, String)>,
        languages: Vec<String>,
    },
    Results(Result<Vec<PlaylistItem>, String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum YoutubeSearchMode {
    All,
    Tracks,
    Albums,
    Artists,
}

impl YoutubeSearchMode {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Tracks => "Tracks",
            Self::Albums => "Albums",
            Self::Artists => "Artists",
        }
    }

    fn kind(self) -> Option<ytdl::SearchKind> {
        match self {
            Self::All => None,
            Self::Tracks => Some(ytdl::SearchKind::Song),
            Self::Albums => Some(ytdl::SearchKind::Album),
            Self::Artists => Some(ytdl::SearchKind::Artist),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum YoutubeView {
    Search,
    ArtistAlbums {
        artist_ref: String,
        artist_name: String,
    },
    AlbumTracks {
        album_id: String,
        title: String,
    },
    ArtistTracks {
        artist_name: String,
    },
}

enum YoutubePayload {
    Search(Result<ytdl::SearchResults, String>),
    ArtistAlbums(Result<ytdl::ArtistAlbums, String>),
    AlbumTracks(Result<ytdl::AlbumInfo, String>),
    ArtistTracks(Result<Vec<ytdl::SearchItem>, String>),
}

struct YoutubeUpdate {
    request_id: u64,
    payload: YoutubePayload,
}

enum YoutubeAction {
    Search,
    OpenArtist {
        artist_ref: String,
        artist_name: String,
    },
    OpenAlbum {
        album_id: String,
        title: String,
    },
    OpenArtistTracks {
        artist_name: String,
    },
    Back,
}

fn filter_param_summary(kind: FilterKind) -> Option<String> {
    let params = kind.params();
    if params.is_empty() {
        return None;
    }
    Some(
        params
            .iter()
            .map(|param| {
                if param.unit.is_empty() {
                    param.name.to_string()
                } else {
                    format!("{} ({})", param.name, param.unit)
                }
            })
            .collect::<Vec<_>>()
            .join(", "),
    )
}

impl PlayerApp {
    fn new(
        tx: mpsc::Sender<Command>,
        updates: mpsc::Receiver<Snapshot>,
        info_tx: mpsc::Sender<Result<FileInfo, String>>,
        info_updates: mpsc::Receiver<Result<FileInfo, String>>,
        radio_browser_updates: mpsc::Receiver<RadioBrowserUpdate>,
        radio_browser_tx: mpsc::Sender<RadioBrowserUpdate>,
        remote_browser_updates: mpsc::Receiver<Result<Vec<super::source::RemoteEntry>, String>>,
        remote_browser_tx: mpsc::Sender<Result<Vec<super::source::RemoteEntry>, String>>,
        notice_tx: mpsc::Sender<String>,
        notice_updates: mpsc::Receiver<String>,
    ) -> Self {
        let (output_devices_tx, output_devices_rx) = mpsc::channel();
        let (cast_devices_tx, cast_devices_rx) = mpsc::channel();
        let (soundfont_tx, soundfont_updates) = mpsc::channel();
        let (youtube_tx, youtube_updates) = mpsc::channel();
        Self {
            tx,
            updates,
            info_tx,
            info_updates,
            info_open: false,
            info: None,
            state: Snapshot::default(),
            selected: HashSet::new(),
            selection_anchor: None,
            search: String::new(),
            search_refine: String::new(),
            search_applied: String::new(),
            search_refine_applied: String::new(),
            search_paths_only: false,
            search_case_sensitive: false,
            search_results: Vec::new(),
            search_results_dirty: true,
            follow: true,
            scroll_to_current: false,
            playlist_scroll_rect: None,
            playlist_scroll_offset: 0.0,
            playlist_scroll_max: 0.0,
            about_open: false,
            codecs_open: false,
            features_open: false,
            radio_hidden_playlists_visible: false,
            output_device_open: false,
            equalizer_open: false,
            auto_mix_open: false,
            filter_open: false,
            filter_edit_index: 0,
            filters_help_open: false,
            filters_reference_open: false,
            shortcuts_open: false,
            taste_open: false,
            taste_duration: 20,
            taste_fade: 3,
            taste_looping: false,
            taste_source: None,
            taste_destination: None,
            rename_queue: None,
            url_dialog_open: false,
            url_input: String::new(),
            url_user: String::new(),
            url_password: String::new(),
            remote_browser_open: false,
            remote_browser_location: String::new(),
            remote_browser_entries: Vec::new(),
            remote_browser_selected: HashSet::new(),
            remote_browser_loading: false,
            remote_browser_error: None,
            remote_browser_search: String::new(),
            remote_browser_search_applied: String::new(),
            remote_browser_refine: String::new(),
            remote_browser_refine_applied: String::new(),
            remote_browser_paths_only: false,
            remote_browser_case_sensitive: false,
            remote_browser_updates,
            remote_browser_tx,
            playlist_browser_open: false,
            playlist_browser_items: Vec::new(),
            playlist_browser_results: Vec::new(),
            playlist_browser_results_dirty: true,
            playlist_browser_selected: HashSet::new(),
            playlist_browser_search: String::new(),
            playlist_browser_search_applied: String::new(),
            playlist_browser_refine: String::new(),
            playlist_browser_refine_applied: String::new(),
            playlist_browser_paths_only: false,
            playlist_browser_case_sensitive: false,
            radio_browser_open: false,
            radio_browser_continent: "Europe".to_string(),
            radio_browser_country: String::new(),
            radio_browser_language: String::new(),
            radio_browser_query: String::new(),
            radio_browser_countries: Vec::new(),
            radio_browser_languages: Vec::new(),
            radio_browser_loading: false,
            radio_browser_status: None,
            radio_browser_results: Vec::new(),
            radio_browser_updates,
            radio_browser_tx,
            youtube_open: false,
            youtube_query: String::new(),
            youtube_search_mode: YoutubeSearchMode::All,
            youtube_view: YoutubeView::Search,
            youtube_history: Vec::new(),
            youtube_loading: false,
            youtube_status: None,
            youtube_request_id: 0,
            youtube_search_results: None,
            youtube_artist_albums: None,
            youtube_album_info: None,
            youtube_artist_tracks: None,
            youtube_selected_tracks: HashSet::new(),
            youtube_destination: None,
            youtube_auth: super::youtube::auth_info().ok().flatten(),
            youtube_sign_in_requested: false,
            youtube_sign_out_requested: false,
            youtube_updates,
            youtube_tx,
            notice: None,
            notice_updates,
            notice_tx,
            output_devices: Vec::new(),
            output_device: None,
            output_devices_loaded: false,
            output_devices_loading: false,
            output_devices_rx,
            output_devices_tx,
            cast_devices: Vec::new(),
            cast_device: None,
            cast_devices_loaded: false,
            cast_devices_loading: false,
            cast_devices_rx,
            cast_devices_tx,
            soundfont_path: None,
            soundfont_loading: false,
            soundfont_updates,
            soundfont_tx,
            position_updated_at: Instant::now(),
            last_local_dir: None,
            last_remote_location: String::new(),
        }
    }

    fn send(&mut self, command: Command) {
        if self.taste_open && command_closes_taste(&command) {
            self.taste_open = false;
            let _ = self.tx.send(Command::TasteStop);
        }
        let _ = self.tx.send(command);
    }

    /// Re-enumerates the output devices in the background.  Expensive on ALSA,
    /// so it only runs when the window is first opened or on explicit refresh.
    fn refresh_output_devices(&mut self) {
        if self.output_devices_loading {
            return;
        }
        self.output_devices_loading = true;
        let tx = self.output_devices_tx.clone();
        thread::spawn(move || {
            let _ = tx.send(super::audio_output::list_output_devices());
        });
    }

    /// Browses the local network for Google Cast receivers (TVs, Android TV
    /// boxes, Chromecast, Google Home, ...).  Runs in the background because
    /// mDNS discovery takes a couple of seconds.
    fn refresh_cast_devices(&mut self) {
        if self.cast_devices_loading {
            return;
        }
        self.cast_devices_loading = true;
        let tx = self.cast_devices_tx.clone();
        thread::spawn(move || {
            let devices = super::cast::discover_cast_devices(Duration::from_secs(2));
            let _ = tx.send(devices);
        });
    }

    /// Opens a chooser for the SoundFont used by MIDI playback, then loads and
    /// validates it in the background so the GUI stays responsive.
    fn choose_soundfont(&mut self) {
        let Some(path) = self
            .local_file_dialog()
            .add_filter("SoundFont 2", &["sf2"])
            .pick_file()
        else {
            return;
        };
        self.remember_local_path(&path, false);
        self.load_soundfont(path);
    }

    /// Loads and validates `path` in the background so the GUI stays
    /// responsive while a large bank is parsed.
    fn load_soundfont(&mut self, path: PathBuf) {
        if self.soundfont_loading {
            return;
        }
        self.soundfont_loading = true;
        let tx = self.soundfont_tx.clone();
        thread::spawn(move || {
            let result = super::tracker_support::select_soundfont(&path)
                .map(|()| path)
                .map_err(|error| error.to_string());
            let _ = tx.send(result);
        });
    }

    /// Restores the automatic SoundFont search for MIDI playback.
    fn use_default_soundfont(&mut self) {
        if self.soundfont_loading {
            return;
        }
        super::tracker_support::reset_soundfont();
        self.soundfont_path = None;
        self.send(Command::SoundfontChanged);
        self.notice = Some("MIDI playback now uses the default SoundFont search.".to_string());
    }

    fn active_queue(&self) -> u64 {
        self.state.active_queue
    }

    fn youtube_sign_in(&mut self) {
        match super::youtube::sign_in() {
            Ok(super::youtube::SignInOutcome::SignedIn(info)) => {
                self.youtube_auth = Some(info);
                self.notice = Some(
                    "YouTube sign-in saved. Cookies were stored in the TeMS Player settings folder."
                        .to_string(),
                );
            }
            Ok(super::youtube::SignInOutcome::Cancelled) => {
                self.notice = Some("YouTube sign-in cancelled.".to_string());
            }
            Err(error) => {
                self.notice = Some(format!("YouTube sign-in failed: {error:#}"));
            }
        }
    }

    fn youtube_sign_out(&mut self) {
        match super::youtube::clear_auth() {
            Ok(()) => {
                self.youtube_auth = None;
                self.notice = Some("Signed out of YouTube; saved cookies were removed.".to_string());
            }
            Err(error) => {
                self.notice = Some(format!("Could not remove YouTube cookies: {error:#}"));
            }
        }
    }

    fn youtube_start_search(&mut self) {
        let query = self.youtube_query.trim().to_string();
        if query.is_empty() {
            self.youtube_status = Some("Enter a title, album or artist name.".to_string());
            return;
        }
        self.youtube_view = YoutubeView::Search;
        self.youtube_history.clear();
        self.youtube_selected_tracks.clear();
        self.youtube_search_results = None;
        self.youtube_request_id = self.youtube_request_id.wrapping_add(1);
        let request_id = self.youtube_request_id;
        self.youtube_loading = true;
        self.youtube_status = Some(format!("Searching for \"{query}\"…"));
        spawn_youtube_search(
            self.youtube_tx.clone(),
            request_id,
            query,
            self.youtube_search_mode.kind(),
            YOUTUBE_SEARCH_LIMIT,
        );
    }

    fn youtube_navigate(&mut self, view: YoutubeView, remember: bool) {
        if remember {
            self.youtube_history.push(self.youtube_view.clone());
        }
        self.youtube_view = view.clone();
        self.youtube_selected_tracks.clear();
        self.youtube_request_id = self.youtube_request_id.wrapping_add(1);
        let request_id = self.youtube_request_id;
        let tx = self.youtube_tx.clone();
        if matches!(view, YoutubeView::Search) {
            self.youtube_loading = false;
            return;
        }
        self.youtube_loading = true;
        match view {
            YoutubeView::ArtistAlbums {
                artist_ref,
                artist_name,
            } => {
                self.youtube_artist_albums = None;
                self.youtube_status = Some(format!("Loading albums of {artist_name}…"));
                spawn_youtube_artist_albums(tx, request_id, artist_ref);
            }
            YoutubeView::AlbumTracks { album_id, title } => {
                self.youtube_album_info = None;
                self.youtube_status = Some(format!("Loading tracks of {title}…"));
                spawn_youtube_album_tracks(tx, request_id, album_id);
            }
            YoutubeView::ArtistTracks { artist_name } => {
                self.youtube_artist_tracks = None;
                self.youtube_status = Some(format!("Loading tracks by {artist_name}…"));
                spawn_youtube_artist_tracks(
                    tx,
                    request_id,
                    artist_name,
                    YOUTUBE_ARTIST_TRACKS_LIMIT,
                );
            }
            YoutubeView::Search => unreachable!(),
        }
    }

    fn youtube_go_back(&mut self) {
        if let Some(previous) = self.youtube_history.pop() {
            self.youtube_navigate(previous, false);
        }
    }

    /// Returns the scroll offset to apply this frame when a playlist row is
    /// dragged near the top or bottom of the visible playlist.
    fn playlist_drag_autoscroll_offset(&self, ctx: &egui::Context) -> Option<f32> {
        if !egui::DragAndDrop::has_payload_of_type::<PlaylistDrag>(ctx) {
            return None;
        }
        let rect = self.playlist_scroll_rect?;
        let (pointer, primary_down, dt) = ctx.input(|input| {
            (
                input
                    .pointer
                    .interact_pos()
                    .or_else(|| input.pointer.latest_pos()),
                input.pointer.primary_down(),
                input.stable_dt.clamp(0.0, 0.1),
            )
        });
        if !primary_down {
            return None;
        }
        let pointer = pointer?;
        if pointer.x < rect.left() - 80.0 || pointer.x > rect.right() + 80.0 {
            return None;
        }
        let delta = playlist_drag_autoscroll_delta(pointer.y, rect.top(), rect.bottom(), dt);
        if delta == 0.0 {
            return None;
        }
        let offset = (self.playlist_scroll_offset + delta).clamp(0.0, self.playlist_scroll_max);
        ((offset - self.playlist_scroll_offset).abs() >= 0.01).then_some(offset)
    }

    /// Display label for a queue id, falling back to its stable number when
    /// the snapshot has not arrived yet.
    fn queue_label(&self, id: u64) -> String {
        self.state
            .queues
            .iter()
            .find(|queue| queue.id == id)
            .map(QueueInfo::label)
            .unwrap_or_else(|| format!("Playlist {}", id + 1))
    }

    /// Replaces the active filter chain and keeps the editor index valid.
    fn set_filter_chain(&mut self, chain: FilterChain) {
        let chain = chain.sanitized();
        if chain.is_empty() {
            self.filter_open = false;
            self.filter_edit_index = 0;
        } else if self.filter_edit_index >= chain.len() {
            self.filter_edit_index = chain.len() - 1;
        }
        self.state.filter = chain.clone();
        self.send(Command::Filter(chain));
    }

    /// Adds `kind` to the chain if needed. `open_settings` also opens the
    /// parameter window, which is what the Audio menu entries do.
    fn activate_filter(&mut self, kind: FilterKind, open_settings: bool) {
        if kind == FilterKind::None {
            self.clear_filters();
            return;
        }
        let mut chain = self.state.filter.clone();
        let index = chain.add(kind);
        self.set_filter_chain(chain);
        self.filter_edit_index = index.min(self.state.filter.len().saturating_sub(1));
        if open_settings && !self.state.filter.is_empty() {
            self.filter_open = true;
        }
    }

    fn clear_filters(&mut self) {
        self.set_filter_chain(FilterChain::default());
    }

    fn toggle_effects(&mut self) {
        let mut chain = self.state.filter.clone();
        chain.effects_enabled = !chain.effects_enabled;
        self.set_filter_chain(chain);
    }

    fn open_filter_settings(&mut self, index: Option<usize>) {
        if let Some(index) = index {
            self.filter_edit_index = index;
        }
        if !self.state.filter.is_empty() {
            self.filter_open = true;
        }
    }

    fn rebuild_search_results(&mut self) {
        self.search_results_dirty = false;
        self.search_results = build_search_results(
            &self.state.playlist,
            self.state.current,
            &self.search_applied,
            &self.search_refine_applied,
            self.search_paths_only,
            self.search_case_sensitive,
        );
    }

    fn load_remote_directory(&mut self, location: String) {
        let location = location.trim().to_string();
        if location.is_empty() {
            return;
        }
        let url =
            match super::source::with_credentials(&location, &self.url_user, &self.url_password) {
                Ok(url) if super::source::is_remote_file_source(Path::new(&url)) => url,
                Ok(_) => {
                    self.remote_browser_error =
                        Some("Browse requires an SFTP or WebDAV URL".to_string());
                    return;
                }
                Err(error) => {
                    self.remote_browser_error = Some(error.to_string());
                    return;
                }
            };
        self.remote_browser_location = url.clone();
        self.last_remote_location = location;
        self.remote_browser_loading = true;
        self.remote_browser_error = None;
        self.remote_browser_selected.clear();
        let tx = self.remote_browser_tx.clone();
        thread::spawn(move || {
            let result = super::source::list_remote_directory(Path::new(&url))
                .map_err(|error| error.to_string());
            let _ = tx.send(result);
        });
    }

    /// Opens the URL dialog, prefilling it with the last remote location used
    /// during this session when the input is currently empty.
    fn open_url_dialog(&mut self) {
        if self.url_input.trim().is_empty() && !self.last_remote_location.is_empty() {
            self.url_input = self.last_remote_location.clone();
        }
        self.url_dialog_open = true;
    }

    /// Starts a local file chooser in the directory of the last selection.
    fn local_file_dialog(&self) -> rfd::FileDialog {
        let mut dialog = rfd::FileDialog::new();
        if let Some(directory) = &self.last_local_dir {
            if directory.is_dir() {
                dialog = dialog.set_directory(directory);
            }
        }
        dialog
    }

    /// Remembers the directory to use for the next local chooser.  For a
    /// folder, the chosen folder itself is remembered; for a file, its parent
    /// directory is.
    fn remember_local_path(&mut self, path: &Path, is_folder: bool) {
        let directory = if is_folder {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        if !directory.as_os_str().is_empty() {
            self.last_local_dir = Some(directory.to_path_buf());
        }
    }

    fn add_dialog(&mut self, mode: InsertMode, kind: AddKind) {
        // Opening individual files should start playback; playlists, folders
        // and remote collections are only loaded.
        let autoplay = mode == InsertMode::Replace && kind == AddKind::Files;
        let queue = self.active_queue();
        let paths = match kind {
            AddKind::Files => self.local_file_dialog().pick_files().unwrap_or_default(),
            AddKind::Playlist => self
                .local_file_dialog()
                .add_filter("Playlists", &["m3u", "m3u8", "xspf"])
                .pick_file()
                .into_iter()
                .collect(),
            AddKind::Folder => self
                .local_file_dialog()
                .pick_folder()
                .map(|path| vec![path])
                .unwrap_or_default(),
        };
        if let Some(first) = paths.first() {
            self.remember_local_path(first, kind == AddKind::Folder);
        }
        if !paths.is_empty() {
            let tx = self.tx.clone();
            thread::spawn(move || {
                let paths: Vec<PlaylistItem> = match kind {
                    AddKind::Files => paths
                        .into_iter()
                        .filter(|path| path.is_file() && is_audio_file(path))
                        .map(|source| PlaylistItem::new(source, None))
                        .collect(),
                    AddKind::Folder => build_playlist(&Args {
                        files: Vec::new(),
                        directory: paths
                            .iter()
                            .map(|path| path.to_string_lossy().to_string())
                            .collect(),
                        m3u: Vec::new(),
                        console: false,
                    })
                    .unwrap_or_default()
                    .into_iter()
                    .map(|source| PlaylistItem::new(source, None))
                    .collect(),
                    AddKind::Playlist => paths
                        .into_iter()
                        .flat_map(|path| read_playlist_items(&path))
                        .collect(),
                };
                let _ = tx.send(Command::Add(queue, paths, mode, autoplay));
            });
        }
    }
}

fn remote_parent_location(source: &str) -> Option<String> {
    let mut url = url::Url::parse(source).ok()?;
    if url.path() == "/" || url.path().is_empty() {
        return None;
    }
    {
        let mut segments = url.path_segments_mut().ok()?;
        segments.pop_if_empty().pop();
        // Keep the trailing slash so the resulting URL is still treated as a
        // directory when it is loaded again.
        segments.push("");
    }
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}

fn spawn_remote_add(
    tx: mpsc::Sender<Command>,
    queue: u64,
    entries: Vec<super::source::RemoteEntry>,
    mode: InsertMode,
) {
    thread::spawn(move || {
        let mut items = Vec::new();
        for entry in entries {
            if entry.is_directory {
                if let Ok(paths) = super::collect_remote_audio_paths(&entry.source) {
                    items.extend(
                        paths
                            .into_iter()
                            .map(|source| PlaylistItem::new(source, None)),
                    );
                }
            } else if is_audio_file(&entry.source) {
                items.push(PlaylistItem::new(entry.source, None));
            }
        }
        if items.is_empty() {
            return;
        }
        let command = match mode {
            InsertMode::AfterCurrent => Command::AddAfterCurrent(queue, items),
            InsertMode::Replace | InsertMode::Append | InsertMode::Prepend => {
                Command::Add(queue, items, mode, false)
            }
        };
        let _ = tx.send(command);
    });
}

fn spawn_youtube_search(
    tx: mpsc::Sender<YoutubeUpdate>,
    request_id: u64,
    query: String,
    kind: Option<ytdl::SearchKind>,
    limit: usize,
) {
    thread::spawn(move || {
        let payload = YoutubePayload::Search(
            super::youtube::search_music(&query, kind, limit).map_err(|error| format!("{error:#}")),
        );
        let _ = tx.send(YoutubeUpdate {
            request_id,
            payload,
        });
    });
}

fn spawn_youtube_artist_albums(
    tx: mpsc::Sender<YoutubeUpdate>,
    request_id: u64,
    artist_ref: String,
) {
    thread::spawn(move || {
        let payload = YoutubePayload::ArtistAlbums(
            super::youtube::artist_albums(&artist_ref).map_err(|error| format!("{error:#}")),
        );
        let _ = tx.send(YoutubeUpdate {
            request_id,
            payload,
        });
    });
}

fn spawn_youtube_album_tracks(tx: mpsc::Sender<YoutubeUpdate>, request_id: u64, album_id: String) {
    thread::spawn(move || {
        let payload = YoutubePayload::AlbumTracks(
            super::youtube::album_info(&album_id).map_err(|error| format!("{error:#}")),
        );
        let _ = tx.send(YoutubeUpdate {
            request_id,
            payload,
        });
    });
}

fn spawn_youtube_artist_tracks(
    tx: mpsc::Sender<YoutubeUpdate>,
    request_id: u64,
    artist_name: String,
    limit: usize,
) {
    thread::spawn(move || {
        let payload = YoutubePayload::ArtistTracks(
            super::youtube::artist_tracks(&artist_name, limit)
                .map_err(|error| format!("{error:#}")),
        );
        let _ = tx.send(YoutubeUpdate {
            request_id,
            payload,
        });
    });
}

fn youtube_artists_text(artists: &[String]) -> String {
    artists
        .iter()
        .map(|artist| artist.trim())
        .filter(|artist| !artist.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn youtube_track_label(title: &str, artists: &[String], fallback: &str) -> String {
    let title = title.trim();
    let artists = youtube_artists_text(artists);
    match (title.is_empty(), artists.is_empty()) {
        (true, true) => fallback.to_string(),
        (true, false) => artists,
        (false, true) => title.to_string(),
        (false, false) => format!("{artists} - {title}"),
    }
}

fn youtube_search_playlist_item(item: &ytdl::SearchItem) -> Option<PlaylistItem> {
    let video_id = item.video_id.as_deref()?;
    Some(PlaylistItem::new(
        super::youtube::watch_source(video_id),
        Some(youtube_track_label(&item.title, &item.artists, video_id)),
    ))
}

fn youtube_album_track_playlist_item(track: &ytdl::AlbumTrack) -> PlaylistItem {
    PlaylistItem::new(
        super::youtube::watch_source(&track.video_id),
        Some(youtube_track_label(
            &track.title,
            &track.artists,
            &track.video_id,
        )),
    )
}

fn youtube_selectable_track(
    ui: &mut egui::Ui,
    video_id: &str,
    label: String,
    selected: &mut HashSet<String>,
) {
    let response = ui.add_sized(
        [ui.available_width(), 24.0],
        egui::Button::new(label)
            .frame(false)
            .selected(selected.contains(video_id))
            .wrap_mode(egui::TextWrapMode::Truncate)
            .sense(egui::Sense::click()),
    );
    if response.clicked() {
        if ui.input(|input| input.modifiers.ctrl || input.modifiers.command) {
            if !selected.insert(video_id.to_string()) {
                selected.remove(video_id);
            }
        } else {
            selected.clear();
            selected.insert(video_id.to_string());
        }
    }
}

/// Draws the search/refine controls for a browser list.  Returns `true` when
/// the active filter changed and the cached result list needs to be rebuilt.
fn browser_search_controls(
    ui: &mut egui::Ui,
    item_count: usize,
    search: &mut String,
    search_applied: &mut String,
    refine: &mut String,
    refine_applied: &mut String,
    paths_only: &mut bool,
    case_sensitive: &mut bool,
) -> bool {
    let live_search = item_count <= LIVE_SEARCH_LIMIT;
    let mut changed = false;
    let mut apply_search = false;
    let mut reset = false;
    ui.horizontal(|ui| {
        ui.label("Search");
        let response = ui.add(egui::TextEdit::singleline(search).desired_width(220.0));
        if live_search && response.changed() && *search_applied != *search {
            *search_applied = search.clone();
            changed = true;
        }
        if ui.button("Search").clicked() {
            apply_search = true;
        }
        if ui.button("Reset").clicked() {
            reset = true;
        }
        if ui.checkbox(paths_only, "Paths only").changed() {
            changed = true;
        }
        if ui.checkbox(case_sensitive, "Case sensitive").changed() {
            changed = true;
        }
        if !live_search {
            ui.label(
                egui::RichText::new("Auto-search disabled above 10,000 tracks")
                    .small()
                    .weak(),
            );
        }
    });
    let mut apply_refine = false;
    let mut clear_refine = false;
    ui.horizontal(|ui| {
        ui.label("Refine");
        let response = ui.add(egui::TextEdit::singleline(refine).desired_width(220.0));
        if live_search && response.changed() && *refine_applied != *refine {
            *refine_applied = refine.clone();
            changed = true;
        }
        if ui.button("Refine").clicked() {
            apply_refine = true;
        }
        if ui.button("Clear refine").clicked() {
            clear_refine = true;
        }
    });
    if apply_search && *search_applied != *search {
        *search_applied = search.clone();
        changed = true;
    }
    if apply_refine && *refine_applied != *refine {
        *refine_applied = refine.clone();
        changed = true;
    }
    if clear_refine && (!refine.is_empty() || !refine_applied.is_empty()) {
        refine.clear();
        refine_applied.clear();
        changed = true;
    }
    if reset
        && (!search.is_empty()
            || !search_applied.is_empty()
            || !refine.is_empty()
            || !refine_applied.is_empty())
    {
        search.clear();
        search_applied.clear();
        refine.clear();
        refine_applied.clear();
        changed = true;
    }
    changed
}

fn spawn_radio_browser_filters(tx: mpsc::Sender<RadioBrowserUpdate>) {
    thread::spawn(move || {
        let result = (|| -> std::result::Result<_, String> {
            let api = RadioBrowserAPI::new().map_err(|error| error.to_string())?;
            let countries = api
                .get_countries()
                .hidebroken(true)
                .limit("300")
                .send()
                .map_err(|error| error.to_string())?
                .into_iter()
                .map(|country| (country.iso_3166_1, country.name))
                .collect::<Vec<_>>();
            let languages = api
                .get_languages()
                .hidebroken(true)
                .limit("500")
                .send()
                .map_err(|error| error.to_string())?
                .into_iter()
                .map(|language| language.name)
                .collect::<Vec<_>>();
            Ok((countries, languages))
        })();
        match result {
            Ok((mut countries, mut languages)) => {
                countries.sort_by(|left, right| left.1.cmp(&right.1));
                languages.sort();
                let _ = tx.send(RadioBrowserUpdate::Filters {
                    countries,
                    languages,
                });
            }
            Err(error) => {
                let _ = tx.send(RadioBrowserUpdate::Results(Err(error)));
            }
        }
    });
}

fn spawn_radio_browser_search(
    tx: mpsc::Sender<RadioBrowserUpdate>,
    country: String,
    country_codes: Vec<String>,
    language: String,
    query: String,
) {
    thread::spawn(move || {
        let result = (|| -> std::result::Result<Vec<PlaylistItem>, String> {
            let api = RadioBrowserAPI::new().map_err(|error| error.to_string())?;
            let mut stations = Vec::new();
            if query.trim().is_empty() {
                for country_code in country_codes {
                    let mut offset = 0;
                    loop {
                        let search = api
                            .get_stations()
                            .hidebroken(true)
                            .countrycode(&country_code)
                            .offset(offset.to_string())
                            .limit("1000");
                        let page = if language.is_empty() {
                            search.send()
                        } else {
                            search.language(&language).send()
                        }
                        .map_err(|error| error.to_string())?;
                        if page.is_empty() {
                            break;
                        }
                        offset += page.len();
                        stations.extend(page);
                    }
                }
            } else {
                for field in ["name", "tag", "country", "state", "language", "codec"] {
                    let search = match field {
                        "name" => api
                            .get_stations()
                            .hidebroken(true)
                            .name(query.trim())
                            .limit("5000"),
                        "tag" => api
                            .get_stations()
                            .hidebroken(true)
                            .tag(query.trim())
                            .limit("5000"),
                        "country" => api
                            .get_stations()
                            .hidebroken(true)
                            .country(query.trim())
                            .limit("5000"),
                        "state" => api
                            .get_stations()
                            .hidebroken(true)
                            .state(query.trim())
                            .limit("5000"),
                        "language" => api
                            .get_stations()
                            .hidebroken(true)
                            .language(query.trim())
                            .limit("5000"),
                        "codec" => api
                            .get_stations()
                            .hidebroken(true)
                            .codec(query.trim())
                            .limit("5000"),
                        _ => unreachable!(),
                    };
                    stations.extend(search.send().map_err(|error| error.to_string())?);
                }
            }
            let mut station_ids = HashSet::new();
            stations.retain(|station| station_ids.insert(station.stationuuid.clone()));
            let stations = stations.into_iter().filter(|station| {
                (country.is_empty() || station.countrycode == country)
                    && (language.is_empty()
                        || station
                            .language
                            .to_lowercase()
                            .contains(&language.to_lowercase()))
            });
            Ok(stations
                .filter_map(|station| {
                    let stream_url = if station.url_resolved.trim().is_empty() {
                        station.url
                    } else {
                        station.url_resolved
                    };
                    (stream_url.starts_with("http://") || stream_url.starts_with("https://")).then(
                        || {
                            PlaylistItem::new(
                                PathBuf::from(stream_url),
                                Some(station.name.trim().to_string()),
                            )
                        },
                    )
                })
                .filter(|station| {
                    station
                        .display_name
                        .as_ref()
                        .is_some_and(|name| !name.is_empty())
                })
                .collect())
        })();
        let _ = tx.send(RadioBrowserUpdate::Results(result));
    });
}

fn countries_for_continent(
    countries: &[(String, String)],
    continent: &str,
) -> Vec<(String, String)> {
    countries
        .iter()
        .filter(|(code, _)| match continent {
            "Africa" => matches!(
                code.as_str(),
                "DZ" | "AO"
                    | "BJ"
                    | "BW"
                    | "BF"
                    | "BI"
                    | "CV"
                    | "CM"
                    | "CF"
                    | "TD"
                    | "KM"
                    | "CG"
                    | "CD"
                    | "CI"
                    | "DJ"
                    | "EG"
                    | "GQ"
                    | "ER"
                    | "SZ"
                    | "ET"
                    | "GA"
                    | "GM"
                    | "GH"
                    | "GN"
                    | "GW"
                    | "KE"
                    | "LS"
                    | "LR"
                    | "LY"
                    | "MG"
                    | "MW"
                    | "ML"
                    | "MR"
                    | "MU"
                    | "YT"
                    | "MA"
                    | "MZ"
                    | "NA"
                    | "NE"
                    | "NG"
                    | "RE"
                    | "RW"
                    | "SH"
                    | "ST"
                    | "SN"
                    | "SC"
                    | "SL"
                    | "SO"
                    | "ZA"
                    | "SS"
                    | "SD"
                    | "TZ"
                    | "TG"
                    | "TN"
                    | "UG"
                    | "EH"
                    | "ZM"
                    | "ZW"
            ),
            "Asia" => matches!(
                code.as_str(),
                "AF" | "AM"
                    | "AZ"
                    | "BH"
                    | "BD"
                    | "BT"
                    | "BN"
                    | "KH"
                    | "CN"
                    | "CY"
                    | "GE"
                    | "HK"
                    | "IN"
                    | "ID"
                    | "IR"
                    | "IQ"
                    | "IL"
                    | "JP"
                    | "JO"
                    | "KZ"
                    | "KW"
                    | "KG"
                    | "LA"
                    | "LB"
                    | "MO"
                    | "MY"
                    | "MV"
                    | "MN"
                    | "MM"
                    | "NP"
                    | "KP"
                    | "OM"
                    | "PK"
                    | "PS"
                    | "PH"
                    | "QA"
                    | "SA"
                    | "SG"
                    | "KR"
                    | "LK"
                    | "SY"
                    | "TW"
                    | "TJ"
                    | "TH"
                    | "TL"
                    | "TR"
                    | "TM"
                    | "AE"
                    | "UZ"
                    | "VN"
                    | "YE"
            ),
            "Europe" => matches!(
                code.as_str(),
                "AL" | "AD"
                    | "AT"
                    | "BY"
                    | "BE"
                    | "BA"
                    | "BG"
                    | "HR"
                    | "CZ"
                    | "DK"
                    | "EE"
                    | "FO"
                    | "FI"
                    | "FR"
                    | "DE"
                    | "GI"
                    | "GR"
                    | "GG"
                    | "HU"
                    | "IS"
                    | "IE"
                    | "IM"
                    | "IT"
                    | "JE"
                    | "XK"
                    | "LV"
                    | "LI"
                    | "LT"
                    | "LU"
                    | "MT"
                    | "MD"
                    | "MC"
                    | "ME"
                    | "NL"
                    | "MK"
                    | "NO"
                    | "PL"
                    | "PT"
                    | "RO"
                    | "RU"
                    | "SM"
                    | "RS"
                    | "SK"
                    | "SI"
                    | "ES"
                    | "SJ"
                    | "SE"
                    | "CH"
                    | "UA"
                    | "GB"
                    | "VA"
            ),
            "North America" => matches!(
                code.as_str(),
                "AI" | "AG"
                    | "AW"
                    | "BS"
                    | "BB"
                    | "BZ"
                    | "BM"
                    | "BQ"
                    | "VG"
                    | "CA"
                    | "KY"
                    | "CR"
                    | "CU"
                    | "CW"
                    | "DM"
                    | "DO"
                    | "SV"
                    | "GL"
                    | "GD"
                    | "GP"
                    | "GT"
                    | "HT"
                    | "HN"
                    | "JM"
                    | "MQ"
                    | "MX"
                    | "MS"
                    | "NI"
                    | "PA"
                    | "PR"
                    | "BL"
                    | "KN"
                    | "LC"
                    | "MF"
                    | "PM"
                    | "VC"
                    | "SX"
                    | "TT"
                    | "TC"
                    | "US"
                    | "VI"
            ),
            "Oceania" => matches!(
                code.as_str(),
                "AS" | "AU"
                    | "CK"
                    | "FJ"
                    | "PF"
                    | "GU"
                    | "KI"
                    | "MH"
                    | "FM"
                    | "NR"
                    | "NC"
                    | "NZ"
                    | "NU"
                    | "NF"
                    | "MP"
                    | "PW"
                    | "PG"
                    | "PN"
                    | "WS"
                    | "SB"
                    | "TK"
                    | "TO"
                    | "TV"
                    | "VU"
                    | "WF"
            ),
            "South America" => matches!(
                code.as_str(),
                "AR" | "BO"
                    | "BR"
                    | "CL"
                    | "CO"
                    | "EC"
                    | "FK"
                    | "GF"
                    | "GY"
                    | "PY"
                    | "PE"
                    | "SR"
                    | "UY"
                    | "VE"
            ),
            _ => false,
        })
        .cloned()
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum AddKind {
    Files,
    Playlist,
    Folder,
}

impl PlayerApp {
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let events = ctx.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => Some((*key, *modifiers)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        for (key, modifiers) in events {
            let alt_only = modifiers.alt && !modifiers.ctrl && !modifiers.command;
            let plain = !modifiers.alt && !modifiers.ctrl && !modifiers.command;
            let handled = if alt_only {
                match key {
                    egui::Key::U => {
                        self.open_url_dialog();
                        true
                    }
                    egui::Key::F => {
                        self.add_dialog(InsertMode::Replace, AddKind::Files);
                        true
                    }
                    egui::Key::D => {
                        self.add_dialog(InsertMode::Replace, AddKind::Folder);
                        true
                    }
                    egui::Key::C => {
                        let queue = self.active_queue();
                        self.send(Command::Clear(queue));
                        true
                    }
                    egui::Key::T => {
                        self.toggle_effects();
                        true
                    }
                    egui::Key::M => {
                        let fullscreen =
                            ctx.input(|input| input.viewport().fullscreen.unwrap_or(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
                        true
                    }
                    egui::Key::R => {
                        self.radio_hidden_playlists_visible =
                            !self.radio_hidden_playlists_visible;
                        true
                    }
                    _ => false,
                }
            } else if plain {
                match key {
                    egui::Key::Equals if modifiers.shift => {
                        self.send(Command::Volume((self.state.volume + 0.01).min(2.0)));
                        true
                    }
                    egui::Key::Plus | egui::Key::Equals if modifiers.shift => {
                        self.send(Command::Volume((self.state.volume + 0.01).min(2.0)));
                        true
                    }
                    egui::Key::Plus => {
                        self.send(Command::Volume((self.state.volume + 0.01).min(2.0)));
                        true
                    }
                    egui::Key::Minus => {
                        self.send(Command::Volume((self.state.volume - 0.01).max(0.0)));
                        true
                    }
                    egui::Key::Equals => {
                        self.send(Command::Volume(1.0));
                        true
                    }
                    egui::Key::N => {
                        self.send(Command::Next);
                        true
                    }
                    egui::Key::P if modifiers.shift => {
                        let index = self
                            .state
                            .current
                            .or(self.state.upcoming)
                            .or_else(|| self.selected.iter().copied().min())
                            .unwrap_or(0)
                            .min(self.state.playlist.len().saturating_sub(1));
                        if !self.state.playlist.is_empty() {
                            let queue = self.active_queue();
                            self.send(Command::Play(queue, index));
                        }
                        true
                    }
                    egui::Key::P => {
                        self.send(Command::Previous);
                        true
                    }
                    egui::Key::S if modifiers.shift => {
                        self.send(Command::Stop);
                        true
                    }
                    egui::Key::S => {
                        self.send(Command::Shuffle);
                        true
                    }
                    egui::Key::ArrowRight => {
                        let target = self.state.position + 5.0;
                        self.send(Command::Seek(if self.state.duration > 0.0 {
                            target.min(self.state.duration)
                        } else {
                            target
                        }));
                        true
                    }
                    egui::Key::ArrowLeft => {
                        self.send(Command::Seek((self.state.position - 5.0).max(0.0)));
                        true
                    }
                    egui::Key::Space => {
                        if self.state.current.is_some() {
                            self.send(Command::TogglePause);
                        } else if !self.state.playlist.is_empty() {
                            let index = self
                                .state
                                .upcoming
                                .filter(|index| *index < self.state.playlist.len())
                                .or_else(|| self.selected.iter().copied().min())
                                .unwrap_or(0)
                                .min(self.state.playlist.len() - 1);
                            let queue = self.active_queue();
                            self.send(Command::Play(queue, index));
                        }
                        true
                    }
                    egui::Key::F => {
                        self.follow = !self.follow;
                        if self.follow {
                            self.scroll_to_current = true;
                        }
                        true
                    }
                    _ => false,
                }
            } else {
                false
            };
            if handled {
                ctx.input_mut(|input| {
                    input.consume_key(modifiers, key);
                });
            }
        }
    }
}

impl eframe::App for PlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_shortcuts(ctx);
        let mut received_update = false;
        while let Ok(devices) = self.output_devices_rx.try_recv() {
            self.output_devices = devices;
            self.output_devices_loaded = true;
            self.output_devices_loading = false;
            received_update = true;
        }
        while let Ok(devices) = self.cast_devices_rx.try_recv() {
            self.cast_devices = devices;
            self.cast_devices_loaded = true;
            self.cast_devices_loading = false;
            received_update = true;
        }
        while let Ok(result) = self.soundfont_updates.try_recv() {
            self.soundfont_loading = false;
            match result {
                Ok(path) => {
                    self.soundfont_path = Some(path);
                    self.send(Command::SoundfontChanged);
                    self.notice = Some(
                        "MIDI SoundFont changed. It applies to MIDI files decoded from now on."
                            .to_string(),
                    );
                }
                Err(error) => {
                    self.notice = Some(format!("Could not load SoundFont: {error}"));
                }
            }
            received_update = true;
        }
        while let Ok(update) = self.radio_browser_updates.try_recv() {
            received_update = true;
            match update {
                RadioBrowserUpdate::Filters {
                    countries,
                    languages,
                } => {
                    self.radio_browser_countries = countries;
                    self.radio_browser_languages = languages;
                    self.radio_browser_loading = false;
                    self.radio_browser_status = None;
                }
                RadioBrowserUpdate::Results(result) => {
                    self.radio_browser_loading = false;
                    match result {
                        Ok(results) => {
                            self.radio_browser_status =
                                Some(format!("{} stations found.", results.len()));
                            self.radio_browser_results = results;
                        }
                        Err(error) => self.radio_browser_status = Some(error),
                    }
                }
            }
        }
        while let Ok(update) = self.youtube_updates.try_recv() {
            received_update = true;
            if update.request_id != self.youtube_request_id {
                continue;
            }
            self.youtube_loading = false;
            match update.payload {
                YoutubePayload::Search(result) => match result {
                    Ok(results) => {
                        let count = results
                            .items
                            .iter()
                            .filter(|item| {
                                matches!(
                                    item.kind,
                                    ytdl::SearchKind::Song
                                        | ytdl::SearchKind::Video
                                        | ytdl::SearchKind::Album
                                        | ytdl::SearchKind::Artist
                                )
                            })
                            .count();
                        self.youtube_status = Some(format!(
                            "{count} result{}.",
                            if count == 1 { "" } else { "s" }
                        ));
                        self.youtube_search_results = Some(results);
                    }
                    Err(error) => {
                        self.youtube_search_results = None;
                        self.youtube_status = Some(error);
                    }
                },
                YoutubePayload::ArtistAlbums(result) => match result {
                    Ok(albums) => {
                        let count = albums.albums.len();
                        self.youtube_status = Some(format!(
                            "{count} album{}.",
                            if count == 1 { "" } else { "s" }
                        ));
                        self.youtube_artist_albums = Some(albums);
                    }
                    Err(error) => {
                        self.youtube_artist_albums = None;
                        self.youtube_status = Some(error);
                    }
                },
                YoutubePayload::AlbumTracks(result) => match result {
                    Ok(info) => {
                        let count = info.tracks.len();
                        self.youtube_status = Some(format!(
                            "{count} track{}.",
                            if count == 1 { "" } else { "s" }
                        ));
                        self.youtube_album_info = Some(info);
                    }
                    Err(error) => {
                        self.youtube_album_info = None;
                        self.youtube_status = Some(error);
                    }
                },
                YoutubePayload::ArtistTracks(result) => match result {
                    Ok(tracks) => {
                        let count = tracks.len();
                        self.youtube_status = Some(format!(
                            "{count} track{}.",
                            if count == 1 { "" } else { "s" }
                        ));
                        self.youtube_artist_tracks = Some(tracks);
                    }
                    Err(error) => {
                        self.youtube_artist_tracks = None;
                        self.youtube_status = Some(error);
                    }
                },
            }
        }
        while let Ok(result) = self.remote_browser_updates.try_recv() {
            self.remote_browser_loading = false;
            match result {
                Ok(entries) => {
                    self.remote_browser_entries = entries;
                    self.remote_browser_selected.clear();
                    self.remote_browser_error = None;
                }
                Err(error) => self.remote_browser_error = Some(error),
            }
            received_update = true;
        }
        while let Ok(info) = self.info_updates.try_recv() {
            self.info = Some(info);
            received_update = true;
        }
        while let Ok(notice) = self.notice_updates.try_recv() {
            self.notice = Some(notice);
            received_update = true;
        }
        while let Ok(snapshot) = self.updates.try_recv() {
            received_update = true;
            let queue_changed = self.state.active_queue != snapshot.active_queue;
            let current_track_changed = self.state.current != snapshot.current
                || self
                    .state
                    .current
                    .and_then(|index| self.state.playlist.get(index))
                    != snapshot
                        .current
                        .and_then(|index| snapshot.playlist.get(index));
            let playlist_changed =
                queue_changed || !Arc::ptr_eq(&self.state.playlist, &snapshot.playlist);
            if queue_changed {
                self.selected.clear();
                self.selection_anchor = None;
            }
            if playlist_changed || (current_track_changed && !self.search_applied.is_empty()) {
                self.search_results_dirty = true;
            }
            if self.follow
                && (current_track_changed || playlist_changed)
                && snapshot.current.is_some()
            {
                self.scroll_to_current = true;
            }
            if let Some(error) = snapshot.cast_error.clone() {
                if self.state.cast_error.as_deref() != Some(error.as_str()) {
                    self.notice = Some(error);
                }
            }
            if snapshot.casting_to.is_none() && self.state.casting_to.is_some() {
                self.cast_device = None;
            }
            self.state = snapshot;
            self.position_updated_at = Instant::now();
        }
        let dropped: Vec<PathBuf> = ctx
            .input(|input| input.raw.dropped_files.clone())
            .into_iter()
            .filter_map(|file| file.path)
            .collect();
        if !dropped.is_empty() {
            if self.taste_open {
                self.taste_open = false;
                let _ = self.tx.send(Command::TasteStop);
            }
            let tx = self.tx.clone();
            let queue = self.active_queue();
            thread::spawn(move || {
                let mut audio_paths: Vec<PlaylistItem> = Vec::new();
                for path in dropped {
                    if path.is_file() && is_audio_file(&path) {
                        audio_paths.push(PlaylistItem::new(path, None));
                    } else if path.is_file() && is_playlist_file(&path) {
                        audio_paths.extend(read_playlist_items(&path));
                    } else if path.is_dir() {
                        audio_paths.extend(
                            build_playlist(&Args {
                                files: Vec::new(),
                                directory: vec![path.to_string_lossy().to_string()],
                                m3u: Vec::new(),
                                console: false,
                            })
                            .unwrap_or_default()
                            .into_iter()
                            .map(|source| PlaylistItem::new(source, None)),
                        );
                    }
                }
                if !audio_paths.is_empty() {
                    let _ = tx.send(Command::Add(queue, audio_paths, InsertMode::Append, false));
                }
            });
        }
        self.selected
            .retain(|index| *index < self.state.playlist.len());
        if self
            .selection_anchor
            .is_some_and(|index| index >= self.state.playlist.len())
        {
            self.selection_anchor = None;
        }
        if self.state.current.is_some() && !self.state.paused {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if self.state.taste.active {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else if (self.info_open && self.info.is_none())
            || self.radio_browser_loading
            || self.remote_browser_loading
            || self.youtube_loading
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if received_update {
            ctx.request_repaint();
        }

        egui::TopBottomPanel::top("menu").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("Open URL or remote folder…").clicked() {
                        self.open_url_dialog();
                        ui.close_menu();
                    }
                    if ui.button("Open files…").clicked() {
                        self.add_dialog(InsertMode::Replace, AddKind::Files);
                        ui.close_menu();
                    }
                    if ui.button("Add files to end…").clicked() {
                        self.add_dialog(InsertMode::Append, AddKind::Files);
                        ui.close_menu();
                    }
                    if ui.button("Add files to beginning…").clicked() {
                        self.add_dialog(InsertMode::Prepend, AddKind::Files);
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Open playlist…").clicked() {
                        self.add_dialog(InsertMode::Replace, AddKind::Playlist);
                        ui.close_menu();
                    }
                    if ui.button("Add playlist to end…").clicked() {
                        self.add_dialog(InsertMode::Append, AddKind::Playlist);
                        ui.close_menu();
                    }
                    if ui.button("Add playlist to beginning…").clicked() {
                        self.add_dialog(InsertMode::Prepend, AddKind::Playlist);
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Open folder…").clicked() {
                        self.add_dialog(InsertMode::Replace, AddKind::Folder);
                        ui.close_menu();
                    }
                    if ui.button("Add folder to end…").clicked() {
                        self.add_dialog(InsertMode::Append, AddKind::Folder);
                        ui.close_menu();
                    }
                    if ui.button("Add folder to beginning…").clicked() {
                        self.add_dialog(InsertMode::Prepend, AddKind::Folder);
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Clear active playlist").clicked() {
                        let queue = self.active_queue();
                        self.send(Command::Clear(queue));
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Quit").clicked() {
                        self.send(Command::Quit);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                ui.menu_button("YouTube", |ui| {
                    if ui.button("Search…").clicked() {
                        self.youtube_open = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    let authenticated = self
                        .youtube_auth
                        .as_ref()
                        .is_some_and(|info| info.authenticated);
                    if authenticated {
                        let count = self
                            .youtube_auth
                            .as_ref()
                            .map(|info| info.cookie_count)
                            .unwrap_or(0);
                        ui.label(format!("Signed in ({count} cookies saved)"));
                        if ui.button("Sign out").clicked() {
                            self.youtube_sign_out_requested = true;
                            ui.close_menu();
                        }
                    } else {
                        ui.label("Not signed in");
                        if ui.button("Sign in…").clicked() {
                            self.youtube_sign_in_requested = true;
                            ui.close_menu();
                        }
                    }
                });
                ui.menu_button("Web radios", |ui| {
                    let mut playlists = Vec::new();
                    if self.radio_hidden_playlists_visible {
                        playlists.push(("Belgium", include_str!("../webradios/be.m3u")));
                        playlists.push(("France", include_str!("../webradios/fr.m3u")));
                    }
                    playlists.push(("MP3 misc", include_str!("../webradios/mp3.m3u")));
                    playlists.push(("AAC misc", include_str!("../webradios/aac.m3u")));
                    for (label, content) in playlists {
                        if ui.button(label).clicked() {
                            let items = parse_m3u(content, None);
                            let queue = self.active_queue();
                            self.send(Command::Add(queue, items, InsertMode::Replace, false));
                            ui.close_menu();
                        }
                    }
                    ui.separator();
                    if ui.button("Search on Radio Browser…").clicked() {
                        self.radio_browser_open = true;
                        if self.radio_browser_countries.is_empty() && !self.radio_browser_loading {
                            self.radio_browser_loading = true;
                            self.radio_browser_status = Some("Loading filters…".to_string());
                            spawn_radio_browser_filters(self.radio_browser_tx.clone());
                        }
                        ui.close_menu();
                    }
                });
                ui.menu_button("Audio", |ui| {
                    if ui
                        .button("Output device…")
                        .on_hover_text(
                            "Choose a local audio output device or a TV / Cast device",
                        )
                        .clicked()
                    {
                        self.output_device_open = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    ui.menu_button("MIDI SoundFont", |ui| {
                        let loading = self.soundfont_loading;
                        let mut reset = false;
                        ui.add_enabled_ui(!loading, |ui| {
                            if ui
                                .selectable_label(
                                    self.soundfont_path.is_none(),
                                    "Default (automatic search)",
                                )
                                .on_hover_text(
                                    "Use the first SoundFont found in the standard search paths",
                                )
                                .clicked()
                            {
                                reset = true;
                            }
                        });
                        if reset {
                            self.use_default_soundfont();
                            ui.close_menu();
                        }
                        let mut chosen_font = None;
                        let bundled = super::tracker_support::soundfonts_next_to_executable();
                        if !bundled.is_empty() {
                            ui.separator();
                            ui.add_enabled_ui(!loading, |ui| {
                                for path in bundled {
                                    let name = path
                                        .file_stem()
                                        .map(|stem| stem.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| path.to_string_lossy().into_owned());
                                    let selected =
                                        self.soundfont_path.as_deref() == Some(path.as_path());
                                    if ui
                                        .selectable_label(selected, name)
                                        .on_hover_text(path.display().to_string())
                                        .clicked()
                                    {
                                        chosen_font = Some(path);
                                    }
                                }
                            });
                        }
                        if let Some(path) = chosen_font {
                            self.load_soundfont(path);
                            ui.close_menu();
                        }
                        ui.separator();
                        match &self.soundfont_path {
                            Some(path) => {
                                let name = path
                                    .file_name()
                                    .map(|name| name.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| path.to_string_lossy().into_owned());
                                ui.label(egui::RichText::new(format!("Current: {name}")).weak())
                                    .on_hover_text(path.display().to_string());
                            }
                            None => {
                                ui.label(egui::RichText::new("Current: automatic").weak());
                            }
                        }
                        if loading {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new());
                                ui.label(egui::RichText::new("Loading SoundFont…").weak());
                            });
                        }
                        if ui
                            .add_enabled(!loading, egui::Button::new("Choose SF2 file…"))
                            .on_hover_text("Select the SoundFont used to play MIDI files")
                            .clicked()
                        {
                            self.choose_soundfont();
                            ui.close_menu();
                        }
                    });
                    ui.separator();
                    if ui.button("Equalizer…").clicked() {
                        self.equalizer_open = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui
                        .button("Clear filters (normal playback)")
                        .on_hover_text("Remove every filter from the active chain")
                        .clicked()
                    {
                        self.clear_filters();
                        ui.close_menu();
                    }
                    ui.menu_button("Filters", |ui| {
                        for kind in FilterKind::CLASSIC {
                            let active = self.state.filter.contains(kind);
                            if ui
                                .selectable_label(active, kind.label())
                                .on_hover_text(if active {
                                    "Active — open its settings"
                                } else {
                                    "Add this filter to the chain"
                                })
                                .clicked()
                            {
                                self.activate_filter(kind, true);
                                ui.close_menu();
                            }
                        }
                    });
                    ui.menu_button("Effects", |ui| {
                        for kind in FilterKind::EFFECTS {
                            let active = self.state.filter.contains(kind);
                            if ui
                                .selectable_label(active, kind.label())
                                .on_hover_text(if active {
                                    "Active — open its settings"
                                } else {
                                    "Add this filter to the chain"
                                })
                                .clicked()
                            {
                                self.activate_filter(kind, true);
                                ui.close_menu();
                            }
                        }
                    });
                    if ui
                        .button("Filter manager…")
                        .on_hover_text(
                            "Add filters, change their order and read their descriptions",
                        )
                        .clicked()
                    {
                        self.filters_help_open = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui
                        .selectable_label(self.state.auto_mix.settings.enabled, "Auto-mix…")
                        .on_hover_text(
                            "Open Auto-mix settings (independent from No gap and Crossfade)",
                        )
                        .clicked()
                    {
                        self.auto_mix_open = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui
                        .button("Taste")
                        .on_hover_text("Preview the queue in random order")
                        .clicked()
                    {
                        self.taste_open = true;
                        let active = self.active_queue();
                        if self.taste_source.is_none() {
                            self.taste_source = Some(active);
                        }
                        if self.taste_destination.is_none() {
                            self.taste_destination = Some(active);
                        }
                        set_taste_window_collapsed(ui.ctx(), false);
                        ui.close_menu();
                    }
                });
                ui.menu_button("Playlist", |ui| {
                    if ui.button("Browse playlist…").clicked() {
                        if let Some(path) = self
                            .local_file_dialog()
                            .add_filter("Playlists", &["m3u", "m3u8", "xspf"])
                            .pick_file()
                        {
                            self.remember_local_path(&path, false);
                            self.playlist_browser_items = read_playlist_items(&path);
                            self.playlist_browser_results.clear();
                            self.playlist_browser_results_dirty = true;
                            self.playlist_browser_selected.clear();
                            self.playlist_browser_search.clear();
                            self.playlist_browser_search_applied.clear();
                            self.playlist_browser_refine.clear();
                            self.playlist_browser_refine_applied.clear();
                            self.playlist_browser_open = true;
                        }
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui
                        .button("Remove duplicate tracks")
                        .on_hover_text(
                            "Keep the first copy of each file path in the active playlist",
                        )
                        .clicked()
                    {
                        let queue = self.active_queue();
                        self.send(Command::Deduplicate(queue));
                        self.selected.clear();
                        self.selection_anchor = None;
                        ui.close_menu();
                    }
                    ui.separator();
                    ui.menu_button("Save active playlist", |ui| {
                        let formats: [(&str, &str, &[&str], &str); 3] = [
                            (
                                "Extended M3U (.m3u)…",
                                "Extended M3U playlist",
                                &["m3u"],
                                "playlist.m3u",
                            ),
                            (
                                "M3U8 (.m3u8)…",
                                "M3U8 playlist",
                                &["m3u8"],
                                "playlist.m3u8",
                            ),
                            (
                                "XSPF (.xspf)…",
                                "XSPF playlist",
                                &["xspf"],
                                "playlist.xspf",
                            ),
                        ];
                        for (label, filter_name, extensions, default_name) in formats {
                            if ui.button(label).clicked() {
                                if let Some(path) = self
                                    .local_file_dialog()
                                    .add_filter(filter_name, extensions)
                                    .set_file_name(default_name)
                                    .save_file()
                                {
                                    self.remember_local_path(&path, false);
                                    if let Err(error) =
                                        save_playlist(&self.state.playlist, &path)
                                    {
                                        self.state.error = Some(error.to_string());
                                    }
                                }
                                ui.close_menu();
                            }
                        }
                    });
                });
                ui.menu_button("Help", |ui| {
                    if ui.button("Shortcuts").clicked() {
                        self.shortcuts_open = true;
                        ui.close_menu();
                    }
                    if ui.button("Codecs").clicked() {
                        self.codecs_open = true;
                        ui.close_menu();
                    }
                    if ui.button("Audio filters").clicked() {
                        self.filters_reference_open = true;
                        ui.close_menu();
                    }
                    if ui.button("Features").clicked() {
                        self.features_open = true;
                        ui.close_menu();
                    }
                    if ui.button("About").clicked() {
                        self.about_open = true;
                        ui.close_menu();
                    }
                });
            });
            ui.separator();
            let queues = self.state.queues.clone();
            let active = self.state.active_queue;
            let can_close = queues.len() > 1;
            egui::ScrollArea::horizontal()
                .id_salt("queue_tabs")
                .max_height(28.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for queue in &queues {
                            let response = ui
                                .selectable_label(active == queue.id, queue.tab_label())
                                .on_hover_text(format!(
                                    "{} track{}",
                                    queue.len,
                                    if queue.len == 1 { "" } else { "s" }
                                ));
                            if response.clicked() && active != queue.id {
                                self.send(Command::SetActiveQueue(queue.id));
                            }
                            response.context_menu(|ui| {
                                if ui.button("Rename…").clicked() {
                                    self.rename_queue =
                                        Some((queue.id, queue.name.clone().unwrap_or_default()));
                                    ui.close_menu();
                                }
                                if ui
                                    .add_enabled(can_close, egui::Button::new("Close playlist"))
                                    .clicked()
                                {
                                    self.send(Command::CloseQueue(queue.id));
                                    ui.close_menu();
                                }
                            });
                        }
                        if ui
                            .button("+")
                            .on_hover_text("Create an empty playlist")
                            .clicked()
                        {
                            self.send(Command::NewQueue);
                        }
                    });
                });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("TeMS-Player");
            ui.horizontal(|ui| {
                ui.label("Search");
                let search_edit =
                    ui.add(egui::TextEdit::singleline(&mut self.search).desired_width(260.0));
                let live_search = self.state.playlist.len() <= LIVE_SEARCH_LIMIT;
                if live_search && search_edit.changed() && self.search != self.search_applied {
                    self.search_applied = self.search.clone();
                    self.search_results_dirty = true;
                }
                if ui.button("Search").clicked() {
                    self.search_applied = self.search.clone();
                    self.search_results_dirty = true;
                }
                if ui.button("Reset").clicked() {
                    self.search.clear();
                    self.search_refine.clear();
                    self.search_applied.clear();
                    self.search_refine_applied.clear();
                    self.search_results_dirty = true;
                }
                if ui
                    .checkbox(&mut self.search_paths_only, "Paths only")
                    .on_hover_text("Search the directory paths only, without the filenames")
                    .changed()
                {
                    self.search_results_dirty = true;
                }
                if ui
                    .checkbox(&mut self.search_case_sensitive, "Case sensitive")
                    .on_hover_text("Match the search text with exact letter case")
                    .changed()
                {
                    self.search_results_dirty = true;
                }
                if !live_search {
                    ui.label(
                        egui::RichText::new("Auto-search disabled above 10,000 tracks")
                            .small()
                            .weak(),
                    );
                }
            });
            ui.horizontal(|ui| {
                ui.label("Refine");
                let refine_edit = ui
                    .add(egui::TextEdit::singleline(&mut self.search_refine).desired_width(220.0));
                let live_refine = self.state.playlist.len() <= LIVE_SEARCH_LIMIT;
                if live_refine
                    && refine_edit.changed()
                    && self.search_refine != self.search_refine_applied
                {
                    self.search_refine_applied = self.search_refine.clone();
                    self.search_results_dirty = true;
                }
                if ui.button("Refine").clicked() {
                    self.search_refine_applied = self.search_refine.clone();
                    self.search_results_dirty = true;
                }
                if ui.button("Clear refine").clicked() {
                    self.search_refine.clear();
                    self.search_refine_applied.clear();
                    self.search_results_dirty = true;
                }
            });
            ui.horizontal(|ui| {
                let mut track_number = self.selected.iter().next().map_or(1, |index| index + 1);
                if ui
                    .add(
                        egui::DragValue::new(&mut track_number)
                            .range(1..=self.state.playlist.len().max(1)),
                    )
                    .changed()
                {
                    let index = track_number.saturating_sub(1);
                    self.selected.clear();
                    self.selected.insert(index);
                    self.selection_anchor = Some(index);
                }
                if ui.button("Go to track").clicked() && !self.state.playlist.is_empty() {
                    let queue = self.active_queue();
                    self.send(Command::GoTo(
                        queue,
                        track_number
                            .saturating_sub(1)
                            .min(self.state.playlist.len() - 1),
                    ));
                }
            });
            ui.horizontal(|ui| {
                let now_playing = self
                    .state
                    .playing_track
                    .clone()
                    .unwrap_or_else(|| "Nothing playing".to_string());
                let playing_here = self.state.current.is_some();
                let now_playing = if playing_here {
                    now_playing
                } else if let Some(queue) = self.state.playing_queue {
                    format!("{} — {}", self.queue_label(queue), now_playing)
                } else {
                    now_playing
                };
                if self.state.playing_track.is_some() {
                    ui.label(
                        egui::RichText::new(now_playing)
                            .color(NOW_PLAYING_COLOR)
                            .family(egui::FontFamily::Name(BOLD_FONT_FAMILY.into())),
                    );
                } else {
                    ui.label(now_playing);
                }
                if let Some(device) = &self.state.casting_to {
                    ui.label(
                        egui::RichText::new(format!("📺 Casting to {device}")).weak(),
                    );
                }
                if ui
                    .add_enabled(
                        playing_here,
                        egui::Button::new("Move playing track to top"),
                    )
                    .clicked()
                {
                    if let Some(index) = self.state.current.filter(|index| *index > 0) {
                        let queue = self.active_queue();
                        self.send(Command::Move(queue, index, 0));
                    }
                    self.follow = true;
                    self.scroll_to_current = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("⏹ Stop").clicked() {
                        self.send(Command::Stop);
                    }
                    let has_current = self.state.current.is_some();
                    let can_start = has_current || !self.state.playlist.is_empty();
                    let play_label = if !has_current {
                        "▶ Play"
                    } else if self.state.paused {
                        "▶ Resume"
                    } else {
                        "⏸ Pause"
                    };
                    if ui
                        .add_enabled(can_start, egui::Button::new(play_label))
                        .clicked()
                    {
                        if has_current {
                            self.send(Command::TogglePause);
                        } else {
                            let index = self
                                .state
                                .upcoming
                                .filter(|index| *index < self.state.playlist.len())
                                .or_else(|| self.selected.iter().copied().min())
                                .unwrap_or(0)
                                .min(self.state.playlist.len().saturating_sub(1));
                            let queue = self.active_queue();
                            self.send(Command::Play(queue, index));
                        }
                    }
                    if ui.button("⏭ Next").clicked() {
                        self.send(Command::Next);
                    }
                    if ui.button("⏮ Previous").clicked() {
                        self.send(Command::Previous);
                    }
                });
            });
            let duration = self.state.duration.max(0.0);
            let mut position = self.state.position.max(0.0);
            let is_live_stream = self.state.playing_is_stream;
            let next_track = self
                .state
                .upcoming
                .and_then(|index| self.state.playlist.get(index))
                .map(PlaylistItem::name)
                .unwrap_or_else(|| "None".to_string());
            ui.label(format!(
                "Next: {next_track} · decode buffer: {}",
                self.state.upcoming_buffer
            ));
            ui.label(format!("Decoded tracks: {}", self.state.decode_status));
            let mut seek_target = None;
            if self.state.current.is_some() && !self.state.paused {
                position = (position + self.position_updated_at.elapsed().as_secs_f64())
                    .min(duration.max(position));
            }
            if is_live_stream {
                ui.horizontal(|ui| {
                    ui.label(format_time(position));
                    let bar =
                        egui::ProgressBar::new((position % 60.0) as f32 / 60.0).animate(false);
                    ui.add_sized([ui.available_width().max(0.0), 18.0], bar);
                    ui.label("LIVE");
                });
            } else {
                let slider_width = ui.available_width().max(0.0);
                let slider = ui
                    .scope(|ui| {
                        ui.spacing_mut().slider_width = slider_width;
                        ui.add_sized(
                            [slider_width, 22.0],
                            egui::Slider::new(&mut position, 0.0..=duration.max(1.0))
                                .show_value(false),
                        )
                    })
                    .inner;
                if slider.drag_stopped() {
                    seek_target = Some(position);
                }
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "{} / {} /",
                        format_time(position),
                        format_time(duration)
                    ));
                    let remaining = (duration - position).max(0.0);
                    ui.label(
                        egui::RichText::new(format_time(remaining))
                            .color(REMAINING_TIME_COLOR),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("+5s").clicked() {
                            let target = self.state.position + 5.0;
                            seek_target = Some(if duration > 0.0 {
                                target.min(duration)
                            } else {
                                target
                            });
                        }
                        if ui.small_button("−5s").clicked() {
                            seek_target = Some((self.state.position - 5.0).max(0.0));
                        }
                    });
                });
            }
            if let Some(seconds) = seek_target {
                self.send(Command::Seek(seconds));
            }
            ui.horizontal(|ui| {
                ui.label("Volume");
                let mut volume = self.state.volume;
                if ui
                    .add(egui::Slider::new(&mut volume, 0.0..=2.0).show_value(true))
                    .changed()
                {
                    self.send(Command::Volume(volume));
                }
                ui.label("Crossfade");
                let mut crossfade_seconds = self.state.crossfade_seconds;
                let is_live_stream = self.state.playing_is_stream;
                if ui
                    .add_enabled(
                        !is_live_stream && !self.state.no_gap,
                        egui::Slider::new(&mut crossfade_seconds, 0.0..=30.0).suffix(" s"),
                    )
                    .changed()
                {
                    self.send(Command::Crossfade(crossfade_seconds));
                }
                let mut no_gap = self.state.no_gap;
                if ui.checkbox(&mut no_gap, "No gap").changed() {
                    self.send(Command::NoGap(no_gap));
                }
                if ui.selectable_label(self.state.shuffle, "Shuffle").clicked() {
                    self.send(Command::Shuffle);
                }
                if ui
                    .button(format!(
                        "Playback: {}",
                        match self.state.repeat {
                            RepeatMode::Off => "play through",
                            RepeatMode::All => "loop all",
                            RepeatMode::One => "loop track",
                            RepeatMode::StopAfterTrack => "stop after track",
                        }
                    ))
                    .on_hover_text(
                        "Play through: play the list once · Loop all: repeat the playlist · Loop track: repeat the current track · Stop after track: prepare the next track, then wait for Play",
                    )
                    .clicked()
                {
                    self.send(Command::Repeat);
                }
                let mut normalize = self.state.normalize.is_enabled();
                if ui
                    .checkbox(&mut normalize, "Normalize")
                    .on_hover_text(
                        "EBU R128 loudness normalization (target -18 LUFS, boost-only or max peak)",
                    )
                    .changed()
                {
                    self.send(Command::Normalize(if normalize {
                        NormalizationMode::Target
                    } else {
                        NormalizationMode::Off
                    }));
                }
                if self.state.normalize.is_enabled() {
                    let mut mode = self.state.normalize;
                    egui::ComboBox::from_id_salt("normalization_mode")
                        .selected_text(match mode {
                            NormalizationMode::Target => "target",
                            NormalizationMode::BoostOnly => "boost only",
                            NormalizationMode::Max => "max",
                            NormalizationMode::Off => "off",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut mode,
                                NormalizationMode::Target,
                                "Target (-18 LUFS)",
                            );
                            ui.selectable_value(
                                &mut mode,
                                NormalizationMode::BoostOnly,
                                "Boost only",
                            );
                            ui.selectable_value(
                                &mut mode,
                                NormalizationMode::Max,
                                "Max (peak below saturation)",
                            );
                        });
                    if mode != self.state.normalize {
                        self.send(Command::Normalize(mode));
                    }
                }
                ui.separator();
                ui.menu_button(
                    format!("Filters: {}", self.state.filter.summary()),
                    |ui| {
                        if ui
                            .selectable_label(
                                self.state.filter.is_empty(),
                                "No filter (normal playback)",
                            )
                            .clicked()
                        {
                            self.clear_filters();
                            ui.close_menu();
                        }
                        ui.separator();
                        for (heading, kinds) in [
                            ("Classic filters", FilterKind::CLASSIC.as_slice()),
                            ("Effects", FilterKind::EFFECTS.as_slice()),
                        ] {
                            ui.label(egui::RichText::new(heading).small().strong());
                            for &kind in kinds {
                                let active = self.state.filter.contains(kind);
                                if ui.selectable_label(active, kind.label()).clicked() {
                                    self.activate_filter(kind, true);
                                    ui.close_menu();
                                }
                            }
                        }
                        ui.separator();
                        if ui.button("Filter settings…").clicked() {
                            self.open_filter_settings(None);
                            ui.close_menu();
                        }
                        if ui.button("Filter manager…").clicked() {
                            self.filters_help_open = true;
                            ui.close_menu();
                        }
                    },
                )
                .response
                .on_hover_text(
                    "Active filter chain. Filters are applied from top to bottom.",
                );
            });
            ui.horizontal(|ui| {
                if ui.checkbox(&mut self.follow, "Follow").changed() && self.follow {
                    self.scroll_to_current = true;
                }
                if ui
                    .small_button("Current")
                    .on_hover_text("Scroll to the currently playing track")
                    .clicked()
                {
                    self.scroll_to_current = true;
                }
                let current_track = self
                    .state
                    .current
                    .map(|index| format!(" · track {}", index + 1))
                    .unwrap_or_default();
                ui.label(
                    egui::RichText::new(format!(
                        "{} tracks{}",
                        self.state.playlist.len(),
                        current_track
                    ))
                    .strong()
                    .size(14.0),
                );
            });
            ui.separator();
            if let Some(metadata) = &self.state.metadata {
                ui.label(metadata);
            }
            if !self.selected.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(format!("{} selected", self.selected.len()));
                    if ui.button("Move after current track").clicked() {
                        let mut indices: Vec<_> = self.selected.iter().copied().collect();
                        indices.sort_unstable();
                        let queue = self.active_queue();
                        self.send(Command::MoveAfterCurrentMany(queue, indices));
                        self.selected.clear();
                        self.selection_anchor = None;
                    }
                    if ui.button("Remove selected").clicked() {
                        let mut indices: Vec<_> = self.selected.iter().copied().collect();
                        indices.sort_unstable();
                        let queue = self.active_queue();
                        self.send(Command::RemoveMany(queue, indices));
                        self.selected.clear();
                        self.selection_anchor = None;
                    }
                });
            }
            if self.search_results_dirty {
                self.rebuild_search_results();
            }
            if !self.search_applied.is_empty() || !self.search_refine_applied.is_empty() {
                ui.label(
                    egui::RichText::new(format!("{} matching tracks", self.search_results.len()))
                        .small()
                        .weak(),
                );
            }
            let scroll_to_current = self.scroll_to_current;
            self.scroll_to_current = false;
            let row_height = 22.0;
            let row_stride = row_height + ui.spacing().item_spacing.y;
            let scroll_offset = scroll_to_current
                .then(|| {
                    self.search_results
                        .iter()
                        .position(|index| Some(*index) == self.state.current)
                        .map(|row| row as f32 * row_stride)
                })
                .flatten();
            let visible_indices = std::mem::take(&mut self.search_results);
            let playlist = self.state.playlist.clone();
            let current = self.state.current;
            let active_queue = self.state.active_queue;
            let move_targets: Vec<(u64, String)> = self
                .state
                .queues
                .iter()
                .filter(|queue| queue.id != active_queue)
                .map(|queue| (queue.id, queue.label()))
                .collect();
            let dragging_playlist = egui::DragAndDrop::has_payload_of_type::<PlaylistDrag>(ctx)
                && ctx.input(|input| input.pointer.primary_down());
            let autoscroll_offset = self.playlist_drag_autoscroll_offset(ctx);
            if dragging_playlist {
                // Keep repainting during a drag so edge auto-scroll and the
                // hovered drop target stay in sync with the moving rows.
                ctx.request_repaint();
            }
            let mut scroll_area = egui::ScrollArea::vertical().id_salt("playlist_tracks");
            if let Some(offset) = scroll_offset.or(autoscroll_offset) {
                scroll_area = scroll_area.vertical_scroll_offset(offset);
            }
            let scroll_output = scroll_area.show_rows(ui, row_height, visible_indices.len(), |ui, rows| {
                for row in rows {
                    let index = visible_indices[row];
                    let item = playlist[index].clone();
                    let label = format!("{:03}  {}", index + 1, item.name());
                    let (drag_handle, response) = ui
                        .horizontal(|ui| {
                            let drag_handle = ui.add_sized(
                                [18.0, 22.0],
                                egui::Button::new("⠿")
                                    .frame(false)
                                    .sense(egui::Sense::drag()),
                            );
                            let available_width = ui.available_width();
                            let name_width = available_width * 0.58;
                            let response = ui.add_sized(
                                [name_width, 22.0],
                                egui::Button::new(label)
                                    .frame(false)
                                    .selected(
                                        current == Some(index) || self.selected.contains(&index),
                                    )
                                    .sense(egui::Sense::click()),
                            );
                            let path_width = (ui.available_width() - 4.0).max(0.0);
                            let path_text = if item.is_stream() {
                                String::new()
                            } else {
                                let directory = super::source::display_directory(&item.source);
                                truncate_left_to_width(ui, &directory, path_width - 2.0)
                            };
                            let path_response = ui.add_sized(
                                [path_width, 22.0],
                                egui::Label::new(path_text).truncate(),
                            );
                            (drag_handle, response.union(path_response))
                        })
                        .inner;
                    if response.clicked() {
                        let (ctrl, shift) = ui.input(|input| {
                            (
                                input.modifiers.ctrl || input.modifiers.command,
                                input.modifiers.shift,
                            )
                        });
                        if shift {
                            let anchor = self.selection_anchor.unwrap_or(index);
                            self.selected.clear();
                            for selected in anchor.min(index)..=anchor.max(index) {
                                self.selected.insert(selected);
                            }
                        } else if ctrl {
                            if !self.selected.insert(index) {
                                self.selected.remove(&index);
                            }
                            self.selection_anchor = Some(index);
                        } else {
                            self.selected.clear();
                            self.selected.insert(index);
                            self.selection_anchor = Some(index);
                        }
                    }
                    if response.double_clicked() {
                        self.send(Command::Play(active_queue, index));
                    }
                    let drag_indices = if self.selected.contains(&index) {
                        let mut indices: Vec<usize> = self
                            .selected
                            .iter()
                            .copied()
                            .filter(|selected| *selected < playlist.len())
                            .collect();
                        indices.sort_unstable();
                        indices
                    } else {
                        vec![index]
                    };
                    drag_handle.dnd_set_drag_payload(PlaylistDrag {
                        indices: drag_indices,
                        primary: index,
                    });
                    if let Some(dragged) = response.dnd_hover_payload::<PlaylistDrag>() {
                        if !dragged.indices.contains(&index) {
                            ui.painter().rect_stroke(
                                response.rect,
                                0.0,
                                egui::Stroke::new(1.0, ui.visuals().selection.stroke.color),
                            );
                        }
                    }
                    if let Some(dragged) = response.dnd_release_payload::<PlaylistDrag>() {
                        if !dragged.indices.contains(&index) {
                            if dragged.indices.len() == 1 {
                                self.send(Command::Move(
                                    active_queue,
                                    dragged.primary,
                                    index,
                                ));
                            } else {
                                self.send(Command::MoveMany(
                                    active_queue,
                                    dragged.indices.clone(),
                                    index,
                                    dragged.primary,
                                ));
                                self.selected.clear();
                                self.selection_anchor = None;
                            }
                        }
                    }
                    response.context_menu(|ui| {
                        let mut indices: Vec<_> = if self.selected.contains(&index) {
                            self.selected.iter().copied().collect()
                        } else {
                            vec![index]
                        };
                        indices.sort_unstable();
                        if !item.is_stream() && ui.button("Info").clicked() {
                            self.info_open = true;
                            self.info = None;
                            let info_tx = self.info_tx.clone();
                            let source = item.source.clone();
                            thread::spawn(move || {
                                let result =
                                    get_file_info(&source).map_err(|error| error.to_string());
                                let _ = info_tx.send(result);
                            });
                            ui.close_menu();
                        }
                        if ui.button("Play").clicked() {
                            self.send(Command::Play(active_queue, index));
                            ui.close_menu();
                        }
                        if ui.button("Move after current track").clicked() {
                            if indices.len() == 1 {
                                self.send(Command::MoveAfterCurrent(active_queue, index));
                            } else {
                                self.send(Command::MoveAfterCurrentMany(
                                    active_queue,
                                    indices.clone(),
                                ));
                            }
                            self.selected.clear();
                            self.selection_anchor = None;
                            ui.close_menu();
                        }
                        if !move_targets.is_empty() {
                            ui.menu_button("Copy to playlist", |ui| {
                                for (target, label) in &move_targets {
                                    if ui.button(label).clicked() {
                                        self.send(Command::CopyToQueue {
                                            from: active_queue,
                                            to: *target,
                                            indices: indices.clone(),
                                        });
                                        self.selected.clear();
                                        self.selection_anchor = None;
                                        ui.close_menu();
                                    }
                                }
                            });
                            ui.menu_button("Move to playlist", |ui| {
                                for (target, label) in &move_targets {
                                    if ui.button(label).clicked() {
                                        self.send(Command::MoveToQueue {
                                            from: active_queue,
                                            to: *target,
                                            indices: indices.clone(),
                                        });
                                        self.selected.clear();
                                        self.selection_anchor = None;
                                        ui.close_menu();
                                    }
                                }
                            });
                        }
                        if ui.button("Remove from playlist").clicked() {
                            if indices.len() == 1 {
                                self.send(Command::Remove(active_queue, index));
                            } else {
                                self.send(Command::RemoveMany(active_queue, indices));
                            }
                            ui.close_menu();
                        }
                        if !item.is_remote_file() && ui.button("Show file location").clicked() {
                            let _ = open_location(&item.source);
                            ui.close_menu();
                        }
                    });
                }
            });
            self.search_results = visible_indices;
            self.playlist_scroll_rect = Some(scroll_output.inner_rect);
            self.playlist_scroll_offset = scroll_output.state.offset.y;
            self.playlist_scroll_max =
                (scroll_output.content_size.y - scroll_output.inner_rect.height()).max(0.0);
            if let Some(error) = &self.state.error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
            if let Some(notice) = self.notice.clone() {
                ui.horizontal(|ui| {
                    ui.colored_label(egui::Color32::from_rgb(170, 110, 0), notice);
                    if ui.small_button("Dismiss").clicked() {
                        self.notice = None;
                    }
                });
            }
        });

        if self.url_dialog_open {
            let url_viewport_id = egui::ViewportId::from_hash_of("url_dialog_viewport");
            let mut submit_url: Option<(String, InsertMode)> = None;
            let mut close_url_dialog = false;
            let mut browse_remote = false;
            let mut close_viewport = false;
            // A separate native viewport keeps this dialog modeless: the main
            // window remains usable while it is open.
            ctx.show_viewport_immediate(
                url_viewport_id,
                egui::ViewportBuilder::default()
                    .with_title("Open URL or remote folder")
                    .with_inner_size([560.0, 300.0])
                    .with_min_inner_size([420.0, 220.0])
                    .with_resizable(true),
                |ctx, _class| {
                    if ctx.input(|input| input.viewport().close_requested()) {
                        close_viewport = true;
                    }
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.label(
                            "HTTP(S) stream, YouTube video/playlist, SFTP file, or WebDAV file/directory URL",
                        );
                        ui.label("Examples: sftp://user:pass@host:22/music/song.flac");
                        ui.label(
                            "WebDAV: webdav://host/share/song.mp3 or webdavs://host/share/song.mp3",
                        );
                        ui.label(
                            "YouTube: youtube://www.youtube.com/watch?v=... or youtube://www.youtube.com/playlist?list=...",
                        );
                        ui.label(
                            "An SFTP/WebDAV directory URL is scanned recursively for audio files.",
                        );
                        ui.text_edit_singleline(&mut self.url_input);
                        if ui.button("Browse…").clicked() {
                            browse_remote = true;
                        }
                        ui.separator();
                        ui.label(
                            "Optional basic credentials (ignored if the URL already contains them)",
                        );
                        ui.horizontal(|ui| {
                            ui.label("User");
                            ui.text_edit_singleline(&mut self.url_user);
                            ui.label("Password");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.url_password)
                                    .password(true)
                                    .desired_width(160.0),
                            );
                        });
                        ui.horizontal(|ui| {
                            if ui.button("Open (replace)").clicked() {
                                submit_url =
                                    Some((self.url_input.trim().to_string(), InsertMode::Replace));
                            }
                            if ui.button("Add to end").clicked() {
                                submit_url =
                                    Some((self.url_input.trim().to_string(), InsertMode::Append));
                            }
                            if ui.button("Add to beginning").clicked() {
                                submit_url =
                                    Some((self.url_input.trim().to_string(), InsertMode::Prepend));
                            }
                            if ui.button("Cancel").clicked() {
                                close_url_dialog = true;
                            }
                        });
                    });
                },
            );
            if close_viewport {
                self.url_dialog_open = false;
            }
            if browse_remote {
                let mut location = String::new();
                for candidate in [
                    &self.url_input,
                    &self.remote_browser_location,
                    &self.last_remote_location,
                ] {
                    let candidate = candidate.trim();
                    if !candidate.is_empty()
                        && super::source::is_remote_file_source(Path::new(candidate))
                    {
                        location = candidate.to_string();
                        break;
                    }
                }
                // A file URL cannot be listed as a directory: browse its
                // parent folder instead so the last file still leads
                // somewhere useful.
                if is_audio_file(Path::new(&location)) {
                    if let Some(parent) = remote_parent_location(&location) {
                        location = parent;
                    }
                }
                self.load_remote_directory(location);
                self.remote_browser_open = true;
            }
            if let Some((url, mode)) = submit_url {
                let requested_location = url.clone();
                let queue = self.active_queue();
                match super::source::with_credentials(&url, &self.url_user, &self.url_password) {
                    Ok(url) if super::source::is_supported_url(&url) => {
                        let url_text = url.clone();
                        let path = if super::source::is_youtube_source(Path::new(&url_text)) {
                            PathBuf::from(url_text.clone())
                        } else if super::youtube::is_youtube_web_url(&url_text) {
                            super::youtube::web_url_source(&url_text)
                        } else {
                            PathBuf::from(url_text)
                        };
                        if super::source::is_youtube_source(&path) {
                            let is_playlist = matches!(
                                super::youtube::classify_source(&path),
                                Ok(super::youtube::LinkKind::Playlist(_))
                            );
                            self.notice = Some(if is_playlist {
                                format!(
                                    "Loading YouTube playlist {}…",
                                    super::source::display_location(&path)
                                )
                            } else {
                                format!(
                                    "Loading {}…",
                                    super::source::display_location(&path)
                                )
                            });
                            let tx = self.tx.clone();
                            let notice_tx = self.notice_tx.clone();
                            let display_path = super::source::display_location(&path);
                            thread::spawn(move || match super::load_youtube_source(path) {
                                Ok(items) => {
                                    let count = items.len();
                                    let autoplay = !is_playlist && mode == InsertMode::Replace;
                                    let _ = tx.send(Command::Add(queue, items, mode, autoplay));
                                    let _ = notice_tx.send(if is_playlist {
                                        format!("Added {count} YouTube track(s).")
                                    } else {
                                        "Added YouTube track.".to_string()
                                    });
                                }
                                Err(error) => {
                                    let _ = notice_tx.send(format!(
                                        "Could not load {display_path}: {error}"
                                    ));
                                }
                            });
                        } else if super::source::is_remote_file_source(&path) && !is_audio_file(&path) {
                            self.notice = Some(format!(
                                "Scanning {}…",
                                super::source::display_location(&path)
                            ));
                            let tx = self.tx.clone();
                            let notice_tx = self.notice_tx.clone();
                            thread::spawn(move || match super::collect_remote_audio_paths(&path) {
                                Ok(paths) if paths.is_empty() => {
                                    let _ = notice_tx.send(format!(
                                        "No audio files found in {}.",
                                        super::source::display_location(&path)
                                    ));
                                }
                                Ok(paths) => {
                                    let count = paths.len();
                                    let items = paths
                                        .into_iter()
                                        .map(|source| PlaylistItem::new(source, None))
                                        .collect();
                                    let _ = tx.send(Command::Add(queue, items, mode, false));
                                    let _ =
                                        notice_tx.send(format!("Added {count} remote file(s)."));
                                }
                                Err(error) => {
                                    let _ = notice_tx.send(format!(
                                        "Could not scan {}: {error}",
                                        super::source::display_location(&path)
                                    ));
                                }
                            });
                        } else {
                            self.send(Command::Add(
                                queue,
                                vec![PlaylistItem::new(path, None)],
                                mode,
                                mode == InsertMode::Replace,
                            ));
                        }
                        self.last_remote_location = requested_location;
                        self.url_input.clear();
                        self.url_password.clear();
                        self.url_dialog_open = false;
                    }
                    Ok(_) => {
                        self.state.error = Some(
                            "Supported URL schemes: http://, https://, youtube://, sftp://, webdav://, webdavs://"
                                .to_string(),
                        );
                    }
                    Err(error) => self.state.error = Some(error.to_string()),
                }
            }
            if close_url_dialog {
                self.url_dialog_open = false;
            }
        }
        if self.remote_browser_open {
            let remote_viewport_id = egui::ViewportId::from_hash_of("remote_browser_viewport");
            let location_path = Path::new(&self.remote_browser_location);
            let title = match super::source::display_remote_server(location_path) {
                Some(server) => format!("Browse remote folder — {server}"),
                None => "Browse remote folder".to_string(),
            };
            let mut close_dialog = false;
            let mut navigate_to = None;
            let mut add_mode = None;
            let mut close_viewport = false;
            // Separate native viewport: modeless, like the URL dialog.
            ctx.show_viewport_immediate(
                remote_viewport_id,
                egui::ViewportBuilder::default()
                    .with_title(title)
                    .with_inner_size([720.0, 520.0])
                    .with_min_inner_size([420.0, 300.0])
                    .with_resizable(true),
                |ctx, _class| {
                    if ctx.input(|input| input.viewport().close_requested()) {
                        close_viewport = true;
                    }
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            let maximized =
                                ctx.input(|input| input.viewport().maximized.unwrap_or(false));
                            if ui
                                .button(if maximized { "Restore" } else { "Maximize" })
                                .clicked()
                            {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                            }
                            let path = super::source::display_remote_path(location_path)
                                .unwrap_or_else(|| self.remote_browser_location.clone());
                            ui.label("Location");
                            ui.label(egui::RichText::new(path).monospace());
                            if remote_parent_location(&self.remote_browser_location).is_some()
                                && ui.button("..").clicked()
                            {
                                navigate_to = remote_parent_location(&self.remote_browser_location);
                            }
                        });
                        let visible_entries: Vec<usize> = self
                            .remote_browser_entries
                            .iter()
                            .enumerate()
                            .filter_map(|(index, entry)| {
                                let item = PlaylistItem::new(entry.source.clone(), None);
                                let main = self.remote_browser_search_applied.trim();
                                let refine = self.remote_browser_refine_applied.trim();
                                let matches = (main.is_empty()
                                    || playlist_item_matches(
                                        &item,
                                        &normalize_query(main, self.remote_browser_case_sensitive),
                                        self.remote_browser_paths_only,
                                        self.remote_browser_case_sensitive,
                                    ))
                                    && (refine.is_empty()
                                        || playlist_item_matches(
                                            &item,
                                            &normalize_query(
                                                refine,
                                                self.remote_browser_case_sensitive,
                                            ),
                                            self.remote_browser_paths_only,
                                            self.remote_browser_case_sensitive,
                                        ));
                                matches.then_some(index)
                            })
                            .collect();
                        ui.horizontal(|ui| {
                            ui.label("Search");
                            let response = ui.add(
                                egui::TextEdit::singleline(&mut self.remote_browser_search)
                                    .desired_width(200.0),
                            );
                            if self.remote_browser_entries.len() <= LIVE_SEARCH_LIMIT
                                && response.changed()
                            {
                                self.remote_browser_search_applied =
                                    self.remote_browser_search.clone();
                            }
                            if ui.button("Search").clicked() {
                                self.remote_browser_search_applied =
                                    self.remote_browser_search.clone();
                            }
                            if ui.button("Reset").clicked() {
                                self.remote_browser_search.clear();
                                self.remote_browser_search_applied.clear();
                                self.remote_browser_refine.clear();
                                self.remote_browser_refine_applied.clear();
                            }
                            ui.checkbox(&mut self.remote_browser_paths_only, "Paths only");
                            ui.checkbox(&mut self.remote_browser_case_sensitive, "Case sensitive");
                        });
                        ui.horizontal(|ui| {
                            ui.label("Refine");
                            let response = ui.add(
                                egui::TextEdit::singleline(&mut self.remote_browser_refine)
                                    .desired_width(200.0),
                            );
                            if self.remote_browser_entries.len() <= LIVE_SEARCH_LIMIT
                                && response.changed()
                            {
                                self.remote_browser_refine_applied =
                                    self.remote_browser_refine.clone();
                            }
                            if ui.button("Refine").clicked() {
                                self.remote_browser_refine_applied =
                                    self.remote_browser_refine.clone();
                            }
                            if ui.button("Clear refine").clicked() {
                                self.remote_browser_refine.clear();
                                self.remote_browser_refine_applied.clear();
                            }
                        });
                        if self.remote_browser_loading {
                            ui.label("Loading…");
                        }
                        if let Some(error) = &self.remote_browser_error {
                            ui.colored_label(egui::Color32::LIGHT_RED, error);
                        }
                        let list_height = (ui.available_height() - 40.0).max(100.0);
                        egui::ScrollArea::vertical()
                            .max_height(list_height)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if let Some(parent) =
                                    remote_parent_location(&self.remote_browser_location)
                                {
                                    if ui.selectable_label(false, "[DIR] ..").clicked() {
                                        navigate_to = Some(parent);
                                    }
                                }
                                for index in visible_entries {
                                    let entry = &self.remote_browser_entries[index];
                                    let name = super::source::display_name(&entry.source)
                                        .or_else(|| {
                                            super::source::display_remote_path(&entry.source)
                                        })
                                        .unwrap_or_else(|| {
                                            super::source::display_location(&entry.source)
                                        });
                                    let text = if entry.is_directory {
                                        format!("[DIR] {name}")
                                    } else {
                                        name
                                    };
                                    let response = ui.selectable_label(
                                        self.remote_browser_selected.contains(&index),
                                        text,
                                    );
                                    if response.clicked() {
                                        if ui.input(|input| {
                                            input.modifiers.ctrl || input.modifiers.command
                                        }) {
                                            if !self.remote_browser_selected.insert(index) {
                                                self.remote_browser_selected.remove(&index);
                                            }
                                        } else {
                                            self.remote_browser_selected.clear();
                                            self.remote_browser_selected.insert(index);
                                        }
                                    }
                                    if entry.is_directory && response.double_clicked() {
                                        navigate_to =
                                            Some(entry.source.to_string_lossy().to_string());
                                    }
                                }
                            });
                        ui.horizontal(|ui| {
                            if ui.button("Add to top").clicked() {
                                add_mode = Some(InsertMode::Prepend);
                            }
                            if ui.button("Add to end").clicked() {
                                add_mode = Some(InsertMode::Append);
                            }
                            if ui.button("Add after current").clicked() {
                                add_mode = Some(InsertMode::AfterCurrent);
                            }
                            if ui.button("Close").clicked() {
                                close_dialog = true;
                            }
                        });
                    });
                },
            );
            if close_viewport {
                self.remote_browser_open = false;
            }
            if let Some(mode) = add_mode {
                let queue = self.active_queue();
                let mut selected: Vec<_> = self.remote_browser_selected.iter().copied().collect();
                selected.sort_unstable();
                let entries = selected
                    .into_iter()
                    .filter_map(|index| self.remote_browser_entries.get(index).cloned())
                    .collect::<Vec<_>>();
                let tx = self.tx.clone();
                if mode == InsertMode::AfterCurrent {
                    thread::spawn(move || {
                        let mut items = Vec::new();
                        for entry in entries {
                            if entry.is_directory {
                                if let Ok(paths) = super::collect_remote_audio_paths(&entry.source)
                                {
                                    items.extend(
                                        paths
                                            .into_iter()
                                            .map(|source| PlaylistItem::new(source, None)),
                                    );
                                }
                            } else if is_audio_file(&entry.source) {
                                items.push(PlaylistItem::new(entry.source, None));
                            }
                        }
                        let _ = tx.send(Command::AddAfterCurrent(queue, items));
                    });
                } else {
                    spawn_remote_add(tx, queue, entries, mode);
                }
            }
            if let Some(location) = navigate_to {
                self.remote_browser_search.clear();
                self.remote_browser_search_applied.clear();
                self.remote_browser_refine.clear();
                self.remote_browser_refine_applied.clear();
                self.load_remote_directory(location);
            }
            if close_dialog {
                self.remote_browser_open = false;
            }
        }
        if self.playlist_browser_open {
            let playlist_viewport_id = egui::ViewportId::from_hash_of("playlist_browser_viewport");
            let mut close_dialog = false;
            let mut add_mode = None;
            let mut add_displayed = false;
            let mut close_viewport = false;
            // Separate native viewport: modeless, like the URL dialog.
            ctx.show_viewport_immediate(
                playlist_viewport_id,
                egui::ViewportBuilder::default()
                    .with_title("Browse playlist")
                    .with_inner_size([720.0, 520.0])
                    .with_min_inner_size([420.0, 300.0])
                    .with_resizable(true),
                |ctx, _class| {
                    if ctx.input(|input| input.viewport().close_requested()) {
                        close_viewport = true;
                    }
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let filters_changed = browser_search_controls(
                            ui,
                            self.playlist_browser_items.len(),
                            &mut self.playlist_browser_search,
                            &mut self.playlist_browser_search_applied,
                            &mut self.playlist_browser_refine,
                            &mut self.playlist_browser_refine_applied,
                            &mut self.playlist_browser_paths_only,
                            &mut self.playlist_browser_case_sensitive,
                        );
                        if filters_changed {
                            self.playlist_browser_selected.clear();
                            self.playlist_browser_results_dirty = true;
                        }
                        if self.playlist_browser_results_dirty {
                            self.playlist_browser_results = build_search_results(
                                &self.playlist_browser_items,
                                None,
                                &self.playlist_browser_search_applied,
                                &self.playlist_browser_refine_applied,
                                self.playlist_browser_paths_only,
                                self.playlist_browser_case_sensitive,
                            );
                            self.playlist_browser_results_dirty = false;
                        }
                        let result_count = self.playlist_browser_results.len();
                        let total_count = self.playlist_browser_items.len();
                        if !self.playlist_browser_search_applied.is_empty()
                            || !self.playlist_browser_refine_applied.is_empty()
                        {
                            ui.label(format!("{result_count} of {total_count} items displayed"));
                        } else {
                            ui.label(format!("{total_count} items"));
                        }
                        // Only build the visible rows: a large playlist would
                        // otherwise lay out (and cache) a label for every entry,
                        // which made opening big playlists consume huge amounts
                        // of memory.
                        let row_height = 22.0;
                        egui::ScrollArea::vertical().max_height(360.0).show_rows(
                            ui,
                            row_height,
                            result_count,
                            |ui, rows| {
                                for row in rows {
                                    let index = self.playlist_browser_results[row];
                                    let item = &self.playlist_browser_items[index];
                                    let response = ui.add_sized(
                                        [ui.available_width(), row_height],
                                        egui::Button::new(format!(
                                            "{} — {}",
                                            item.name(),
                                            super::source::display_location(&item.source)
                                        ))
                                        .frame(false)
                                        .selected(self.playlist_browser_selected.contains(&index))
                                        .wrap_mode(egui::TextWrapMode::Truncate)
                                        .sense(egui::Sense::click()),
                                    );
                                    if response.clicked() {
                                        if ui.input(|input| {
                                            input.modifiers.ctrl || input.modifiers.command
                                        }) {
                                            if !self.playlist_browser_selected.insert(index) {
                                                self.playlist_browser_selected.remove(&index);
                                            }
                                        } else {
                                            self.playlist_browser_selected.clear();
                                            self.playlist_browser_selected.insert(index);
                                        }
                                    }
                                }
                            },
                        );
                        ui.horizontal(|ui| {
                            if ui.button("Add to top").clicked() {
                                add_mode = Some(InsertMode::Prepend);
                            }
                            if ui.button("Add to end").clicked() {
                                add_mode = Some(InsertMode::Append);
                            }
                            if ui.button("Add after current").clicked() {
                                add_mode = Some(InsertMode::AfterCurrent);
                            }
                            if ui
                                .button("Add displayed")
                                .on_hover_text(
                                    "Add every displayed item to the end of the playlist",
                                )
                                .clicked()
                            {
                                add_displayed = true;
                            }
                            if ui.button("Close").clicked() {
                                close_dialog = true;
                            }
                        });
                    });
                },
            );
            if close_viewport {
                self.playlist_browser_open = false;
            }
            if add_displayed {
                let items: Vec<_> = self
                    .playlist_browser_results
                    .iter()
                    .filter_map(|index| self.playlist_browser_items.get(*index).cloned())
                    .collect();
                if !items.is_empty() {
                    let queue = self.active_queue();
                    self.send(Command::Add(queue, items, InsertMode::Append, false));
                }
            }
            if let Some(mode) = add_mode {
                let queue = self.active_queue();
                let mut indices: Vec<_> = self.playlist_browser_selected.iter().copied().collect();
                indices.sort_unstable();
                let items: Vec<_> = indices
                    .into_iter()
                    .filter_map(|index| self.playlist_browser_items.get(index).cloned())
                    .collect();
                if mode == InsertMode::AfterCurrent {
                    self.send(Command::AddAfterCurrent(queue, items));
                } else {
                    self.send(Command::Add(queue, items, mode, false));
                }
            }
            if close_dialog {
                self.playlist_browser_open = false;
            }
        }
        if self.output_device_open {
            if !self.output_devices_loaded && !self.output_devices_loading {
                self.refresh_output_devices();
            }
            if !self.cast_devices_loaded && !self.cast_devices_loading {
                self.refresh_cast_devices();
            }
            let casting_active = self.cast_device.is_some() || self.state.casting_to.is_some();
            let mut open = self.output_device_open;
            let mut chosen_output: Option<Option<OutputDeviceSelection>> = None;
            let mut chosen_cast: Option<Option<CastDeviceInfo>> = None;
            let mut refresh_output = false;
            let mut refresh_cast = false;
            egui::Window::new("Audio output")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(380.0)
                .show(ctx, |ui| {
                    ui.label(egui::RichText::new("Local output").strong());
                    let output_selected_text = self
                        .output_device
                        .as_ref()
                        .and_then(|selection| {
                            self.output_devices
                                .iter()
                                .find(|info| &info.selection == selection)
                                .map(OutputDeviceInfo::label)
                        })
                        .unwrap_or_else(|| {
                            self.output_device
                                .as_ref()
                                .map(|selection| selection.name.clone())
                                .unwrap_or_else(|| "System default".to_string())
                        });
                    ui.horizontal(|ui| {
                        ui.label("Device");
                        egui::ComboBox::from_id_salt("output_device_combo")
                            .selected_text(output_selected_text)
                            .width(280.0)
                            .height(360.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(
                                        self.output_device.is_none(),
                                        "System default",
                                    )
                                    .on_hover_text(
                                        "Follow the output device selected in the operating system",
                                    )
                                    .clicked()
                                {
                                    chosen_output = Some(None);
                                }
                                ui.separator();
                                for info in &self.output_devices {
                                    let selected =
                                        self.output_device.as_ref() == Some(&info.selection);
                                    if ui.selectable_label(selected, info.label()).clicked() {
                                        chosen_output = Some(Some(info.selection.clone()));
                                    }
                                }
                            });
                    });
                    if self.output_devices_loading {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new());
                            ui.label(egui::RichText::new("Looking for output devices…").weak());
                        });
                    } else if self.output_devices.is_empty() {
                        ui.label(egui::RichText::new("No output device detected").weak());
                    }
                    if ui
                        .add_enabled(
                            !self.output_devices_loading,
                            egui::Button::new("Refresh device list"),
                        )
                        .clicked()
                    {
                        refresh_output = true;
                    }
                    ui.separator();
                    ui.label(egui::RichText::new("TVs and Android devices (Cast)").strong());
                    let cast_selected_text = self
                        .cast_device
                        .as_ref()
                        .map(CastDeviceInfo::label)
                        .unwrap_or_else(|| "None".to_string());
                    ui.horizontal(|ui| {
                        ui.label("Device");
                        egui::ComboBox::from_id_salt("cast_device_combo")
                            .selected_text(cast_selected_text)
                            .width(280.0)
                            .height(240.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(
                                        self.cast_device.is_none(),
                                        "None (local output)",
                                    )
                                    .clicked()
                                {
                                    chosen_cast = Some(None);
                                }
                                ui.separator();
                                for device in &self.cast_devices {
                                    let selected = self.cast_device.as_ref() == Some(device);
                                    if ui
                                        .selectable_label(selected, device.label())
                                        .clicked()
                                    {
                                        chosen_cast = Some(Some(device.clone()));
                                    }
                                }
                            });
                    });
                    if self.cast_devices_loading {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new());
                            ui.label(egui::RichText::new("Looking for Cast devices…").weak());
                        });
                    } else if self.cast_devices.is_empty() {
                        ui.label(egui::RichText::new("No Cast device detected").weak());
                    }
                    if ui
                        .add_enabled(
                            !self.cast_devices_loading,
                            egui::Button::new("Refresh Cast devices"),
                        )
                        .clicked()
                    {
                        refresh_cast = true;
                    }
                });
            self.output_device_open = open;
            if refresh_output {
                self.refresh_output_devices();
            }
            if refresh_cast {
                self.refresh_cast_devices();
            }
            if let Some(selection) = chosen_output {
                if casting_active {
                    self.cast_device = None;
                    self.send(Command::CastDevice(None));
                }
                self.output_device = selection.clone();
                self.send(Command::OutputDevice(selection));
            }
            if let Some(selection) = chosen_cast {
                self.cast_device = selection.clone();
                self.send(Command::CastDevice(selection));
            }
        }
        if self.radio_browser_open {
            let mut close_dialog = false;
            let mut add_request = None;
            egui::Window::new("Radio Browser")
                .open(&mut self.radio_browser_open)
                .collapsible(false)
                .default_width(560.0)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Continent");
                        egui::ComboBox::from_id_salt("radio_browser_continent")
                            .selected_text(&self.radio_browser_continent)
                            .show_ui(ui, |ui| {
                                for (code, label) in [
                                    ("Africa", "Africa"),
                                    ("Asia", "Asia"),
                                    ("Europe", "Europe"),
                                    ("North America", "North America"),
                                    ("Oceania", "Oceania"),
                                    ("South America", "South America"),
                                ] {
                                    ui.selectable_value(
                                        &mut self.radio_browser_continent,
                                        code.to_string(),
                                        label,
                                    );
                                }
                            });
                    });
                    let countries = countries_for_continent(
                        &self.radio_browser_countries,
                        &self.radio_browser_continent,
                    );
                    if !self.radio_browser_country.is_empty()
                        && !countries
                            .iter()
                            .any(|(code, _)| code == &self.radio_browser_country)
                    {
                        self.radio_browser_country.clear();
                    }
                    ui.horizontal(|ui| {
                        ui.label("Country");
                        egui::ComboBox::from_id_salt("radio_browser_country")
                            .selected_text(if self.radio_browser_country.is_empty() {
                                "All countries"
                            } else {
                                countries
                                    .iter()
                                    .find(|(code, _)| code == &self.radio_browser_country)
                                    .map(|(_, name)| name.as_str())
                                    .unwrap_or("Tous les pays")
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.radio_browser_country,
                                    String::new(),
                                    "All countries",
                                );
                                for (code, name) in &countries {
                                    ui.selectable_value(
                                        &mut self.radio_browser_country,
                                        code.clone(),
                                        name,
                                    );
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Language");
                        egui::ComboBox::from_id_salt("radio_browser_language")
                            .selected_text(if self.radio_browser_language.is_empty() {
                                "All languages"
                            } else {
                                &self.radio_browser_language
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.radio_browser_language,
                                    String::new(),
                                    "All languages",
                                );
                                for language in &self.radio_browser_languages {
                                    ui.selectable_value(
                                        &mut self.radio_browser_language,
                                        language.clone(),
                                        language,
                                    );
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Search text");
                        ui.text_edit_singleline(&mut self.radio_browser_query);
                    });
                    if self.radio_browser_loading {
                        ui.spinner();
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!self.radio_browser_loading, egui::Button::new("Search"))
                            .clicked()
                        {
                            self.radio_browser_loading = true;
                            self.radio_browser_status = Some("Searching…".to_string());
                            let country_codes = countries_for_continent(
                                &self.radio_browser_countries,
                                &self.radio_browser_continent,
                            )
                            .into_iter()
                            .map(|(code, _)| code)
                            .filter(|code| {
                                self.radio_browser_country.is_empty()
                                    || code == &self.radio_browser_country
                            })
                            .collect();
                            spawn_radio_browser_search(
                                self.radio_browser_tx.clone(),
                                self.radio_browser_country.clone(),
                                country_codes,
                                self.radio_browser_language.clone(),
                                self.radio_browser_query.clone(),
                            );
                        }
                        if ui
                            .add_enabled(
                                !self.radio_browser_results.is_empty(),
                                egui::Button::new("Replace playlist"),
                            )
                            .clicked()
                        {
                            add_request =
                                Some((self.radio_browser_results.clone(), InsertMode::Replace));
                            close_dialog = true;
                        }
                        if ui
                            .add_enabled(
                                !self.radio_browser_results.is_empty(),
                                egui::Button::new("Add to playlist"),
                            )
                            .clicked()
                        {
                            add_request =
                                Some((self.radio_browser_results.clone(), InsertMode::Append));
                            close_dialog = true;
                        }
                    });
                    if let Some(status) = &self.radio_browser_status {
                        ui.label(status);
                    }
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, |ui| {
                            for station in &self.radio_browser_results {
                                ui.label(station.name());
                            }
                        });
                });
            if let Some((stations, mode)) = add_request {
                let queue = self.active_queue();
                self.send(Command::Add(queue, stations, mode, false));
            }
            if close_dialog {
                self.radio_browser_open = false;
            }
        }
        if self.youtube_open {
            let queues = self.state.queues.clone();
            let active_queue = self.state.active_queue;
            let mut action: Option<YoutubeAction> = None;
            let mut pending_add: Option<(u64, InsertMode, Vec<PlaylistItem>)> = None;
            egui::Window::new("YouTube search")
                .open(&mut self.youtube_open)
                .collapsible(false)
                .default_width(760.0)
                .default_height(560.0)
                .resizable(true)
                .show(ctx, |ui| {
                    let mut trigger_search = false;
                    ui.horizontal(|ui| {
                        let authenticated = self
                            .youtube_auth
                            .as_ref()
                            .is_some_and(|info| info.authenticated);
                        if authenticated {
                            ui.label("YouTube account: signed in");
                        } else {
                            ui.label(
                                egui::RichText::new("YouTube account: not signed in").weak(),
                            );
                            if ui.button("Sign in…").clicked() {
                                self.youtube_sign_in_requested = true;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Search");
                        let response = ui.add(
                            egui::TextEdit::singleline(&mut self.youtube_query)
                                .desired_width(280.0)
                                .hint_text("Title, album or artist"),
                        );
                        if response.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter))
                        {
                            trigger_search = true;
                        }
                        egui::ComboBox::from_id_salt("youtube_search_mode")
                            .selected_text(self.youtube_search_mode.label())
                            .show_ui(ui, |ui| {
                                for mode in [
                                    YoutubeSearchMode::All,
                                    YoutubeSearchMode::Tracks,
                                    YoutubeSearchMode::Albums,
                                    YoutubeSearchMode::Artists,
                                ] {
                                    ui.selectable_value(
                                        &mut self.youtube_search_mode,
                                        mode,
                                        mode.label(),
                                    );
                                }
                            });
                        if ui
                            .add_enabled(!self.youtube_loading, egui::Button::new("Search"))
                            .clicked()
                        {
                            trigger_search = true;
                        }
                    });
                    if trigger_search && !self.youtube_loading {
                        action = Some(YoutubeAction::Search);
                    }
                    ui.horizontal(|ui| {
                        if (self.youtube_view != YoutubeView::Search
                            || !self.youtube_history.is_empty())
                            && ui
                                .add_enabled(!self.youtube_loading, egui::Button::new("◀ Back"))
                                .clicked()
                        {
                            action = Some(YoutubeAction::Back);
                        }
                        match &self.youtube_view {
                            YoutubeView::Search => {
                                ui.label(egui::RichText::new("Search results").strong());
                            }
                            YoutubeView::ArtistAlbums { artist_name, .. } => {
                                ui.label(
                                    egui::RichText::new(format!("Artist: {artist_name}")).strong(),
                                );
                            }
                            YoutubeView::AlbumTracks { title, .. } => {
                                ui.label(
                                    egui::RichText::new(format!("Album: {title}")).strong(),
                                );
                            }
                            YoutubeView::ArtistTracks { artist_name } => {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "All tracks by {artist_name}"
                                    ))
                                    .strong(),
                                );
                            }
                        }
                    });
                    if self.youtube_loading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            if let Some(status) = &self.youtube_status {
                                ui.label(status);
                            }
                        });
                    } else if let Some(status) = &self.youtube_status {
                        ui.label(status);
                    }
                    ui.separator();
                    let current_view = self.youtube_view.clone();
                    let mut visible_tracks: Vec<(String, PlaylistItem)> = Vec::new();
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| match current_view {
                            YoutubeView::Search => {
                                if let Some(results) = &self.youtube_search_results {
                                    let mut displayed = 0usize;
                                    for item in &results.items {
                                        match item.kind {
                                            ytdl::SearchKind::Song | ytdl::SearchKind::Video => {
                                                let Some(video_id) = item.video_id.clone() else {
                                                    continue;
                                                };
                                                let Some(playlist_item) =
                                                    youtube_search_playlist_item(item)
                                                else {
                                                    continue;
                                                };
                                                let mut label = format!(
                                                    "[Track] {}",
                                                    item.title.trim()
                                                );
                                                let artists =
                                                    youtube_artists_text(&item.artists);
                                                if !artists.is_empty() {
                                                    label.push_str(&format!(" · {artists}"));
                                                }
                                                if let Some(album) = &item.album {
                                                    if !album.trim().is_empty() {
                                                        label.push_str(&format!(
                                                            " · {}",
                                                            album.trim()
                                                        ));
                                                    }
                                                }
                                                if let Some(duration) = item.duration_seconds {
                                                    label.push_str(&format!(
                                                        " · {}",
                                                        format_time(duration as f64)
                                                    ));
                                                }
                                                visible_tracks
                                                    .push((video_id.clone(), playlist_item));
                                                youtube_selectable_track(
                                                    ui,
                                                    &video_id,
                                                    label,
                                                    &mut self.youtube_selected_tracks,
                                                );
                                                displayed += 1;
                                            }
                                            ytdl::SearchKind::Album => {
                                                let Some(album_id) = &item.browse_id else {
                                                    continue;
                                                };
                                                let mut label =
                                                    format!("[Album] {}", item.title.trim());
                                                let artists =
                                                    youtube_artists_text(&item.artists);
                                                if !artists.is_empty() {
                                                    label.push_str(&format!(" — {artists}"));
                                                }
                                                if let Some(year) = item.year {
                                                    label.push_str(&format!(" ({year})"));
                                                }
                                                label.push_str("  ›");
                                                if ui
                                                    .add_sized(
                                                        [ui.available_width(), 24.0],
                                                        egui::Button::new(label)
                                                            .frame(false)
                                                            .wrap_mode(
                                                                egui::TextWrapMode::Truncate,
                                                            )
                                                            .sense(egui::Sense::click()),
                                                    )
                                                    .clicked()
                                                {
                                                    action = Some(YoutubeAction::OpenAlbum {
                                                        album_id: album_id.clone(),
                                                        title: item.title.clone(),
                                                    });
                                                }
                                                displayed += 1;
                                            }
                                            ytdl::SearchKind::Artist => {
                                                let artist_ref = item
                                                    .browse_id
                                                    .clone()
                                                    .unwrap_or_else(|| item.title.clone());
                                                let label = format!(
                                                    "[Artist] {}  ›",
                                                    item.title.trim()
                                                );
                                                if ui
                                                    .add_sized(
                                                        [ui.available_width(), 24.0],
                                                        egui::Button::new(label)
                                                            .frame(false)
                                                            .wrap_mode(
                                                                egui::TextWrapMode::Truncate,
                                                            )
                                                            .sense(egui::Sense::click()),
                                                    )
                                                    .clicked()
                                                {
                                                    action = Some(YoutubeAction::OpenArtist {
                                                        artist_ref,
                                                        artist_name: item.title.clone(),
                                                    });
                                                }
                                                displayed += 1;
                                            }
                                            _ => {}
                                        }
                                    }
                                    if displayed == 0 {
                                        ui.label(egui::RichText::new("No results.").weak());
                                    }
                                } else if !self.youtube_loading {
                                    ui.label(
                                        egui::RichText::new(
                                            "Enter a title, album or artist name and press Search.",
                                        )
                                        .weak(),
                                    );
                                }
                            }
                            YoutubeView::ArtistAlbums { artist_name, .. } => {
                                ui.horizontal(|ui| {
                                    if ui.button("All tracks of this artist").clicked() {
                                        action = Some(YoutubeAction::OpenArtistTracks {
                                            artist_name,
                                        });
                                    }
                                });
                                if let Some(albums) = &self.youtube_artist_albums {
                                    if albums.albums.is_empty() {
                                        ui.label(
                                            egui::RichText::new("No albums found.").weak(),
                                        );
                                    }
                                    for album in &albums.albums {
                                        let mut label = album.title.trim().to_string();
                                        let artists = youtube_artists_text(&album.artists);
                                        if !artists.is_empty() {
                                            label.push_str(&format!(" — {artists}"));
                                        }
                                        let mut meta = Vec::new();
                                        if let Some(album_type) = &album.album_type {
                                            meta.push(album_type.clone());
                                        }
                                        if let Some(year) = album.year {
                                            meta.push(year.to_string());
                                        }
                                        if !meta.is_empty() {
                                            label.push_str(&format!(" ({})", meta.join(", ")));
                                        }
                                        label.push_str("  ›");
                                        if ui
                                            .add_sized(
                                                [ui.available_width(), 24.0],
                                                egui::Button::new(label)
                                                    .frame(false)
                                                    .wrap_mode(egui::TextWrapMode::Truncate)
                                                    .sense(egui::Sense::click()),
                                            )
                                            .clicked()
                                        {
                                            action = Some(YoutubeAction::OpenAlbum {
                                                album_id: album.browse_id.clone(),
                                                title: album.title.clone(),
                                            });
                                        }
                                    }
                                } else if !self.youtube_loading {
                                    ui.label(
                                        egui::RichText::new("No albums loaded.").weak(),
                                    );
                                }
                            }
                            YoutubeView::AlbumTracks { .. } => {
                                if let Some(info) = &self.youtube_album_info {
                                    let mut header = info.title.trim().to_string();
                                    let artists = youtube_artists_text(&info.artists);
                                    if !artists.is_empty() {
                                        header.push_str(&format!(" — {artists}"));
                                    }
                                    let mut meta = Vec::new();
                                    if let Some(album_type) = &info.album_type {
                                        meta.push(album_type.clone());
                                    }
                                    if let Some(year) = info.year {
                                        meta.push(year.to_string());
                                    }
                                    if !meta.is_empty() {
                                        header.push_str(&format!(" ({})", meta.join(", ")));
                                    }
                                    if let Some(duration) = info.duration_seconds {
                                        header.push_str(&format!(
                                            " · {}",
                                            format_time(duration as f64)
                                        ));
                                    }
                                    ui.label(egui::RichText::new(header).strong());
                                    if info.tracks.is_empty() {
                                        ui.label(
                                            egui::RichText::new("No tracks found.").weak(),
                                        );
                                    }
                                    for (position, track) in info.tracks.iter().enumerate() {
                                        let playlist_item =
                                            youtube_album_track_playlist_item(track);
                                        let number = track
                                            .index
                                            .unwrap_or((position + 1) as u64);
                                        let mut label = format!(
                                            "{number:>2}. {}",
                                            youtube_track_label(
                                                &track.title,
                                                &track.artists,
                                                &track.video_id
                                            )
                                        );
                                        if let Some(duration) = track.duration_seconds {
                                            label.push_str(&format!(
                                                " · {}",
                                                format_time(duration as f64)
                                            ));
                                        }
                                        visible_tracks
                                            .push((track.video_id.clone(), playlist_item));
                                        youtube_selectable_track(
                                            ui,
                                            &track.video_id,
                                            label,
                                            &mut self.youtube_selected_tracks,
                                        );
                                    }
                                } else if !self.youtube_loading {
                                    ui.label(
                                        egui::RichText::new("No album tracks loaded.").weak(),
                                    );
                                }
                            }
                            YoutubeView::ArtistTracks { .. } => {
                                if let Some(tracks) = &self.youtube_artist_tracks {
                                    if tracks.is_empty() {
                                        ui.label(
                                            egui::RichText::new("No tracks found.").weak(),
                                        );
                                    }
                                    for item in tracks {
                                        let Some(video_id) = item.video_id.clone() else {
                                            continue;
                                        };
                                        let Some(playlist_item) =
                                            youtube_search_playlist_item(item)
                                        else {
                                            continue;
                                        };
                                        let mut label = youtube_track_label(
                                            &item.title,
                                            &item.artists,
                                            &video_id,
                                        );
                                        if let Some(album) = &item.album {
                                            if !album.trim().is_empty() {
                                                label.push_str(&format!(
                                                    " · {}",
                                                    album.trim()
                                                ));
                                            }
                                        }
                                        if let Some(duration) = item.duration_seconds {
                                            label.push_str(&format!(
                                                " · {}",
                                                format_time(duration as f64)
                                            ));
                                        }
                                        visible_tracks
                                            .push((video_id.clone(), playlist_item));
                                        youtube_selectable_track(
                                            ui,
                                            &video_id,
                                            label,
                                            &mut self.youtube_selected_tracks,
                                        );
                                    }
                                } else if !self.youtube_loading {
                                    ui.label(
                                        egui::RichText::new("No tracks loaded.").weak(),
                                    );
                                }
                            }
                        });
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                !visible_tracks.is_empty(),
                                egui::Button::new("Select all"),
                            )
                            .clicked()
                        {
                            self.youtube_selected_tracks = visible_tracks
                                .iter()
                                .map(|(video_id, _)| video_id.clone())
                                .collect();
                        }
                        if ui
                            .add_enabled(
                                !self.youtube_selected_tracks.is_empty(),
                                egui::Button::new("Clear selection"),
                            )
                            .clicked()
                        {
                            self.youtube_selected_tracks.clear();
                        }
                        ui.label(
                            egui::RichText::new(format!(
                                "{} track{} selected",
                                self.youtube_selected_tracks.len(),
                                if self.youtube_selected_tracks.len() == 1 {
                                    ""
                                } else {
                                    "s"
                                }
                            ))
                            .weak(),
                        );
                        ui.label(
                            egui::RichText::new("Ctrl/Command-click to select several tracks")
                                .small()
                                .weak(),
                        );
                    });
                    let mut destination = self
                        .youtube_destination
                        .filter(|id| queues.iter().any(|queue| queue.id == *id))
                        .unwrap_or(active_queue);
                    let mut chosen_destination = None;
                    ui.horizontal(|ui| {
                        ui.label("Destination");
                        egui::ComboBox::from_id_salt("youtube_destination")
                            .selected_text(
                                queues
                                    .iter()
                                    .find(|queue| queue.id == destination)
                                    .map(QueueInfo::label)
                                    .unwrap_or_else(|| "Active playlist".to_string()),
                            )
                            .show_ui(ui, |ui| {
                                for queue in &queues {
                                    if ui
                                        .selectable_label(
                                            destination == queue.id,
                                            queue.label(),
                                        )
                                        .clicked()
                                    {
                                        chosen_destination = Some(queue.id);
                                    }
                                }
                            });
                    });
                    if let Some(id) = chosen_destination {
                        self.youtube_destination = Some(id);
                        destination = id;
                    }
                    let selected_items: Vec<PlaylistItem> = visible_tracks
                        .iter()
                        .filter(|(video_id, _)| {
                            self.youtube_selected_tracks.contains(video_id)
                        })
                        .map(|(_, item)| item.clone())
                        .collect();
                    let has_selection = !selected_items.is_empty();
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(has_selection, egui::Button::new("Replace playlist"))
                            .on_hover_text(
                                "Replace the destination playlist with the selected tracks",
                            )
                            .clicked()
                        {
                            pending_add = Some((
                                destination,
                                InsertMode::Replace,
                                selected_items.clone(),
                            ));
                        }
                        if ui
                            .add_enabled(has_selection, egui::Button::new("Add to top"))
                            .clicked()
                        {
                            pending_add = Some((
                                destination,
                                InsertMode::Prepend,
                                selected_items.clone(),
                            ));
                        }
                        if ui
                            .add_enabled(has_selection, egui::Button::new("Add to end"))
                            .clicked()
                        {
                            pending_add = Some((
                                destination,
                                InsertMode::Append,
                                selected_items.clone(),
                            ));
                        }
                        if ui
                            .add_enabled(
                                has_selection,
                                egui::Button::new("Add after current"),
                            )
                            .clicked()
                        {
                            pending_add = Some((
                                destination,
                                InsertMode::AfterCurrent,
                                selected_items.clone(),
                            ));
                        }
                    });
                });
            if let Some((queue, mode, items)) = pending_add {
                if !items.is_empty() {
                    if mode == InsertMode::AfterCurrent {
                        self.send(Command::AddAfterCurrent(queue, items));
                    } else {
                        self.send(Command::Add(queue, items, mode, false));
                    }
                }
            }
            match action {
                Some(YoutubeAction::Search) => self.youtube_start_search(),
                Some(YoutubeAction::OpenArtist {
                    artist_ref,
                    artist_name,
                }) => self.youtube_navigate(
                    YoutubeView::ArtistAlbums {
                        artist_ref,
                        artist_name,
                    },
                    true,
                ),
                Some(YoutubeAction::OpenAlbum { album_id, title }) => self.youtube_navigate(
                    YoutubeView::AlbumTracks { album_id, title },
                    true,
                ),
                Some(YoutubeAction::OpenArtistTracks { artist_name }) => self.youtube_navigate(
                    YoutubeView::ArtistTracks { artist_name },
                    true,
                ),
                Some(YoutubeAction::Back) => self.youtube_go_back(),
                None => {}
            }
        }
        if self.equalizer_open {
            let mut settings = self.state.equalizer;
            let mut changed = false;
            egui::Window::new("Equalizer")
                .open(&mut self.equalizer_open)
                .collapsible(false)
                .default_width(560.0)
                .default_height(340.0)
                .show(ctx, |ui| {
                    ui.set_min_height(240.0);
                    changed |= ui.checkbox(&mut settings.bypass, "Bypass").changed();
                    ui.horizontal(|ui| {
                        ui.label("Preamp");
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut settings.preamp, -12.0..=12.0).suffix(" dB"),
                            )
                            .changed();
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        for (index, frequency) in [
                            "31", "63", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            ui.vertical(|ui| {
                                changed |= ui
                                    .add(
                                        egui::Slider::new(&mut settings.bands[index], -12.0..=12.0)
                                            .vertical()
                                            .show_value(true)
                                            .suffix(" dB"),
                                    )
                                    .changed();
                                ui.label(format!("{frequency} Hz"));
                            });
                        }
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Flat").clicked() {
                            settings = EqualizerSettings::default();
                            changed = true;
                        }
                        if ui.button("Bass").clicked() {
                            settings.bands = [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
                            changed = true;
                        }
                        if ui.button("Voice").clicked() {
                            settings.bands = [-2.0, -1.0, 0.0, 1.0, 3.0, 4.0, 3.0, 1.0, 0.0, -1.0];
                            changed = true;
                        }
                        if ui.button("Classical").clicked() {
                            settings.bands = [4.0, 3.0, 2.0, 0.0, -2.0, -2.0, 0.0, 2.0, 3.0, 4.0];
                            changed = true;
                        }
                        if ui.button("Reset").clicked() {
                            settings = EqualizerSettings::default();
                            changed = true;
                        }
                    });
                });
            if changed {
                self.state.equalizer = settings;
                self.send(Command::Equalizer(settings));
            }
        }
        if self.auto_mix_open {
            let mut settings = self.state.auto_mix.settings;
            let status = self.state.auto_mix.status.clone();
            let mut changed = false;
            egui::Window::new("Auto-mix")
                .open(&mut self.auto_mix_open)
                .collapsible(false)
                .resizable(false)
                .default_width(460.0)
                .show(ctx, |ui| {
                    changed |= ui
                        .checkbox(&mut settings.enabled, "Enable smart auto-mix")
                        .on_hover_text(
                            "Choose fade points from the loudness curves of the current and next tracks",
                        )
                        .changed();
                    ui.add_enabled_ui(settings.enabled, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Transition window");
                            changed |= ui
                                .add(
                                    egui::Slider::new(
                                        &mut settings.window_seconds,
                                        automix_mode::MIN_WINDOW_SECONDS
                                            ..=automix_mode::MAX_WINDOW_SECONDS,
                                    )
                                    .suffix(" s"),
                                )
                                .on_hover_text(
                                    "How far from the end and start of the tracks the matcher looks for matching fade points",
                                )
                                .changed();
                        });
                        changed |= ui
                            .checkbox(
                                &mut settings.crossfade_enabled,
                                "Crossfade at the end of each track",
                            )
                            .on_hover_text(
                                "Enable a standard 1–5 s fade-out / fade-in crossfade in addition to smart auto-mix",
                            )
                            .changed();
                        ui.horizontal(|ui| {
                            ui.label("Crossfade duration");
                            changed |= ui
                                .add_enabled(
                                    settings.crossfade_enabled,
                                    egui::Slider::new(
                                        &mut settings.crossfade_seconds,
                                        automix_mode::MIN_CROSSFADE_SECONDS
                                            ..=automix_mode::MAX_CROSSFADE_SECONDS,
                                    )
                                    .suffix(" s"),
                                )
                                .on_hover_text(
                                    "Overlap duration between the end of the current track and the start of the next one",
                                )
                                .changed();
                        });
                        changed |= ui
                            .add_enabled(
                                settings.crossfade_enabled,
                                egui::Checkbox::new(
                                    &mut settings.smart_priority,
                                    "Smart auto-mix priority",
                                ),
                            )
                            .on_hover_text(
                                "Keep the loudness-based smart auto-mix transition as the main plan; the 1–5 s crossfade is then used only when the smart plan is unavailable or would be an abrupt cut. Unchecked, the crossfade is overlaid on the last seconds of the smart transition.",
                            )
                            .changed();
                    });
                    ui.label(
                        egui::RichText::new(
                            "Auto-mix only plans the transition when it is enabled. The loudness-based plan stays active when both tracks are analyzed. Without Smart priority, the end-of-track crossfade overlays a standard fade-out / fade-in on the last seconds of that transition. With Smart priority, the loudness plan is kept as-is and the crossfade is used only when that plan is unavailable or would be an abrupt cut. Otherwise the regular No gap / Crossfade behavior is kept unchanged.",
                        )
                        .weak(),
                    );
                    ui.separator();
                    ui.label(egui::RichText::new("Status").strong());
                    ui.label(status);
                });
            if changed {
                let settings = settings.normalized();
                self.state.auto_mix.settings = settings;
                self.send(Command::AutoMix(settings));
            }
        }
        if self.taste_open {
            let taste = self.state.taste.clone();
            let queues = self.state.queues.clone();
            let active = self.state.active_queue;
            if self
                .taste_source
                .is_none_or(|id| !queues.iter().any(|queue| queue.id == id))
            {
                self.taste_source = Some(active);
            }
            if self
                .taste_destination
                .is_none_or(|id| !queues.iter().any(|queue| queue.id == id))
            {
                self.taste_destination = Some(active);
            }
            let mut source = self.taste_source.unwrap_or(active);
            let mut destination = self.taste_destination.unwrap_or(active);
            let mut open = self.taste_open;
            let mut duration = self.taste_duration;
            let mut fade = self.taste_fade;
            let mut looping = self.taste_looping;
            let mut close_requested = false;
            let mut play = false;
            let mut pause = false;
            let mut stop = false;
            let mut like = false;
            let mut dislike = false;
            let mut minimize = false;
            egui::Window::new("Taste")
                .open(&mut open)
                .collapsible(true)
                .resizable(false)
                .default_width(360.0)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Source");
                        ui.add_enabled_ui(!taste.active, |ui| {
                            egui::ComboBox::from_id_salt("taste_source")
                                .selected_text(
                                    queues
                                        .iter()
                                        .find(|queue| queue.id == source)
                                        .map(QueueInfo::label)
                                        .unwrap_or_else(|| "Playlist".to_string()),
                                )
                                .show_ui(ui, |ui| {
                                    for queue in &queues {
                                        ui.selectable_value(
                                            &mut source,
                                            queue.id,
                                            queue.label(),
                                        );
                                    }
                                });
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Destination");
                        ui.add_enabled_ui(!taste.active, |ui| {
                            egui::ComboBox::from_id_salt("taste_destination")
                                .selected_text(
                                    queues
                                        .iter()
                                        .find(|queue| queue.id == destination)
                                        .map(QueueInfo::label)
                                        .unwrap_or_else(|| "Playlist".to_string()),
                                )
                                .show_ui(ui, |ui| {
                                    for queue in &queues {
                                        ui.selectable_value(
                                            &mut destination,
                                            queue.id,
                                            queue.label(),
                                        );
                                    }
                                });
                        });
                    });
                    let same_queue = source == destination;
                    let destination_label = queues
                        .iter()
                        .find(|queue| queue.id == destination)
                        .map(QueueInfo::label)
                        .unwrap_or_else(|| "the destination".to_string());
                    ui.label(
                        egui::RichText::new(if same_queue {
                            "Liked tracks move to the top of the source playlist."
                        } else {
                            "Liked tracks are copied to the destination; the source is left unchanged."
                        })
                        .small()
                        .weak(),
                    );
                    ui.horizontal(|ui| {
                        ui.label("Duration");
                        ui.add_enabled(
                            !taste.active,
                            egui::Slider::new(&mut duration, 10..=30).suffix(" s"),
                        );
                    });
                    let max_fade = (duration / 3).max(1);
                    fade = fade.clamp(1, max_fade);
                    ui.horizontal(|ui| {
                        ui.label("Fade");
                        ui.add_enabled(
                            !taste.active,
                            egui::Slider::new(&mut fade, 1..=max_fade).suffix(" s"),
                        );
                    });
                    ui.checkbox(&mut looping, "Loop the whole source playlist");
                    ui.label(
                        egui::RichText::new("The fade never exceeds one third of the duration.")
                            .small()
                            .weak(),
                    );
                    ui.separator();
                    if taste.active {
                        if let Some(track) = &taste.track {
                            ui.label(
                                egui::RichText::new(track)
                                    .family(egui::FontFamily::Name(BOLD_FONT_FAMILY.into()))
                                    .strong()
                                    .size(16.0),
                            );
                        }
                        if let Some(location) = &taste.location {
                            let width = ui.available_width();
                            let displayed = truncate_left_to_width(ui, location, width);
                            ui.add(
                                egui::Label::new(egui::RichText::new(displayed).small().weak())
                                    .truncate(),
                            )
                            .on_hover_text(location);
                        }
                        if taste.playing {
                            let progress =
                                (taste.elapsed / taste.duration.max(0.001)).clamp(0.0, 1.0) as f32;
                            ui.add(egui::ProgressBar::new(progress));
                            ui.label(format!(
                                "{:.0} s remaining",
                                (taste.duration - taste.elapsed).max(0.0)
                            ));
                        } else {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Preparing the next preview…");
                            });
                        }
                    } else if taste.finished {
                        ui.label("Every queued track has been previewed.");
                    } else if let Some(error) = &taste.error {
                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                    } else {
                        ui.label("Press Play to preview the source playlist in random order.");
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!taste.active || taste.paused, egui::Button::new("Play"))
                            .clicked()
                        {
                            play = true;
                        }
                        if ui
                            .add_enabled(taste.active && !taste.paused, egui::Button::new("Pause"))
                            .clicked()
                        {
                            pause = true;
                        }
                        if ui
                            .add_enabled(taste.active, egui::Button::new("Stop"))
                            .clicked()
                        {
                            stop = true;
                        }
                        if ui
                            .button("Minimize")
                            .on_hover_text("Collapse the window to its title bar")
                            .clicked()
                        {
                            minimize = true;
                        }
                        if ui.button("Close").clicked() {
                            close_requested = true;
                        }
                    });
                    if taste.active {
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui
                                .add(taste_action_button("I like it", TASTE_LIKE_COLOR))
                                .on_hover_text(if same_queue {
                                    "Move this track to the top of the playlist and continue"
                                } else {
                                    "Add this track to the destination playlist and continue"
                                })
                                .clicked()
                            {
                                like = true;
                            }
                            if ui
                                .add(taste_action_button("Not for me", TASTE_DISLIKE_COLOR))
                                .on_hover_text(if same_queue {
                                    "Skip this preview and remove the track from the playlist"
                                } else {
                                    "Skip this preview without removing it from the source"
                                })
                                .clicked()
                            {
                                dislike = true;
                            }
                        });
                        if !same_queue {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Liked tracks are added to {destination_label}."
                                ))
                                .small()
                                .weak(),
                            );
                        }
                    }
                });
            self.taste_source = Some(source);
            self.taste_destination = Some(destination);
            self.taste_duration = duration;
            self.taste_fade = fade;
            if minimize {
                set_taste_window_collapsed(ctx, true);
            }
            if looping != self.taste_looping {
                self.taste_looping = looping;
                if open && !close_requested {
                    self.send(Command::TasteSetLoop(looping));
                }
            }
            if close_requested {
                open = false;
            }
            if !open {
                if taste.active {
                    self.send(Command::TasteStop);
                }
                self.taste_open = false;
            } else if play {
                if taste.active && taste.paused {
                    self.send(Command::TasteTogglePause);
                } else {
                    self.send(Command::TasteStart {
                        source,
                        destination,
                        duration: duration as f64,
                        fade: fade as f64,
                        looping,
                    });
                }
            } else if pause {
                self.send(Command::TasteTogglePause);
            } else if stop {
                self.send(Command::TasteStop);
            } else if like {
                self.send(Command::TasteNext { dislike: false });
            } else if dislike {
                self.send(Command::TasteNext { dislike: true });
            }
        }
        if let Some((id, mut name)) = self.rename_queue.clone() {
            if name.chars().count() > 20 {
                name = name.chars().take(20).collect();
            }
            let mut save = false;
            let mut cancel = false;
            egui::Window::new("Rename playlist")
                .collapsible(false)
                .resizable(false)
                .default_width(300.0)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Display name for Playlist {} (20 characters maximum)",
                        id + 1
                    ));
                    ui.add(
                        egui::TextEdit::singleline(&mut name).desired_width(ui.available_width()),
                    );
                    ui.label(
                        egui::RichText::new(format!("{}/20", name.chars().count()))
                            .small()
                            .weak(),
                    );
                    ui.label(
                        egui::RichText::new("Leave empty to use the playlist number again.")
                            .small()
                            .weak(),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            save = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
            if save {
                let trimmed = name.trim();
                let name = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.chars().take(20).collect::<String>())
                };
                self.send(Command::RenameQueue(id, name));
                self.rename_queue = None;
            } else if cancel {
                self.rename_queue = None;
            } else {
                self.rename_queue = Some((id, name));
            }
        }
        if self.filter_open {
            if self.state.filter.is_empty() {
                self.filter_open = false;
            } else {
                let mut chain = self.state.filter.clone();
                let index = self.filter_edit_index.min(chain.len() - 1);
                self.filter_edit_index = index;
                let mut settings = chain.filters[index];
                let mut changed = false;
                let mut remove = false;
                let mut open_manager = false;
                let title = format!(
                    "Filter {} of {} — {}",
                    index + 1,
                    chain.len(),
                    settings.kind.label()
                );
                egui::Window::new(title)
                    .open(&mut self.filter_open)
                    .collapsible(false)
                    .resizable(false)
                    .default_width(400.0)
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Position {} in the chain — applied after the filters above it.",
                                    index + 1
                                ))
                                .small(),
                            );
                        });
                        if ui.button("Show filter manager…").clicked() {
                            open_manager = true;
                        }
                        ui.separator();
                        ui.label(settings.kind.description());
                        ui.separator();
                        for (param_index, param) in settings.kind.params().iter().enumerate() {
                            let mut value = settings.values[param_index];
                            ui.horizontal(|ui| {
                                ui.label(param.name);
                                let mut slider =
                                    egui::Slider::new(&mut value, param.min..=param.max)
                                        .logarithmic(param.logarithmic);
                                if param.integer {
                                    slider = slider.step_by(1.0).fixed_decimals(0);
                                }
                                if !param.unit.is_empty() {
                                    slider = slider.suffix(format!(" {}", param.unit));
                                }
                                changed |= ui.add(slider).changed();
                            });
                            settings.values[param_index] = value;
                        }
                        if settings.kind == FilterKind::Vinyl {
                            ui.small("Type: 0 = dull, 1 = clear, 2 = cassette");
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("Reset").clicked() {
                                settings = FilterSettings::for_kind(settings.kind);
                                changed = true;
                            }
                            if ui.button("Remove from chain").clicked() {
                                remove = true;
                            }
                        });
                    });
                if open_manager {
                    self.filters_help_open = true;
                }
                if remove {
                    chain.remove(index);
                    if index < self.filter_edit_index {
                        self.filter_edit_index -= 1;
                    }
                    self.set_filter_chain(chain);
                } else if changed {
                    chain.filters[index] = settings.sanitized();
                    self.set_filter_chain(chain);
                }
            }
        }
        if self.filters_help_open {
            let mut open = self.filters_help_open;
            let mut chain = self.state.filter.clone();
            let mut changed = false;
            let mut add_kind = None;
            let mut remove_index = None;
            let mut reorder = None;
            let mut open_settings = None;
            egui::Window::new("Filter manager")
                .open(&mut open)
                .collapsible(false)
                .default_width(600.0)
                .default_height(560.0)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.label(
                            "Filters are applied from top to bottom. Drag the ≡ handle, or use the \
                             arrows, to change the order. Several filters can be active at once.",
                        );
                        ui.separator();
                        if chain.is_empty() {
                            ui.label(
                                egui::RichText::new(
                                    "No filter is active. Add one from the list below.",
                                )
                                .italics(),
                            );
                        }
                        for index in 0..chain.len() {
                            let settings = chain.filters[index];
                            let row = ui.horizontal(|ui| {
                                ui.dnd_drag_source(
                                    egui::Id::new(("filter_drag", index)),
                                    index,
                                    |ui| {
                                        ui.label("≡").on_hover_text("Drag to reorder");
                                    },
                                );
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{}. {}",
                                        index + 1,
                                        settings.kind.label()
                                    ))
                                    .strong(),
                                );
                                if let Some(summary) = filter_param_summary(settings.kind) {
                                    ui.label(egui::RichText::new(summary).small());
                                }
                                if ui.button("Settings…").clicked() {
                                    open_settings = Some(index);
                                }
                                if ui.button("Reset").clicked() {
                                    chain.filters[index] = FilterSettings::for_kind(settings.kind);
                                    changed = true;
                                }
                                if ui.button("Remove").clicked() {
                                    remove_index = Some(index);
                                }
                                if ui
                                    .add_enabled(index > 0, egui::Button::new("↑"))
                                    .on_hover_text("Move earlier")
                                    .clicked()
                                {
                                    reorder = Some((index, index - 1));
                                }
                                if ui
                                    .add_enabled(index + 1 < chain.len(), egui::Button::new("↓"))
                                    .on_hover_text("Move later")
                                    .clicked()
                                {
                                    reorder = Some((index, index + 1));
                                }
                            });
                            if let Some(from) = row.response.dnd_hover_payload::<usize>() {
                                if *from != index {
                                    ui.painter().hline(
                                        row.response.rect.x_range(),
                                        row.response.rect.top(),
                                        egui::Stroke::new(
                                            2.0_f32,
                                            ui.visuals().selection.stroke.color,
                                        ),
                                    );
                                }
                            }
                            if let Some(from) = row.response.dnd_release_payload::<usize>() {
                                if *from != index {
                                    reorder = Some((*from, index));
                                }
                            }
                        }
                        ui.separator();
                        ui.label(egui::RichText::new("Add a filter").strong());
                        for (heading, kinds) in [
                            ("Classic filters", FilterKind::CLASSIC.as_slice()),
                            ("Effects", FilterKind::EFFECTS.as_slice()),
                        ] {
                            ui.heading(heading);
                            for &kind in kinds {
                                let active = chain.contains(kind);
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(kind.label()).strong());
                                    if active {
                                        ui.label(egui::RichText::new("Active").strong());
                                    } else if ui.button("Add").clicked() {
                                        add_kind = Some(kind);
                                    }
                                });
                                ui.label(kind.description());
                                if let Some(summary) = filter_param_summary(kind) {
                                    ui.label(
                                        egui::RichText::new(format!("Settings: {summary}")).small(),
                                    );
                                }
                                ui.separator();
                            }
                        }
                        ui.label(
                            "Classic filters and most effects come from the oxideav-audio-filter \
                             crate. Vinyl is the VinylDsp effect from the doux project.",
                        );
                    });
                });
            if let Some((from, to)) = reorder {
                chain.move_filter(from, to);
                if self.filter_edit_index == from {
                    self.filter_edit_index = to;
                } else if from < self.filter_edit_index && to >= self.filter_edit_index {
                    self.filter_edit_index -= 1;
                } else if from > self.filter_edit_index && to <= self.filter_edit_index {
                    self.filter_edit_index += 1;
                }
                changed = true;
            }
            if let Some(index) = remove_index {
                chain.remove(index);
                if index < self.filter_edit_index {
                    self.filter_edit_index -= 1;
                }
                changed = true;
            }
            if let Some(kind) = add_kind {
                let index = chain.add(kind);
                self.filter_edit_index = index;
                changed = true;
            }
            if let Some(index) = open_settings {
                self.filter_edit_index = index;
                self.filter_open = true;
            }
            if changed {
                self.set_filter_chain(chain);
            }
            self.filters_help_open = open;
        }
        if self.filters_reference_open {
            let mut open = self.filters_reference_open;
            egui::Window::new("Audio filters")
                .open(&mut open)
                .collapsible(false)
                .default_width(600.0)
                .default_height(560.0)
                .show(ctx, |ui| {
                    ui.label(
                        "The filter chain is applied in order, from the first filter to the last. \
                         Use Audio → Filter manager to add filters, adjust their settings and \
                         reorder them.",
                    );
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for (heading, kinds) in [
                                ("Classic filters", FilterKind::CLASSIC.as_slice()),
                                ("Effects", FilterKind::EFFECTS.as_slice()),
                            ] {
                                ui.heading(heading);
                                for &kind in kinds {
                                    ui.label(egui::RichText::new(kind.label()).strong());
                                    ui.label(kind.description());
                                    if let Some(summary) = filter_param_summary(kind) {
                                        ui.label(
                                            egui::RichText::new(format!("Parameters: {summary}"))
                                                .small(),
                                        );
                                    }
                                    ui.add_space(6.0);
                                }
                            }
                        });
                });
            self.filters_reference_open = open;
        }
        if self.info_open {
            egui::Window::new("Track info")
                .open(&mut self.info_open)
                .collapsible(false)
                .show(ctx, |ui| match &self.info {
                    Some(Ok(info)) => {
                        let location = super::source::display_location(&info.path);
                        let directory = super::source::display_directory(&info.path);
                        ui.label(format!("Path: {directory}"));
                        ui.label(format!(
                            "Filename: {}",
                            super::source::display_name(&info.path).unwrap_or_default()
                        ));
                        ui.label(format!("Full path: {location}"));
                        ui.label(format!(
                            "Total duration: {}",
                            format_time(info.duration_secs)
                        ));
                        ui.label(format!("Codec: {}", info.codec));
                    }
                    Some(Err(error)) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                    }
                    None => {
                        ui.spinner();
                    }
                });
        }
        if self.shortcuts_open {
            egui::Window::new("Keyboard shortcuts")
                .open(&mut self.shortcuts_open)
                .collapsible(false)
                .show(ctx, |ui| {
                    egui::Grid::new("keyboard_shortcuts")
                        .num_columns(2)
                        .striped(true)
                        .show(ui, |ui| {
                            for (shortcut, action) in [
                                ("+", "Increase volume by 0.01"),
                                ("-", "Decrease volume by 0.01"),
                                ("=", "Set volume to 1.0"),
                                ("Alt+U", "Open URL or remote folder"),
                                ("Alt+F", "Open files"),
                                ("Alt+D", "Open folder"),
                                ("Alt+C", "Clear active playlist"),
                                ("N", "Next track"),
                                ("P", "Previous track"),
                                ("Right arrow", "Seek forward 5 seconds"),
                                ("Left arrow", "Seek backward 5 seconds"),
                                ("Alt+T", "Toggle effects on/off"),
                                ("Alt+M", "Toggle fullscreen"),
                                ("Space", "Pause or resume"),
                                ("Shift+P", "Play"),
                                ("Shift+S", "Stop"),
                                ("S", "Toggle shuffle"),
                                ("F", "Toggle follow"),
                            ] {
                                ui.label(shortcut);
                                ui.label(action);
                                ui.end_row();
                            }
                        });
                });
        }
        if self.codecs_open {
            egui::Window::new("Supported codecs and formats")
                .open(&mut self.codecs_open)
                .default_width(560.0)
                .default_height(480.0)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.heading("Lossy and lossless codecs");
                        ui.label("AAC: decoded by the pure-Rust fdk-aac-rs port. AAC-LC, HE-AAC, HE-AAC v2, AAC-LD, AAC-ELD, ELDv2 and xHE-AAC/USAC are supported, in raw ADTS, ADIF, LATM/LOAS files and in M4A/MP4/MKV containers.");
                        ui.label("ALAC: Apple's lossless audio codec.");
                        ui.label("FLAC: open lossless audio compression.");
                        ui.label("MPEG Audio: MP1, MP2, MP3 and mp3PRO (SBR extension decoded by the local tems-mp3 crate).");
                        ui.label("Vorbis: lossy audio, usually stored in Ogg containers.");
                        ui.label("Opus: modern lossy audio, supported in Ogg, WebM and MKV.");
                        ui.label("OAC (Open Audio Codec): decoded by the local oac crate, in native .oac files and Ogg OacHead streams.");
                        ui.label("Monkey's Audio (APE): lossless; version 3950 and later.");
                        ui.label("WavPack: lossless, 16/24/32-bit integer or 32-bit float, mono or stereo.");
                        ui.label("TwinVQ (VQF): lossy audio, mono or stereo.");
                        ui.label("Bonk: lossy or lossless audio, decoded by the pure-Rust bonk crate.");
                        ui.label("TTA: True Audio lossless audio.");
                        ui.label("TAA: TeMS Advanced Audio, an experimental MDCT codec decoded by the local taa crate.");
                        ui.label("OptimFROG (OFR/OFS): lossless audio, decoded by the local openfrog crate.");
                        ui.label("CELT: Ogg-encapsulated CELT audio.");
                        ui.label("Speex: Ogg-encapsulated narrowband, wideband and ultra-wideband speech audio.");
                        ui.label("RealAudio: 14.4, 28.8, Cook, Lossless/RALF, SIPR, ATRAC3, AC-3 and AAC in RA/RM/IVR files. RealMedia video is ignored.");
                        ui.label("AC-3, E-AC-3 and AC-4: Dolby Digital, Dolby Digital Plus and AC-4 audio.");
                        ui.label("DTS: DTS Core audio. The EXSS/XCH/XXCH/X96/XLL extension substreams are not decoded.");
                        ui.label("WMA: Windows Media Audio v1 and v2. WMA Pro and WMA Lossless are not decoded.");
                        ui.label("Musepack: SV7 and SV8 audio.");
                        ui.label("Shorten (SHN): lossless audio, usually wrapped in a WAV/AIFF header.");
                        ui.separator();
                        ui.heading("Audio containers and PCM");
                        ui.label("WAV, AIFF and CAF: PCM and ADPCM audio.");
                        ui.label("M4A/M4B, MP4, MKV, MKA and WebM: supported when they contain a supported audio stream. Only the first audio track is decoded.");
                        ui.label("Ogg/OGA: Vorbis, Opus, Speex, CELT and OAC audio.");
                        ui.separator();
                        ui.heading("DSD");
                        ui.label("Uncompressed DSF and DFF are converted to PCM for playback. DSD64/128/256/512 and 1–6 channels are supported.");
                        ui.label("DST-compressed DFF and raw DSD streams are not supported.");
                        ui.separator();
                        ui.heading("MIDI and tracker modules");
                        ui.label("MIDI (.mid/.midi): synthesized with a SoundFont 2 (.sf2) bank found automatically or selected via Audio → MIDI SoundFont.");
                        ui.label("Tracker modules (.mod, .s3m, .xm, .it): played with their embedded samples.");
                        ui.separator();
                        ui.heading("Recognized file extensions");
                        ui.label(super::supported_extensions_label());
                        ui.label("An extension only identifies files to inspect; playback also requires a valid file containing a supported audio stream.");
                        ui.label("Not supported: WMA Pro/Lossless, DTS extension substreams (EXSS/XCH/XXCH/X96/XLL), DST-compressed DFF, raw DSD and OptimFROG FLOAT32 streams.");
                    });
                });
        }
        if self.features_open {
            egui::Window::new("Features")
                .open(&mut self.features_open)
                .collapsible(false)
                .resizable(true)
                .default_width(640.0)
                .default_height(600.0)
                .min_size([420.0, 300.0])
                .show(ctx, |ui| {
                    let section_title = |ui: &mut egui::Ui, title: &str| {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(title)
                                .family(egui::FontFamily::Name(BOLD_FONT_FAMILY.into()))
                                .size(18.0),
                        );
                        ui.add_space(2.0);
                    };
                    egui::ScrollArea::vertical()
                        .id_salt("features_scroll")
                        .auto_shrink([false, false])
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                        )
                        .show(ui, |ui| {
                            ui.style_mut().spacing.item_spacing.y = 5.0;
                            section_title(ui, "Sources and playlists");
                            ui.label("Open individual local audio files or recursively scan local folders. Replace, append or prepend files, folders and playlists; drag and drop supported files, folders or playlists into the window.");
                            ui.label("Multiple queues/playlists are shown as tabs. The + button creates an empty playlist; right-click a tab to rename it (20 characters maximum) or close it. Unnamed playlists are numbered. Menus act on the active tab, and only one playlist can play at a time.");
                            ui.label("Right-click a track and use Copy to playlist to add the selected tracks to another queue without removing them from the current one, or Move to playlist to transfer them. Copying or moving a file that is already in the destination keeps a single copy, and Playlist → Remove duplicate tracks cleans up an existing playlist.");
                            ui.label("Extended M3U, M3U8 and XSPF playlists can be opened, dragged and dropped, and saved from the GUI. Browse playlist inspects a playlist file without confusing it with the built-in playlists. HTTP(S) radio streams are also supported.");
                            ui.label("Remote files and directories are supported over SFTP (sftp://) and WebDAV (webdav:// or webdavs://). Remote directories can be scanned recursively. Remote tracks are fetched as needed for playback.");
                            ui.separator();
                            section_title(ui, "YouTube");
                            ui.label("YouTube → Search… searches YouTube Music by title, album or artist. Album and artist views open their ordered track lists, and selected tracks can replace, prepend, append or be inserted after the current track in the active playlist or another queue.");
                            ui.label("YouTube → Sign in… saves the session cookies used for authenticated searches; Sign out removes them. youtube:// links can also be used in the command line, playlists and the Open URL dialog.");
                            ui.separator();
                            section_title(ui, "Taste");
                            ui.label("Taste previews a selected source playlist in random order. Choose a destination playlist: liked tracks are added there, and the source is left unchanged when it differs from the destination. When both playlists are the same, I like it moves the track to the top and Not for me removes it.");
                            ui.separator();
                            section_title(ui, "Playback");
                            ui.label("The playback time counter shows elapsed time, total duration and remaining time; remaining time is shown in red.");
                            ui.label("Shuffle uses one stable randomized order, rebuilt when the playlist changes.");
                            ui.label("No gap is enabled by default and uses a short transition fade. Turn it off to adjust the crossfade from 0 to 30 seconds. Crossfade is unavailable for live streams.");
                            ui.label("Audio → Auto-mix… opens the smart auto-mix settings and enables or disables it. When enabled and both tracks are analyzed, fade points and curves are chosen from their loudness curves using a 15–30 second transition window. An optional end-of-track crossfade from 1 to 5 seconds overlays a standard fade-out / fade-in on the last seconds of that transition; when Smart auto-mix priority is checked, the loudness plan stays unchanged and the crossfade is used only if the loudness plan is unavailable or would be an abrupt cut.");
                            ui.label("Playback modes: play through, loop all, loop the current track, or stop after the current track.");
                            ui.separator();
                            section_title(ui, "Audio filters and equalizer");
                            ui.label("Audio → Equalizer… adjusts the graphic equalizer. The filter chain is applied in order from the first filter to the last, and several classic filters and effects can be active at once.");
                            ui.label("Audio → Filter manager… adds or removes filters, edits their settings, and reorders them by dragging the handle or using the arrow buttons. Audio → Clear filters restores normal playback, and Help → Audio filters lists every filter with its description.");
                            ui.separator();
                            section_title(ui, "Output devices and Cast");
                            ui.label("Audio → Output device… selects a local sound output device, a Chromecast, Android TV or Google TV receiver discovered on the local network, or stops casting. Casting forwards play, pause, seek, volume, stop and track changes to the receiver, and stopping casting resumes local playback at the current position.");
                            ui.separator();
                            section_title(ui, "MIDI and tracker modules");
                            ui.label("MIDI files are synthesized with a SoundFont 2 bank found automatically in the standard search paths. Use Audio → MIDI SoundFont to choose a specific SF2 file, or Default (automatic search) to restore automatic discovery.");
                            ui.label("MOD, S3M, XM and IT tracker modules play with their own embedded samples.");
                            ui.separator();
                            section_title(ui, "Loudness normalization");
                            ui.label("Optional EBU R128 / ITU-R BS.1770 integrated-loudness normalization analyzes decoded PCM. Target mode aims for -18 LUFS and adjusts quieter or louder tracks; Boost only raises quieter tracks and never attenuates; Max amplifies the track as much as possible so its peak sits just below saturation at -1 dBFS (attenuating only if the source peak is already above that ceiling).");
                            ui.label("A -1 dBFS peak ceiling limits the applied gain to reduce clipping. Measurements are refined as more of the track becomes available.");
                            ui.separator();
                            section_title(ui, "Search and refine");
                            ui.label("Search filters the playlist by filename or displayed path. Paths only restricts matching to directory paths; Case sensitive controls letter-case matching.");
                            ui.label("Refine searches within the current results. Reset clears both search fields and restores the full playlist. With very large playlists, use Search and Refine to apply queries.");
                            ui.separator();
                            section_title(ui, "Radio discovery");
                            ui.label("The Web radios menu offers built-in MP3 misc and AAC misc station playlists");
                            ui.label("Radio Browser search can filter stations by name, tag, country, state, language and codec.");
                            ui.add_space(8.0);
                        });
                });
        }
        if self.about_open {
            egui::Window::new("About TeMS-Player")
                .open(&mut self.about_open)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.heading("TeMS-Player 2.7.0");
                    ui.label("Author: Philippe TEMESI");
                    ui.hyperlink_to("Website: https://www.tems.be", "https://www.tems.be");
                    ui.label("Year: 2026");
                });
        }
        if self.youtube_sign_out_requested {
            self.youtube_sign_out_requested = false;
            self.youtube_sign_out();
            ctx.request_repaint();
        }
        if self.youtube_sign_in_requested {
            self.youtube_sign_in_requested = false;
            // The dedicated ytdl-login helper runs in its own process so its
            // WebView event loop stays isolated from the GUI event loop.
            self.youtube_sign_in();
            ctx.request_repaint();
        }
    }
}

fn open_location(path: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    std::process::Command::new("xdg-open")
        .arg(path.parent().unwrap_or(path))
        .spawn()?;
    #[cfg(target_os = "macos")]
    std::process::Command::new("open")
        .arg(path.parent().unwrap_or(path))
        .spawn()?;
    #[cfg(target_os = "windows")]
    std::process::Command::new("explorer")
        .arg(path.parent().unwrap_or(path))
        .spawn()?;
    Ok(())
}

#[derive(Clone)]
struct StreamMetadata {
    sample_rate: u32,
    channels: u16,
    duration_secs: f64,
    codec: String,
    bitrate: Option<u32>,
}

#[derive(Default)]
struct AutoMixAnalysis {
    features: Option<TrackFeatures>,
    receiver: Option<mpsc::Receiver<Option<TrackFeatures>>>,
    failed: bool,
}

struct StreamTrack {
    info_receiver: mpsc::Receiver<Result<StreamMetadata, String>>,
    info: Option<StreamMetadata>,
    decoded_chunks: Arc<Mutex<Vec<Arc<Vec<f32>>>>>,
    queued_samples: usize,
    playback_position: usize,
    decoder_done: Arc<AtomicBool>,
    decoder_cancelled: Arc<AtomicBool>,
    decoder_error: Arc<Mutex<Option<String>>>,
    normalization_gain: Arc<AtomicU32>,
    normalization_finalized: bool,
    started: bool,
    automix: AutoMixAnalysis,
}

impl StreamTrack {
    fn required_samples(&self, seconds: f64) -> usize {
        self.info.as_ref().map_or(0, |info| {
            (seconds * info.sample_rate as f64 * info.channels as f64) as usize
        })
    }

    fn ready(&self, required_samples: usize) -> bool {
        let required_samples = required_samples.saturating_add(self.playback_position);
        let decoder_done = self.decoder_done.load(Ordering::Relaxed);
        let valid_info = self.info.as_ref().is_some_and(|info| {
            info.sample_rate > 0 && info.channels > 0 && (info.duration_secs > 0.0 || decoder_done)
        });
        valid_info
            && self.failed().is_none()
            && (decoder_done || self.queued_samples >= required_samples)
    }

    fn failed(&self) -> Option<String> {
        self.decoder_error.lock().unwrap().clone()
    }

    fn decoded_seconds(&self) -> f64 {
        let samples = self
            .decoded_chunks
            .lock()
            .unwrap()
            .iter()
            .map(|chunk| chunk.len())
            .sum::<usize>();
        self.info.as_ref().map_or(0.0, |info| {
            samples as f64 / (info.sample_rate.max(1) as f64 * info.channels.max(1) as f64)
        })
    }

    fn replay_from(&self, position: usize) -> Option<usize> {
        if self.failed().is_some() {
            return None;
        }
        if self.decoder_done.load(Ordering::Relaxed) {
            let total_samples = self
                .decoded_chunks
                .lock()
                .unwrap()
                .iter()
                .map(|chunk| chunk.len())
                .sum::<usize>();
            Some(position.min(total_samples))
        } else {
            Some(position)
        }
    }

    fn metadata(&self) -> String {
        let info = self.info.as_ref().unwrap();
        format!(
            "{} · {} Hz · {} channels · {} · {} kbps",
            info.codec,
            info.sample_rate,
            info.channels,
            format_time(info.duration_secs),
            info.bitrate.unwrap_or(0)
        )
    }
}

fn stream_metadata(info: FileInfo) -> StreamMetadata {
    StreamMetadata {
        sample_rate: info.sample_rate,
        channels: info.channels,
        duration_secs: info.duration_secs,
        codec: info.codec,
        bitrate: info.bitrate,
    }
}

fn start_track_decode(path: PathBuf) -> StreamTrack {
    let (info_tx, info_rx) = mpsc::channel();
    let decoded_chunks = Arc::new(Mutex::new(Vec::new()));
    let decoder_done = Arc::new(AtomicBool::new(false));
    let decoder_cancelled = Arc::new(AtomicBool::new(false));
    let decoder_error = Arc::new(Mutex::new(None));
    let thread_done = decoder_done.clone();
    let thread_cancelled = decoder_cancelled.clone();
    let thread_error = decoder_error.clone();
    let thread_chunks = decoded_chunks.clone();
    thread::spawn(move || {
        // Remote files are downloaded here, lazily, once for both probing and
        // decoding.  Local files are read directly from disk.
        let reader = match super::source::SourceReader::open(&path) {
            Ok(reader) => reader,
            Err(error) => {
                eprintln!(
                    "Could not open {}: {error:#}",
                    super::source::display_location(&path)
                );
                *thread_error.lock().unwrap() = Some(error.to_string());
                let _ = info_tx.send(Err(error.to_string()));
                thread_done.store(true, Ordering::Relaxed);
                return;
            }
        };
        let codec = match super::get_file_info_reader(&path, &reader) {
            Ok(info) => {
                let codec = info.codec.clone();
                let _ = info_tx.send(Ok(stream_metadata(info)));
                codec
            }
            Err(error) => {
                eprintln!(
                    "Could not read {}: {error:#}",
                    super::source::display_location(&path)
                );
                *thread_error.lock().unwrap() = Some(error.to_string());
                let _ = info_tx.send(Err(error.to_string()));
                thread_done.store(true, Ordering::Relaxed);
                return;
            }
        };
        let mut total_samples = 0usize;
        let result = super::decode_audio_chunks_reader(&path, &reader, |chunk| {
            total_samples = total_samples.saturating_add(chunk.len());
            thread_chunks.lock().unwrap().push(Arc::new(chunk));
            !thread_cancelled.load(Ordering::Relaxed)
        });
        match result {
            Ok((sample_rate, channels)) => {
                // Some containers (notably Opus) only expose their real
                // duration after the whole stream has been read.  Send a
                // corrected metadata update so the UI and length are right.
                let duration_secs =
                    total_samples as f64 / (sample_rate.max(1) as f64 * channels.max(1) as f64);
                if duration_secs > 0.0 {
                    let bitrate = reader
                        .len()
                        .map(|size| (size as f64 * 8.0 / duration_secs / 1000.0) as u32);
                    let _ = info_tx.send(Ok(StreamMetadata {
                        sample_rate,
                        channels,
                        duration_secs,
                        codec,
                        bitrate,
                    }));
                }
            }
            Err(error) => {
                *thread_error.lock().unwrap() = Some(error.to_string());
                let _ = info_tx.send(Err(error.to_string()));
            }
        }
        thread_done.store(true, Ordering::Relaxed);
    });
    StreamTrack {
        info_receiver: info_rx,
        info: None,
        decoded_chunks,
        queued_samples: 0,
        playback_position: 0,
        decoder_done,
        decoder_cancelled,
        decoder_error,
        normalization_gain: Arc::new(AtomicU32::new(1.0f32.to_bits())),
        normalization_finalized: false,
        started: false,
        automix: AutoMixAnalysis::default(),
    }
}

fn poll_automix_analysis(track: &mut StreamTrack) {
    let result = match track.automix.receiver.as_ref() {
        Some(receiver) => match receiver.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
        },
        None => return,
    };
    if let Some(result) = result {
        track.automix.receiver = None;
        match result {
            Some(features) => track.automix.features = Some(features),
            None => track.automix.failed = true,
        }
    }
}

fn maybe_start_automix_analysis(track: &mut StreamTrack) {
    if track.automix.features.is_some()
        || track.automix.receiver.is_some()
        || track.automix.failed
    {
        return;
    }
    if !track.decoder_done.load(Ordering::Relaxed)
        || track.failed().is_some()
        || track.decoder_cancelled.load(Ordering::Relaxed)
    {
        return;
    }
    let (sample_rate, channels) = match track.info.as_ref() {
        Some(info) if info.sample_rate > 0 && info.channels > 0 && info.duration_secs > 0.0 => {
            (info.sample_rate, info.channels)
        }
        _ => return,
    };
    let chunks = track.decoded_chunks.lock().unwrap().clone();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let result = super::automix_mode::analyze_track(&chunks, sample_rate, channels);
        let _ = tx.send(result);
    });
    track.automix.receiver = Some(rx);
}

fn pump_track(track: &mut StreamTrack) {
    loop {
        match track.info_receiver.try_recv() {
            Ok(Ok(info)) => track.info = Some(info),
            Ok(Err(error)) => {
                *track.decoder_error.lock().unwrap() = Some(error);
                break;
            }
            Err(_) => break,
        }
    }
    let decoded_samples = track
        .decoded_chunks
        .lock()
        .unwrap()
        .iter()
        .map(|chunk| chunk.len())
        .sum();
    track.queued_samples = decoded_samples;
}

fn upcoming_buffer_samples(_no_gap: bool, crossfade_seconds: f32) -> f64 {
    5.0f64.max(crossfade_seconds as f64)
}

fn stream_buffer_status(
    upcoming: Option<usize>,
    playlist: &[PlaylistItem],
    tracks: &HashMap<PathBuf, StreamTrack>,
    no_gap: bool,
    crossfade_seconds: f32,
) -> String {
    let Some(item) = upcoming.and_then(|index| playlist.get(index)) else {
        return "none".to_string();
    };
    if item.is_stream() {
        return "Live stream (not pre-decoded)".to_string();
    }
    match tracks.get(&item.source) {
        Some(track) if track.failed().is_some() => "Decode error".to_string(),
        Some(track)
            if track.ready(
                track.required_samples(upcoming_buffer_samples(no_gap, crossfade_seconds)),
            ) =>
        {
            "Ready".to_string()
        }
        Some(track) => format!("Buffering {:.1}s", track.decoded_seconds()),
        None => "Empty".to_string(),
    }
}

fn decode_track_status(
    index: Option<usize>,
    playlist: &[PlaylistItem],
    tracks: &HashMap<PathBuf, StreamTrack>,
) -> String {
    let Some(item) = index.and_then(|index| playlist.get(index)) else {
        return "none".to_string();
    };
    if item.is_stream() {
        return "live".to_string();
    }
    match tracks.get(&item.source) {
        Some(track) if track.failed().is_some() => "error".to_string(),
        Some(track) if track.decoder_done.load(Ordering::Relaxed) => {
            format!("complete {:.1}s", track.decoded_seconds())
        }
        Some(track) => format!("{:.1}s", track.decoded_seconds()),
        None => "0.0s".to_string(),
    }
}

fn decode_trio_status(
    previous: Option<usize>,
    current: Option<usize>,
    upcoming: Option<usize>,
    playlist: &[PlaylistItem],
    tracks: &HashMap<PathBuf, StreamTrack>,
) -> String {
    format!(
        "Previous: {} · Current: {} · Next: {}",
        decode_track_status(previous, playlist, tracks),
        decode_track_status(current, playlist, tracks),
        decode_track_status(upcoming, playlist, tracks),
    )
}

struct FadingPlayback {
    handle: thread::JoinHandle<Result<()>>,
    stop: Arc<AtomicBool>,
    gain: Arc<Mutex<f32>>,
    incoming_gain: Arc<Mutex<f32>>,
    started: Instant,
    duration: f32,
    /// `Some((fade_out_curve, fade_in_curve))` for auto-mix transitions;
    /// `None` keeps the historical equal-power crossfade envelope.
    automix_curves: Option<(CurveType, CurveType)>,
    /// Additional standard fade-out / fade-in overlaid at the end of an
    /// auto-mix transition (0.0 when disabled).
    overlay_crossfade_secs: f32,
}

struct AutoMixPlanCache {
    out_path: PathBuf,
    in_path: PathBuf,
    window_bits: u32,
    crossfade_enabled: bool,
    crossfade_bits: u32,
    smart_priority: bool,
    out_duration_bits: u64,
    in_duration_bits: u64,
    out_features_ready: bool,
    in_features_ready: bool,
    plan: Option<AutoMixPlan>,
}

struct PendingAutoTransition {
    plan: AutoMixPlan,
    target_path: PathBuf,
}

fn cached_automix_plan(
    cache: &mut Option<AutoMixPlanCache>,
    out_path: &Path,
    in_path: &Path,
    out_track: &StreamTrack,
    in_track: &StreamTrack,
    auto_mix: AutoMixSettings,
) -> Option<AutoMixPlan> {
    let window_bits = auto_mix.window_seconds.to_bits();
    let crossfade_bits = auto_mix.crossfade_seconds.to_bits();
    let out_duration = out_track
        .info
        .as_ref()
        .map_or(0.0, |info| info.duration_secs);
    let in_duration = in_track
        .info
        .as_ref()
        .map_or(0.0, |info| info.duration_secs);
    let out_duration_bits = out_duration.to_bits();
    let in_duration_bits = in_duration.to_bits();
    let out_features_ready = out_track.automix.features.is_some();
    let in_features_ready = in_track.automix.features.is_some();
    if let Some(entry) = cache.as_ref() {
        if entry.out_path.as_path() == out_path
            && entry.in_path.as_path() == in_path
            && entry.window_bits == window_bits
            && entry.crossfade_enabled == auto_mix.crossfade_enabled
            && entry.crossfade_bits == crossfade_bits
            && entry.smart_priority == auto_mix.smart_priority
            && entry.out_duration_bits == out_duration_bits
            && entry.in_duration_bits == in_duration_bits
            && entry.out_features_ready == out_features_ready
            && entry.in_features_ready == in_features_ready
        {
            return entry.plan;
        }
    }
    let smart_plan = match (
        out_track.automix.features.as_ref(),
        in_track.automix.features.as_ref(),
    ) {
        (Some(out_features), Some(in_features)) => super::automix_mode::plan_transition(
            out_features,
            in_features,
            auto_mix.window_seconds,
        ),
        _ => None,
    };
    let end_crossfade_plan = if auto_mix.crossfade_enabled
        && out_duration > 0.0
        && in_duration > 0.0
    {
        super::automix_mode::end_crossfade_plan(
            out_duration,
            in_duration,
            auto_mix.crossfade_seconds,
        )
    } else {
        None
    };
    let plan = super::automix_mode::apply_end_crossfade_option(
        smart_plan,
        end_crossfade_plan,
        auto_mix.crossfade_enabled,
        auto_mix.crossfade_seconds,
        auto_mix.smart_priority,
    );
    *cache = Some(AutoMixPlanCache {
        out_path: out_path.to_path_buf(),
        in_path: in_path.to_path_buf(),
        window_bits,
        crossfade_enabled: auto_mix.crossfade_enabled,
        crossfade_bits,
        smart_priority: auto_mix.smart_priority,
        out_duration_bits,
        in_duration_bits,
        out_features_ready,
        in_features_ready,
        plan,
    });
    plan
}

fn format_plan_time(seconds: f64) -> String {
    let seconds = seconds.max(0.0);
    let minutes = (seconds / 60.0) as u64;
    let remainder = seconds - minutes as f64 * 60.0;
    format!("{:02}:{:04.1}", minutes, remainder)
}

fn automix_search_mode_label(mode: SmartMixSearchMode) -> &'static str {
    match mode {
        SmartMixSearchMode::Strict => "strict match",
        SmartMixSearchMode::Relaxed => "relaxed match",
        SmartMixSearchMode::Fallback => "fallback",
    }
}

fn auto_mix_status_text(
    auto_mix: AutoMixSettings,
    current: Option<usize>,
    next: Option<usize>,
    playlist: &[PlaylistItem],
    tracks: &HashMap<PathBuf, StreamTrack>,
    active_stream: bool,
    cache: &mut Option<AutoMixPlanCache>,
) -> String {
    if !auto_mix.enabled {
        return "Auto-mix is off. The regular No gap / Crossfade behavior is used.".to_string();
    }
    if active_stream {
        return "Auto-mix is not available for live streams.".to_string();
    }
    let Some(current_index) = current else {
        return "No track is playing.".to_string();
    };
    let Some(next_index) = next else {
        return "No upcoming track for the next transition.".to_string();
    };
    let (Some(out_item), Some(in_item)) =
        (playlist.get(current_index), playlist.get(next_index))
    else {
        return "No upcoming track for the next transition.".to_string();
    };
    if out_item.is_stream() || in_item.is_stream() {
        return "Auto-mix is not available when a live stream is involved.".to_string();
    }
    if out_item.source == in_item.source {
        return "Auto-mix is not used when the same track repeats; the regular transition is used."
            .to_string();
    }
    let Some(out_track) = tracks.get(&out_item.source) else {
        return "Waiting for the current track to be decoded…".to_string();
    };
    let Some(in_track) = tracks.get(&in_item.source) else {
        return "Waiting for the next track to be decoded…".to_string();
    };
    let out_info_ready = out_track
        .info
        .as_ref()
        .is_some_and(|info| info.duration_secs > 0.0);
    let in_info_ready = in_track
        .info
        .as_ref()
        .is_some_and(|info| info.duration_secs > 0.0);
    let fallback_ready = auto_mix.crossfade_enabled && out_info_ready && in_info_ready;
    let smart_ready =
        out_track.automix.features.is_some() && in_track.automix.features.is_some();
    if !smart_ready && !fallback_ready {
        if out_track.automix.features.is_none() {
            if out_track.automix.failed {
                return "Auto-mix analysis failed for the current track; the regular transition is used."
                    .to_string();
            }
            if !out_track.decoder_done.load(Ordering::Relaxed) {
                return "Waiting for the current track to finish decoding before analysis…"
                    .to_string();
            }
            return "Analyzing the current track…".to_string();
        }
        if in_track.automix.features.is_none() {
            if in_track.automix.failed {
                return "Auto-mix analysis failed for the next track; the regular transition is used."
                    .to_string();
            }
            if !in_track.decoder_done.load(Ordering::Relaxed) {
                return "Waiting for the next track to finish decoding before analysis…"
                    .to_string();
            }
            return "Analyzing the next track…".to_string();
        }
    }
    match cached_automix_plan(
        cache,
        &out_item.source,
        &in_item.source,
        out_track,
        in_track,
        auto_mix,
    ) {
        Some(plan) if plan.standard_crossfade => format!(
            "Next transition: end-of-track crossfade · fade out at {} · overlap {:.1} s (fade-out / fade-in)",
            format_plan_time(plan.source_fade_start_secs),
            plan.fade_duration_secs,
        ),
        Some(plan) => {
            let overlay = plan
                .overlay_crossfade_secs
                .map(|seconds| {
                    format!(" · + {:.1} s fade-out / fade-in overlay at the end", seconds)
                })
                .unwrap_or_default();
            format!(
                "Next transition: fade out at {} · start next at {} · overlap {:.1} s · {} (score {:.2}, loudness gap {:.1} dB){}",
                format_plan_time(plan.source_fade_start_secs),
                format_plan_time(plan.incoming_start_secs),
                plan.fade_duration_secs,
                automix_search_mode_label(plan.search_mode),
                plan.score,
                plan.volume_delta_db,
                overlay,
            )
        }
        None => {
            "No suitable auto-mix point found for the next transition; the regular transition is used."
                .to_string()
        }
    }
}

fn calculate_normalization_gain(
    chunks: &[Arc<Vec<f32>>],
    sample_rate: u32,
    channels: u16,
    mode: NormalizationMode,
) -> f32 {
    if !mode.is_enabled() {
        return 1.0;
    }
    let analysis = super::loudness::analyze(
        chunks.iter().map(|chunk| chunk.as_slice()),
        sample_rate,
        channels,
    );
    match mode {
        NormalizationMode::Off => 1.0,
        NormalizationMode::Target => super::loudness::normalization_gain(analysis, false),
        NormalizationMode::BoostOnly => super::loudness::normalization_gain(analysis, true),
        NormalizationMode::Max => super::loudness::peak_normalization_gain(analysis),
    }
}

fn stop_fading_playback(fading: &mut Option<FadingPlayback>) {
    if let Some(previous) = fading.take() {
        previous.stop.store(true, Ordering::Relaxed);
        let _ = previous.handle.join();
    }
}

/// Cancels an in-progress stop fade so a new playback starts at full gain.
fn cancel_stop_fade(stop_fade_started: &mut Option<Instant>, playback_gain: &Arc<Mutex<f32>>) {
    if stop_fade_started.take().is_some() {
        *playback_gain.lock().unwrap() = 1.0;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TastePhase {
    Idle,
    Running,
    Finished,
}

/// One track owned by a Taste session: its decoder, output stream and gain
/// envelope.  A session keeps the outgoing preview and a pre-decoded incoming
/// preview alive at the same time so their fades can overlap.
struct TastePreview {
    /// Playlist index this preview was taken from.
    index: usize,
    label: String,
    location: String,
    track: Option<StreamTrack>,
    handle: Option<thread::JoinHandle<Result<()>>>,
    stop: Arc<AtomicBool>,
    position: Arc<AtomicUsize>,
    completion: Arc<AtomicBool>,
    gain: Arc<Mutex<f32>>,
    start_position: usize,
    sample_rate: u32,
    channels: u16,
    started: bool,
}

impl TastePreview {
    fn new(index: usize, item: &PlaylistItem) -> Self {
        Self {
            index,
            label: item.name(),
            location: super::source::display_directory(&item.source),
            track: Some(start_track_decode(item.source.clone())),
            handle: None,
            stop: Arc::new(AtomicBool::new(false)),
            position: Arc::new(AtomicUsize::new(0)),
            completion: Arc::new(AtomicBool::new(false)),
            gain: Arc::new(Mutex::new(0.0)),
            start_position: 0,
            sample_rate: 0,
            channels: 0,
            started: false,
        }
    }

    fn pump(&mut self) {
        if let Some(track) = self.track.as_mut() {
            pump_track(track);
        }
    }

    fn failed(&self) -> Option<String> {
        self.track.as_ref().and_then(|track| track.failed())
    }

    fn elapsed(&self) -> f64 {
        if !self.started || self.sample_rate == 0 || self.channels == 0 {
            return 0.0;
        }
        let played = self
            .position
            .load(Ordering::Relaxed)
            .saturating_sub(self.start_position);
        played as f64 / (self.sample_rate as f64 * self.channels as f64)
    }

    fn finished(&self) -> bool {
        self.started
            && (self.completion.load(Ordering::Relaxed)
                || self
                    .handle
                    .as_ref()
                    .is_some_and(|handle| handle.is_finished()))
    }

    /// Cancels the decoder and stops (and joins) the output stream.
    fn stop_playback(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        *self.gain.lock().unwrap() = 0.0;
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        if let Some(track) = self.track.take() {
            track.decoder_cancelled.store(true, Ordering::Relaxed);
        }
        self.started = false;
    }

    /// Starts the output stream once metadata and enough audio are available.
    /// Returns `true` when the preview is (or has just been) playing.
    fn try_start(
        &mut self,
        duration: f64,
        volume: &Arc<Mutex<f32>>,
        equalizer: &Arc<Mutex<EqualizerSettings>>,
        filters: &Arc<Mutex<FilterChain>>,
        paused: &Arc<AtomicBool>,
        output_device: &Arc<Mutex<Option<OutputDeviceSelection>>>,
    ) -> bool {
        if self.started {
            return true;
        }
        let Some(track) = self.track.as_ref() else {
            return false;
        };
        if track.failed().is_some() {
            return false;
        }
        let Some(info) = track.info.clone() else {
            return false;
        };
        let rate = info.sample_rate.max(1);
        let channels = info.channels.max(1);
        if self.sample_rate == 0 {
            let total_samples =
                (info.duration_secs.max(0.0) * rate as f64 * channels as f64) as usize;
            let segment_samples = (duration * rate as f64 * channels as f64) as usize;
            // Start far enough from the end that the whole preview fits.
            let max_start = total_samples.saturating_sub(segment_samples);
            let start_position = if max_start > 0 {
                thread_rng().gen_range(0..=max_start)
            } else {
                0
            };
            self.start_position = start_position;
            self.sample_rate = rate;
            self.channels = channels;
            self.position.store(start_position, Ordering::Relaxed);
        }
        let segment_samples = (duration * self.sample_rate as f64 * self.channels as f64) as usize;
        let required_samples = self.start_position.saturating_add(segment_samples);
        let decoder_done = track.decoder_done.load(Ordering::Relaxed);
        if !decoder_done && track.queued_samples < required_samples {
            return false;
        }
        let chunks = track.decoded_chunks.clone();
        let done = track.decoder_done.clone();
        let start_position = self.start_position;
        let rate = self.sample_rate;
        let channels = self.channels;
        self.stop = Arc::new(AtomicBool::new(false));
        self.completion = Arc::new(AtomicBool::new(false));
        self.gain = Arc::new(Mutex::new(0.0));
        self.started = true;
        let playback_volume = super::PlaybackVolume {
            global: volume.clone(),
            gain: self.gain.clone(),
            equalizer: equalizer.clone(),
            filters: filters.clone(),
            track_gain: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            normalization_enabled: Arc::new(AtomicBool::new(false)),
        };
        let control = super::AudioPlaybackControl {
            stop: self.stop.clone(),
            position: self.position.clone(),
            paused: paused.clone(),
            completion: self.completion.clone(),
        };
        let buffer = super::DecodedAudioBuffer {
            chunks,
            done,
            start_position,
        };
        let output_device = output_device.lock().unwrap().clone();
        self.handle = Some(thread::spawn(move || {
            super::play_audio_stream(
                buffer,
                rate,
                channels,
                playback_volume,
                control,
                output_device,
            )
        }));
        true
    }
}

impl Drop for TastePreview {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(track) = self.track.as_ref() {
            track.decoder_cancelled.store(true, Ordering::Relaxed);
        }
    }
}

/// Independent preview session used by the Taste window.  It owns its own
/// decoders and output streams, so the regular playlist playback can be
/// stopped while the queue is sampled in random order.
struct TastePlayback {
    phase: TastePhase,
    /// Playlist indices still waiting to be previewed, in random order.
    order: Vec<usize>,
    /// The preview that is currently audible (and still considered by
    /// "I like it" / "Not for me" while it fades out).
    current: Option<TastePreview>,
    /// The next preview, decoded in the background and faded in over the
    /// outgoing preview's fade-out.
    next: Option<TastePreview>,
    /// Elapsed time of the outgoing preview when the crossfade began.
    crossfade_start: Option<f64>,
    paused: Arc<AtomicBool>,
    duration: f64,
    fade: f64,
    loop_queue: bool,
    stalled: usize,
    error: Option<String>,
}

impl Default for TastePlayback {
    fn default() -> Self {
        Self {
            phase: TastePhase::Idle,
            order: Vec::new(),
            current: None,
            next: None,
            crossfade_start: None,
            paused: Arc::new(AtomicBool::new(false)),
            duration: 20.0,
            fade: 3.0,
            loop_queue: false,
            stalled: 0,
            error: None,
        }
    }
}

/// Maps a playlist index after the entry at `moved` is moved to the front.
fn remap_index_after_move_to_front(value: usize, moved: usize) -> usize {
    if value == moved {
        0
    } else if value < moved {
        value + 1
    } else {
        value
    }
}

/// Indices of the queue entries that can be previewed, in random order.
fn taste_order(playlist: &[PlaylistItem]) -> Vec<usize> {
    let mut order: Vec<usize> = playlist
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.is_stream())
        .map(|(index, _)| index)
        .collect();
    order.shuffle(&mut thread_rng());
    order
}

impl TastePlayback {
    fn start(&mut self, duration: f64, fade: f64, looping: bool, order: Vec<usize>) {
        self.discard_previews();
        self.duration = duration.clamp(10.0, 30.0);
        self.fade = fade.clamp(1.0, (self.duration / 3.0).max(1.0));
        self.loop_queue = looping;
        self.order = order;
        self.paused.store(false, Ordering::Relaxed);
        self.stalled = 0;
        self.error = None;
        self.phase = if self.order.is_empty() {
            self.error = Some("The queue has no playable tracks.".to_string());
            TastePhase::Finished
        } else {
            TastePhase::Running
        };
    }

    fn discard_previews(&mut self) {
        self.crossfade_start = None;
        if let Some(mut current) = self.current.take() {
            current.stop_playback();
        }
        if let Some(mut next) = self.next.take() {
            next.stop_playback();
        }
    }

    fn stop(&mut self) {
        self.discard_previews();
        self.phase = TastePhase::Idle;
        self.order.clear();
        self.error = None;
        self.stalled = 0;
    }

    fn finish_session(&mut self) {
        self.discard_previews();
        self.phase = TastePhase::Finished;
        self.order.clear();
        self.stalled = 0;
    }

    fn started(&self) -> bool {
        self.current.as_ref().is_some_and(|current| current.started)
    }

    /// Pops the next playable index from the shuffled order, reshuffling the
    /// whole queue first when looping and the current pass is exhausted.
    fn take_preview(&mut self, playlist: &[PlaylistItem]) -> Option<TastePreview> {
        loop {
            if self.order.is_empty() && self.loop_queue {
                self.order = taste_order(playlist);
            }
            let index = self.order.pop()?;
            let Some(item) = playlist.get(index) else {
                continue;
            };
            if item.is_stream() {
                continue;
            }
            return Some(TastePreview::new(index, item));
        }
    }

    fn prepare_next(&mut self, playlist: &[PlaylistItem]) {
        if self.next.is_some() {
            return;
        }
        let exclude = self.current.as_ref().map(|current| current.index);
        let playable = playlist.iter().filter(|item| !item.is_stream()).count();
        loop {
            if self.order.is_empty() && self.loop_queue {
                self.order = taste_order(playlist);
            }
            let Some(index) = self.order.pop() else {
                break;
            };
            let Some(item) = playlist.get(index) else {
                continue;
            };
            if item.is_stream() {
                continue;
            }
            // In loop mode a new pass includes the current track again; do
            // not crossfade a track into itself when another choice exists.
            if Some(index) == exclude && playable > 1 {
                continue;
            }
            self.next = Some(TastePreview::new(index, item));
            return;
        }
    }

    /// Drops the outgoing preview and promotes the pre-decoded next one.
    fn advance(&mut self, playlist: &[PlaylistItem]) {
        self.crossfade_start = None;
        if let Some(mut current) = self.current.take() {
            current.stop_playback();
        }
        if self.next.is_none() {
            self.prepare_next(playlist);
        }
        match self.next.take() {
            Some(next) => {
                self.current = Some(next);
                self.prepare_next(playlist);
            }
            None => self.finish_session(),
        }
    }

    /// Starts decoding the next queued track (used by the window buttons).
    fn begin_next(&mut self, playlist: &[PlaylistItem]) {
        self.advance(playlist);
    }

    /// Removes the outgoing preview from the queue and keeps the shuffled
    /// order and the incoming preview's index consistent.
    fn dislike_current(&mut self, playlist: &mut Vec<PlaylistItem>) -> bool {
        let Some(index) = self.current.as_ref().map(|current| current.index) else {
            return false;
        };
        if index >= playlist.len() {
            return false;
        }
        playlist.remove(index);
        self.order.retain(|item| *item != index);
        for item in &mut self.order {
            if *item > index {
                *item -= 1;
            }
        }
        if self.next.as_ref().is_some_and(|next| next.index == index) {
            // The preloaded preview is the track that was just removed.
            self.next = None;
        } else if let Some(next) = self.next.as_mut() {
            if next.index > index {
                next.index -= 1;
            }
        }
        true
    }

    /// Moves the outgoing preview's track to the very top of the queue while
    /// keeping the shuffled order and the incoming preview's index consistent.
    fn like_current(&mut self, playlist: &mut Vec<PlaylistItem>) -> bool {
        let Some(index) = self.current.as_ref().map(|current| current.index) else {
            return false;
        };
        if index >= playlist.len() || index == 0 {
            return false;
        }
        let item = playlist.remove(index);
        playlist.insert(0, item);
        if let Some(current) = self.current.as_mut() {
            current.index = 0;
        }
        if let Some(next) = self.next.as_mut() {
            next.index = remap_index_after_move_to_front(next.index, index);
        }
        for item in &mut self.order {
            *item = remap_index_after_move_to_front(*item, index);
        }
        true
    }

    fn snapshot(&self) -> TasteSnapshot {
        let active = self.phase == TastePhase::Running;
        let current = self.current.as_ref();
        TasteSnapshot {
            active,
            paused: active && self.paused.load(Ordering::Relaxed),
            playing: active
                && current.is_some_and(|current| {
                    current.started
                        && current
                            .handle
                            .as_ref()
                            .is_some_and(|handle| !handle.is_finished())
                }),
            track: active
                .then(|| current.map(|current| current.label.clone()))
                .flatten(),
            location: active
                .then(|| current.map(|current| current.location.clone()))
                .flatten(),
            elapsed: if active {
                current.map_or(0.0, TastePreview::elapsed)
            } else {
                0.0
            },
            duration: self.duration,
            finished: self.phase == TastePhase::Finished,
            remaining: self.order.len() + usize::from(self.next.is_some()),
            error: self.error.clone(),
        }
    }

    /// Pumps the decoders, starts the output streams and keeps the fade and
    /// crossfade envelopes up to date.
    fn service(
        &mut self,
        playlist: &[PlaylistItem],
        volume: &Arc<Mutex<f32>>,
        equalizer: &Arc<Mutex<EqualizerSettings>>,
        filters: &Arc<Mutex<FilterChain>>,
        output_device: &Arc<Mutex<Option<OutputDeviceSelection>>>,
    ) {
        if self.phase != TastePhase::Running {
            return;
        }
        if self.current.is_none() {
            self.current = self.take_preview(playlist);
            if self.current.is_none() {
                self.finish_session();
                return;
            }
            self.prepare_next(playlist);
        }

        let current_error = {
            let Some(current) = self.current.as_mut() else {
                return;
            };
            current.pump();
            current.failed()
        };
        if let Some(error) = current_error {
            if let Some(current) = self.current.as_ref() {
                eprintln!("Taste preview skipped {}: {error}", current.label);
            }
            self.advance(playlist);
            return;
        }

        // Keep the next preview decoding while the current one plays so its
        // audio is ready when the outgoing fade starts.
        loop {
            if self.next.is_none() {
                self.prepare_next(playlist);
            }
            let failure = {
                let Some(next) = self.next.as_mut() else {
                    break;
                };
                next.pump();
                next.failed().map(|error| (next.label.clone(), error))
            };
            match failure {
                Some((label, error)) => {
                    eprintln!("Taste preview skipped {label}: {error}");
                    self.next = None;
                }
                None => break,
            }
        }

        let paused = self.paused.clone();
        let duration = self.duration;
        let started = self.current.as_mut().is_some_and(|current| {
            current.try_start(duration, volume, equalizer, filters, &paused, output_device)
        });
        if !started {
            return;
        }

        let (elapsed, finished) = match self.current.as_ref() {
            Some(current) => (current.elapsed(), current.finished()),
            None => return,
        };

        if finished {
            if elapsed < 0.001 {
                // A stream that never advanced is most likely a device
                // failure; stop after one failed attempt per playable track
                // instead of looping forever.
                self.stalled += 1;
                let playable = playlist
                    .iter()
                    .filter(|item| !item.is_stream())
                    .count()
                    .max(1);
                if self.stalled > playable {
                    self.error = Some("Audio output could not be started.".to_string());
                    self.finish_session();
                    return;
                }
            } else {
                self.stalled = 0;
            }
            self.advance(playlist);
            return;
        }

        let fade = self.fade.max(0.001);
        if self.crossfade_start.is_none() && elapsed >= self.duration - fade && self.next.is_some()
        {
            let next_started = self.next.as_mut().is_some_and(|next| {
                next.try_start(duration, volume, equalizer, filters, &paused, output_device)
            });
            if next_started {
                self.crossfade_start = Some(elapsed);
            }
        }

        if let Some(start) = self.crossfade_start {
            // Sample-based progress so pausing freezes the crossfade too.
            let progress = ((elapsed - start) / fade).clamp(0.0, 1.0);
            let outgoing_gain = (progress * std::f64::consts::FRAC_PI_2).cos();
            let incoming_gain = (progress * std::f64::consts::FRAC_PI_2).sin();
            if let Some(current) = self.current.as_ref() {
                *current.gain.lock().unwrap() = outgoing_gain as f32;
            }
            if let Some(next) = self.next.as_ref() {
                *next.gain.lock().unwrap() = incoming_gain as f32;
            }
            if progress >= 1.0 {
                self.advance(playlist);
            }
            return;
        }

        let fade_in = ((elapsed / fade).clamp(0.0, 1.0) * std::f64::consts::FRAC_PI_2).sin();
        // Only fade the last preview out by itself; when a next track exists
        // its crossfade takes over instead.
        let fade_out = if self.next.is_some() {
            1.0
        } else {
            (((self.duration - elapsed).max(0.0) / fade).clamp(0.0, 1.0)
                * std::f64::consts::FRAC_PI_2)
                .sin()
        };
        if let Some(current) = self.current.as_ref() {
            *current.gain.lock().unwrap() = fade_in.min(fade_out) as f32;
        }
        if elapsed >= self.duration && self.next.is_none() {
            self.finish_session();
        }
    }
}

fn save_playlist_m3u(playlist: &[PlaylistItem], path: &Path) -> Result<()> {
    let file = File::create(path)?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "#EXTM3U")?;
    for track in playlist {
        let name = track.name().replace(['\r', '\n'], " ");
        writeln!(writer, "#EXTINF:-1,{}", name)?;
        writeln!(writer, "{}", track.source.display())?;
    }
    writer.flush()?;
    Ok(())
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn playlist_location_uri(source: &Path) -> String {
    if super::source::is_remote_source(source) {
        return source.to_string_lossy().into_owned();
    }
    url::Url::from_file_path(source)
        .map(|url| url.to_string())
        .unwrap_or_else(|_| source.to_string_lossy().into_owned())
}

fn save_playlist_xspf(playlist: &[PlaylistItem], path: &Path) -> Result<()> {
    let file = File::create(path)?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>")?;
    writeln!(writer, "<playlist version=\"1\" xmlns=\"http://xspf.org/ns/0/\">")?;
    writeln!(writer, "  <trackList>")?;
    for track in playlist {
        writeln!(writer, "    <track>")?;
        writeln!(
            writer,
            "      <location>{}</location>",
            xml_escape(&playlist_location_uri(&track.source))
        )?;
        writeln!(writer, "      <title>{}</title>", xml_escape(&track.name()))?;
        writeln!(writer, "    </track>")?;
    }
    writeln!(writer, "  </trackList>")?;
    writeln!(writer, "</playlist>")?;
    writer.flush()?;
    Ok(())
}

fn save_playlist(playlist: &[PlaylistItem], path: &Path) -> Result<()> {
    let is_xspf = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xspf"));
    if is_xspf {
        save_playlist_xspf(playlist, path)
    } else {
        save_playlist_m3u(playlist, path)
    }
}

/// A playlist that is kept in the worker while another one owns playback.
struct IdleQueue {
    id: u64,
    name: Option<String>,
    playlist: Vec<PlaylistItem>,
    snapshot: Arc<Vec<PlaylistItem>>,
    dirty: bool,
}

impl IdleQueue {
    fn new(id: u64, name: Option<String>, playlist: Vec<PlaylistItem>) -> Self {
        Self {
            id,
            name,
            snapshot: Arc::new(playlist.clone()),
            playlist,
            dirty: false,
        }
    }

    fn snapshot(&mut self) -> Arc<Vec<PlaylistItem>> {
        if self.dirty {
            self.snapshot = Arc::new(self.playlist.clone());
            self.dirty = false;
        }
        self.snapshot.clone()
    }
}

fn take_idle_queue(queues: &mut Vec<IdleQueue>, id: u64) -> Option<IdleQueue> {
    let position = queues.iter().position(|queue| queue.id == id)?;
    Some(queues.remove(position))
}

fn retake_playlist(
    context_id: u64,
    context_name: &mut Option<String>,
    playlist: &mut Vec<PlaylistItem>,
    playlist_snapshot: &mut Arc<Vec<PlaylistItem>>,
    playlist_dirty: &mut bool,
) -> IdleQueue {
    if *playlist_dirty {
        *playlist_snapshot = Arc::new(playlist.clone());
        *playlist_dirty = false;
    }
    IdleQueue {
        id: context_id,
        name: context_name.take(),
        playlist: std::mem::take(playlist),
        snapshot: playlist_snapshot.clone(),
        dirty: false,
    }
}

fn playback_worker(
    mut playlist: Vec<PlaylistItem>,
    autoplay: bool,
    rx: mpsc::Receiver<Command>,
    updates: mpsc::Sender<Snapshot>,
    repaint_signal: egui::Context,
) {
    let volume = Arc::new(Mutex::new(1.0));
    let equalizer = Arc::new(Mutex::new(EqualizerSettings::default()));
    let filters = Arc::new(Mutex::new(FilterChain::default()));
    let output_device = Arc::new(Mutex::new(None::<OutputDeviceSelection>));
    let mut current: Option<usize> = if autoplay && !playlist.is_empty() {
        Some(0)
    } else {
        None
    };
    let mut shuffle = false;
    let mut repeat = RepeatMode::Off;
    let mut paused = Arc::new(AtomicBool::new(false));
    let mut stop = Arc::new(AtomicBool::new(false));
    let mut pos = Arc::new(AtomicUsize::new(0));
    let mut length = 0usize;
    let mut sample_rate = 0u32;
    let mut channels = 0u16;
    let mut duration = 0.0;
    let mut codec_metadata = None;
    let mut crossfade_seconds = 0.0f32;
    let mut no_gap = true;
    let normalization_enabled = Arc::new(AtomicBool::new(false));
    let mut normalization_mode = NormalizationMode::Off;
    let mut upcoming: Option<usize> = None;
    let mut shuffle_history = Vec::<PathBuf>::new();
    let mut shuffle_back_transition = false;
    let mut shuffle_plan = ShufflePlan::default();
    let mut shuffle_plan_revision = u64::MAX;
    let mut playlist_revision = 0u64;
    let mut pending_play: Option<(usize, PathBuf)> = None;
    let mut force_transition = false;
    let mut active_audio: Option<PathBuf> = None;
    let mut stream_tracks = HashMap::<PathBuf, StreamTrack>::new();
    let mut playback_completion = Arc::new(AtomicBool::new(false));
    let mut active_stream = false;
    let mut crossfade_before_stream = None;
    let stream_error = Arc::new(Mutex::new(None::<String>));
    let stream_metadata = Arc::new(Mutex::new(None::<String>));
    let mut playback_error = None;
    let mut play_handle: Option<thread::JoinHandle<Result<()>>> = None;
    let mut playback_gain = Arc::new(Mutex::new(1.0));
    let mut fading_playback: Option<FadingPlayback> = None;
    let mut auto_mix = AutoMixSettings::default();
    let mut auto_mix_plan_cache: Option<AutoMixPlanCache> = None;
    let mut pending_auto_transition: Option<PendingAutoTransition> = None;
    let mut stop_fade_started: Option<Instant> = None;
    let mut needs_load = current.is_some();
    let mut running = true;
    let mut last_snapshot: Option<Snapshot> = None;
    let mut last_snapshot_at = Instant::now();
    let mut force_snapshot = true;
    let mut playlist_snapshot = Arc::new(playlist.clone());
    let mut playlist_dirty = false;
    let mut taste = TastePlayback::default();
    let mut taste_source_items: Vec<PlaylistItem> = Vec::new();
    let mut taste_source_id = 0u64;
    let mut taste_destination_id = 0u64;
    let mut idle_queues: Vec<IdleQueue> = Vec::new();
    let mut context_id = 0u64;
    let mut context_name: Option<String> = None;
    let mut view_queue_id = 0u64;
    let mut next_queue_id = 1u64;
    // A queue change requested by Play/GoTo, an autoplaying Add, or closing
    // the queue that owns playback.  The tuple is (queue, index, discard).
    let mut pending_switch: Option<(u64, Option<usize>, bool)> = None;

    let mut restore_pause_after_reload = false;
    let mut cast_session: Option<CastSession> = None;
    let mut cast_media_loaded = false;
    let mut cast_error: Option<String> = None;

    while running {
        if taste.phase == TastePhase::Running {
            taste.service(
                &taste_source_items,
                &volume,
                &equalizer,
                &filters,
                &output_device,
            );
        }
        if let Some(fading) = fading_playback.as_ref() {
            let progress =
                (fading.started.elapsed().as_secs_f32() / fading.duration).clamp(0.0, 1.0);
            if let Some((fade_out_curve, fade_in_curve)) = fading.automix_curves {
                let (out_gain, in_gain) =
                    super::automix_mode::curve_gains(fade_out_curve, fade_in_curve, progress);
                let (out_gain, in_gain) = if fading.overlay_crossfade_secs > 0.0 {
                    super::automix_mode::overlay_crossfade_gains(
                        out_gain,
                        in_gain,
                        progress,
                        fading.duration,
                        fading.overlay_crossfade_secs,
                    )
                } else {
                    (out_gain, in_gain)
                };
                *fading.gain.lock().unwrap() = out_gain;
                *fading.incoming_gain.lock().unwrap() = in_gain;
            } else {
                *fading.gain.lock().unwrap() = (progress * std::f32::consts::FRAC_PI_2).cos();
                *fading.incoming_gain.lock().unwrap() =
                    (progress * std::f32::consts::FRAC_PI_2).sin();
            }
            if progress >= 1.0 {
                stop_fading_playback(&mut fading_playback);
            }
        }
        if shuffle {
            if shuffle_plan_revision != playlist_revision {
                shuffle_plan.rebuild(playlist.len(), current);
                shuffle_plan_revision = playlist_revision;
                upcoming = None;
            }
        } else if !shuffle_plan.is_empty() {
            shuffle_plan.clear();
            shuffle_plan_revision = u64::MAX;
        }
        if let Some(index) = current.filter(|index| *index < playlist.len()) {
            let path = playlist[index].source.clone();
            if !playlist[index].is_stream() {
                if !stream_tracks.contains_key(&path) {
                    stream_tracks.insert(path.clone(), start_track_decode(path.clone()));
                }
                if let Some(track) = stream_tracks.get_mut(&path) {
                    pump_track(track);
                    if auto_mix.enabled {
                        poll_automix_analysis(track);
                        maybe_start_automix_analysis(track);
                    }
                    if track.decoder_done.load(Ordering::Relaxed)
                        && !track.normalization_finalized
                        && normalization_mode.is_enabled()
                    {
                        if let Some(info) = track.info.as_ref() {
                            let chunks = track.decoded_chunks.lock().unwrap().clone();
                            let gain = calculate_normalization_gain(
                                &chunks,
                                info.sample_rate,
                                info.channels,
                                normalization_mode,
                            );
                            track
                                .normalization_gain
                                .store(gain.to_bits(), Ordering::Relaxed);
                            track.normalization_finalized = true;
                        }
                    }
                    if track.started
                        && track.decoder_done.load(Ordering::Relaxed)
                        && active_audio.as_ref() == Some(&path)
                    {
                        if let Some(info) = track.info.as_ref() {
                            duration = info.duration_secs;
                            length = (duration * info.sample_rate as f64 * info.channels as f64)
                                as usize;
                        }
                    }
                }
            }
        }
        if let Some(index) = upcoming.filter(|index| *index < playlist.len()) {
            let path = playlist[index].source.clone();
            if !playlist[index].is_stream() {
                if !stream_tracks.contains_key(&path) {
                    stream_tracks.insert(path.clone(), start_track_decode(path.clone()));
                }
                if let Some(track) = stream_tracks.get_mut(&path) {
                    pump_track(track);
                    if auto_mix.enabled {
                        poll_automix_analysis(track);
                        maybe_start_automix_analysis(track);
                    }
                }
            }
        }
        if let Some(index) = current {
            let previous_path = if shuffle {
                shuffle_history
                    .iter()
                    .rev()
                    .find(|path| **path != playlist[index].source)
                    .cloned()
            } else {
                let previous = if shuffle {
                    shuffle_history
                        .iter()
                        .rev()
                        .find(|path| **path != playlist[index].source)
                        .and_then(|path| playlist.iter().position(|item| item.source == *path))
                } else if index == 0 && repeat == RepeatMode::All {
                    playlist.len().checked_sub(1)
                } else {
                    index.checked_sub(1)
                };
                previous.and_then(|previous| playlist.get(previous).map(|item| item.source.clone()))
            };
            if let Some(path) = previous_path {
                if let Some(item) = playlist.iter().find(|item| item.source == path) {
                    if !item.is_stream() {
                        if !stream_tracks.contains_key(&path) {
                            stream_tracks.insert(path.clone(), start_track_decode(path.clone()));
                        }
                        if let Some(track) = stream_tracks.get_mut(&path) {
                            pump_track(track);
                        }
                    }
                }
            }
        }
        if let Some((index, path)) = pending_play.clone() {
            let target_index = playlist.iter().position(|item| item.source == path);
            if target_index.is_none() {
                pending_play = None;
                upcoming = None;
                force_transition = false;
            } else if stream_tracks.get(&path).is_some_and(|track| {
                track.ready(
                    track.required_samples(upcoming_buffer_samples(no_gap, crossfade_seconds)),
                )
            }) {
                pending_play = None;
                if active_stream || play_handle.is_none() || active_audio.is_none() {
                    stop.store(true, Ordering::Relaxed);
                    if let Some(handle) = play_handle.take() {
                        let _ = handle.join();
                    }
                    stop.store(false, Ordering::Relaxed);
                    active_stream = false;
                    if let Some(previous_crossfade) = crossfade_before_stream.take() {
                        crossfade_seconds = previous_crossfade;
                    }
                    active_audio = None;
                    current = target_index.or(Some(index));
                    upcoming = None;
                    needs_load = true;
                } else {
                    upcoming = target_index;
                    force_transition = true;
                }
            } else if let Some(error) = stream_tracks.get(&path).and_then(StreamTrack::failed) {
                pending_play = None;
                upcoming = None;
                force_transition = false;
                playback_error = Some(error);
            }
        }
        if !needs_load
            && active_audio.is_some()
            && !active_stream
            && !force_transition
            && pending_play.is_none()
        {
            if shuffle {
                if upcoming.is_none() {
                    upcoming = current.and_then(|index| shuffle_plan.next(Some(index), repeat));
                }
            } else {
                reconcile_upcoming(&mut upcoming, current, playlist.len(), false, repeat);
            }
        }
        if let Some(index) = current {
            let previous = if shuffle {
                shuffle_history
                    .iter()
                    .rev()
                    .find(|path| **path != playlist[index].source)
                    .and_then(|path| playlist.iter().position(|item| item.source == *path))
            } else if index == 0 && repeat == RepeatMode::All {
                playlist.len().checked_sub(1)
            } else {
                index.checked_sub(1)
            };
            let next = upcoming.or_else(|| {
                mode_next_index(
                    Some(index),
                    playlist.len(),
                    shuffle.then_some(&shuffle_plan),
                    repeat,
                )
            });
            let mut keep = [previous, Some(index), next]
                .into_iter()
                .flatten()
                .filter_map(|index| playlist.get(index).map(|item| item.source.clone()))
                .collect::<HashSet<_>>();
            if let Some(next) = upcoming {
                if let Some(item) = playlist.get(next) {
                    keep.insert(item.source.clone());
                }
            }
            if let Some((_, path)) = &pending_play {
                keep.insert(path.clone());
            }
            if let Some(path) = &active_audio {
                keep.insert(path.clone());
            }
            stream_tracks.retain(|path, track| {
                let retain = keep.contains(path);
                if !retain {
                    track.decoder_cancelled.store(true, Ordering::Relaxed);
                }
                retain
            });
        } else {
            let mut keep = HashSet::new();
            if let Some(index) = upcoming.filter(|&index| index < playlist.len()) {
                keep.insert(playlist[index].source.clone());
            }
            if let Some((_, path)) = &pending_play {
                keep.insert(path.clone());
            }
            if keep.is_empty() {
                for track in stream_tracks.values() {
                    track.decoder_cancelled.store(true, Ordering::Relaxed);
                }
                stream_tracks.clear();
            } else {
                stream_tracks.retain(|path, track| {
                    let retain = keep.contains(path);
                    if !retain {
                        track.decoder_cancelled.store(true, Ordering::Relaxed);
                    }
                    retain
                });
            }
        }
        // Poll the Cast session first so a finished track can advance before
        // the local playback branch decides what to load.
        if cast_session.is_some() {
            let (cast_events, cast_position) = match cast_session.as_ref() {
                Some(session) => {
                    let mut events = Vec::new();
                    while let Some(event) = session.try_recv_event() {
                        events.push(event);
                    }
                    (events, session.position_secs())
                }
                None => (Vec::new(), 0.0),
            };
            let mut cast_failed: Option<String> = None;
            let mut cast_finished = false;
            for event in cast_events {
                match event {
                    CastEvent::Connected | CastEvent::Loaded => {
                        cast_error = None;
                        force_snapshot = true;
                    }
                    CastEvent::Finished => cast_finished = true,
                    CastEvent::Error(error) => cast_failed = Some(error),
                }
            }
            if let Some(error) = cast_failed {
                cast_error = Some(error);
                cast_media_loaded = false;
                if let Some(mut old) = cast_session.take() {
                    old.shutdown();
                }
                if current.is_some() {
                    let was_paused = paused.load(Ordering::Relaxed);
                    restore_pause_after_reload = was_paused;
                    if active_stream {
                        active_stream = false;
                        if let Some(previous) = crossfade_before_stream.take() {
                            crossfade_seconds = previous;
                        }
                    }
                    if let Some(path) = active_audio.clone() {
                        if let Some(track) = stream_tracks.get_mut(&path) {
                            if sample_rate > 0 && channels > 0 {
                                let samples = (cast_position.max(0.0)
                                    * sample_rate as f64
                                    * channels as f64)
                                    as usize;
                                track.playback_position = samples;
                            }
                        }
                    }
                    active_audio = None;
                    needs_load = true;
                }
                force_snapshot = true;
            } else if cast_finished && cast_session.is_some() {
                cast_media_loaded = false;
                if let Some(index) = current {
                    if shuffle && repeat != RepeatMode::One && repeat != RepeatMode::StopAfterTrack {
                        if let Some(item) = playlist.get(index) {
                            shuffle_history.push(item.source.clone());
                        }
                    }
                    active_audio = None;
                    if active_stream {
                        active_stream = false;
                        if let Some(previous) = crossfade_before_stream.take() {
                            crossfade_seconds = previous;
                        }
                    }
                    current = match repeat {
                        RepeatMode::One => current,
                        RepeatMode::StopAfterTrack => None,
                        RepeatMode::Off | RepeatMode::All => upcoming.or_else(|| {
                            mode_next_index(
                                current,
                                playlist.len(),
                                shuffle.then_some(&shuffle_plan),
                                repeat,
                            )
                        }),
                    };
                    needs_load = current.is_some();
                    if current.is_none() {
                        length = 0;
                        duration = 0.0;
                        codec_metadata = None;
                    }
                }
                force_snapshot = true;
            }
        }
        if let Some(index) = current.filter(|&index| index < playlist.len()) {
            let item = playlist[index].clone();
            let path = item.source.clone();
            if item.is_stream() {
                if needs_load {
                    needs_load = false;
                    stop_fading_playback(&mut fading_playback);
                    if let Some(previous_handle) = play_handle.take() {
                        stop.store(true, Ordering::Relaxed);
                        let _ = previous_handle.join();
                    }
                    active_audio = None;
                    playback_error = None;
                    crossfade_before_stream = Some(crossfade_seconds);
                    crossfade_seconds = 0.0;
                    active_stream = true;
                    upcoming = None;
                    force_transition = false;
                    duration = 0.0;
                    length = 0;
                    sample_rate = 1000;
                    channels = 1;
                    pos = Arc::new(AtomicUsize::new(0));
                    stop = Arc::new(AtomicBool::new(false));
                    paused = Arc::new(AtomicBool::new(false));
                    if std::mem::take(&mut restore_pause_after_reload) {
                        paused.store(true, Ordering::Relaxed);
                    }
                    let audio_url = path.to_string_lossy().into_owned();
                    if let Some(cast) = cast_session.as_ref() {
                        codec_metadata = Some(format!(
                            "Casting live stream to {}…",
                            cast.device().label()
                        ));
                        cast_media_loaded = true;
                        cast_error = None;
                        cast.send(CastCommand::LoadStream {
                            url: audio_url,
                            title: item.name(),
                            paused: paused.load(Ordering::Relaxed),
                        });
                    } else {
                        codec_metadata = Some("Connecting to live stream…".to_string());
                        let audio_stop = stop.clone();
                        let audio_pos = pos.clone();
                        let audio_pause = paused.clone();
                        let audio_volume = volume.clone();
                        let audio_equalizer = equalizer.clone();
                        let audio_filters = filters.clone();
                        let audio_output_device = output_device.lock().unwrap().clone();
                        let metadata_ref = stream_metadata.clone();
                        let audio_error = stream_error.clone();
                        play_handle = Some(thread::spawn(move || {
                            let result = super::play_stream(
                                audio_url,
                                audio_volume,
                                audio_stop.clone(),
                                audio_pos,
                                audio_pause,
                                metadata_ref,
                                audio_equalizer,
                                audio_filters,
                                audio_output_device,
                            );
                            if !audio_stop.load(Ordering::Relaxed) {
                                *audio_error.lock().unwrap() = Some(match result {
                                    Ok(()) => "Radio stream ended".to_string(),
                                    Err(error) => error.to_string(),
                                });
                            }
                            Ok(())
                        }));
                    }
                }
            } else {
                if active_stream && pending_play.is_none() {
                    stop.store(true, Ordering::Relaxed);
                    if let Some(handle) = play_handle.take() {
                        let _ = handle.join();
                    }
                    stop.store(false, Ordering::Relaxed);
                    active_stream = false;
                    if let Some(previous_crossfade) = crossfade_before_stream.take() {
                        crossfade_seconds = previous_crossfade;
                    }
                }
                if needs_load {
                    if let Some(track) = stream_tracks.get_mut(&path) {
                        pump_track(track);
                        let required = if track.started {
                            0
                        } else {
                            track.required_samples(upcoming_buffer_samples(
                                no_gap,
                                crossfade_seconds,
                            ))
                        };
                        if let Some(error) = track.failed() {
                            eprintln!(
                                "Could not load {}: {error}",
                                super::source::display_location(&path)
                            );
                            duration = 0.0;
                            length = 0;
                            playback_error = Some(error);
                            current = mode_manual_next_index(
                                current,
                                playlist.len(),
                                shuffle.then_some(&shuffle_plan),
                                repeat,
                            );
                            needs_load = current.is_some();
                        } else if track.ready(required)
                            && (cast_session.is_none()
                                || track.decoder_done.load(Ordering::Relaxed))
                        {
                            needs_load = false;
                            let info = track.info.as_ref().unwrap().clone();
                            let metadata = track.metadata();
                            playback_error = None;
                            let playback_rate = info.sample_rate;
                            let playback_channels = info.channels;
                            let pending_auto = pending_auto_transition.take();
                            let auto_plan = pending_auto
                                .filter(|pending| {
                                    pending.target_path == path
                                        && upcoming.is_some()
                                        && active_audio.is_some()
                                        && play_handle.is_some()
                                })
                                .map(|pending| pending.plan);
                            let is_crossfade = auto_plan.is_some()
                                || (upcoming.is_some()
                                    && active_audio.is_some()
                                    && play_handle.is_some()
                                    && (no_gap || crossfade_seconds > 0.0));
                            if is_crossfade {
                                stop_fading_playback(&mut fading_playback);
                                let remaining = length.saturating_sub(pos.load(Ordering::Relaxed))
                                    as f64
                                    / (sample_rate.max(1) as f64 * channels.max(1) as f64);
                                let (fade_duration, automix_curves) =
                                    if let Some(plan) = auto_plan {
                                        (
                                            plan.fade_duration_secs
                                                .min(remaining as f32)
                                                .max(0.05),
                                            (!plan.standard_crossfade).then_some((
                                                plan.fade_out_curve,
                                                plan.fade_in_curve,
                                            )),
                                        )
                                    } else {
                                        (
                                            (if no_gap { 0.05 } else { crossfade_seconds })
                                                .min(remaining as f32)
                                                .max(0.05),
                                            None,
                                        )
                                    };
                                let outgoing_gain = playback_gain.clone();
                                let outgoing_stop = stop.clone();
                                let incoming_gain = Arc::new(Mutex::new(0.0));
                                let overlay_crossfade_secs = auto_plan
                                    .and_then(|plan| plan.overlay_crossfade_secs)
                                    .unwrap_or(0.0);
                                fading_playback = play_handle.take().map(|handle| FadingPlayback {
                                    handle,
                                    stop: outgoing_stop,
                                    gain: outgoing_gain,
                                    incoming_gain: incoming_gain.clone(),
                                    started: Instant::now(),
                                    duration: fade_duration,
                                    automix_curves,
                                    overlay_crossfade_secs,
                                });
                                playback_gain = incoming_gain;
                                if let Some(plan) = auto_plan {
                                    let offset = (plan.incoming_start_secs
                                        * playback_rate as f64
                                        * playback_channels as f64)
                                        as usize;
                                    track.playback_position = offset;
                                }
                            } else {
                                stop_fading_playback(&mut fading_playback);
                                if let Some(previous_handle) = play_handle.take() {
                                    stop.store(true, Ordering::Relaxed);
                                    let _ = previous_handle.join();
                                }
                                playback_gain = Arc::new(Mutex::new(1.0));
                            }
                            active_audio = Some(path.clone());
                            upcoming = None;
                            force_transition = false;
                            duration = info.duration_secs;
                            sample_rate = playback_rate;
                            channels = playback_channels;
                            length = (duration * playback_rate as f64 * playback_channels as f64)
                                as usize;
                            pos = Arc::new(AtomicUsize::new(0));
                            stop = Arc::new(AtomicBool::new(false));
                            if !is_crossfade {
                                paused = Arc::new(AtomicBool::new(false));
                            }
                            if std::mem::take(&mut restore_pause_after_reload) {
                                paused.store(true, Ordering::Relaxed);
                            }
                            let playback_position = track
                                .replay_from(track.playback_position)
                                .unwrap_or(track.playback_position);
                            track.playback_position = 0;
                            let normalization_gain = if normalization_mode.is_enabled() {
                                if track.normalization_finalized {
                                    f32::from_bits(track.normalization_gain.load(Ordering::Relaxed))
                                } else {
                                    let chunks = track.decoded_chunks.lock().unwrap().clone();
                                    calculate_normalization_gain(
                                        &chunks,
                                        info.sample_rate,
                                        info.channels,
                                        normalization_mode,
                                    )
                                }
                            } else {
                                1.0
                            };
                            track
                                .normalization_gain
                                .store(normalization_gain.to_bits(), Ordering::Relaxed);
                            track.normalization_finalized = normalization_mode.is_enabled()
                                && (track.normalization_finalized
                                    || track.decoder_done.load(Ordering::Relaxed));
                            let audio_normalization_gain = track.normalization_gain.clone();
                            track.started = true;
                            playback_completion = Arc::new(AtomicBool::new(false));
                            let audio_completion = playback_completion.clone();
                            let audio_decoded_chunks = track.decoded_chunks.clone();
                            let audio_decoder_done = track.decoder_done.clone();
                            let audio_start_position = playback_position;
                            let audio_stop = stop.clone();
                            let audio_pos = pos.clone();
                            audio_pos.store(playback_position, Ordering::Relaxed);
                            let audio_pause = paused.clone();
                            let audio_volume = volume.clone();
                            let audio_gain = playback_gain.clone();
                            let audio_equalizer = equalizer.clone();
                            let audio_filters = filters.clone();
                            let audio_normalization = normalization_enabled.clone();
                            let audio_output_device = output_device.lock().unwrap().clone();
                            codec_metadata = Some(metadata);
                            if let Some(cast) = cast_session.as_ref() {
                                let start_seconds = playback_position as f64
                                    / ((playback_rate.max(1) as f64)
                                        * (playback_channels.max(1) as f64));
                                cast_media_loaded = true;
                                cast_error = None;
                                cast.send(CastCommand::LoadPcm {
                                    chunks: track.decoded_chunks.clone(),
                                    sample_rate: playback_rate,
                                    channels: playback_channels,
                                    title: item.name(),
                                    start_time: start_seconds.max(0.0),
                                    paused: paused.load(Ordering::Relaxed),
                                    duration: Some(info.duration_secs),
                                });
                            } else {
                                play_handle = Some(thread::spawn(move || {
                                    super::play_audio_stream(
                                        super::DecodedAudioBuffer {
                                            chunks: audio_decoded_chunks,
                                            done: audio_decoder_done,
                                            start_position: audio_start_position,
                                        },
                                        playback_rate,
                                        playback_channels,
                                        super::PlaybackVolume {
                                            global: audio_volume,
                                            gain: audio_gain,
                                            equalizer: audio_equalizer,
                                            filters: audio_filters,
                                            track_gain: audio_normalization_gain,
                                            normalization_enabled: audio_normalization,
                                        },
                                        super::AudioPlaybackControl {
                                            stop: audio_stop,
                                            position: audio_pos,
                                            paused: audio_pause,
                                            completion: audio_completion,
                                        },
                                        audio_output_device,
                                    )
                                }));
                            }
                        } else if let Some(error) = track.failed() {
                            duration = 0.0;
                            length = 0;
                            playback_error = Some(error);
                            current = mode_manual_next_index(
                                current,
                                playlist.len(),
                                shuffle.then_some(&shuffle_plan),
                                repeat,
                            );
                            needs_load = current.is_some();
                        }
                    }
                }
            }
        } else if current.is_none() {
            needs_load = false;
        }
        if let Some(fade_started) = stop_fade_started {
            let elapsed = fade_started.elapsed().as_secs_f32();
            let fade_duration = crossfade_seconds.max(0.01);
            *playback_gain.lock().unwrap() = (1.0 - elapsed / fade_duration).clamp(0.0, 1.0);
            if elapsed >= fade_duration {
                stop_fading_playback(&mut fading_playback);
                stop.store(true, Ordering::Relaxed);
                if let Some(handle) = play_handle.take() {
                    let _ = handle.join();
                }
                stop_fade_started = None;
                active_audio = None;
                current = None;
                length = 0;
                duration = 0.0;
                codec_metadata = None;
                *playback_gain.lock().unwrap() = 1.0;
            }
        }
        let transition_fade_seconds = if no_gap { 0.05 } else { crossfade_seconds };
        let transition_target = if !needs_load
            && stop_fade_started.is_none()
            && play_handle.is_some()
            && !active_stream
            && active_audio.is_some()
        {
            match repeat {
                RepeatMode::One => current,
                RepeatMode::StopAfterTrack => None,
                RepeatMode::Off | RepeatMode::All => upcoming,
            }
        } else {
            None
        };
        let auto_plan_active = if auto_mix.enabled
            && !force_transition
            && !needs_load
            && stop_fade_started.is_none()
            && play_handle.is_some()
            && !active_stream
            && active_audio.is_some()
        {
            match (current, transition_target) {
                (Some(current_index), Some(target_index)) if current_index != target_index => {
                    match (
                        playlist.get(current_index),
                        playlist.get(target_index),
                    ) {
                        (Some(out_item), Some(in_item))
                            if !out_item.is_stream()
                                && !in_item.is_stream()
                                && out_item.source != in_item.source =>
                        {
                            let out_track = stream_tracks.get(&out_item.source);
                            let in_track = stream_tracks.get(&in_item.source);
                            match (out_track, in_track) {
                                (Some(out_track), Some(in_track)) => cached_automix_plan(
                                    &mut auto_mix_plan_cache,
                                    &out_item.source,
                                    &in_item.source,
                                    out_track,
                                    in_track,
                                    auto_mix,
                                ),
                                _ => None,
                            }
                        }
                        _ => None,
                    }
                }
                _ => None,
            }
        } else {
            None
        };
        let auto_transition_ready = auto_plan_active.is_some();
        if (transition_fade_seconds > 0.0 || auto_transition_ready)
            && stop_fade_started.is_none()
            && !needs_load
            && play_handle.is_some()
            && !active_stream
            && active_audio.is_some()
        {
            let target = transition_target;
            let playback_position = pos.load(Ordering::Relaxed);
            let frames_left = length.saturating_sub(playback_position) / channels.max(1) as usize;
            let fade_frames = (transition_fade_seconds * sample_rate as f32) as usize;
            let should_transition = if force_transition {
                true
            } else if let Some(plan) = &auto_plan_active {
                let trigger_sample = (plan.source_fade_start_secs
                    * sample_rate as f64
                    * channels.max(1) as f64) as usize;
                playback_position >= trigger_sample
            } else {
                frames_left <= fade_frames
            };
            if should_transition {
                if let Some(target_index) = target {
                    if let Some(item) = playlist.get(target_index).filter(|item| !item.is_stream())
                    {
                        let path = &item.source;
                        upcoming = Some(target_index);
                        let buffer_seconds = upcoming_buffer_samples(no_gap, crossfade_seconds);
                        let ready = stream_tracks.get(path).is_some_and(|track| {
                            let offset = auto_plan_active.map_or(0, |plan| {
                                track.info.as_ref().map_or(0, |info| {
                                    (plan.incoming_start_secs
                                        * info.sample_rate as f64
                                        * info.channels as f64)
                                        as usize
                                })
                            });
                            track.ready(track.required_samples(buffer_seconds) + offset)
                        });
                        if ready {
                            force_transition = false;
                            if shuffle && !shuffle_back_transition && current != Some(target_index)
                            {
                                if let Some(previous) =
                                    current.and_then(|index| playlist.get(index))
                                {
                                    shuffle_history.push(previous.source.clone());
                                }
                            }
                            if let Some(plan) = auto_plan_active {
                                pending_auto_transition = Some(PendingAutoTransition {
                                    plan,
                                    target_path: item.source.clone(),
                                });
                            } else {
                                pending_auto_transition = None;
                            }
                            current = Some(target_index);
                            shuffle_back_transition = false;
                            needs_load = true;
                        } else if stream_tracks
                            .get(path)
                            .and_then(StreamTrack::failed)
                            .is_some()
                        {
                            pending_auto_transition = None;
                            upcoming = None;
                            force_transition = false;
                            current = mode_manual_next_index(
                                current,
                                playlist.len(),
                                shuffle.then_some(&shuffle_plan),
                                repeat,
                            );
                            needs_load = current.is_some();
                        }
                    }
                }
            }
        }

        if cast_media_loaded
            && cast_session.is_some()
            && current
                .filter(|index| *index < playlist.len())
                .is_none()
        {
            if let Some(cast) = cast_session.as_ref() {
                cast.send(CastCommand::StopMedia);
            }
            cast_media_loaded = false;
        }
        if !active_stream
            && play_handle
                .as_ref()
                .is_some_and(|handle| handle.is_finished())
            && !playback_completion.load(Ordering::Relaxed)
            && !stop.load(Ordering::Relaxed)
        {
            playback_error = Some("Audio output stream stopped unexpectedly".to_string());
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(error) = stream_error.lock().unwrap().take() {
            if active_stream {
                active_stream = false;
                if let Some(previous_crossfade) = crossfade_before_stream.take() {
                    crossfade_seconds = previous_crossfade;
                }
                codec_metadata = None;
                playback_error = Some(error);
                current = mode_manual_next_index(
                    current,
                    playlist.len(),
                    shuffle.then_some(&shuffle_plan),
                    repeat,
                );
                needs_load = current.is_some();
                stop.store(true, Ordering::Relaxed);
            }
        }
        let current_position = if current.is_none() {
            0.0
        } else if let Some(cast) = cast_session.as_ref() {
            cast.position_secs()
        } else if sample_rate > 0 && channels > 0 {
            pos.load(Ordering::Relaxed) as f64 / (sample_rate as f64 * channels as f64)
        } else {
            0.0
        };
        if active_stream {
            if let Some(cast) = cast_session.as_ref() {
                codec_metadata = Some(
                    stream_metadata
                        .lock()
                        .unwrap()
                        .clone()
                        .unwrap_or_else(|| {
                            format!("Live radio · casting to {}", cast.device().label())
                        }),
                );
            } else {
                codec_metadata = Some(
                    stream_metadata
                        .lock()
                        .unwrap()
                        .clone()
                        .unwrap_or_else(|| {
                            "Live internet radio · seeking unavailable".to_string()
                        }),
                );
            }
            duration = 0.0;
        }
        let position_tick_due = last_snapshot_at.elapsed() >= Duration::from_millis(100);
        if force_snapshot || position_tick_due {
            let previous = current.and_then(|index| {
                if shuffle {
                    shuffle_history
                        .iter()
                        .rev()
                        .find(|path| **path != playlist[index].source)
                        .and_then(|path| playlist.iter().position(|item| item.source == *path))
                } else if index == 0 && repeat == RepeatMode::All {
                    playlist.len().checked_sub(1)
                } else {
                    index.checked_sub(1)
                }
            });
            let next = upcoming.or_else(|| {
                current.and_then(|index| {
                    mode_next_index(
                        Some(index),
                        playlist.len(),
                        shuffle.then_some(&shuffle_plan),
                        repeat,
                    )
                })
            });
            let auto_mix_status = auto_mix_status_text(
                auto_mix,
                current,
                next,
                &playlist,
                &stream_tracks,
                active_stream,
                &mut auto_mix_plan_cache,
            );
            if playlist_dirty {
                playlist_snapshot = Arc::new(playlist.clone());
                playlist_dirty = false;
            }
            if view_queue_id != context_id
                && !idle_queues.iter().any(|queue| queue.id == view_queue_id)
            {
                view_queue_id = context_id;
            }
            let view_is_context = view_queue_id == context_id;
            let view_playlist = if view_is_context {
                playlist_snapshot.clone()
            } else {
                idle_queues
                    .iter_mut()
                    .find(|queue| queue.id == view_queue_id)
                    .map(IdleQueue::snapshot)
                    .unwrap_or_else(|| playlist_snapshot.clone())
            };
            let view_current = if view_is_context { current } else { None };
            let view_upcoming = if view_is_context { upcoming } else { None };
            let playing_track = current
                .and_then(|index| playlist.get(index))
                .map(PlaylistItem::name);
            let playing_is_stream = current
                .and_then(|index| playlist.get(index))
                .is_some_and(PlaylistItem::is_stream);
            let playing_queue = current.is_some().then_some(context_id);
            let mut queues = Vec::with_capacity(idle_queues.len() + 1);
            queues.push(QueueInfo {
                id: context_id,
                name: context_name.clone(),
                len: playlist.len(),
                current,
                playing: current.is_some(),
            });
            queues.extend(idle_queues.iter().map(|queue| QueueInfo {
                id: queue.id,
                name: queue.name.clone(),
                len: queue.playlist.len(),
                current: None,
                playing: false,
            }));
            queues.sort_by_key(|queue| queue.id);
            let snapshot = Snapshot {
                queues,
                active_queue: view_queue_id,
                playing_queue,
                playing_track,
                playing_is_stream,
                playlist: view_playlist,
                current: view_current,
                upcoming: view_upcoming,
                upcoming_buffer: stream_buffer_status(
                    upcoming,
                    &playlist,
                    &stream_tracks,
                    no_gap,
                    crossfade_seconds,
                ),
                decode_status: decode_trio_status(
                    previous,
                    current,
                    next,
                    &playlist,
                    &stream_tracks,
                ),
                position: current_position,
                duration,
                volume: *volume.lock().unwrap(),
                crossfade_seconds,
                no_gap,
                normalize: normalization_mode,
                equalizer: *equalizer.lock().unwrap(),
                filter: filters.lock().unwrap().clone(),
                paused: paused.load(Ordering::Relaxed),
                shuffle,
                repeat,
                error: playback_error.clone(),
                metadata: codec_metadata.clone(),
                taste: taste.snapshot(),
                auto_mix: AutoMixSnapshot {
                    settings: auto_mix,
                    status: auto_mix_status,
                },
                casting_to: cast_session.as_ref().map(|session| session.device().label()),
                cast_error: cast_error.clone(),
            };
            let snapshot_changed = last_snapshot.as_ref().is_none_or(|last| {
                last.queues != snapshot.queues
                    || last.active_queue != snapshot.active_queue
                    || last.playing_queue != snapshot.playing_queue
                    || last.playing_track != snapshot.playing_track
                    || last.playing_is_stream != snapshot.playing_is_stream
                    || !Arc::ptr_eq(&last.playlist, &snapshot.playlist)
                    || last.current != snapshot.current
                    || last.upcoming != snapshot.upcoming
                    || last.upcoming_buffer != snapshot.upcoming_buffer
                    || last.decode_status != snapshot.decode_status
                    || last.duration != snapshot.duration
                    || last.volume != snapshot.volume
                    || last.crossfade_seconds != snapshot.crossfade_seconds
                    || last.no_gap != snapshot.no_gap
                    || last.normalize != snapshot.normalize
                    || last.equalizer != snapshot.equalizer
                    || last.filter != snapshot.filter
                    || last.paused != snapshot.paused
                    || last.shuffle != snapshot.shuffle
                    || last.repeat != snapshot.repeat
                    || last.error != snapshot.error
                    || last.metadata != snapshot.metadata
                    || last.taste != snapshot.taste
                    || last.auto_mix != snapshot.auto_mix
                    || last.casting_to != snapshot.casting_to
                    || last.cast_error != snapshot.cast_error
            });
            if force_snapshot || snapshot_changed || (!snapshot.paused && current.is_some()) {
                last_snapshot = Some(snapshot.clone());
                let _ = updates.send(snapshot);
                repaint_signal.request_repaint();
                force_snapshot = false;
            }
            last_snapshot_at = Instant::now();
        }

        let command_timeout =
            if taste.phase == TastePhase::Running && !taste.paused.load(Ordering::Relaxed) {
                Duration::from_millis(20)
            } else if fading_playback.is_some() {
                Duration::from_millis(5)
            } else if !paused.load(Ordering::Relaxed) && current.is_some() {
                Duration::from_millis(100)
            } else {
                Duration::from_millis(100)
            };
        let received = rx.recv_timeout(command_timeout);
        if let Ok(command) = &received {
            if taste.phase == TastePhase::Running && command_closes_taste(command) {
                taste.stop();
                taste_source_items.clear();
                force_snapshot = true;
            }
        }
        match received {
            Ok(Command::GoTo(id, index)) => {
                pending_auto_transition = None;
                if id == context_id {
                    if index < playlist.len() {
                        cancel_stop_fade(&mut stop_fade_started, &playback_gain);
                        if shuffle {
                            upcoming = None;
                            shuffle_history.clear();
                        }
                        let path = playlist[index].source.clone();
                        if !playlist[index].is_stream()
                            && play_handle.is_some()
                            && (active_audio.is_some() || active_stream)
                        {
                            upcoming = Some(index);
                            pending_play = Some((index, path));
                        } else {
                            if active_stream {
                                active_stream = false;
                                crossfade_seconds =
                                    crossfade_before_stream.take().unwrap_or(crossfade_seconds);
                            }
                            stop_fading_playback(&mut fading_playback);
                            upcoming = None;
                            active_audio = None;
                            stop.store(true, Ordering::Relaxed);
                            current = Some(index);
                            needs_load = true;
                        }
                    }
                } else if idle_queues
                    .iter()
                    .any(|queue| queue.id == id && index < queue.playlist.len())
                {
                    pending_switch = Some((id, Some(index), false));
                }
            }
            Ok(Command::TasteStart {
                source,
                destination,
                duration: taste_duration,
                fade: taste_fade,
                looping,
            }) => {
                let source_items = if source == context_id {
                    Some(playlist.clone())
                } else {
                    idle_queues
                        .iter()
                        .find(|queue| queue.id == source)
                        .map(|queue| queue.playlist.clone())
                };
                let destination_exists = destination == context_id
                    || idle_queues.iter().any(|queue| queue.id == destination);
                if let (Some(source_items), true) = (source_items, destination_exists) {
                    // The preview owns the audio device, so regular playback stops.
                    pending_auto_transition = None;
                    stop_fading_playback(&mut fading_playback);
                    cancel_stop_fade(&mut stop_fade_started, &playback_gain);
                    pending_play = None;
                    upcoming = None;
                    force_transition = false;
                    if active_stream {
                        active_stream = false;
                        crossfade_seconds =
                            crossfade_before_stream.take().unwrap_or(crossfade_seconds);
                    }
                    stop.store(true, Ordering::Relaxed);
                    if let Some(handle) = play_handle.take() {
                        let _ = handle.join();
                    }
                    stop.store(false, Ordering::Relaxed);
                    active_audio = None;
                    current = None;
                    needs_load = false;
                    length = 0;
                    duration = 0.0;
                    codec_metadata = None;
                    playback_error = None;
                    for track in stream_tracks.values() {
                        track.decoder_cancelled.store(true, Ordering::Relaxed);
                    }
                    stream_tracks.clear();
                    taste_source_id = source;
                    taste_destination_id = destination;
                    taste_source_items = source_items;
                    taste.start(
                        taste_duration,
                        taste_fade,
                        looping,
                        taste_order(&taste_source_items),
                    );
                    force_snapshot = true;
                }
            }
            Ok(Command::TasteTogglePause) => {
                if taste.phase == TastePhase::Running && taste.started() {
                    taste
                        .paused
                        .store(!taste.paused.load(Ordering::Relaxed), Ordering::Relaxed);
                    force_snapshot = true;
                }
            }
            Ok(Command::TasteStop) => {
                taste.stop();
                force_snapshot = true;
            }
            Ok(Command::TasteSetLoop(looping)) => {
                taste.loop_queue = looping;
            }
            Ok(Command::TasteNext { dislike }) => {
                if taste.phase == TastePhase::Running {
                    // `taste.current` is still the outgoing track while it
                    // fades out, so both buttons apply to what the user is
                    // actually listening to.
                    let current_index = taste.current.as_ref().map(|current| current.index);
                    let current_item =
                        current_index.and_then(|index| taste_source_items.get(index).cloned());
                    let same_queue = taste_source_id == taste_destination_id;
                    if let (Some(index), Some(item)) = (current_index, current_item) {
                        if same_queue {
                            let changed = if dislike {
                                taste.dislike_current(&mut taste_source_items)
                            } else {
                                taste.like_current(&mut taste_source_items)
                            };
                            if changed {
                                if taste_source_id == context_id {
                                    if dislike {
                                        if index < playlist.len() {
                                            playlist.remove(index);
                                        }
                                    } else if index > 0 && index < playlist.len() {
                                        let moved = playlist.remove(index);
                                        playlist.insert(0, moved);
                                    }
                                    playlist_dirty = true;
                                    playlist_revision = playlist_revision.wrapping_add(1);
                                } else if let Some(queue) = idle_queues
                                    .iter_mut()
                                    .find(|queue| queue.id == taste_source_id)
                                {
                                    if dislike {
                                        if index < queue.playlist.len() {
                                            queue.playlist.remove(index);
                                        }
                                    } else if index > 0 && index < queue.playlist.len() {
                                        let moved = queue.playlist.remove(index);
                                        queue.playlist.insert(0, moved);
                                    }
                                    queue.dirty = true;
                                }
                            }
                        } else if !dislike {
                            // Liked tracks are copied to the destination; the
                            // source playlist is left untouched.  Never create
                            // a second copy of a source already in the
                            // destination under another name.
                            if taste_destination_id == context_id {
                                if extend_unique_playlist(&mut playlist, vec![item]) > 0 {
                                    playlist_dirty = true;
                                    playlist_revision = playlist_revision.wrapping_add(1);
                                }
                            } else if let Some(queue) = idle_queues
                                .iter_mut()
                                .find(|queue| queue.id == taste_destination_id)
                            {
                                if extend_unique_playlist(&mut queue.playlist, vec![item]) > 0 {
                                    queue.dirty = true;
                                }
                            }
                        }
                        // "Not for me" with different playlists only skips the
                        // preview; the source keeps the rejected track.
                    }
                    taste.begin_next(&taste_source_items);
                    force_snapshot = true;
                }
            }
            Ok(Command::Quit) => {
                stop_fading_playback(&mut fading_playback);
                active_audio = None;
                stop.store(true, Ordering::Relaxed);
                running = false;
            }
            Ok(Command::Add(id, paths, mode, autoplay)) => {
                if id == context_id {
                    if mode == InsertMode::Replace || autoplay {
                        pending_auto_transition = None;
                        cancel_stop_fade(&mut stop_fade_started, &playback_gain);
                    }
                    if mode == InsertMode::Replace {
                        pending_play = None;
                        if active_stream {
                            active_stream = false;
                            crossfade_seconds =
                                crossfade_before_stream.take().unwrap_or(crossfade_seconds);
                        }
                        stop_fading_playback(&mut fading_playback);
                        upcoming = None;
                        active_audio = None;
                        stop.store(true, Ordering::Relaxed);
                        playlist = paths;
                        current = if autoplay && !playlist.is_empty() {
                            Some(0)
                        } else {
                            None
                        };
                        shuffle_history.clear();
                        length = 0;
                        duration = 0.0;
                        codec_metadata = None;
                        for track in stream_tracks.values() {
                            track.decoder_cancelled.store(true, Ordering::Relaxed);
                        }
                        stream_tracks.clear();
                        needs_load = current.is_some();
                    } else if mode == InsertMode::Prepend {
                        let count = paths.len();
                        if let Some((index, _)) = &mut pending_play {
                            *index += count;
                        }
                        playlist.splice(0..0, paths);
                        if let Some(index) = current {
                            current = Some(index + count);
                        }
                    } else {
                        playlist.extend(paths);
                    }
                    if autoplay && current.is_none() && !playlist.is_empty() {
                        current = Some(0);
                        needs_load = true;
                    }
                    playlist_dirty = true;
                    playlist_revision = playlist_revision.wrapping_add(1);
                } else if let Some(queue) = idle_queues.iter_mut().find(|queue| queue.id == id) {
                    match mode {
                        InsertMode::Replace => queue.playlist = paths,
                        InsertMode::Prepend => {
                            queue.playlist.splice(0..0, paths);
                        }
                        InsertMode::Append | InsertMode::AfterCurrent => {
                            queue.playlist.extend(paths)
                        }
                    }
                    queue.dirty = true;
                    if autoplay && !queue.playlist.is_empty() {
                        pending_switch = Some((id, Some(0), false));
                    }
                    force_snapshot = true;
                }
            }
            Ok(Command::Remove(id, index)) => {
                if id == context_id {
                    if index < playlist.len() {
                        if active_stream && current == Some(index) {
                            active_stream = false;
                            crossfade_seconds =
                                crossfade_before_stream.take().unwrap_or(crossfade_seconds);
                        }
                        if let Some((_, path)) = &pending_play {
                            if path == &playlist[index].source {
                                pending_play = None;
                            }
                        }
                        remove_playlist_indices(
                            &mut playlist,
                            &[index],
                            &mut current,
                            &mut upcoming,
                            &mut active_audio,
                            &mut stop,
                            &mut needs_load,
                        );
                        force_transition = false;
                        if current.is_some_and(|index| index >= playlist.len()) || needs_load {
                            stream_tracks.retain(|path, track| {
                                let retain = playlist.iter().any(|item| &item.source == path);
                                if !retain {
                                    track.decoder_cancelled.store(true, Ordering::Relaxed);
                                }
                                retain
                            });
                        }
                        playlist_dirty = true;
                        playlist_revision = playlist_revision.wrapping_add(1);
                    }
                } else if let Some(queue) = idle_queues.iter_mut().find(|queue| queue.id == id) {
                    if index < queue.playlist.len() {
                        queue.playlist.remove(index);
                        queue.dirty = true;
                    }
                }
            }
            Ok(Command::RemoveMany(id, indices)) => {
                if id == context_id {
                    if active_stream && current.is_some_and(|index| indices.contains(&index)) {
                        active_stream = false;
                        crossfade_seconds =
                            crossfade_before_stream.take().unwrap_or(crossfade_seconds);
                    }
                    if pending_play.as_ref().is_some_and(|(_, path)| {
                        playlist
                            .iter()
                            .enumerate()
                            .any(|(index, item)| indices.contains(&index) && item.source == *path)
                    }) {
                        pending_play = None;
                    }
                    remove_playlist_indices(
                        &mut playlist,
                        &indices,
                        &mut current,
                        &mut upcoming,
                        &mut active_audio,
                        &mut stop,
                        &mut needs_load,
                    );
                    force_transition = false;
                    for track in stream_tracks.values() {
                        track.decoder_cancelled.store(true, Ordering::Relaxed);
                    }
                    stream_tracks.clear();
                    playlist_dirty = true;
                    playlist_revision = playlist_revision.wrapping_add(1);
                } else if let Some(queue) = idle_queues.iter_mut().find(|queue| queue.id == id) {
                    let removed: HashSet<usize> = indices
                        .into_iter()
                        .filter(|index| *index < queue.playlist.len())
                        .collect();
                    if !removed.is_empty() {
                        queue.playlist = queue
                            .playlist
                            .drain(..)
                            .enumerate()
                            .filter_map(|(index, item)| (!removed.contains(&index)).then_some(item))
                            .collect();
                        queue.dirty = true;
                    }
                }
            }
            Ok(Command::Clear(id)) => {
                pending_auto_transition = None;
                if id == context_id {
                    pending_play = None;
                    if active_stream {
                        active_stream = false;
                        crossfade_seconds =
                            crossfade_before_stream.take().unwrap_or(crossfade_seconds);
                    }
                    stop_fading_playback(&mut fading_playback);
                    upcoming = None;
                    active_audio = None;
                    stop.store(true, Ordering::Relaxed);
                    playlist.clear();
                    for track in stream_tracks.values() {
                        track.decoder_cancelled.store(true, Ordering::Relaxed);
                    }
                    stream_tracks.clear();
                    current = None;
                    needs_load = false;
                    length = 0;
                    duration = 0.0;
                    codec_metadata = None;
                    playlist_dirty = true;
                    playlist_revision = playlist_revision.wrapping_add(1);
                } else if let Some(queue) = idle_queues.iter_mut().find(|queue| queue.id == id) {
                    queue.playlist.clear();
                    queue.dirty = true;
                }
            }
            Ok(Command::Move(id, from, to)) => {
                if id == context_id {
                    if from < playlist.len() && to < playlist.len() {
                        if let Some((index, path)) = &mut pending_play {
                            *index = playlist
                                .iter()
                                .position(|item| item.source == *path)
                                .unwrap_or(*index);
                        }
                        if from != to {
                            let path = playlist.remove(from);
                            playlist.insert(to, path);
                            current = current.map(|index| {
                                if index == from {
                                    to
                                } else if from < index && index <= to {
                                    index - 1
                                } else if to <= index && index < from {
                                    index + 1
                                } else {
                                    index
                                }
                            });
                            upcoming = upcoming.map(|index| {
                                if index == from {
                                    to
                                } else if from < index && index <= to {
                                    index - 1
                                } else if to <= index && index < from {
                                    index + 1
                                } else {
                                    index
                                }
                            });
                            for track in stream_tracks.values() {
                                track.decoder_cancelled.store(true, Ordering::Relaxed);
                            }
                            stream_tracks.clear();
                            remap_pending_play(&playlist, &mut pending_play);
                            needs_load = play_handle.is_none() && current.is_some();
                        }
                        playlist_dirty = true;
                        playlist_revision = playlist_revision.wrapping_add(1);
                    }
                } else if let Some(queue) = idle_queues.iter_mut().find(|queue| queue.id == id) {
                    if from < queue.playlist.len() && to < queue.playlist.len() && from != to {
                        let item = queue.playlist.remove(from);
                        queue.playlist.insert(to, item);
                        queue.dirty = true;
                    }
                }
            }
            Ok(Command::MoveMany(id, indices, target, primary)) => {
                if id == context_id {
                    if let Some(map) =
                        move_playlist_indices(&mut playlist, &indices, target, primary)
                    {
                        current = current.map(|index| map.get(index).copied().unwrap_or(index));
                        upcoming = upcoming.map(|index| map.get(index).copied().unwrap_or(index));
                        for track in stream_tracks.values() {
                            track.decoder_cancelled.store(true, Ordering::Relaxed);
                        }
                        stream_tracks.clear();
                        remap_pending_play(&playlist, &mut pending_play);
                        needs_load = play_handle.is_none() && current.is_some();
                        playlist_dirty = true;
                        playlist_revision = playlist_revision.wrapping_add(1);
                    }
                } else if let Some(queue) = idle_queues.iter_mut().find(|queue| queue.id == id) {
                    if move_playlist_indices(&mut queue.playlist, &indices, target, primary)
                        .is_some()
                    {
                        queue.dirty = true;
                    }
                }
            }
            Ok(Command::MoveAfterCurrent(id, index)) => {
                if id == context_id {
                    if index < playlist.len() {
                        reorder_after_current(&mut playlist, &mut current, &mut upcoming, &[index]);
                        for track in stream_tracks.values() {
                            track.decoder_cancelled.store(true, Ordering::Relaxed);
                        }
                        stream_tracks.clear();
                        remap_pending_play(&playlist, &mut pending_play);
                        playlist_dirty = true;
                        playlist_revision = playlist_revision.wrapping_add(1);
                        force_snapshot = true;
                    }
                } else if let Some(queue) = idle_queues.iter_mut().find(|queue| queue.id == id) {
                    // An idle playlist has no current track: "after current"
                    // means the end of that playlist.
                    if index < queue.playlist.len() {
                        let item = queue.playlist.remove(index);
                        queue.playlist.push(item);
                        queue.dirty = true;
                    }
                }
            }
            Ok(Command::MoveAfterCurrentMany(id, indices)) => {
                if id == context_id {
                    reorder_after_current(&mut playlist, &mut current, &mut upcoming, &indices);
                    for track in stream_tracks.values() {
                        track.decoder_cancelled.store(true, Ordering::Relaxed);
                    }
                    stream_tracks.clear();
                    remap_pending_play(&playlist, &mut pending_play);
                    playlist_dirty = true;
                    playlist_revision = playlist_revision.wrapping_add(1);
                    force_snapshot = true;
                } else if let Some(queue) = idle_queues.iter_mut().find(|queue| queue.id == id) {
                    let mut moving: Vec<PlaylistItem> = indices
                        .iter()
                        .filter(|index| **index < queue.playlist.len())
                        .filter_map(|index| queue.playlist.get(*index).cloned())
                        .collect();
                    let removed: HashSet<usize> = indices
                        .into_iter()
                        .filter(|index| *index < queue.playlist.len())
                        .collect();
                    if !removed.is_empty() {
                        queue.playlist = queue
                            .playlist
                            .drain(..)
                            .enumerate()
                            .filter_map(|(index, item)| (!removed.contains(&index)).then_some(item))
                            .collect();
                        queue.playlist.append(&mut moving);
                        queue.dirty = true;
                    }
                }
            }
            Ok(Command::AddAfterCurrent(id, paths)) => {
                if id == context_id {
                    let (insertion, count) = insert_after_current(&mut playlist, current, paths);
                    if let Some(index) = upcoming.as_mut().filter(|index| **index >= insertion) {
                        *index += count;
                    }
                    if let Some((index, _)) = pending_play
                        .as_mut()
                        .filter(|(index, _)| *index >= insertion)
                    {
                        *index += count;
                    }
                    if current.is_some() && count > 0 {
                        upcoming = Some(insertion);
                        pending_play = playlist
                            .get(insertion)
                            .map(|item| (insertion, item.source.clone()));
                    }
                    for track in stream_tracks.values() {
                        track.decoder_cancelled.store(true, Ordering::Relaxed);
                    }
                    stream_tracks.clear();
                    playlist_dirty = true;
                    playlist_revision = playlist_revision.wrapping_add(1);
                } else if let Some(queue) = idle_queues.iter_mut().find(|queue| queue.id == id) {
                    queue.playlist.extend(paths);
                    queue.dirty = true;
                }
            }
            Ok(Command::MoveToQueue { from, to, indices }) => {
                if from != to {
                    let mut selected: Vec<usize> = indices.into_iter().collect();
                    selected.sort_unstable();
                    selected.dedup();
                    let mut items = Vec::new();
                    if from == context_id {
                        let valid: Vec<usize> = selected
                            .iter()
                            .copied()
                            .filter(|index| *index < playlist.len())
                            .collect();
                        if !valid.is_empty() {
                            items = valid
                                .iter()
                                .filter_map(|index| playlist.get(*index).cloned())
                                .collect();
                            if active_stream && current.is_some_and(|index| valid.contains(&index))
                            {
                                active_stream = false;
                                crossfade_seconds =
                                    crossfade_before_stream.take().unwrap_or(crossfade_seconds);
                            }
                            if pending_play.as_ref().is_some_and(|(_, path)| {
                                playlist.iter().enumerate().any(|(index, item)| {
                                    valid.contains(&index) && item.source == *path
                                })
                            }) {
                                pending_play = None;
                            }
                            remove_playlist_indices(
                                &mut playlist,
                                &valid,
                                &mut current,
                                &mut upcoming,
                                &mut active_audio,
                                &mut stop,
                                &mut needs_load,
                            );
                            force_transition = false;
                            for track in stream_tracks.values() {
                                track.decoder_cancelled.store(true, Ordering::Relaxed);
                            }
                            stream_tracks.clear();
                            remap_pending_play(&playlist, &mut pending_play);
                            playlist_dirty = true;
                            playlist_revision = playlist_revision.wrapping_add(1);
                        }
                    } else if let Some(queue) =
                        idle_queues.iter_mut().find(|queue| queue.id == from)
                    {
                        let removed: HashSet<usize> = selected
                            .iter()
                            .copied()
                            .filter(|index| *index < queue.playlist.len())
                            .collect();
                        if !removed.is_empty() {
                            items = queue
                                .playlist
                                .iter()
                                .enumerate()
                                .filter_map(|(index, item)| {
                                    removed.contains(&index).then_some(item.clone())
                                })
                                .collect();
                            queue.playlist = queue
                                .playlist
                                .drain(..)
                                .enumerate()
                                .filter_map(|(index, item)| {
                                    (!removed.contains(&index)).then_some(item)
                                })
                                .collect();
                            queue.dirty = true;
                        }
                    }
                    if !items.is_empty() {
                        if to == context_id {
                            if extend_unique_playlist(&mut playlist, items) > 0 {
                                playlist_dirty = true;
                                playlist_revision = playlist_revision.wrapping_add(1);
                            }
                        } else if let Some(queue) =
                            idle_queues.iter_mut().find(|queue| queue.id == to)
                        {
                            if extend_unique_playlist(&mut queue.playlist, items) > 0 {
                                queue.dirty = true;
                            }
                        }
                    }
                }
                force_snapshot = true;
            }
            Ok(Command::CopyToQueue { from, to, indices }) => {
                if from != to {
                    let mut selected: Vec<usize> = indices.into_iter().collect();
                    selected.sort_unstable();
                    selected.dedup();
                    let items: Vec<PlaylistItem> = if from == context_id {
                        selected
                            .iter()
                            .filter_map(|index| playlist.get(*index).cloned())
                            .collect()
                    } else if let Some(queue) = idle_queues.iter().find(|queue| queue.id == from) {
                        selected
                            .iter()
                            .filter_map(|index| queue.playlist.get(*index).cloned())
                            .collect()
                    } else {
                        Vec::new()
                    };
                    if !items.is_empty() {
                        if to == context_id {
                            if extend_unique_playlist(&mut playlist, items) > 0 {
                                playlist_dirty = true;
                                playlist_revision = playlist_revision.wrapping_add(1);
                            }
                        } else if let Some(queue) =
                            idle_queues.iter_mut().find(|queue| queue.id == to)
                        {
                            if extend_unique_playlist(&mut queue.playlist, items) > 0 {
                                queue.dirty = true;
                            }
                        }
                    }
                }
                force_snapshot = true;
            }
            Ok(Command::Deduplicate(id)) => {
                if id == context_id {
                    let mut seen = HashSet::<PathBuf>::new();
                    let duplicates: Vec<usize> = playlist
                        .iter()
                        .enumerate()
                        .filter_map(|(index, item)| {
                            (!seen.insert(item.source.clone())).then_some(index)
                        })
                        .collect();
                    if !duplicates.is_empty() {
                        if active_stream && current.is_some_and(|index| duplicates.contains(&index))
                        {
                            active_stream = false;
                            crossfade_seconds =
                                crossfade_before_stream.take().unwrap_or(crossfade_seconds);
                        }
                        if pending_play.as_ref().is_some_and(|(_, path)| {
                            playlist.iter().enumerate().any(|(index, item)| {
                                duplicates.contains(&index) && item.source == *path
                            })
                        }) {
                            pending_play = None;
                        }
                        remove_playlist_indices(
                            &mut playlist,
                            &duplicates,
                            &mut current,
                            &mut upcoming,
                            &mut active_audio,
                            &mut stop,
                            &mut needs_load,
                        );
                        force_transition = false;
                        for track in stream_tracks.values() {
                            track.decoder_cancelled.store(true, Ordering::Relaxed);
                        }
                        stream_tracks.clear();
                        remap_pending_play(&playlist, &mut pending_play);
                        playlist_dirty = true;
                        playlist_revision = playlist_revision.wrapping_add(1);
                    }
                } else if let Some(queue) = idle_queues.iter_mut().find(|queue| queue.id == id) {
                    let mut seen = HashSet::<PathBuf>::new();
                    let before = queue.playlist.len();
                    queue
                        .playlist
                        .retain(|item| seen.insert(item.source.clone()));
                    if queue.playlist.len() != before {
                        queue.dirty = true;
                    }
                }
                force_snapshot = true;
            }
            Ok(Command::NewQueue) => {
                let id = next_queue_id;
                next_queue_id = next_queue_id.wrapping_add(1);
                idle_queues.push(IdleQueue::new(id, None, Vec::new()));
                view_queue_id = id;
                force_snapshot = true;
            }
            Ok(Command::CloseQueue(id)) => {
                if id == context_id {
                    if idle_queues.is_empty() {
                        let new_id = next_queue_id;
                        next_queue_id = next_queue_id.wrapping_add(1);
                        idle_queues.push(IdleQueue::new(new_id, None, Vec::new()));
                    }
                    if let Some(target) = idle_queues.iter().map(|queue| queue.id).min() {
                        pending_switch = Some((target, None, true));
                    }
                } else {
                    take_idle_queue(&mut idle_queues, id);
                    if view_queue_id == id {
                        view_queue_id = context_id;
                    }
                    force_snapshot = true;
                }
            }
            Ok(Command::RenameQueue(id, name)) => {
                let name = name.and_then(|name| {
                    let trimmed = name.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.chars().take(20).collect::<String>())
                    }
                });
                if id == context_id {
                    context_name = name;
                } else if let Some(queue) = idle_queues.iter_mut().find(|queue| queue.id == id) {
                    queue.name = name;
                }
                force_snapshot = true;
            }
            Ok(Command::SetActiveQueue(id)) => {
                if id == context_id || idle_queues.iter().any(|queue| queue.id == id) {
                    view_queue_id = id;
                    force_snapshot = true;
                }
            }
            Ok(Command::Play(id, index)) => {
                pending_auto_transition = None;
                if id == context_id {
                    if index < playlist.len() {
                        cancel_stop_fade(&mut stop_fade_started, &playback_gain);
                        if shuffle {
                            upcoming = None;
                            shuffle_history.clear();
                        }
                        let path = playlist[index].source.clone();
                        if !playlist[index].is_stream()
                            && play_handle.is_some()
                            && (active_audio.is_some() || active_stream)
                        {
                            upcoming = Some(index);
                            pending_play = Some((index, path));
                        } else {
                            if active_stream {
                                active_stream = false;
                                crossfade_seconds =
                                    crossfade_before_stream.take().unwrap_or(crossfade_seconds);
                            }
                            stop_fading_playback(&mut fading_playback);
                            upcoming = None;
                            active_audio = None;
                            stop.store(true, Ordering::Relaxed);
                            current = Some(index);
                            needs_load = true;
                        }
                    }
                } else if idle_queues
                    .iter()
                    .any(|queue| queue.id == id && index < queue.playlist.len())
                {
                    pending_switch = Some((id, Some(index), false));
                }
            }
            Ok(Command::TogglePause) if current.is_some() => {
                let new_paused = !paused.load(Ordering::Relaxed);
                paused.store(new_paused, Ordering::Relaxed);
                if let Some(cast) = cast_session.as_ref() {
                    cast.send(if new_paused {
                        CastCommand::Pause
                    } else {
                        CastCommand::Play
                    });
                }
            }
            Ok(Command::Stop) => {
                pending_auto_transition = None;
                upcoming = None;
                shuffle_history.clear();
                if let Some(cast) = cast_session.as_ref() {
                    cast.send(CastCommand::StopMedia);
                    cast_media_loaded = false;
                }
                if active_stream {
                    stop_fading_playback(&mut fading_playback);
                    active_audio = None;
                    stop.store(true, Ordering::Relaxed);
                    current = None;
                    length = 0;
                    duration = 0.0;
                    codec_metadata = None;
                    active_stream = false;
                    if let Some(previous_crossfade) = crossfade_before_stream.take() {
                        crossfade_seconds = previous_crossfade;
                    }
                    needs_load = false;
                    continue;
                }
                let fade_in_progress = stop_fade_started.take().is_some();
                force_transition = false;
                needs_load = false;
                if fade_in_progress {
                    // Second Stop press: cut immediately instead of restarting
                    // a fade from an already lowered gain.
                    stop_fading_playback(&mut fading_playback);
                    *playback_gain.lock().unwrap() = 1.0;
                    active_audio = None;
                    stop.store(true, Ordering::Relaxed);
                    current = None;
                    length = 0;
                    duration = 0.0;
                    codec_metadata = None;
                } else if !active_stream
                    && (no_gap || crossfade_seconds > 0.0)
                    && play_handle.is_some()
                {
                    stop_fading_playback(&mut fading_playback);
                    *playback_gain.lock().unwrap() = 1.0;
                    stop_fade_started = Some(Instant::now());
                } else {
                    stop_fading_playback(&mut fading_playback);
                    active_audio = None;
                    stop.store(true, Ordering::Relaxed);
                    current = None;
                    length = 0;
                    duration = 0.0;
                    codec_metadata = None;
                }
            }
            Ok(Command::Next) => {
                pending_auto_transition = None;
                cancel_stop_fade(&mut stop_fade_started, &playback_gain);
                let was_stream = active_stream;
                if active_stream {
                    if let Some(previous_crossfade) = crossfade_before_stream.take() {
                        crossfade_seconds = previous_crossfade;
                    }
                    active_stream = false;
                }
                if !was_stream && (no_gap || crossfade_seconds > 0.0) && play_handle.is_some() {
                    upcoming = mode_manual_next_index(
                        current,
                        playlist.len(),
                        shuffle.then_some(&shuffle_plan),
                        repeat,
                    );
                    force_transition = true;
                } else {
                    upcoming = None;
                    force_transition = false;
                    active_audio = None;
                    stop.store(true, Ordering::Relaxed);
                }
                if was_stream || (!no_gap && crossfade_seconds == 0.0) || play_handle.is_none() {
                    if shuffle {
                        if let Some(previous) = current.and_then(|index| playlist.get(index)) {
                            shuffle_history.push(previous.source.clone());
                        }
                    }
                    current = mode_manual_next_index(
                        current,
                        playlist.len(),
                        shuffle.then_some(&shuffle_plan),
                        repeat,
                    );
                    needs_load = current.is_some();
                } else {
                    needs_load = false;
                }
            }
            Ok(Command::Previous) => {
                pending_auto_transition = None;
                cancel_stop_fade(&mut stop_fade_started, &playback_gain);
                if shuffle {
                    if let Some(previous) = shuffle_history.pop() {
                        if let Some(index) =
                            playlist.iter().position(|item| item.source == previous)
                        {
                            upcoming = Some(index);
                            force_transition = true;
                            shuffle_back_transition = true;
                        }
                        continue;
                    }
                }
                let was_stream = active_stream;
                if active_stream {
                    if let Some(previous_crossfade) = crossfade_before_stream.take() {
                        crossfade_seconds = previous_crossfade;
                    }
                    active_stream = false;
                }
                if !was_stream && (no_gap || crossfade_seconds > 0.0) && play_handle.is_some() {
                    upcoming = current.map(|index| {
                        if index == 0 && repeat == RepeatMode::All {
                            playlist.len().saturating_sub(1)
                        } else {
                            index.saturating_sub(1)
                        }
                    });
                    force_transition = true;
                } else {
                    upcoming = None;
                    force_transition = false;
                    active_audio = None;
                    stop.store(true, Ordering::Relaxed);
                }
                if was_stream || (!no_gap && crossfade_seconds == 0.0) || play_handle.is_none() {
                    current = current.map(|index| {
                        if index == 0 && repeat == RepeatMode::All {
                            playlist.len().saturating_sub(1)
                        } else {
                            index.saturating_sub(1)
                        }
                    });
                    needs_load = current.is_some();
                } else {
                    needs_load = false;
                }
            }
            Ok(Command::Seek(seconds)) if !active_stream && sample_rate > 0 && channels > 0 => {
                if let Some(cast) = cast_session.as_ref() {
                    cast.send(CastCommand::Seek(seconds.max(0.0)));
                } else {
                    let sample = seek_sample_position(seconds, sample_rate, channels, length);
                    if let Some(path) = active_audio.as_ref() {
                        if let Some(track) = stream_tracks.get_mut(path) {
                            if track.started {
                                let target = track.replay_from(sample).unwrap_or(sample);
                                track.playback_position = target;
                                pos.store(target, Ordering::Relaxed);
                                stop.store(true, Ordering::Relaxed);
                                needs_load = true;
                            }
                        }
                    }
                }
            }
            Ok(Command::Volume(value)) => {
                let value = value.clamp(0.0, 2.0);
                *volume.lock().unwrap() = value;
                if let Some(cast) = cast_session.as_ref() {
                    cast.send(CastCommand::SetVolume(super::cast::cast_volume(value)));
                }
            }
            Ok(Command::Normalize(mode)) => {
                normalization_mode = mode;
                normalization_enabled.store(mode.is_enabled(), Ordering::Relaxed);
                for track in stream_tracks.values_mut() {
                    track.normalization_finalized = false;
                }
                if mode.is_enabled() {
                    if let Some(path) = active_audio.as_ref() {
                        if let Some(track) = stream_tracks.get_mut(path) {
                            if let Some(info) = track.info.as_ref() {
                                let chunks = track.decoded_chunks.lock().unwrap().clone();
                                let gain = calculate_normalization_gain(
                                    &chunks,
                                    info.sample_rate,
                                    info.channels,
                                    mode,
                                );
                                track
                                    .normalization_gain
                                    .store(gain.to_bits(), Ordering::Relaxed);
                                track.normalization_finalized =
                                    track.decoder_done.load(Ordering::Relaxed);
                            }
                        }
                    }
                }
            }
            Ok(Command::Equalizer(settings)) => {
                *equalizer.lock().unwrap() = EqualizerSettings {
                    bands: settings.bands.map(|gain| gain.clamp(-12.0, 12.0)),
                    preamp: settings.preamp.clamp(-12.0, 12.0),
                    bypass: settings.bypass,
                };
            }
            Ok(Command::Filter(settings)) => {
                *filters.lock().unwrap() = settings.sanitized();
            }
            Ok(Command::OutputDevice(selection)) => {
                pending_auto_transition = None;
                let changed = {
                    let mut current = output_device.lock().unwrap();
                    if *current == selection {
                        false
                    } else {
                        *current = selection;
                        true
                    }
                };
                if changed && taste.phase == TastePhase::Running {
                    // Restart the current Taste preview on the new device.
                    taste.discard_previews();
                    taste.stalled = 0;
                }
                if changed && (active_audio.is_some() || active_stream) {
                    // Recreate the output stream on the newly selected device.
                    // Local tracks resume at the current sample; live streams
                    // reconnect because they cannot be resumed.
                    let was_paused = paused.load(Ordering::Relaxed);
                    stop_fading_playback(&mut fading_playback);
                    if let Some(handle) = play_handle.take() {
                        stop.store(true, Ordering::Relaxed);
                        let _ = handle.join();
                    }
                    let reload_scheduled = if active_stream {
                        active_stream = false;
                        if let Some(previous_crossfade) = crossfade_before_stream.take() {
                            crossfade_seconds = previous_crossfade;
                        }
                        needs_load = true;
                        true
                    } else if let Some(path) = active_audio.as_ref() {
                        if let Some(track) = stream_tracks.get_mut(path) {
                            let position = pos.load(Ordering::Relaxed);
                            track.playback_position =
                                track.replay_from(position).unwrap_or(position);
                            needs_load = true;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if reload_scheduled {
                        restore_pause_after_reload = was_paused;
                    }
                }
            }
            Ok(Command::CastDevice(selection)) => {
                pending_auto_transition = None;
                let had_cast = cast_session.is_some();
                let switching = selection.is_some() || had_cast;
                if switching {
                    let position_secs = if let Some(session) = cast_session.as_ref() {
                        session.position_secs()
                    } else if sample_rate > 0 && channels > 0 {
                        pos.load(Ordering::Relaxed) as f64
                            / (sample_rate as f64 * channels as f64)
                    } else {
                        0.0
                    };
                    let was_paused = paused.load(Ordering::Relaxed);
                    cast_media_loaded = false;
                    cast_error = None;
                    if let Some(mut old) = cast_session.take() {
                        old.shutdown();
                    }
                    stop_fading_playback(&mut fading_playback);
                    cancel_stop_fade(&mut stop_fade_started, &playback_gain);
                    if let Some(handle) = play_handle.take() {
                        stop.store(true, Ordering::Relaxed);
                        let _ = handle.join();
                    }
                    stop.store(false, Ordering::Relaxed);
                    if active_stream {
                        active_stream = false;
                        if let Some(previous) = crossfade_before_stream.take() {
                            crossfade_seconds = previous;
                        }
                    }
                    if let Some(path) = active_audio.clone() {
                        if let Some(track) = stream_tracks.get_mut(&path) {
                            if sample_rate > 0 && channels > 0 {
                                let samples = (position_secs.max(0.0)
                                    * sample_rate as f64
                                    * channels as f64)
                                    as usize;
                                track.playback_position = samples;
                            }
                        }
                    }
                    active_audio = None;
                    if current.is_some() {
                        needs_load = true;
                        restore_pause_after_reload = was_paused;
                    }
                    if let Some(device) = selection {
                        let session = CastSession::start(device);
                        let volume = *volume.lock().unwrap();
                        session.send(CastCommand::SetVolume(super::cast::cast_volume(volume)));
                        cast_session = Some(session);
                    }
                    force_snapshot = true;
                }
            }
            Ok(Command::SoundfontChanged) => {
                // Drop pre-decoded MIDI tracks so the next tracks are rendered
                // with the newly selected bank.  The track currently playing
                // keeps its buffers to avoid interrupting it.
                stream_tracks.retain(|path, track| {
                    if active_audio.as_ref() == Some(path) || !super::tracker_support::is_midi(path)
                    {
                        true
                    } else {
                        track.decoder_cancelled.store(true, Ordering::Relaxed);
                        false
                    }
                });
            }
            Ok(Command::Crossfade(value)) => {
                pending_auto_transition = None;
                if active_stream {
                    continue;
                }
                crossfade_seconds = value.clamp(0.0, 30.0);
                if !no_gap && crossfade_seconds == 0.0 {
                    if let Some(index) = upcoming.take() {
                        current = Some(index);
                        active_audio = None;
                        force_transition = false;
                        stop.store(true, Ordering::Relaxed);
                        needs_load = true;
                    }
                }
            }
            Ok(Command::NoGap(enabled)) => {
                no_gap = enabled;
            }
            Ok(Command::AutoMix(settings)) => {
                auto_mix = settings.normalized();
                if !auto_mix.enabled {
                    pending_auto_transition = None;
                }
                force_snapshot = true;
            }
            Ok(Command::Shuffle) => {
                shuffle = !shuffle;
                shuffle_history.clear();
                shuffle_back_transition = false;
                if !force_transition {
                    upcoming = None;
                }
            }
            Ok(Command::Repeat) => {
                repeat = match repeat {
                    RepeatMode::Off => RepeatMode::All,
                    RepeatMode::All => RepeatMode::One,
                    RepeatMode::One => RepeatMode::StopAfterTrack,
                    RepeatMode::StopAfterTrack => RepeatMode::Off,
                };
                if !force_transition {
                    upcoming = None;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => running = false,
            _ => {}
        }

        // A queue switch is deferred until after the command that requested
        // it, so the current output stream is always stopped before another
        // playlist can start.  Only one queue can own playback.
        if let Some((target_id, target_index, discard_current)) = pending_switch.take() {
            pending_auto_transition = None;
            stop_fading_playback(&mut fading_playback);
            cancel_stop_fade(&mut stop_fade_started, &playback_gain);
            pending_play = None;
            upcoming = None;
            force_transition = false;
            if active_stream {
                active_stream = false;
                crossfade_seconds = crossfade_before_stream.take().unwrap_or(crossfade_seconds);
            }
            stop.store(true, Ordering::Relaxed);
            if let Some(handle) = play_handle.take() {
                let _ = handle.join();
            }
            stop.store(false, Ordering::Relaxed);
            active_audio = None;
            length = 0;
            duration = 0.0;
            codec_metadata = None;
            playback_error = None;
            for track in stream_tracks.values() {
                track.decoder_cancelled.store(true, Ordering::Relaxed);
            }
            stream_tracks.clear();

            if target_id != context_id {
                if !discard_current {
                    let parked = retake_playlist(
                        context_id,
                        &mut context_name,
                        &mut playlist,
                        &mut playlist_snapshot,
                        &mut playlist_dirty,
                    );
                    idle_queues.push(parked);
                }
                if let Some(target) = take_idle_queue(&mut idle_queues, target_id) {
                    context_id = target.id;
                    context_name = target.name;
                    playlist = target.playlist;
                    playlist_snapshot = target.snapshot;
                    playlist_dirty = target.dirty;
                } else {
                    context_id = target_id;
                    context_name = None;
                    playlist = Vec::new();
                    playlist_snapshot = Arc::new(Vec::new());
                    playlist_dirty = false;
                }
                playlist_revision = playlist_revision.wrapping_add(1);
                shuffle_plan_revision = u64::MAX;
                shuffle_history.clear();
                shuffle_back_transition = false;
            }

            current = target_index.filter(|index| *index < playlist.len());
            view_queue_id = context_id;
            needs_load = current.is_some();
            force_snapshot = true;
        }

        if stop_fade_started.is_none()
            && (stop.load(Ordering::Relaxed)
                || (playback_completion.load(Ordering::Relaxed) && !needs_load)
                || (active_stream && play_handle.is_some() && playback_error.is_some()))
            && play_handle.is_some()
        {
            if let Some(handle) = play_handle.take() {
                let _ = handle.join();
            }
            if !stop.load(Ordering::Relaxed)
                && ((playback_completion.load(Ordering::Relaxed) && !needs_load)
                    || playback_error.is_some())
            {
                if let Some(path) = active_audio.as_ref() {
                    if shuffle && repeat != RepeatMode::One && repeat != RepeatMode::StopAfterTrack
                    {
                        shuffle_history.push(path.clone());
                    }
                }
                active_audio = None;
                current = match repeat {
                    RepeatMode::One => current,
                    RepeatMode::StopAfterTrack => None,
                    RepeatMode::Off | RepeatMode::All => upcoming.or_else(|| {
                        mode_next_index(
                            current,
                            playlist.len(),
                            shuffle.then_some(&shuffle_plan),
                            repeat,
                        )
                    }),
                };
                needs_load = current.is_some();
            }
            if stop.load(Ordering::Relaxed) {
                stop.store(false, Ordering::Relaxed);
                if !needs_load {
                    active_audio = None;
                }
                playback_completion.store(false, Ordering::Relaxed);
            }
            if current.is_none() {
                length = 0;
                duration = 0.0;
            }
        }
    }
    stop_fading_playback(&mut fading_playback);
    stop.store(true, Ordering::Relaxed);
    if let Some(handle) = play_handle {
        let _ = handle.join();
    }
}

fn reconcile_upcoming(
    upcoming: &mut Option<usize>,
    current: Option<usize>,
    playlist_len: usize,
    shuffle: bool,
    repeat: RepeatMode,
) {
    if !shuffle {
        *upcoming = current.and_then(|index| {
            if repeat == RepeatMode::One {
                Some(index)
            } else {
                next_index_automatic(Some(index), playlist_len, false, repeat)
            }
        });
    }
}

fn remap_pending_play(playlist: &[PlaylistItem], pending_play: &mut Option<(usize, PathBuf)>) {
    if let Some((index, path)) = pending_play {
        if let Some(position) = playlist.iter().position(|item| item.source == *path) {
            *index = position;
        }
    }
}

/// Appends items to a playlist, skipping any whose source is already present.
/// Moving a track to another playlist must not leave a second copy of the same
/// file under a different display name.  When the existing entry has no
/// display name, a richer name from the moved item is kept.
fn extend_unique_playlist(destination: &mut Vec<PlaylistItem>, items: Vec<PlaylistItem>) -> usize {
    let mut positions = HashMap::<PathBuf, usize>::new();
    for (index, item) in destination.iter().enumerate() {
        positions.entry(item.source.clone()).or_insert(index);
    }
    let mut added = 0;
    for item in items {
        if let Some(&position) = positions.get(&item.source) {
            if destination[position].display_name.is_none() && item.display_name.is_some() {
                destination[position].display_name = item.display_name;
            }
            continue;
        }
        positions.insert(item.source.clone(), destination.len());
        destination.push(item);
        added += 1;
    }
    added
}

fn insert_after_current(
    playlist: &mut Vec<PlaylistItem>,
    current: Option<usize>,
    paths: Vec<PlaylistItem>,
) -> (usize, usize) {
    let insertion = current
        .filter(|index| *index < playlist.len())
        .map_or(playlist.len(), |index| index + 1);
    let count = paths.len();
    playlist.splice(insertion..insertion, paths);
    (insertion, count)
}

/// Moves the items at `indices` (original playlist positions) as a block onto
/// `target`, preserving their relative order. The block lands before the
/// target when it comes from below, and after it when it comes from above,
/// matching the single-item drag behavior. Returns the old-to-new index map
/// when the playlist actually changed.
fn move_playlist_indices(
    playlist: &mut Vec<PlaylistItem>,
    indices: &[usize],
    target: usize,
    primary: usize,
) -> Option<Vec<usize>> {
    let len = playlist.len();
    if target >= len || primary >= len {
        return None;
    }
    let mut selected: Vec<usize> = indices
        .iter()
        .copied()
        .filter(|index| *index < len)
        .collect();
    selected.sort_unstable();
    selected.dedup();
    if selected.is_empty() || selected.contains(&target) {
        return None;
    }
    let before_target = selected.iter().filter(|index| **index < target).count();
    let target_remaining = target - before_target;
    let insertion = if primary < target {
        target_remaining + 1
    } else {
        target_remaining
    };

    let entries: Vec<(usize, PlaylistItem)> = playlist.drain(..).enumerate().collect();
    let mut moving = Vec::with_capacity(selected.len());
    let mut remaining = Vec::with_capacity(len - selected.len());
    for (old_index, item) in entries {
        if selected.binary_search(&old_index).is_ok() {
            moving.push((old_index, item));
        } else {
            remaining.push((old_index, item));
        }
    }
    let insertion = insertion.min(remaining.len());
    remaining.splice(insertion..insertion, moving);

    let mut map = vec![0; len];
    for (new_index, (old_index, _)) in remaining.iter().enumerate() {
        map[*old_index] = new_index;
    }
    *playlist = remaining.into_iter().map(|(_, item)| item).collect();
    Some(map)
}

const PLAYLIST_DRAG_SCROLL_EDGE: f32 = 48.0;
const PLAYLIST_DRAG_SCROLL_MAX_SPEED: f32 = 900.0;

/// Vertical auto-scroll speed (pixels this frame) while dragging near the
/// top or bottom edge of the playlist viewport. Negative scrolls upward.
fn playlist_drag_autoscroll_delta(pointer_y: f32, view_top: f32, view_bottom: f32, dt: f32) -> f32 {
    let height = view_bottom - view_top;
    if height <= 0.0 || dt <= 0.0 {
        return 0.0;
    }
    let zone = PLAYLIST_DRAG_SCROLL_EDGE.min(height * 0.25);
    let above = view_top + zone - pointer_y;
    let below = pointer_y - (view_bottom - zone);
    if above > 0.0 {
        let strength = (above / zone).clamp(0.0, 1.0);
        -PLAYLIST_DRAG_SCROLL_MAX_SPEED * strength * dt
    } else if below > 0.0 {
        let strength = (below / zone).clamp(0.0, 1.0);
        PLAYLIST_DRAG_SCROLL_MAX_SPEED * strength * dt
    } else {
        0.0
    }
}

fn reorder_after_current(
    playlist: &mut Vec<PlaylistItem>,
    current: &mut Option<usize>,
    upcoming: &mut Option<usize>,
    indices: &[usize],
) {
    let Some(current_index) = current.filter(|index| *index < playlist.len()) else {
        return;
    };
    let selected: HashSet<_> = indices
        .iter()
        .copied()
        .filter(|index| *index < playlist.len() && *index != current_index)
        .collect();
    if selected.is_empty() {
        return;
    }
    let mut entries: Vec<_> = playlist.drain(..).enumerate().collect();
    let moving: Vec<_> = entries
        .iter()
        .filter(|(index, _)| selected.contains(index))
        .cloned()
        .collect();
    entries.retain(|(index, _)| !selected.contains(index));
    let current_position = entries
        .iter()
        .position(|(old_index, _)| *old_index == current_index)
        .unwrap_or(0);
    let insertion = current_position + 1;
    entries.splice(insertion..insertion, moving);
    *current = entries
        .iter()
        .position(|(old_index, _)| *old_index == current_index);
    *upcoming = Some(insertion);
    *playlist = entries.into_iter().map(|(_, path)| path).collect();
}

fn remove_playlist_indices(
    playlist: &mut Vec<PlaylistItem>,
    indices: &[usize],
    current: &mut Option<usize>,
    upcoming: &mut Option<usize>,
    active_audio: &mut Option<PathBuf>,
    stop: &mut Arc<AtomicBool>,
    needs_load: &mut bool,
) {
    let removed: HashSet<_> = indices
        .iter()
        .copied()
        .filter(|index| *index < playlist.len())
        .collect();
    if removed.is_empty() {
        return;
    }
    let current_removed = current.is_some_and(|index| removed.contains(&index));
    let current_before = current.unwrap_or(0);
    let upcoming_before = *upcoming;
    let removed_before_current = removed
        .iter()
        .filter(|index| **index < current_before)
        .count();
    *playlist = playlist
        .drain(..)
        .enumerate()
        .filter_map(|(index, path)| (!removed.contains(&index)).then_some(path))
        .collect();
    *current = if current_removed {
        (!playlist.is_empty()).then_some(current_before.min(playlist.len() - 1))
    } else {
        current.map(|index| index - removed_before_current)
    };
    *upcoming = upcoming_before.and_then(|index| {
        if removed.contains(&index) {
            None
        } else {
            Some(
                index
                    - removed
                        .iter()
                        .filter(|removed_index| **removed_index < index)
                        .count(),
            )
        }
    });
    if current_removed {
        *active_audio = None;
        stop.store(true, Ordering::Relaxed);
        *needs_load = current.is_some();
    }
}

fn next_index(
    current: Option<usize>,
    length: usize,
    shuffle: bool,
    repeat: RepeatMode,
) -> Option<usize> {
    let index = current?;
    if length == 0 {
        return None;
    }
    if shuffle {
        if length == 1 {
            return (repeat != RepeatMode::Off).then_some(index);
        }
        return Some(super::get_random_index(index, length));
    }
    if index + 1 < length {
        Some(index + 1)
    } else if repeat == RepeatMode::All {
        Some(0)
    } else {
        None
    }
}

/// Next track used for previews and preparation.  `One` keeps the current
/// track; `StopAfterTrack` prepares the following track but the worker stops
/// playback when the current one ends.
fn next_index_automatic(
    current: Option<usize>,
    length: usize,
    shuffle: bool,
    repeat: RepeatMode,
) -> Option<usize> {
    match repeat {
        RepeatMode::One => current,
        RepeatMode::Off | RepeatMode::All | RepeatMode::StopAfterTrack => {
            next_index(current, length, shuffle, repeat)
        }
    }
}

#[derive(Default)]
struct ShufflePlan {
    order: Vec<usize>,
}

impl ShufflePlan {
    fn clear(&mut self) {
        self.order.clear();
    }

    fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Builds a new permutation with the current track first, so the order is
    /// fixed until the playlist changes again.
    fn rebuild(&mut self, length: usize, current: Option<usize>) {
        self.order = (0..length).collect();
        if self.order.is_empty() {
            return;
        }
        self.order.shuffle(&mut thread_rng());
        if let Some(current) = current.filter(|&index| index < length) {
            if let Some(position) = self.order.iter().position(|&index| index == current) {
                self.order.swap(0, position);
            }
        }
    }

    fn advance(&self, current: Option<usize>, wrap: bool) -> Option<usize> {
        let index = current?;
        let position = self.order.iter().position(|&item| item == index)?;
        if position + 1 < self.order.len() {
            Some(self.order[position + 1])
        } else if wrap {
            self.order.first().copied()
        } else {
            None
        }
    }

    fn next(&self, current: Option<usize>, repeat: RepeatMode) -> Option<usize> {
        if self.order.is_empty() {
            return None;
        }
        match repeat {
            RepeatMode::One => current,
            RepeatMode::Off | RepeatMode::StopAfterTrack => self.advance(current, false),
            RepeatMode::All => self.advance(current, true),
        }
    }

    /// Manual Next ignores `One`/`StopAfterTrack`; it still advances through
    /// the shuffled order and only wraps in `All` mode.
    fn manual_next(&self, current: Option<usize>, repeat: RepeatMode) -> Option<usize> {
        self.advance(current, repeat == RepeatMode::All)
    }
}

fn mode_next_index(
    current: Option<usize>,
    length: usize,
    shuffle_plan: Option<&ShufflePlan>,
    repeat: RepeatMode,
) -> Option<usize> {
    match shuffle_plan {
        Some(plan) => plan.next(current, repeat),
        None => next_index_automatic(current, length, false, repeat),
    }
}

fn mode_manual_next_index(
    current: Option<usize>,
    length: usize,
    shuffle_plan: Option<&ShufflePlan>,
    repeat: RepeatMode,
) -> Option<usize> {
    match shuffle_plan {
        Some(plan) => plan.manual_next(current, repeat),
        None => next_index(current, length, false, repeat),
    }
}

fn format_time(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

/// Converts a seek target in seconds to a sample offset.  When the duration is
/// not known yet (`length == 0`), the target is kept as-is instead of being
/// clamped to zero; `StreamTrack::replay_from` will clamp it once decoding is
/// complete.
fn seek_sample_position(seconds: f64, sample_rate: u32, channels: u16, length: usize) -> usize {
    let sample = (seconds.max(0.0) * sample_rate as f64 * channels as f64) as usize;
    if length > 0 {
        sample.min(length)
    } else {
        sample
    }
}

fn text_matches(text: &str, query: &str, case_sensitive: bool) -> bool {
    if case_sensitive {
        text.contains(query)
    } else {
        text.to_lowercase().contains(query)
    }
}

fn playlist_item_matches(
    item: &PlaylistItem,
    query: &str,
    paths_only: bool,
    case_sensitive: bool,
) -> bool {
    if paths_only {
        return text_matches(
            &super::source::display_directory(&item.source),
            query,
            case_sensitive,
        );
    }
    text_matches(&item.name(), query, case_sensitive)
        || text_matches(
            &super::source::display_location(&item.source),
            query,
            case_sensitive,
        )
}

fn normalize_query(query: &str, case_sensitive: bool) -> String {
    if case_sensitive {
        query.to_owned()
    } else {
        query.to_lowercase()
    }
}

fn build_search_results(
    playlist: &[PlaylistItem],
    current: Option<usize>,
    main: &str,
    refine: &str,
    paths_only: bool,
    case_sensitive: bool,
) -> Vec<usize> {
    let main = normalize_query(main, case_sensitive);
    let refine = normalize_query(refine, case_sensitive);
    if main.is_empty() && refine.is_empty() {
        return (0..playlist.len()).collect();
    }
    let mut results = Vec::new();
    for (index, item) in playlist.iter().enumerate() {
        let in_main = main.is_empty()
            || current == Some(index)
            || playlist_item_matches(item, &main, paths_only, case_sensitive);
        if !in_main {
            continue;
        }
        if !refine.is_empty() && !playlist_item_matches(item, &refine, paths_only, case_sensitive) {
            continue;
        }
        results.push(index);
    }
    results
}

/// Truncates `text` from the left so that it fits in `max_width`, keeping the
/// rightmost characters.  The removed prefix is replaced by an ellipsis.
fn truncate_left_to_width(ui: &egui::Ui, text: &str, max_width: f32) -> String {
    let font_id = egui::TextStyle::Body.resolve(ui.style());
    truncate_text_left(text, max_width, |candidate| {
        ui.fonts(|fonts| {
            fonts
                .layout_no_wrap(candidate.to_owned(), font_id.clone(), egui::Color32::WHITE)
                .size()
                .x
        })
    })
}

fn truncate_text_left(text: &str, max_width: f32, measure: impl Fn(&str) -> f32) -> String {
    if text.is_empty() || max_width <= 0.0 {
        return String::new();
    }
    if measure(text) <= max_width {
        return text.to_owned();
    }
    let ellipsis = '…';
    if measure(&ellipsis.to_string()) > max_width {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    // Find the smallest number of leading characters to drop while the
    // remaining text (plus the ellipsis) still fits.
    let (mut low, mut high) = (0, chars.len());
    while low < high {
        let mid = (low + high) / 2;
        let candidate = format!("{ellipsis}{}", chars[mid..].iter().collect::<String>());
        if measure(&candidate) <= max_width {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    format!("{ellipsis}{}", chars[low..].iter().collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::{
        build_search_results, countries_for_continent, decode_trio_status, extend_unique_playlist,
        initial_autoplay_requested, insert_after_current, install_fonts, move_playlist_indices,
        next_index, next_index_automatic, playlist_drag_autoscroll_delta, reconcile_upcoming,
        remap_index_after_move_to_front, remote_parent_location, remove_playlist_indices,
        reorder_after_current, save_playlist, seek_sample_position, truncate_text_left,
        upcoming_buffer_samples, youtube_album_track_playlist_item, youtube_search_playlist_item,
        youtube_track_label, AutoMixAnalysis, QueueInfo, RepeatMode, ShufflePlan, StreamMetadata,
        StreamTrack, YoutubeSearchMode, BOLD_FONT_FAMILY,
    };
    use crate::Args;
    use crate::{parse_m3u, parse_xspf, PlaylistItem};
    use eframe::egui;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Arc;

    fn paths(count: usize) -> Vec<PlaylistItem> {
        (0..count)
            .map(|index| PlaylistItem::new(PathBuf::from(format!("{index}.wav")), None))
            .collect()
    }

    #[test]
    fn transition_buffers_keep_five_seconds_or_crossfade_duration() {
        assert_eq!(upcoming_buffer_samples(true, 0.0), 5.0);
        assert_eq!(upcoming_buffer_samples(false, 3.0), 5.0);
        assert_eq!(upcoming_buffer_samples(false, 8.0), 8.0);
    }

    #[test]
    fn youtube_search_helpers_build_playlist_entries() {
        assert_eq!(YoutubeSearchMode::All.kind(), None);
        assert_eq!(
            YoutubeSearchMode::Tracks.kind(),
            Some(ytdl::SearchKind::Song)
        );
        assert_eq!(
            YoutubeSearchMode::Albums.kind(),
            Some(ytdl::SearchKind::Album)
        );
        assert_eq!(
            YoutubeSearchMode::Artists.kind(),
            Some(ytdl::SearchKind::Artist)
        );
        assert_eq!(youtube_track_label("  ", &[], "fallback"), "fallback");
        assert_eq!(
            youtube_track_label("Wonderwall", &["Oasis".to_string()], "id"),
            "Oasis - Wonderwall"
        );

        let item = ytdl::SearchItem {
            kind: ytdl::SearchKind::Song,
            title: "Wonderwall".to_string(),
            video_id: Some("ZrOKjDZOtkA".to_string()),
            browse_id: None,
            artists: vec!["Oasis".to_string()],
            album: Some("(What's the Story) Morning Glory?".to_string()),
            duration_seconds: Some(259),
            year: None,
            thumbnail_url: None,
        };
        let playlist_item = youtube_search_playlist_item(&item).unwrap();
        assert_eq!(
            playlist_item.source,
            PathBuf::from("youtube://www.youtube.com/watch?v=ZrOKjDZOtkA")
        );
        assert_eq!(playlist_item.name(), "Oasis - Wonderwall");

        let track = ytdl::AlbumTrack {
            video_id: "aaaaaaaaaaa".to_string(),
            index: Some(1),
            title: "Speak to Me".to_string(),
            artists: vec!["Pink Floyd".to_string()],
            duration_seconds: Some(90),
            thumbnail_url: None,
        };
        let playlist_item = youtube_album_track_playlist_item(&track);
        assert_eq!(
            playlist_item.source,
            PathBuf::from("youtube://www.youtube.com/watch?v=aaaaaaaaaaa")
        );
        assert_eq!(playlist_item.name(), "Pink Floyd - Speak to Me");
    }

    #[test]
    fn queue_labels_use_custom_names_or_numbers() {
        let named = QueueInfo {
            id: 4,
            name: Some("Jazz".to_string()),
            len: 3,
            current: None,
            playing: false,
        };
        assert_eq!(named.label(), "Jazz");
        assert_eq!(named.tab_label(), "Jazz");

        let unnamed = QueueInfo {
            id: 2,
            name: None,
            len: 0,
            current: None,
            playing: true,
        };
        assert_eq!(unnamed.label(), "Playlist 3");
        assert_eq!(unnamed.tab_label(), "▶ Playlist 3");
    }

    #[test]
    fn moving_to_a_playlist_does_not_duplicate_existing_sources() {
        let mut destination = vec![PlaylistItem::new(
            PathBuf::from("same.wav"),
            Some("Correct name".to_string()),
        )];
        let moved = vec![
            PlaylistItem::new(PathBuf::from("same.wav"), Some("Wrong name".to_string())),
            PlaylistItem::new(PathBuf::from("other.wav"), None),
        ];
        let added = extend_unique_playlist(&mut destination, moved);
        assert_eq!(added, 1);
        assert_eq!(destination.len(), 2);
        assert_eq!(destination[0].name(), "Correct name");
        assert_eq!(destination[1].source, PathBuf::from("other.wav"));
    }

    #[test]
    fn moving_fills_a_missing_display_name_without_duplicating() {
        let mut destination = vec![PlaylistItem::new(PathBuf::from("same.wav"), None)];
        let moved = vec![PlaylistItem::new(
            PathBuf::from("same.wav"),
            Some("M3U title".to_string()),
        )];
        assert_eq!(extend_unique_playlist(&mut destination, moved), 0);
        assert_eq!(destination.len(), 1);
        assert_eq!(destination[0].name(), "M3U title");
    }

    #[test]
    fn moving_a_track_to_the_front_remaps_other_indices() {
        // Moving index 3 to the front pushes 0..3 down by one; later entries
        // keep their index because they shift left and right again.
        assert_eq!(remap_index_after_move_to_front(3, 3), 0);
        assert_eq!(remap_index_after_move_to_front(0, 3), 1);
        assert_eq!(remap_index_after_move_to_front(2, 3), 3);
        assert_eq!(remap_index_after_move_to_front(4, 3), 4);
    }

    #[test]
    fn embedded_bold_font_family_is_available() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let font_id = egui::FontId::new(16.0, egui::FontFamily::Name(BOLD_FONT_FAMILY.into()));
        let galley = ctx
            .fonts(|fonts| fonts.layout_no_wrap("Bold".to_owned(), font_id, egui::Color32::BLACK));
        assert!(galley.size().x > 0.0);
    }

    #[test]
    fn decode_trio_reports_seconds_and_complete_state() {
        let playlist = paths(3);
        let mut tracks = std::collections::HashMap::new();
        let (_tx, info_receiver) = std::sync::mpsc::channel();
        let track = StreamTrack {
            info_receiver,
            info: Some(StreamMetadata {
                sample_rate: 10,
                channels: 1,
                duration_secs: 20.0,
                codec: "test".to_string(),
                bitrate: None,
            }),
            decoded_chunks: Arc::new(std::sync::Mutex::new(vec![Arc::new(vec![0.0; 50])])),
            queued_samples: 50,
            playback_position: 0,
            decoder_done: Arc::new(AtomicBool::new(true)),
            decoder_cancelled: Arc::new(AtomicBool::new(false)),
            decoder_error: Arc::new(std::sync::Mutex::new(None)),
            normalization_gain: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            normalization_finalized: true,
            automix: AutoMixAnalysis::default(),
            started: true,
        };
        tracks.insert(playlist[1].source.clone(), track);

        assert_eq!(
            decode_trio_status(Some(0), Some(1), Some(2), &playlist, &tracks),
            "Previous: 0.0s · Current: complete 5.0s · Next: 0.0s"
        );
    }

    #[test]
    fn stream_track_starts_after_buffer_but_is_not_ready_for_transition_until_decoded() {
        let track = StreamTrack {
            info_receiver: std::sync::mpsc::channel().1,
            info: Some(StreamMetadata {
                sample_rate: 10,
                channels: 1,
                duration_secs: 20.0,
                codec: "test".to_string(),
                bitrate: None,
            }),
            decoded_chunks: Arc::new(std::sync::Mutex::new(vec![Arc::new(vec![0.0; 50])])),
            queued_samples: 50,
            playback_position: 0,
            decoder_done: Arc::new(AtomicBool::new(false)),
            decoder_cancelled: Arc::new(AtomicBool::new(false)),
            decoder_error: Arc::new(std::sync::Mutex::new(None)),
            normalization_gain: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            normalization_finalized: true,
            automix: AutoMixAnalysis::default(),
            started: false,
        };

        assert!(track.ready(50));
        assert!(!track.ready(200));
        assert_eq!(track.replay_from(100), Some(100));

        let mut playing_track = track;
        playing_track.started = true;
        assert!(playing_track.ready(50));

        playing_track.playback_position = 150;
        assert!(!playing_track.ready(100));
        playing_track.decoder_done.store(true, Ordering::Relaxed);
        assert!(playing_track.ready(200));
        assert_eq!(playing_track.replay_from(1000), Some(50));
    }

    #[test]
    fn unknown_duration_waits_for_decoder_instead_of_ending_immediately() {
        let mut track = StreamTrack {
            info_receiver: std::sync::mpsc::channel().1,
            info: Some(StreamMetadata {
                sample_rate: 48000,
                channels: 2,
                duration_secs: 0.0,
                codec: "Opus".to_string(),
                bitrate: None,
            }),
            decoded_chunks: Arc::new(std::sync::Mutex::new(Vec::new())),
            queued_samples: 480_000,
            playback_position: 0,
            decoder_done: Arc::new(AtomicBool::new(false)),
            decoder_cancelled: Arc::new(AtomicBool::new(false)),
            decoder_error: Arc::new(std::sync::Mutex::new(None)),
            normalization_gain: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            normalization_finalized: true,
            automix: AutoMixAnalysis::default(),
            started: false,
        };
        assert!(!track.ready(1));
        track.decoder_done.store(true, Ordering::Relaxed);
        assert!(track.ready(1));
    }

    #[test]
    fn search_results_support_main_and_refined_queries() {
        let items = vec![
            PlaylistItem::new(PathBuf::from("/music/Alpha Song.flac"), None),
            PlaylistItem::new(PathBuf::from("/music/Beta Song.mp3"), None),
            PlaylistItem::new(PathBuf::from("/music/Gamma.flac"), None),
        ];
        assert_eq!(
            build_search_results(&items, None, "", "", false, false),
            vec![0, 1, 2]
        );
        assert_eq!(
            build_search_results(&items, None, "song", "", false, false),
            vec![0, 1]
        );
        assert_eq!(
            build_search_results(&items, None, "song", "beta", false, false),
            vec![1]
        );
        assert_eq!(
            build_search_results(&items, Some(2), "song", "", false, false),
            vec![0, 1, 2]
        );
    }

    #[test]
    fn search_can_target_paths_only_and_be_case_sensitive() {
        let items = vec![
            PlaylistItem::new(PathBuf::from("/Music/Alpha Song.flac"), None),
            PlaylistItem::new(PathBuf::from("/music/Beta Song.mp3"), None),
            PlaylistItem::new(PathBuf::from("/other/Gamma.flac"), None),
        ];
        assert_eq!(
            build_search_results(&items, None, "music", "", true, false),
            vec![0, 1]
        );
        assert_eq!(
            build_search_results(&items, None, "Music", "", true, true),
            vec![0]
        );
        assert_eq!(
            build_search_results(&items, None, "song", "", true, false),
            Vec::<usize>::new()
        );
        assert_eq!(
            build_search_results(&items, None, "Song", "", false, true),
            vec![0, 1]
        );
        assert_eq!(
            build_search_results(&items, None, "song", "", false, true),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn add_after_current_falls_back_to_end_when_nothing_is_playing() {
        let mut playlist = paths(2);
        let additions = vec![PlaylistItem::new(PathBuf::from("new.wav"), None)];
        assert_eq!(insert_after_current(&mut playlist, None, additions), (2, 1));
        assert_eq!(playlist[2].source, PathBuf::from("new.wav"));
    }

    #[test]
    fn add_after_current_inserts_immediately_after_playing_track() {
        let mut playlist = paths(3);
        let additions = vec![PlaylistItem::new(PathBuf::from("new.wav"), None)];
        assert_eq!(
            insert_after_current(&mut playlist, Some(1), additions),
            (2, 1)
        );
        assert_eq!(playlist[2].source, PathBuf::from("new.wav"));
        assert_eq!(playlist[3].source, PathBuf::from("2.wav"));
    }

    #[test]
    fn remote_parent_location_preserves_scheme_and_credentials() {
        assert_eq!(
            remote_parent_location("sftp://alice:secret@example.com/music/album/"),
            Some("sftp://alice:secret@example.com/music/".to_string())
        );
        assert_eq!(
            remote_parent_location("webdav://example.com/share/song.flac"),
            Some("webdav://example.com/share/".to_string())
        );
        assert_eq!(remote_parent_location("sftp://example.com/"), None);
    }

    #[test]
    fn seek_target_is_preserved_while_the_duration_is_unknown() {
        assert_eq!(seek_sample_position(12.0, 1000, 2, 0), 24_000);
        assert_eq!(seek_sample_position(-3.0, 1000, 2, 0), 0);
        assert_eq!(seek_sample_position(12.0, 1000, 2, 10_000), 10_000);
    }

    #[test]
    fn path_truncation_keeps_the_rightmost_characters() {
        let measure = |text: &str| text.chars().count() as f32;
        assert_eq!(
            truncate_text_left("/music/artist/album", 30.0, measure),
            "/music/artist/album"
        );
        assert_eq!(
            truncate_text_left("/music/artist/album", 10.0, measure),
            "…ist/album"
        );
        assert_eq!(truncate_text_left("song.flac", 3.0, measure), "…ac");
    }

    #[test]
    fn m3u_preserves_station_names_and_http_urls() {
        let items = parse_m3u(
            "#EXTM3U\n#EXTINF:-1,Station One\nhttps://radio.example/live.mp3\n#EXTINF:-1,Station Two\nhttp://radio.example/stream",
            None,
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].display_name.as_deref(), Some("Station One"));
        assert_eq!(
            items[0].source,
            PathBuf::from("https://radio.example/live.mp3")
        );
        assert_eq!(items[1].display_name.as_deref(), Some("Station Two"));
        assert!(items.iter().all(PlaylistItem::is_stream));
    }

    #[test]
    fn m3u_accepts_sftp_and_webdav_without_touching_the_network() {
        let items = parse_m3u(
            "#EXTM3U\n#EXTINF:-1,SFTP track\nsftp://alice:secret@example.com:2222/music/song.flac\n#EXTINF:-1,WebDAV track\nwebdavs://example.com/share/song.mp3\n#EXTINF:-1,Missing local file\nmissing-file.flac\n",
            Some(Path::new("/tmp")),
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name(), "SFTP track");
        assert_eq!(items[1].name(), "WebDAV track");
        assert!(items[0].is_remote_file());
        assert!(items[1].is_remote_file());
        assert!(!items[0].is_stream());
        assert!(!items[1].is_stream());
    }

    #[test]
    fn playlists_are_saved_in_extended_m3u_m3u8_and_xspf() {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "tems-player-save-{}-{suffix}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("first.mp3");
        std::fs::write(&first, b"").unwrap();
        let playlist = vec![
            PlaylistItem::new(first.clone(), Some("Rock & Roll <1>".to_string())),
            PlaylistItem::new(
                PathBuf::from("https://radio.example/live.mp3"),
                Some("Radio".to_string()),
            ),
        ];

        let m3u_path = dir.join("saved.m3u");
        save_playlist(&playlist, &m3u_path).unwrap();
        let m3u_text = std::fs::read_to_string(&m3u_path).unwrap();
        assert!(m3u_text.starts_with("#EXTM3U\n"));
        assert!(m3u_text.contains("#EXTINF:-1,Rock & Roll <1>\n"));
        assert!(m3u_text.contains("#EXTINF:-1,Radio\nhttps://radio.example/live.mp3\n"));
        let m3u_items = parse_m3u(&m3u_text, dir.parent());
        assert_eq!(m3u_items.len(), 2);
        assert_eq!(m3u_items[0].display_name.as_deref(), Some("Rock & Roll <1>"));
        assert_eq!(m3u_items[1].display_name.as_deref(), Some("Radio"));

        let m3u8_path = dir.join("saved.m3u8");
        save_playlist(&playlist, &m3u8_path).unwrap();
        let m3u8_text = std::fs::read_to_string(&m3u8_path).unwrap();
        assert!(m3u8_text.contains("#EXTINF:-1,Radio"));
        assert_eq!(parse_m3u(&m3u8_text, Some(&dir)).len(), 2);

        let xspf_path = dir.join("saved.xspf");
        save_playlist(&playlist, &xspf_path).unwrap();
        let xspf_text = std::fs::read_to_string(&xspf_path).unwrap();
        assert!(xspf_text.contains("xmlns=\"http://xspf.org/ns/0/\""));
        assert!(xspf_text.contains("Rock &amp; Roll &lt;1&gt;"));
        let xspf_items = parse_xspf(&xspf_text, Some(&dir));
        assert_eq!(xspf_items.len(), 2);
        assert_eq!(xspf_items[0].source, first);
        assert_eq!(xspf_items[0].display_name.as_deref(), Some("Rock & Roll <1>"));
        assert_eq!(
            xspf_items[1].source,
            PathBuf::from("https://radio.example/live.mp3")
        );
        assert_eq!(xspf_items[1].display_name.as_deref(), Some("Radio"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn continent_filter_groups_countries_by_region() {
        let countries = vec![
            ("BE".to_string(), "Belgium".to_string()),
            ("JP".to_string(), "Japan".to_string()),
            ("BR".to_string(), "Brazil".to_string()),
        ];
        assert_eq!(
            countries_for_continent(&countries, "Europe"),
            vec![("BE".to_string(), "Belgium".to_string())]
        );
        assert_eq!(
            countries_for_continent(&countries, "Asia"),
            vec![("JP".to_string(), "Japan".to_string())]
        );
        assert!(countries_for_continent(&countries, "Unknown").is_empty());
    }

    #[test]
    fn upcoming_track_tracks_playlist_edits_outside_shuffle() {
        let mut upcoming = Some(1);
        reconcile_upcoming(&mut upcoming, Some(2), 5, false, RepeatMode::Off);
        assert_eq!(upcoming, Some(3));

        reconcile_upcoming(&mut upcoming, Some(4), 5, false, RepeatMode::All);
        assert_eq!(upcoming, Some(0));

        reconcile_upcoming(&mut upcoming, Some(4), 5, false, RepeatMode::Off);
        assert_eq!(upcoming, None);

        reconcile_upcoming(&mut upcoming, Some(2), 5, true, RepeatMode::Off);
        assert_eq!(upcoming, None);
    }

    #[test]
    fn shuffled_next_does_not_repeat_current_and_single_track_obeys_repeat() {
        assert_ne!(next_index(Some(2), 5, true, RepeatMode::Off), Some(2));
        assert_eq!(next_index(Some(0), 1, true, RepeatMode::Off), None);
        assert_eq!(next_index(Some(0), 1, true, RepeatMode::All), Some(0));
        assert_eq!(next_index(Some(0), 1, true, RepeatMode::One), Some(0));
    }

    #[test]
    fn initial_autoplay_covers_files_directories_and_playlists() {
        let args = |files: Vec<&str>, directory: Vec<&str>, m3u: Vec<&str>| Args {
            files: files.into_iter().map(str::to_string).collect(),
            directory: directory.into_iter().map(str::to_string).collect(),
            m3u: m3u.into_iter().map(str::to_string).collect(),
            console: false,
        };
        let playlist_path = std::env::temp_dir().join(format!(
            "tems-player-autoplay-{}.m3u",
            std::process::id()
        ));
        std::fs::write(&playlist_path, "#EXTM3U\n").unwrap();
        let playlist = playlist_path.to_string_lossy().into_owned();

        assert!(!initial_autoplay_requested(&args(vec![], vec![], vec![])));
        assert!(initial_autoplay_requested(&args(
            vec!["https://radio.example/live.mp3"],
            vec![],
            vec![]
        )));
        assert!(initial_autoplay_requested(&args(
            vec!["sftp://example.com/music/song.flac"],
            vec![],
            vec![]
        )));
        assert!(initial_autoplay_requested(&args(
            vec![&playlist],
            vec![],
            vec![]
        )));
        assert!(initial_autoplay_requested(&args(
            vec![],
            vec![],
            vec![&playlist]
        )));
        assert!(initial_autoplay_requested(&args(
            vec![],
            vec!["/music"],
            vec![]
        )));
        assert!(initial_autoplay_requested(&args(
            vec!["/music"],
            vec![],
            vec![]
        )));
        assert!(initial_autoplay_requested(&args(
            vec!["sftp://example.com/music"],
            vec![],
            vec![]
        )));
        assert!(initial_autoplay_requested(&args(
            vec![],
            vec!["sftp://example.com/music"],
            vec![]
        )));
        let _ = std::fs::remove_file(playlist_path);
    }

    #[test]
    fn shuffle_plan_uses_a_stable_order() {
        let plan = ShufflePlan {
            order: vec![2, 0, 3, 1],
        };
        assert_eq!(plan.next(Some(2), RepeatMode::Off), Some(0));
        assert_eq!(plan.next(Some(0), RepeatMode::Off), Some(3));
        assert_eq!(plan.next(Some(1), RepeatMode::Off), None);
        assert_eq!(plan.next(Some(1), RepeatMode::All), Some(2));
        assert_eq!(plan.next(Some(0), RepeatMode::One), Some(0));
        assert_eq!(plan.next(Some(0), RepeatMode::StopAfterTrack), Some(3));
        assert_eq!(plan.manual_next(Some(0), RepeatMode::One), Some(3));

        let mut rebuilt = ShufflePlan::default();
        rebuilt.rebuild(4, Some(2));
        assert_eq!(rebuilt.order.len(), 4);
        assert_eq!(rebuilt.order[0], 2);
        let mut sorted = rebuilt.order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, vec![0, 1, 2, 3]);
    }

    #[test]
    fn stop_after_track_prepares_the_next_track() {
        assert_eq!(
            next_index_automatic(Some(1), 5, false, RepeatMode::StopAfterTrack),
            Some(2)
        );
        assert_eq!(
            next_index_automatic(Some(4), 5, false, RepeatMode::StopAfterTrack),
            None
        );
        assert_eq!(
            next_index(Some(1), 5, false, RepeatMode::StopAfterTrack),
            Some(2)
        );

        let mut upcoming = Some(2);
        reconcile_upcoming(&mut upcoming, Some(1), 5, false, RepeatMode::StopAfterTrack);
        assert_eq!(upcoming, Some(2));
    }

    #[test]
    fn moving_current_track_does_not_change_its_identity() {
        let mut playlist = paths(4);
        let mut current = Some(2);
        let mut upcoming = Some(3);
        reorder_after_current(&mut playlist, &mut current, &mut upcoming, &[2]);
        assert_eq!(playlist, paths(4));
        assert_eq!(current, Some(2));
        assert_eq!(upcoming, Some(3));
    }

    #[test]
    fn moving_multiple_tracks_preserves_order_and_makes_them_upcoming() {
        let mut playlist = paths(5);
        let mut current = Some(2);
        let mut upcoming = Some(4);
        reorder_after_current(&mut playlist, &mut current, &mut upcoming, &[0, 4]);
        assert_eq!(
            playlist,
            vec![
                paths(5)[1].clone(),
                paths(5)[2].clone(),
                paths(5)[0].clone(),
                paths(5)[4].clone(),
                paths(5)[3].clone()
            ]
        );
        assert_eq!(current, Some(1));
        assert_eq!(upcoming, Some(2));
    }

    #[test]
    fn moving_multiple_tracks_preserves_their_order() {
        let mut playlist = paths(6);
        let map = move_playlist_indices(&mut playlist, &[1, 2], 4, 1).unwrap();
        assert_eq!(
            playlist,
            vec![
                paths(6)[0].clone(),
                paths(6)[3].clone(),
                paths(6)[4].clone(),
                paths(6)[1].clone(),
                paths(6)[2].clone(),
                paths(6)[5].clone()
            ]
        );
        assert_eq!(map, vec![0, 3, 4, 1, 2, 5]);

        let mut playlist = paths(6);
        let map = move_playlist_indices(&mut playlist, &[3, 4], 1, 3).unwrap();
        assert_eq!(
            playlist,
            vec![
                paths(6)[0].clone(),
                paths(6)[3].clone(),
                paths(6)[4].clone(),
                paths(6)[1].clone(),
                paths(6)[2].clone(),
                paths(6)[5].clone()
            ]
        );
        assert_eq!(map, vec![0, 3, 4, 1, 2, 5]);
    }

    #[test]
    fn moving_multiple_tracks_uses_grabbed_row_direction_and_ignores_selected_targets() {
        let mut playlist = paths(6);
        let map = move_playlist_indices(&mut playlist, &[0, 5], 3, 0).unwrap();
        assert_eq!(
            playlist,
            vec![
                paths(6)[1].clone(),
                paths(6)[2].clone(),
                paths(6)[3].clone(),
                paths(6)[0].clone(),
                paths(6)[5].clone(),
                paths(6)[4].clone()
            ]
        );
        assert_eq!(map, vec![3, 0, 1, 2, 5, 4]);

        let mut playlist = paths(4);
        assert!(move_playlist_indices(&mut playlist, &[1, 2], 2, 1).is_none());
        assert_eq!(playlist, paths(4));
        assert!(move_playlist_indices(&mut playlist, &[1], 1, 1).is_none());
        assert_eq!(playlist, paths(4));
    }

    #[test]
    fn dragging_near_playlist_edges_scrolls_up_or_down() {
        assert_eq!(playlist_drag_autoscroll_delta(50.0, 0.0, 100.0, 0.1), 0.0);
        assert!(playlist_drag_autoscroll_delta(2.0, 0.0, 100.0, 0.1) < 0.0);
        assert!(playlist_drag_autoscroll_delta(98.0, 0.0, 100.0, 0.1) > 0.0);
        assert_eq!(playlist_drag_autoscroll_delta(50.0, 0.0, 0.0, 0.1), 0.0);
    }

    #[test]
    fn removing_multiple_tracks_keeps_current_track_without_restarting_it() {
        let mut playlist = paths(5);
        let mut current = Some(3);
        let mut upcoming = Some(4);
        let mut active_audio = None;
        let mut stop = Arc::new(AtomicBool::new(false));
        let mut needs_load = false;
        remove_playlist_indices(
            &mut playlist,
            &[0, 2],
            &mut current,
            &mut upcoming,
            &mut active_audio,
            &mut stop,
            &mut needs_load,
        );
        assert_eq!(
            playlist,
            vec![
                paths(5)[1].clone(),
                paths(5)[3].clone(),
                paths(5)[4].clone()
            ]
        );
        assert_eq!(current, Some(1));
        assert_eq!(upcoming, Some(2));
        assert!(!stop.load(Ordering::Relaxed));
        assert!(!needs_load);
    }
}
