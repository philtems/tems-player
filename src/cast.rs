//! Google Cast (Chromecast / Android TV) audio output.
//!
//! Devices are discovered over mDNS (`_googlecast._tcp.local.`) and driven
//! with the CASTV2 protocol over TLS.  The player encodes its decoded PCM audio
//! to a seekable Ogg Opus stream (48 kHz stereo, 192 kbit/s) served by a small
//! HTTP server bound on the local network.  This keeps casting independent
//! from the source format: every codec the player can decode (including
//! remote, YouTube and tracker modules) can be cast.

use anyhow::{anyhow, bail, Context, Result};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use ogg::{PacketWriteEndInfo, PacketWriter};
use rustls::{ClientConfig, ClientConnection, ServerName, StreamOwned};
use rusty_opus::{Application, OpusEncoder};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

pub const CAST_SERVICE_TYPE: &str = "_googlecast._tcp.local.";
const DEFAULT_MEDIA_RECEIVER: &str = "CC1AD845";
const SENDER_ID: &str = "sender-0";
const RECEIVER_ID: &str = "receiver-0";

const CONNECTION_NAMESPACE: &str = "urn:x-cast:com.google.cast.tp.connection";
const HEARTBEAT_NAMESPACE: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
const RECEIVER_NAMESPACE: &str = "urn:x-cast:com.google.cast.receiver";
const MEDIA_NAMESPACE: &str = "urn:x-cast:com.google.cast.media";

/// One Cast receiver found on the local network.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CastDeviceInfo {
    pub id: String,
    pub name: String,
    pub model: String,
    pub host: String,
    pub port: u16,
}

impl CastDeviceInfo {
    pub fn label(&self) -> String {
        let name = self.name.trim();
        let model = self.model.trim();
        if name.is_empty() {
            if model.is_empty() {
                format!("Cast device ({})", self.host)
            } else {
                model.to_string()
            }
        } else if model.is_empty() || name.eq_ignore_ascii_case(model) {
            name.to_string()
        } else {
            format!("{name} ({model})")
        }
    }
}

fn device_from_service(info: &ServiceInfo) -> Option<CastDeviceInfo> {
    let properties = info.get_properties();
    let name = properties
        .get("fn")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            info.get_fullname()
                .split('.')
                .next()
                .unwrap_or("Cast device")
                .to_string()
        });
    let model = properties
        .get("md")
        .map(|value| value.trim().to_string())
        .unwrap_or_default();
    let host = info
        .get_addresses()
        .iter()
        .min()
        .map(|address| address.to_string())?;
    let port = if info.get_port() == 0 {
        8009
    } else {
        info.get_port()
    };
    let id = properties
        .get("id")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("{host}:{port}"));
    Some(CastDeviceInfo {
        id,
        name,
        model,
        host,
        port,
    })
}

/// Browses `_googlecast._tcp.local.` for at most `timeout` and returns the
/// resolved devices sorted by name.
pub fn discover_cast_devices(timeout: Duration) -> Vec<CastDeviceInfo> {
    let Ok(daemon) = ServiceDaemon::new() else {
        return Vec::new();
    };
    let Ok(receiver) = daemon.browse(CAST_SERVICE_TYPE) else {
        let _ = daemon.shutdown();
        return Vec::new();
    };
    let deadline = Instant::now() + timeout;
    let mut devices = HashMap::<String, CastDeviceInfo>::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match receiver.recv_timeout(remaining.min(Duration::from_millis(200))) {
            Ok(ServiceEvent::ServiceResolved(info)) => {
                if let Some(device) = device_from_service(&info) {
                    devices.insert(device.id.clone(), device);
                }
            }
            Ok(_) => {}
            Err(_) => {
                if receiver.is_disconnected() {
                    break;
                }
            }
        }
    }
    let _ = daemon.stop_browse(CAST_SERVICE_TYPE);
    let _ = daemon.shutdown();
    let mut devices: Vec<_> = devices.into_values().collect();
    devices.sort_by(|left, right| {
        left.label()
            .to_lowercase()
            .cmp(&right.label().to_lowercase())
            .then(left.host.cmp(&right.host))
    });
    devices
}

/// Maps the player's 0..2 volume slider to the Cast receiver's 0..1 scale.
/// The slider's normal position (1.0) is full Cast volume; values above 1.0
/// are software boost on local output only and are clamped.
pub fn cast_volume(player_volume: f32) -> f32 {
    player_volume.clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastPlayerState {
    Idle,
    Playing,
    Paused,
    Buffering,
}

impl CastPlayerState {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "PLAYING" => Some(Self::Playing),
            "PAUSED" => Some(Self::Paused),
            "BUFFERING" => Some(Self::Buffering),
            "IDLE" => Some(Self::Idle),
            _ => None,
        }
    }
}

/// Playback state shared between the Cast worker thread and the playback
/// worker.  The position is extrapolated from the last status anchor while
/// the receiver is playing.
#[derive(Clone, Debug)]
pub struct CastPlaybackState {
    pub connected: bool,
    pub state: CastPlayerState,
    pub anchor_time: f64,
    pub duration: Option<f64>,
    pub media_session_id: Option<i64>,
    pub transport_id: Option<String>,
    pub session_id: Option<String>,
    anchor_at: Instant,
}

impl Default for CastPlaybackState {
    fn default() -> Self {
        Self {
            connected: false,
            state: CastPlayerState::Idle,
            anchor_time: 0.0,
            duration: None,
            media_session_id: None,
            transport_id: None,
            session_id: None,
            anchor_at: Instant::now(),
        }
    }
}

impl CastPlaybackState {
    pub fn position_secs(&self) -> f64 {
        let raw = match self.state {
            CastPlayerState::Playing => {
                self.anchor_time + self.anchor_at.elapsed().as_secs_f64()
            }
            _ => self.anchor_time,
        };
        let raw = raw.max(0.0);
        match self.duration {
            Some(duration) if duration > 0.0 => raw.min(duration),
            _ => raw,
        }
    }
}

impl fmt::Display for CastPlayerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Idle => "idle",
            Self::Playing => "playing",
            Self::Paused => "paused",
            Self::Buffering => "buffering",
        })
    }
}

#[derive(Clone, Debug)]
pub enum CastEvent {
    Connected,
    Loaded,
    Finished,
    Error(String),
}

pub enum CastCommand {
    LoadPcm {
        chunks: Arc<Mutex<Vec<Arc<Vec<f32>>>>>,
        sample_rate: u32,
        channels: u16,
        title: String,
        start_time: f64,
        paused: bool,
        duration: Option<f64>,
    },
    LoadStream {
        url: String,
        title: String,
        paused: bool,
    },
    Pause,
    Play,
    StopMedia,
    Seek(f64),
    SetVolume(f32),
    Shutdown,
}

/// Handle to a running Cast connection worker.
pub struct CastSession {
    device: CastDeviceInfo,
    tx: Sender<CastCommand>,
    join: Option<thread::JoinHandle<()>>,
    status: Arc<Mutex<CastPlaybackState>>,
    events: Receiver<CastEvent>,
}

impl CastSession {
    pub fn start(device: CastDeviceInfo) -> Self {
        let (tx, rx) = mpsc::channel();
        let (events_tx, events) = mpsc::channel();
        let status = Arc::new(Mutex::new(CastPlaybackState::default()));
        let worker_device = device.clone();
        let worker_status = status.clone();
        let join = thread::Builder::new()
            .name("cast-session".to_string())
            .spawn(move || cast_worker(worker_device, rx, events_tx, worker_status))
            .ok();
        Self {
            device,
            tx,
            join,
            status,
            events,
        }
    }

    pub fn device(&self) -> &CastDeviceInfo {
        &self.device
    }

    pub fn send(&self, command: CastCommand) {
        let _ = self.tx.send(command);
    }

    pub fn try_recv_event(&self) -> Option<CastEvent> {
        self.events.try_recv().ok()
    }

    pub fn position_secs(&self) -> f64 {
        self.status.lock().unwrap().position_secs()
    }

    pub fn shutdown(&mut self) {
        let _ = self.tx.send(CastCommand::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for CastSession {
    fn drop(&mut self) {
        let _ = self.tx.send(CastCommand::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

// ---------------------------------------------------------------------------
// CASTV2 protocol (minimal protobuf framing and channel messages)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct CastFrame {
    namespace: String,
    payload: String,
}

fn encode_varint(mut value: u64, output: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        output.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn write_length_field(field: u32, bytes: &[u8], output: &mut Vec<u8>) {
    output.push(((field << 3) | 2) as u8);
    encode_varint(bytes.len() as u64, output);
    output.extend_from_slice(bytes);
}

fn encode_cast_message(source: &str, destination: &str, namespace: &str, payload: &str) -> Vec<u8> {
    let mut message = Vec::new();
    // protocol_version = CASTV2_1_0 (0)
    message.push((1 << 3) as u8);
    encode_varint(0, &mut message);
    write_length_field(2, source.as_bytes(), &mut message);
    write_length_field(3, destination.as_bytes(), &mut message);
    write_length_field(4, namespace.as_bytes(), &mut message);
    // payload_type = STRING (0)
    message.push((5 << 3) as u8);
    encode_varint(0, &mut message);
    write_length_field(6, payload.as_bytes(), &mut message);
    let mut frame = Vec::with_capacity(4 + message.len());
    frame.extend_from_slice(&(message.len() as u32).to_be_bytes());
    frame.extend_from_slice(&message);
    frame
}

fn read_varint(bytes: &[u8], cursor: &mut usize) -> Result<u64> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let Some(&byte) = bytes.get(*cursor) else {
            bail!("Truncated protobuf varint");
        };
        *cursor += 1;
        value |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift >= 64 {
            bail!("Invalid protobuf varint");
        }
    }
}

fn decode_cast_message(bytes: &[u8]) -> Result<CastFrame> {
    let mut cursor = 0usize;
    let mut namespace = String::new();
    let mut payload = String::new();
    while cursor < bytes.len() {
        let tag = read_varint(bytes, &mut cursor)?;
        let field = (tag >> 3) as u32;
        let wire = (tag & 7) as u8;
        match wire {
            0 => {
                let _ = read_varint(bytes, &mut cursor)?;
            }
            1 => cursor = cursor.checked_add(8).filter(|end| *end <= bytes.len())
                .context("Truncated protobuf fixed64 field")?,
            2 => {
                let length = read_varint(bytes, &mut cursor)? as usize;
                let end = cursor
                    .checked_add(length)
                    .filter(|end| *end <= bytes.len())
                    .context("Truncated protobuf length-delimited field")?;
                match field {
                    4 => namespace = String::from_utf8_lossy(&bytes[cursor..end]).into_owned(),
                    6 => payload = String::from_utf8_lossy(&bytes[cursor..end]).into_owned(),
                    _ => {}
                }
                cursor = end;
            }
            5 => cursor = cursor.checked_add(4).filter(|end| *end <= bytes.len())
                .context("Truncated protobuf fixed32 field")?,
            _ => bail!("Unsupported protobuf wire type {wire}"),
        }
    }
    Ok(CastFrame { namespace, payload })
}

#[derive(Debug)]
struct NoCertificateVerification;

impl rustls::client::ServerCertVerifier for NoCertificateVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::Certificate,
        _intermediates: &[rustls::Certificate],
        _server_name: &ServerName,
        _scts: &mut dyn Iterator<Item = &[u8]>,
        _ocsp_response: &[u8],
        _now: SystemTime,
    ) -> std::result::Result<rustls::client::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::ServerCertVerified::assertion())
    }
}

struct CastConnection {
    stream: StreamOwned<ClientConnection, TcpStream>,
    incoming: Vec<u8>,
    next_request_id: u64,
}

impl CastConnection {
    fn connect(host: &str, port: u16) -> Result<Self> {
        let addresses: Vec<SocketAddr> = (host, port)
            .to_socket_addrs()
            .with_context(|| format!("Could not resolve Cast device {host}"))?
            .collect();
        let address = addresses
            .first()
            .copied()
            .ok_or_else(|| anyhow!("No address found for Cast device {host}"))?;
        let tcp = TcpStream::connect_timeout(&address, Duration::from_secs(3))?;
        tcp.set_nodelay(true).ok();
        tcp.set_write_timeout(Some(Duration::from_secs(5))).ok();
        tcp.set_read_timeout(Some(Duration::from_secs(3))).ok();
        let mut config = ClientConfig::builder()
            .with_safe_defaults()
            .with_custom_certificate_verifier(Arc::new(NoCertificateVerification))
            .with_no_client_auth();
        config.enable_early_data = false;
        let server_name = ServerName::try_from(host)
            .map_err(|_| anyhow!("Invalid Cast device host name {host}"))?;
        let connection = ClientConnection::new(Arc::new(config), server_name)?;
        let mut stream = StreamOwned::new(connection, tcp);
        while stream.conn.is_handshaking() {
            stream.conn.complete_io(&mut stream.sock)?;
        }
        stream.sock.set_read_timeout(Some(Duration::from_millis(50)))?;
        Ok(Self {
            stream,
            incoming: Vec::new(),
            next_request_id: 1,
        })
    }

    fn next_request_id(&mut self) -> u64 {
        let id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1).max(1);
        id
    }

    fn write_frame(&mut self, frame: &[u8]) -> Result<()> {
        self.stream
            .sock
            .set_write_timeout(Some(Duration::from_secs(5)))?;
        self.stream.write_all(frame)?;
        self.stream.flush()?;
        Ok(())
    }

    fn send_json(&mut self, namespace: &str, destination: &str, payload: &Value) -> Result<()> {
        let frame = encode_cast_message(SENDER_ID, destination, namespace, &payload.to_string());
        self.write_frame(&frame)
    }

    fn send_connection_connect(&mut self, destination: &str) -> Result<()> {
        self.send_json(
            CONNECTION_NAMESPACE,
            destination,
            &json!({ "type": "CONNECT", "userAgent": "TeMS-Player" }),
        )
    }

    fn take_frame(&mut self) -> Result<Option<CastFrame>> {
        if self.incoming.len() < 4 {
            return Ok(None);
        }
        let length = u32::from_be_bytes([
            self.incoming[0],
            self.incoming[1],
            self.incoming[2],
            self.incoming[3],
        ]) as usize;
        if length > 4 * 1024 * 1024 {
            bail!("Cast message too large ({length} bytes)");
        }
        if self.incoming.len() < 4 + length {
            return Ok(None);
        }
        let bytes: Vec<u8> = self.incoming[4..4 + length].to_vec();
        self.incoming.drain(..4 + length);
        Ok(Some(decode_cast_message(&bytes)?))
    }

    fn read_message_timeout(&mut self, timeout: Duration) -> Result<Option<CastFrame>> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(frame) = self.take_frame()? {
                return Ok(Some(frame));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            self.stream
                .sock
                .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))?;
            let mut buffer = [0u8; 8192];
            match self.stream.read(&mut buffer) {
                Ok(0) => bail!("Cast device closed the connection"),
                Ok(count) => self.incoming.extend_from_slice(&buffer[..count]),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}

fn reply_to_heartbeat(conn: &mut CastConnection, frame: &CastFrame) {
    if frame.namespace != HEARTBEAT_NAMESPACE {
        return;
    }
    let Ok(value) = serde_json::from_str::<Value>(&frame.payload) else {
        return;
    };
    if value.get("type").and_then(Value::as_str) == Some("PING") {
        let _ = conn.send_json(
            HEARTBEAT_NAMESPACE,
            RECEIVER_ID,
            &json!({ "type": "PONG" }),
        );
    }
}

fn apply_status_entry(
    status: &mut CastPlaybackState,
    entry: &Value,
    media_session_id: &mut Option<i64>,
) {
    if let Some(id) = entry.get("mediaSessionId").and_then(Value::as_i64) {
        *media_session_id = Some(id);
        status.media_session_id = Some(id);
    }
    if let Some(state) = entry
        .get("playerState")
        .and_then(Value::as_str)
        .and_then(CastPlayerState::parse)
    {
        status.state = state;
    }
    if let Some(current_time) = entry.get("currentTime").and_then(Value::as_f64) {
        status.anchor_time = current_time.max(0.0);
        status.anchor_at = Instant::now();
    }
    if let Some(duration) = entry
        .pointer("/media/duration")
        .and_then(Value::as_f64)
        .filter(|duration| *duration > 0.0)
    {
        status.duration = Some(duration);
    }
}

fn handle_media_value(
    value: &Value,
    status: &Arc<Mutex<CastPlaybackState>>,
    media_session_id: &mut Option<i64>,
    events: &Sender<CastEvent>,
) {
    if value.get("type").and_then(Value::as_str) != Some("MEDIA_STATUS") {
        return;
    }
    let Some(entries) = value.get("status").and_then(Value::as_array) else {
        return;
    };
    let Some(entry) = entries.last() else {
        return;
    };
    let previous_state = {
        let mut status = status.lock().unwrap();
        let previous = status.state;
        apply_status_entry(&mut status, entry, media_session_id);
        previous
    };
    let is_idle = entry.get("playerState").and_then(Value::as_str) == Some("IDLE");
    if is_idle && previous_state != CastPlayerState::Idle {
        match entry.get("idleReason").and_then(Value::as_str) {
            Some("FINISHED") => {
                let _ = events.send(CastEvent::Finished);
            }
            Some("ERROR") => {
                let _ = events.send(CastEvent::Error(
                    "The Cast device could not play this media".to_string(),
                ));
            }
            _ => {}
        }
    }
}

/// Processes an incoming frame, replies to heartbeats and updates the shared
/// playback state.  Returns the parsed JSON payload for media/receiver
/// messages.
fn process_incoming(
    conn: &mut CastConnection,
    frame: CastFrame,
    status: &Arc<Mutex<CastPlaybackState>>,
    media_session_id: &mut Option<i64>,
    events: &Sender<CastEvent>,
) -> Option<Value> {
    if frame.namespace == HEARTBEAT_NAMESPACE {
        reply_to_heartbeat(conn, &frame);
        return None;
    }
    let value: Value = serde_json::from_str(&frame.payload).ok()?;
    if frame.namespace == MEDIA_NAMESPACE {
        handle_media_value(&value, status, media_session_id, events);
    }
    Some(value)
}

fn is_cast_error_response(value: &Value) -> bool {
    matches!(
        value.get("type").and_then(Value::as_str),
        Some("LOAD_FAILED" | "LOAD_CANCELLED" | "INVALID_REQUEST" | "INVALID_PLAYER_STATE" | "ERROR")
    )
}

fn cast_error_message(value: &Value) -> String {
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("ERROR");
    let reason = value
        .get("reason")
        .and_then(Value::as_str)
        .or_else(|| value.get("detailedErrorCode").and_then(Value::as_str));
    match reason {
        Some(reason) if !reason.is_empty() => format!("{kind}: {reason}"),
        _ => kind.to_string(),
    }
}

fn wait_for_response(
    conn: &mut CastConnection,
    namespace: &str,
    request_id: u64,
    timeout: Duration,
    status: &Arc<Mutex<CastPlaybackState>>,
    media_session_id: &mut Option<i64>,
    events: &Sender<CastEvent>,
) -> Result<Value> {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            bail!("Timed out waiting for the Cast device response");
        }
        let Some(frame) = conn.read_message_timeout(remaining.min(Duration::from_millis(100)))? else {
            continue;
        };
        let frame_namespace = frame.namespace.clone();
        let Some(value) = process_incoming(conn, frame, status, media_session_id, events) else {
            continue;
        };
        if value.get("requestId").and_then(Value::as_u64) != Some(request_id) {
            continue;
        }
        if is_cast_error_response(&value) {
            bail!("Cast request failed ({})", cast_error_message(&value));
        }
        if frame_namespace == namespace {
            return Ok(value);
        }
    }
}

fn find_media_receiver_app(value: &Value) -> Option<Value> {
    let applications = value
        .pointer("/status/applications")
        .or_else(|| value.get("applications"))
        .and_then(Value::as_array)?;
    applications
        .iter()
        .find(|app| {
            app.get("appId").and_then(Value::as_str) == Some(DEFAULT_MEDIA_RECEIVER)
        })
        .cloned()
}

fn ensure_media_receiver(
    conn: &mut CastConnection,
    launched: &mut Option<(String, String)>,
    status: &Arc<Mutex<CastPlaybackState>>,
    media_session_id: &mut Option<i64>,
    events: &Sender<CastEvent>,
) -> Result<(String, String)> {
    if let Some(app) = launched.clone() {
        return Ok(app);
    }
    conn.send_connection_connect(RECEIVER_ID)?;
    let request_id = conn.next_request_id();
    conn.send_json(
        RECEIVER_NAMESPACE,
        RECEIVER_ID,
        &json!({ "type": "GET_STATUS", "requestId": request_id }),
    )?;
    let status_value = wait_for_response(
        conn,
        RECEIVER_NAMESPACE,
        request_id,
        Duration::from_secs(5),
        status,
        media_session_id,
        events,
    )?;
    let app = match find_media_receiver_app(&status_value) {
        Some(app) => app,
        None => {
            let request_id = conn.next_request_id();
            conn.send_json(
                RECEIVER_NAMESPACE,
                RECEIVER_ID,
                &json!({
                    "type": "LAUNCH",
                    "requestId": request_id,
                    "appId": DEFAULT_MEDIA_RECEIVER
                }),
            )?;
            let launch_value = wait_for_response(
                conn,
                RECEIVER_NAMESPACE,
                request_id,
                Duration::from_secs(10),
                status,
                media_session_id,
                events,
            )?;
            find_media_receiver_app(&launch_value)
                .ok_or_else(|| anyhow!("Cast device did not launch the media receiver"))?
        }
    };
    let transport_id = app
        .get("transportId")
        .and_then(Value::as_str)
        .or_else(|| app.get("sessionId").and_then(Value::as_str))
        .unwrap_or(DEFAULT_MEDIA_RECEIVER)
        .to_string();
    let session_id = app
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or(&transport_id)
        .to_string();
    conn.send_connection_connect(&transport_id)?;
    {
        let mut status = status.lock().unwrap();
        status.transport_id = Some(transport_id.clone());
        status.session_id = Some(session_id.clone());
    }
    *launched = Some((transport_id, session_id));
    Ok(launched.clone().unwrap())
}

fn split_artist_title(display: &str) -> (Option<&str>, &str) {
    if let Some((artist, title)) = display.split_once(" - ") {
        let artist = artist.trim();
        let title = title.trim();
        if !artist.is_empty() && !title.is_empty() {
            return (Some(artist), title);
        }
    }
    (None, display.trim())
}

#[allow(clippy::too_many_arguments)]
fn load_media(
    conn: &mut CastConnection,
    transport_id: &str,
    session_id: &str,
    url: &str,
    content_type: &str,
    stream_type: &str,
    title: &str,
    duration: Option<f64>,
    start_time: f64,
    paused: bool,
    status: &Arc<Mutex<CastPlaybackState>>,
    media_session_id: &mut Option<i64>,
    events: &Sender<CastEvent>,
) -> Result<()> {
    let (artist, track_title) = split_artist_title(title);
    let mut metadata = json!({
        "metadataType": 0,
        "title": track_title,
    });
    if let Some(artist) = artist {
        metadata["subtitle"] = json!(artist);
    }
    let mut media = json!({
        "contentId": url,
        "streamType": stream_type,
        "contentType": content_type,
        "metadata": metadata,
    });
    if let Some(duration) = duration.filter(|duration| *duration > 0.0) {
        media["duration"] = json!(duration);
    }
    let request_id = conn.next_request_id();
    conn.send_json(
        MEDIA_NAMESPACE,
        transport_id,
        &json!({
            "requestId": request_id,
            "type": "LOAD",
            "sessionId": session_id,
            "media": media,
            "autoplay": !paused,
            "currentTime": start_time.max(0.0),
        }),
    )?;
    let response = wait_for_response(
        conn,
        MEDIA_NAMESPACE,
        request_id,
        Duration::from_secs(15),
        status,
        media_session_id,
        events,
    )?;
    if let Some(entry) = response
        .get("status")
        .and_then(Value::as_array)
        .and_then(|entries| entries.last())
    {
        if let Some(id) = entry.get("mediaSessionId").and_then(Value::as_i64) {
            *media_session_id = Some(id);
        }
    }
    {
        let mut state = status.lock().unwrap();
        if let Some(id) = *media_session_id {
            state.media_session_id = Some(id);
        }
        if paused {
            state.state = CastPlayerState::Paused;
            state.anchor_time = start_time.max(0.0);
            state.anchor_at = Instant::now();
        } else if state.state == CastPlayerState::Idle {
            state.state = CastPlayerState::Buffering;
            state.anchor_time = start_time.max(0.0);
            state.anchor_at = Instant::now();
        }
        if state.anchor_time == 0.0 && start_time > 0.0 {
            state.anchor_time = start_time.max(0.0);
            state.anchor_at = Instant::now();
        }
        if let Some(duration) = duration.filter(|duration| *duration > 0.0) {
            state.duration = Some(duration);
        }
    }
    Ok(())
}

fn handle_cast_command(
    conn: &mut CastConnection,
    device: &CastDeviceInfo,
    command: CastCommand,
    launched: &mut Option<(String, String)>,
    media_session_id: &mut Option<i64>,
    status: &Arc<Mutex<CastPlaybackState>>,
    events: &Sender<CastEvent>,
) -> Result<()> {
    match command {
        CastCommand::LoadPcm {
            chunks,
            sample_rate,
            channels,
            title,
            start_time,
            paused,
            duration,
        } => {
            let (transport_id, session_id) =
                ensure_media_receiver(conn, launched, status, media_session_id, events)?;
            let server = CastMediaServer::global()?;
            let (url, content_type, wav_duration) =
                server.register_pcm(chunks, sample_rate, channels, &device.host)?;
            load_media(
                conn,
                &transport_id,
                &session_id,
                &url,
                &content_type,
                "BUFFERED",
                &title,
                duration.or(Some(wav_duration)),
                start_time,
                paused,
                status,
                media_session_id,
                events,
            )?;
            let _ = events.send(CastEvent::Loaded);
        }
        CastCommand::LoadStream { url, title, paused } => {
            let (transport_id, session_id) =
                ensure_media_receiver(conn, launched, status, media_session_id, events)?;
            let content_type = stream_content_type(&url);
            load_media(
                conn,
                &transport_id,
                &session_id,
                &url,
                content_type,
                "LIVE",
                &title,
                None,
                0.0,
                paused,
                status,
                media_session_id,
                events,
            )?;
            let _ = events.send(CastEvent::Loaded);
        }
        CastCommand::Pause => {
            if let (Some((transport_id, _)), Some(id)) = (launched.clone(), *media_session_id) {
                let request_id = conn.next_request_id();
                conn.send_json(
                    MEDIA_NAMESPACE,
                    &transport_id,
                    &json!({
                        "requestId": request_id,
                        "type": "PAUSE",
                        "mediaSessionId": id,
                    }),
                )?;
                let _ = wait_for_response(
                    conn,
                    MEDIA_NAMESPACE,
                    request_id,
                    Duration::from_secs(5),
                    status,
                    media_session_id,
                    events,
                );
                let mut state = status.lock().unwrap();
                if state.state != CastPlayerState::Idle {
                    state.state = CastPlayerState::Paused;
                    state.anchor_at = Instant::now();
                }
            }
        }
        CastCommand::Play => {
            if let (Some((transport_id, _)), Some(id)) = (launched.clone(), *media_session_id) {
                let request_id = conn.next_request_id();
                conn.send_json(
                    MEDIA_NAMESPACE,
                    &transport_id,
                    &json!({
                        "requestId": request_id,
                        "type": "PLAY",
                        "mediaSessionId": id,
                    }),
                )?;
                let _ = wait_for_response(
                    conn,
                    MEDIA_NAMESPACE,
                    request_id,
                    Duration::from_secs(5),
                    status,
                    media_session_id,
                    events,
                );
                let mut state = status.lock().unwrap();
                if state.state != CastPlayerState::Idle {
                    state.state = CastPlayerState::Playing;
                    state.anchor_at = Instant::now();
                }
            }
        }
        CastCommand::StopMedia => {
            if let (Some((transport_id, _)), Some(id)) = (launched.clone(), *media_session_id) {
                let request_id = conn.next_request_id();
                conn.send_json(
                    MEDIA_NAMESPACE,
                    &transport_id,
                    &json!({
                        "requestId": request_id,
                        "type": "STOP",
                        "mediaSessionId": id,
                    }),
                )?;
                let _ = wait_for_response(
                    conn,
                    MEDIA_NAMESPACE,
                    request_id,
                    Duration::from_secs(5),
                    status,
                    media_session_id,
                    events,
                );
            }
            *media_session_id = None;
            let mut state = status.lock().unwrap();
            state.state = CastPlayerState::Idle;
            state.media_session_id = None;
            state.anchor_time = 0.0;
            state.anchor_at = Instant::now();
        }
        CastCommand::Seek(seconds) => {
            if let (Some((transport_id, _)), Some(id)) = (launched.clone(), *media_session_id) {
                let paused = status.lock().unwrap().state == CastPlayerState::Paused;
                let request_id = conn.next_request_id();
                conn.send_json(
                    MEDIA_NAMESPACE,
                    &transport_id,
                    &json!({
                        "requestId": request_id,
                        "type": "SEEK",
                        "mediaSessionId": id,
                        "currentTime": seconds.max(0.0),
                        "resumeState": if paused { "PLAYBACK_PAUSE" } else { "PLAYBACK_START" },
                    }),
                )?;
                let _ = wait_for_response(
                    conn,
                    MEDIA_NAMESPACE,
                    request_id,
                    Duration::from_secs(5),
                    status,
                    media_session_id,
                    events,
                );
                let mut state = status.lock().unwrap();
                state.anchor_time = seconds.max(0.0);
                state.anchor_at = Instant::now();
            }
        }
        CastCommand::SetVolume(volume) => {
            let request_id = conn.next_request_id();
            conn.send_json(
                RECEIVER_NAMESPACE,
                RECEIVER_ID,
                &json!({
                    "requestId": request_id,
                    "type": "SET_VOLUME",
                    "volume": { "level": volume.clamp(0.0, 1.0), "muted": false },
                }),
            )?;
            let _ = wait_for_response(
                conn,
                RECEIVER_NAMESPACE,
                request_id,
                Duration::from_secs(5),
                status,
                media_session_id,
                events,
            );
        }
        CastCommand::Shutdown => unreachable!(),
    }
    Ok(())
}

fn cast_worker(
    device: CastDeviceInfo,
    rx: Receiver<CastCommand>,
    events: Sender<CastEvent>,
    status: Arc<Mutex<CastPlaybackState>>,
) {
    let result = (|| -> Result<()> {
        let mut conn = CastConnection::connect(&device.host, device.port).with_context(|| {
            format!(
                "Could not connect to Cast device {} ({}:{})",
                device.label(),
                device.host,
                device.port
            )
        })?;
        status.lock().unwrap().connected = true;
        let _ = events.send(CastEvent::Connected);

        let mut launched: Option<(String, String)> = None;
        let mut media_session_id: Option<i64> = None;
        loop {
            if let Some(frame) = conn.read_message_timeout(Duration::from_millis(20))? {
                let _ = process_incoming(
                    &mut conn,
                    frame,
                    &status,
                    &mut media_session_id,
                    &events,
                );
            }
            match rx.try_recv() {
                Ok(CastCommand::Shutdown) => {
                    if let (Some((transport_id, _)), Some(id)) =
                        (launched.clone(), media_session_id)
                    {
                        let request_id = conn.next_request_id();
                        let _ = conn.send_json(
                            MEDIA_NAMESPACE,
                            &transport_id,
                            &json!({
                                "requestId": request_id,
                                "type": "STOP",
                                "mediaSessionId": id,
                            }),
                        );
                        let _ = wait_for_response(
                            &mut conn,
                            MEDIA_NAMESPACE,
                            request_id,
                            Duration::from_secs(2),
                            &status,
                            &mut media_session_id,
                            &events,
                        );
                    }
                    break;
                }
                Ok(command) => {
                    handle_cast_command(
                        &mut conn,
                        &device,
                        command,
                        &mut launched,
                        &mut media_session_id,
                        &status,
                        &events,
                    )?;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        Ok(())
    })();
    status.lock().unwrap().connected = false;
    if let Err(error) = result {
        let _ = events.send(CastEvent::Error(format!("{error:#}")));
    }
}

// ---------------------------------------------------------------------------
// Local HTTP server exposing encoded audio as a seekable Ogg Opus stream
// ---------------------------------------------------------------------------

const CAST_OPUS_SAMPLE_RATE: u32 = 48_000;
const CAST_OPUS_CHANNELS: usize = 2;
const CAST_OPUS_BITRATE_BPS: i32 = 192_000;
// 0 is the fastest encoder setting; with RestrictedLowDelay the encoder stays
// on the CELT path (no SILK/hybrid mode search).
const CAST_OPUS_COMPLEXITY: i32 = 0;
const CAST_OPUS_FRAME_SAMPLES: usize = 960; // 20 ms at 48 kHz
const CAST_OPUS_PRE_SKIP: u16 = 312;
const CAST_OPUS_PAGE_PACKETS: u64 = 50; // ~1 s per Ogg page
const CAST_OPUS_SERIAL: u32 = 0x5445_4d53; // "TEMS"

struct StereoFrameSource<'a> {
    chunks: &'a [Arc<Vec<f32>>],
    source_channels: usize,
    chunk_index: usize,
    frame_index: usize,
}

impl<'a> StereoFrameSource<'a> {
    fn new(chunks: &'a [Arc<Vec<f32>>], source_channels: usize) -> Self {
        Self {
            chunks,
            source_channels: source_channels.max(1),
            chunk_index: 0,
            frame_index: 0,
        }
    }

    fn next_frame(&mut self) -> Option<[f32; 2]> {
        while self.chunk_index < self.chunks.len() {
            let chunk = &self.chunks[self.chunk_index];
            let frames = chunk.len() / self.source_channels;
            if self.frame_index >= frames {
                self.chunk_index += 1;
                self.frame_index = 0;
                continue;
            }
            let base = self.frame_index * self.source_channels;
            let left = chunk[base];
            let right = if self.source_channels == 1 {
                left
            } else {
                chunk[base + 1]
            };
            self.frame_index += 1;
            return Some([left, right]);
        }
        None
    }
}

fn encode_ogg_opus(
    chunks: &[Arc<Vec<f32>>],
    sample_rate: u32,
    channels: u16,
) -> Result<Vec<u8>> {
    let sample_rate = sample_rate.max(1);
    let source_channels = channels.max(1) as usize;
    let total_input_frames: u64 = chunks
        .iter()
        .map(|chunk| (chunk.len() / source_channels) as u64)
        .sum();
    let total_output_frames = (total_input_frames as u128 * CAST_OPUS_SAMPLE_RATE as u128
        / sample_rate as u128) as u64;
    // The decoder discards `CAST_OPUS_PRE_SKIP` samples at the start, so encode
    // enough packets to cover the pre-skip plus the actual output frames.
    let total_packets = ((CAST_OPUS_PRE_SKIP as u64 + total_output_frames
        + CAST_OPUS_FRAME_SAMPLES as u64
        - 1)
        / CAST_OPUS_FRAME_SAMPLES as u64)
        .max(1);

    let mut encoder = OpusEncoder::new(
        CAST_OPUS_SAMPLE_RATE as i32,
        CAST_OPUS_CHANNELS,
        Application::RestrictedLowDelay,
    )
    .map_err(|error| anyhow!("Could not initialize the Opus encoder: {error}"))?;
    encoder.bitrate_bps = CAST_OPUS_BITRATE_BPS;
    encoder.complexity = CAST_OPUS_COMPLEXITY;

    let mut writer = PacketWriter::new(Vec::new());
    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1);
    head.push(CAST_OPUS_CHANNELS as u8);
    head.extend_from_slice(&CAST_OPUS_PRE_SKIP.to_le_bytes());
    head.extend_from_slice(&CAST_OPUS_SAMPLE_RATE.to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes());
    head.push(0);
    writer.write_packet(head, CAST_OPUS_SERIAL, PacketWriteEndInfo::EndPage, 0)?;

    let vendor = b"tems-player";
    let mut tags = Vec::with_capacity(8 + 4 + vendor.len() + 4);
    tags.extend_from_slice(b"OpusTags");
    tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    tags.extend_from_slice(vendor);
    tags.extend_from_slice(&0u32.to_le_bytes());
    writer.write_packet(tags, CAST_OPUS_SERIAL, PacketWriteEndInfo::EndPage, 0)?;

    let mut source = StereoFrameSource::new(chunks, source_channels);
    let mut current_frame = source.next_frame();
    let mut next_frame = source.next_frame();
    let mut base_index = 0u64;
    let mut frame_buf = vec![0.0f32; CAST_OPUS_FRAME_SAMPLES * CAST_OPUS_CHANNELS];
    let mut frame_fill = 0usize;
    let mut output_index = 0u64;
    let mut packet_index = 0u64;
    let mut packet = [0u8; 4096];

    loop {
        if output_index < total_output_frames {
            let numerator = output_index.saturating_mul(sample_rate as u64);
            let src_index = numerator / CAST_OPUS_SAMPLE_RATE as u64;
            let frac = (numerator % CAST_OPUS_SAMPLE_RATE as u64) as f32
                / CAST_OPUS_SAMPLE_RATE as f32;
            while base_index < src_index {
                current_frame = next_frame;
                next_frame = source.next_frame();
                base_index += 1;
            }
            if let Some(current) = current_frame {
                let next = next_frame.unwrap_or(current);
                frame_buf[frame_fill * CAST_OPUS_CHANNELS] =
                    current[0] + (next[0] - current[0]) * frac;
                frame_buf[frame_fill * CAST_OPUS_CHANNELS + 1] =
                    current[1] + (next[1] - current[1]) * frac;
                frame_fill += 1;
            }
            output_index += 1;
        }

        let flushing = output_index >= total_output_frames;
        if !flushing && frame_fill < CAST_OPUS_FRAME_SAMPLES {
            continue;
        }
        if flushing && packet_index >= total_packets {
            break;
        }
        for sample in &mut frame_buf[frame_fill * CAST_OPUS_CHANNELS..] {
            *sample = 0.0;
        }
        let encoded_len = encoder
            .encode(&frame_buf, CAST_OPUS_FRAME_SAMPLES, &mut packet)
            .map_err(|error| anyhow!("Opus encoding failed: {error}"))?;
        let is_last = packet_index + 1 >= total_packets;
        let granule = if is_last {
            CAST_OPUS_PRE_SKIP as u64 + total_output_frames
        } else {
            (packet_index + 1) * CAST_OPUS_FRAME_SAMPLES as u64
        };
        let end = if is_last {
            PacketWriteEndInfo::EndStream
        } else if (packet_index + 1) % CAST_OPUS_PAGE_PACKETS == 0 {
            PacketWriteEndInfo::EndPage
        } else {
            PacketWriteEndInfo::NormalPacket
        };
        writer.write_packet(
            packet[..encoded_len].to_vec(),
            CAST_OPUS_SERIAL,
            end,
            granule,
        )?;
        packet_index += 1;
        frame_fill = 0;
        if is_last {
            break;
        }
    }
    Ok(writer.into_inner())
}

#[derive(Clone)]
struct OggOpusMedia {
    data: Arc<Vec<u8>>,
}

impl OggOpusMedia {
    fn total_len(&self) -> u64 {
        self.data.len() as u64
    }
}

#[derive(Default)]
struct MediaRegistry {
    next_id: u64,
    order: VecDeque<String>,
    entries: HashMap<String, OggOpusMedia>,
}

struct CastMediaServer {
    port: u16,
    registry: Arc<Mutex<MediaRegistry>>,
}

static CAST_MEDIA_SERVER: OnceLock<std::result::Result<Arc<CastMediaServer>, String>> =
    OnceLock::new();

impl CastMediaServer {
    fn global() -> Result<Arc<CastMediaServer>> {
        let entry = CAST_MEDIA_SERVER.get_or_init(|| {
            CastMediaServer::start()
                .map(Arc::new)
                .map_err(|error| format!("{error:#}"))
        });
        match entry {
            Ok(server) => Ok(server.clone()),
            Err(error) => bail!("{error}"),
        }
    }

    fn start() -> Result<Self> {
        let server = Server::http("0.0.0.0:0")
            .map_err(|error| anyhow!("Could not start the Cast media server: {error}"))?;
        let port = server
            .server_addr()
            .to_ip()
            .context("Cast media server did not bind an IP address")?
            .port();
        let server = Arc::new(server);
        let registry = Arc::new(Mutex::new(MediaRegistry::default()));
        for index in 0..4 {
            let server = server.clone();
            let registry = registry.clone();
            thread::Builder::new()
                .name(format!("cast-http-{index}"))
                .spawn(move || loop {
                    match server.recv_timeout(Duration::from_millis(200)) {
                        Ok(Some(request)) => {
                            let _ = handle_media_request(request, &registry);
                        }
                        Ok(None) => {}
                        Err(_) => break,
                    }
                })
                .context("Could not start Cast media server thread")?;
        }
        Ok(Self { port, registry })
    }

    fn register_pcm(
        &self,
        chunks: Arc<Mutex<Vec<Arc<Vec<f32>>>>>,
        sample_rate: u32,
        channels: u16,
        target_host: &str,
    ) -> Result<(String, String, f64)> {
        let sample_rate = sample_rate.max(1);
        let source_channels = channels.max(1);
        let chunks = chunks.lock().unwrap().clone();
        let total_frames = chunks
            .iter()
            .map(|chunk| (chunk.len() / source_channels as usize) as u64)
            .sum::<u64>();
        let data = Arc::new(encode_ogg_opus(&chunks, sample_rate, source_channels)?);
        let media = OggOpusMedia { data };
        let duration = total_frames as f64 / sample_rate as f64;
        let token = {
            let mut registry = self.registry.lock().unwrap();
            registry.next_id = registry.next_id.wrapping_add(1).max(1);
            let token = registry.next_id.to_string();
            registry.entries.insert(token.clone(), media);
            registry.order.push_back(token.clone());
            while registry.order.len() > 32 {
                if let Some(oldest) = registry.order.pop_front() {
                    registry.entries.remove(&oldest);
                }
            }
            token
        };
        let host = local_ip_for(target_host);
        let url = format!("http://{host}:{}/cast/{token}.opus", self.port);
        Ok((url, "audio/ogg".to_string(), duration))
    }
}

struct ByteRangeReader {
    data: Arc<Vec<u8>>,
    pos: u64,
    remaining: u64,
}

impl ByteRangeReader {
    fn new(data: Arc<Vec<u8>>, start: u64, length: u64) -> Self {
        Self {
            data,
            pos: start,
            remaining: length,
        }
    }
}

impl Read for ByteRangeReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 || output.is_empty() {
            return Ok(0);
        }
        let start = self.pos.min(self.data.len() as u64) as usize;
        let available = self.data.len().saturating_sub(start);
        let count = available
            .min(output.len())
            .min(self.remaining as usize);
        if count == 0 {
            return Ok(0);
        }
        output[..count].copy_from_slice(&self.data[start..start + count]);
        self.pos += count as u64;
        self.remaining -= count as u64;
        Ok(count)
    }
}

fn parse_range(
    header: Option<&str>,
    total: u64,
) -> std::result::Result<(u64, u64, bool), ()> {
    let Some(header) = header.map(str::trim).filter(|value| !value.is_empty()) else {
        if total == 0 {
            return Ok((0, 0, false));
        }
        return Ok((0, total - 1, false));
    };
    let value = header.strip_prefix("bytes=").ok_or(())?;
    let first = value.split(',').next().unwrap_or("").trim();
    let (start_text, end_text) = first.split_once('-').ok_or(())?;
    if total == 0 {
        return Err(());
    }
    if start_text.trim().is_empty() {
        let suffix: u64 = end_text.trim().parse().map_err(|_| ())?;
        if suffix == 0 {
            return Err(());
        }
        let start = total.saturating_sub(suffix);
        return Ok((start, total - 1, true));
    }
    let start: u64 = start_text.trim().parse().map_err(|_| ())?;
    if start >= total {
        return Err(());
    }
    let end = if end_text.trim().is_empty() {
        total - 1
    } else {
        end_text.trim().parse::<u64>().map_err(|_| ())?.min(total - 1)
    };
    if end < start {
        return Err(());
    }
    Ok((start, end, true))
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("valid HTTP header")
}

fn cors_headers(content_type: Option<&str>) -> Vec<Header> {
    let mut headers = vec![
        header("Accept-Ranges", "bytes"),
        header("Access-Control-Allow-Origin", "*"),
        header("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS"),
        header("Access-Control-Allow-Headers", "Range"),
        header("Cache-Control", "no-store"),
    ];
    if let Some(content_type) = content_type {
        headers.push(header("Content-Type", content_type));
    }
    headers
}

fn respond_error(request: Request, status: u16, message: &str) {
    let mut response = Response::from_string(message)
        .with_status_code(StatusCode(status))
        .with_header(header("Content-Type", "text/plain; charset=utf-8"));
    for extra in cors_headers(None) {
        response.add_header(extra);
    }
    let _ = request.respond(response);
}

fn handle_media_request(
    request: Request,
    registry: &Arc<Mutex<MediaRegistry>>,
) -> Result<()> {
    let method = request.method().clone();
    if method == Method::Options {
        let mut response = Response::empty(204);
        for extra in cors_headers(None) {
            response.add_header(extra);
        }
        let _ = request.respond(response);
        return Ok(());
    }
    let url = request.url().to_string();
    let path = url.split('?').next().unwrap_or(&url);
    let Some(rest) = path.strip_prefix("/cast/") else {
        respond_error(request, 404, "Not found");
        return Ok(());
    };
    let token = rest.split('.').next().unwrap_or(rest);
    let media = registry.lock().unwrap().entries.get(token).cloned();
    let Some(media) = media else {
        respond_error(request, 404, "Unknown media");
        return Ok(());
    };
    let total = media.total_len();
    let range_header = request
        .headers()
        .iter()
        .find(|entry| entry.field.equiv("Range"))
        .map(|entry| entry.value.as_str().to_string());
    let (start, end, partial) = match parse_range(range_header.as_deref(), total) {
        Ok(range) => range,
        Err(()) => {
            let mut response = Response::empty(416).with_header(header(
                "Content-Range",
                &format!("bytes */{total}"),
            ));
            for extra in cors_headers(None) {
                response.add_header(extra);
            }
            let _ = request.respond(response);
            return Ok(());
        }
    };
    let length = if total == 0 {
        0
    } else if end >= start {
        end - start + 1
    } else {
        0
    };
    if method == Method::Head {
        let mut headers = cors_headers(Some("audio/ogg"));
        if partial {
            headers.push(header(
                "Content-Range",
                &format!("bytes {start}-{end}/{total}"),
            ));
        }
        let response = Response::new(
            StatusCode(if partial { 206 } else { 200 }),
            headers,
            io::empty(),
            Some(length as usize),
            None,
        );
        let _ = request.respond(response);
        return Ok(());
    }
    if method != Method::Get {
        respond_error(request, 405, "Method not allowed");
        return Ok(());
    }
    let mut headers = cors_headers(Some("audio/ogg"));
    if partial {
        headers.push(header(
            "Content-Range",
            &format!("bytes {start}-{end}/{total}"),
        ));
    }
    let reader = ByteRangeReader::new(media.data.clone(), start, length);
    let response = Response::new(
        StatusCode(if partial { 206 } else { 200 }),
        headers,
        reader,
        Some(length as usize),
        None,
    );
    let _ = request.respond(response);
    Ok(())
}

fn local_ip_for(target_host: &str) -> IpAddr {
    let target = target_host
        .parse::<IpAddr>()
        .ok()
        .map(|ip| SocketAddr::new(ip, 8009))
        .or_else(|| {
            (target_host, 8009)
                .to_socket_addrs()
                .ok()
                .and_then(|mut addresses| addresses.next())
        });
    if let Some(target) = target {
        if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
            if socket.connect(target).is_ok() {
                if let Ok(local) = socket.local_addr() {
                    if !local.ip().is_unspecified() {
                        return local.ip();
                    }
                }
            }
        }
    }
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0") {
        if socket.connect("8.8.8.8:80").is_ok() {
            if let Ok(local) = socket.local_addr() {
                if !local.ip().is_unspecified() {
                    return local.ip();
                }
            }
        }
    }
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}

fn stream_content_type(url: &str) -> &'static str {
    let extension = url::Url::parse(url)
        .ok()
        .and_then(|url| {
            Path::new(url.path())
                .extension()
                .and_then(|extension| extension.to_str())
                .map(str::to_ascii_lowercase)
        })
        .unwrap_or_default();
    match extension.as_str() {
        "mp3" | "mp2" | "mp1" => "audio/mpeg",
        "m4a" | "mp4" | "m4b" | "aac" | "adif" | "loas" | "latm" => "audio/mp4",
        "flac" => "audio/flac",
        "wav" | "wave" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "webm" | "mka" | "mkv" => "audio/webm",
        "aif" | "aiff" => "audio/aiff",
        "caf" => "audio/x-caf",
        _ => "audio/mpeg",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cast_messages_round_trip() {
        let encoded = encode_cast_message(
            "sender-0",
            "receiver-0",
            CONNECTION_NAMESPACE,
            r#"{"type":"CONNECT"}"#,
        );
        let length = u32::from_be_bytes([encoded[0], encoded[1], encoded[2], encoded[3]]) as usize;
        assert_eq!(length, encoded.len() - 4);
        let frame = decode_cast_message(&encoded[4..]).unwrap();
        assert_eq!(frame.namespace, CONNECTION_NAMESPACE);
        assert_eq!(frame.payload, r#"{"type":"CONNECT"}"#);
    }

    #[test]
    fn ranges_cover_full_partial_and_suffix_requests() {
        assert_eq!(parse_range(None, 100).unwrap(), (0, 99, false));
        assert_eq!(parse_range(Some("bytes=0-9"), 100).unwrap(), (0, 9, true));
        assert_eq!(parse_range(Some("bytes=10-"), 100).unwrap(), (10, 99, true));
        assert_eq!(parse_range(Some("bytes=-10"), 100).unwrap(), (90, 99, true));
        assert_eq!(parse_range(Some("bytes=90-200"), 100).unwrap(), (90, 99, true));
        assert!(parse_range(Some("bytes=100-"), 100).is_err());
        assert!(parse_range(Some("bytes=9-2"), 100).is_err());
        assert!(parse_range(Some("items=0-1"), 100).is_err());
    }

    #[test]
    fn opus_encoder_resamples_mono_and_writes_ogg_opus() {
        // 0.1 s mono at 24 kHz -> 0.1 s stereo at 48 kHz (4800 output frames).
        let chunk = Arc::new(vec![0.25f32; 2400]);
        let bytes = encode_ogg_opus(&[chunk], 24_000, 1).unwrap();
        assert_eq!(&bytes[..4], b"OggS");
        let head_offset = bytes
            .windows(8)
            .position(|window| window == b"OpusHead")
            .expect("OpusHead");
        assert_eq!(bytes[head_offset + 8], 1);
        assert_eq!(bytes[head_offset + 9], 2);
        assert_eq!(
            u16::from_le_bytes([bytes[head_offset + 10], bytes[head_offset + 11]]),
            CAST_OPUS_PRE_SKIP
        );
        assert_eq!(
            u32::from_le_bytes([
                bytes[head_offset + 12],
                bytes[head_offset + 13],
                bytes[head_offset + 14],
                bytes[head_offset + 15],
            ]),
            CAST_OPUS_SAMPLE_RATE
        );

        // Last Ogg page granule position = pre-skip + 4800 output frames.
        let mut pos = 0usize;
        let mut last_granule = 0u64;
        while pos + 27 <= bytes.len() {
            assert_eq!(&bytes[pos..pos + 4], b"OggS");
            let granule = u64::from_le_bytes(bytes[pos + 6..pos + 14].try_into().unwrap());
            let segments = bytes[pos + 26] as usize;
            let body_len: usize = bytes[pos + 27..pos + 27 + segments]
                .iter()
                .map(|value| *value as usize)
                .sum();
            last_granule = granule;
            pos += 27 + segments + body_len;
        }
        assert_eq!(pos, bytes.len());
        assert_eq!(last_granule, CAST_OPUS_PRE_SKIP as u64 + 4800);
    }

    #[test]
    fn media_server_serves_ogg_opus_and_ranges() {
        let server = CastMediaServer::start().unwrap();
        let chunks = Arc::new(Mutex::new(vec![Arc::new(vec![0.0f32, 0.0, 0.0, 0.0])]));
        let (url, content_type, duration) =
            server.register_pcm(chunks, 48_000, 2, "127.0.0.1").unwrap();
        assert_eq!(content_type, "audio/ogg");
        assert!((duration - 2.0 / 48_000.0).abs() < 1e-9);
        let parsed = url::Url::parse(&url).unwrap();
        assert_eq!(parsed.host_str(), Some("127.0.0.1"));
        assert_eq!(parsed.port(), Some(server.port));
        assert!(parsed.path().ends_with(".opus"));

        let response = http_request(server.port, parsed.path(), None);
        let header_end = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .unwrap()
            + 4;
        let headers = String::from_utf8_lossy(&response[..header_end]);
        assert!(
            headers.starts_with("HTTP/1.1 200"),
            "response: {}",
            &headers[..headers.len().min(200)]
        );
        assert!(headers.to_ascii_lowercase().contains("content-type: audio/ogg"));
        let body = &response[header_end..];
        assert_eq!(&body[..4], b"OggS");
        assert!(body.windows(8).any(|window| window == b"OpusHead"));

        let total = body.len();
        let range = "bytes=10-29";
        let response = http_request(server.port, parsed.path(), Some(range));
        let header_end = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .unwrap()
            + 4;
        let headers = String::from_utf8_lossy(&response[..header_end]);
        assert!(
            headers.starts_with("HTTP/1.1 206"),
            "response: {}",
            &headers[..headers.len().min(200)]
        );
        assert!(headers.contains(&format!("Content-Range: bytes 10-29/{total}")));
        assert_eq!(&response[header_end..], &body[10..30]);
    }

    fn http_request(port: u16, path: &str, range: Option<&str>) -> Vec<u8> {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let range_header = range
            .map(|value| format!("Range: {value}\r\n"))
            .unwrap_or_default();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{range_header}Connection: close\r\n\r\n"
        )
        .unwrap();
        let mut response = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let count = stream.read(&mut buffer).unwrap();
            if count == 0 {
                break;
            }
            response.extend_from_slice(&buffer[..count]);
            if let Some(position) = response.windows(4).position(|window| window == b"\r\n\r\n") {
                let header_end = position + 4;
                let headers = String::from_utf8_lossy(&response[..header_end]);
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("Content-Length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if response.len() >= header_end + content_length {
                    response.truncate(header_end + content_length);
                    break;
                }
            }
        }
        response
    }

    #[test]
    fn volume_mapping_uses_documented_scale() {
        assert_eq!(cast_volume(0.0), 0.0);
        assert_eq!(cast_volume(0.5), 0.5);
        assert_eq!(cast_volume(1.0), 1.0);
        assert_eq!(cast_volume(2.0), 1.0);
        assert_eq!(cast_volume(5.0), 1.0);
    }

    #[test]
    fn device_labels_include_model_when_useful() {
        let device = CastDeviceInfo {
            id: "1".to_string(),
            name: "Salon".to_string(),
            model: "Chromecast".to_string(),
            host: "192.168.1.20".to_string(),
            port: 8009,
        };
        assert_eq!(device.label(), "Salon (Chromecast)");
        let device = CastDeviceInfo {
            model: "Salon".to_string(),
            ..device
        };
        assert_eq!(device.label(), "Salon");
    }
}
