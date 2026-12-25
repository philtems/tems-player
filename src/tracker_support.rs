use anyhow::{Context, Result};
use oxideav_core::{AudioFrame, Decoder, Frame, Packet, TimeBase};
use oxideav_midi::instruments::tone::ToneInstrument;
use oxideav_midi::instruments::{Instrument, Voice};
use oxideav_midi::MidiDecoder;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::{audio_extension, bitrate_for, FileInfo, SourceReader};

const SAMPLE_RATE: u32 = 44_100;
const CHANNELS: u16 = 2;

/// SoundFont selected for MIDI playback.  `override_path` is `None` when the
/// user relies on the automatic search; the loaded instrument is cached so a
/// bank is parsed once and reused for every MIDI file.
static SOUNDFONT: Mutex<SoundfontSelection> = Mutex::new(SoundfontSelection {
    override_path: None,
    loaded_for: None,
    instrument: None,
});

struct SoundfontSelection {
    override_path: Option<PathBuf>,
    /// Which override the cached instrument was loaded for.
    loaded_for: Option<Option<PathBuf>>,
    /// `None` when no bank could be opened and the tone generator is used.
    instrument: Option<Arc<dyn Instrument>>,
}

pub(crate) fn is_midi(path: &Path) -> bool {
    matches!(audio_extension(path).as_deref(), Some("mid" | "midi"))
}

pub(crate) fn is_source(path: &Path) -> bool {
    is_midi(path)
        || matches!(
            audio_extension(path).as_deref(),
            Some("mod" | "s3m" | "xm" | "it")
        )
}

/// Selects (and validates) a SoundFont for all subsequent MIDI decodes.
pub(crate) fn select_soundfont(path: &Path) -> Result<()> {
    let instrument = oxideav_midi::instruments::sf2::Sf2Instrument::open(path)
        .map_err(|error| anyhow::anyhow!("{}: {error}", path.display()))?;
    let mut selection = SOUNDFONT.lock().unwrap();
    selection.override_path = Some(path.to_path_buf());
    selection.loaded_for = Some(selection.override_path.clone());
    selection.instrument = Some(Arc::new(instrument));
    Ok(())
}

/// Returns to the automatic SoundFont search.
pub(crate) fn reset_soundfont() {
    let mut selection = SOUNDFONT.lock().unwrap();
    selection.override_path = None;
    selection.loaded_for = None;
    selection.instrument = None;
}

pub(crate) fn get_info(path: &Path, reader: &SourceReader) -> Result<FileInfo> {
    let bytes = reader.read_all()?;
    let extension = audio_extension(path).unwrap_or_default();
    let (duration_secs, codec) = match extension.as_str() {
        "mid" | "midi" => {
            let smf = oxideav_midi::smf::parse(&bytes)
                .map_err(|error| anyhow::anyhow!("MIDI: {error}"))?;
            (smf.duration_seconds(), "MIDI")
        }
        "mod" => {
            let header = oxideav_mod::header::parse_header(&bytes)
                .map_err(|error| anyhow::anyhow!("MOD: {error}"))?;
            ((header.song_length as f64) * 64.0 * 6.0 / 50.0, "MOD")
        }
        "s3m" => {
            let header = oxideav_s3m::header::parse_header(&bytes)
                .map_err(|error| anyhow::anyhow!("S3M: {error}"))?;
            let orders = header
                .order
                .iter()
                .take_while(|&&order| order != 0xFF)
                .filter(|&&order| order != 0xFE)
                .count() as f64;
            let speed = match header.initial_speed {
                0 | 0xFF => 6,
                speed => speed,
            };
            let tempo = if header.initial_tempo < 33 {
                125
            } else {
                header.initial_tempo
            };
            let ticks_per_second = tempo as f64 * 2.0 / 5.0;
            let duration = orders * 64.0 * speed as f64 / ticks_per_second;
            (duration, "S3M")
        }
        "xm" => {
            let header = oxideav_mod::xm::parse_header(&bytes)
                .map_err(|error| anyhow::anyhow!("XM: {error}"))?;
            let (patterns, _) = oxideav_mod::xm::parse_patterns(&header, &bytes)
                .map_err(|error| anyhow::anyhow!("XM: {error}"))?;
            (
                oxideav_mod::xm::estimate_duration_micros(&header, &patterns) as f64 / 1_000_000.0,
                "XM",
            )
        }
        "it" => {
            let module = oxideav_mod::it::parse_module(&bytes)
                .map_err(|error| anyhow::anyhow!("IT: {error}"))?;
            (
                oxideav_mod::it::estimate_duration_micros(&module.header, &module.patterns) as f64
                    / 1_000_000.0,
                "IT",
            )
        }
        _ => anyhow::bail!("Unsupported tracker source"),
    };
    let file_size = reader.len().unwrap_or(bytes.len() as u64);
    Ok(FileInfo {
        path: path.to_path_buf(),
        sample_rate: SAMPLE_RATE,
        channels: CHANNELS,
        duration_secs,
        codec: codec.to_string(),
        file_size,
        bitrate: bitrate_for(file_size, duration_secs),
    })
}

pub(crate) fn decode_chunks(
    path: &Path,
    reader: &SourceReader,
    mut on_chunk: impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    let bytes = reader.read_all()?;
    match audio_extension(path).as_deref() {
        Some("mid" | "midi") => decode_midi(&bytes, &mut on_chunk),
        Some("mod") => decode_mod(&bytes, &mut on_chunk),
        Some("s3m") => decode_s3m(&bytes, &mut on_chunk),
        Some("xm") => decode_xm(&bytes, &mut on_chunk),
        Some("it") => decode_it(&bytes, &mut on_chunk),
        _ => anyhow::bail!("Unsupported tracker source"),
    }
}

fn decode_midi(bytes: &[u8], on_chunk: &mut impl FnMut(Vec<f32>) -> bool) -> Result<(u32, u16)> {
    let instrument = midi_instrument();
    let decoder = MidiDecoder::with_instrument(instrument);
    decode_midi_with_decoder(decoder, bytes, on_chunk)
}

/// Returns the cached SF2 instrument for the current selection, reloading it
/// when the user picked another bank.
fn midi_instrument() -> Arc<dyn Instrument> {
    let mut selection = SOUNDFONT.lock().unwrap();
    let requested = selection.override_path.clone();
    if selection.loaded_for.as_ref() != Some(&requested) {
        selection.instrument = load_soundfont(requested.as_deref());
        selection.loaded_for = Some(requested);
    }
    match &selection.instrument {
        Some(soundfont) => Arc::new(SoundFontFallbackInstrument {
            soundfont: Arc::clone(soundfont),
            fallback: ToneInstrument::new(),
        }),
        None => Arc::new(ToneInstrument::new()),
    }
}

/// Opens the user-selected bank, or the first usable bank from the automatic
/// search paths when none was selected.
fn load_soundfont(override_path: Option<&Path>) -> Option<Arc<dyn Instrument>> {
    if let Some(path) = override_path {
        match oxideav_midi::instruments::sf2::Sf2Instrument::open(path) {
            Ok(instrument) => return Some(Arc::new(instrument)),
            Err(error) => eprintln!("MIDI: could not load SoundFont {}: {error}", path.display()),
        }
    }
    for path in soundfont_candidates() {
        if override_path == Some(path.as_path()) {
            continue;
        }
        if let Ok(instrument) = oxideav_midi::instruments::sf2::Sf2Instrument::open(&path) {
            return Some(Arc::new(instrument));
        }
    }
    None
}

struct SoundFontFallbackInstrument {
    soundfont: Arc<dyn Instrument>,
    fallback: ToneInstrument,
}

impl Instrument for SoundFontFallbackInstrument {
    fn name(&self) -> &str {
        self.soundfont.name()
    }

    fn make_voice(
        &self,
        program: u8,
        key: u8,
        velocity: u8,
        sample_rate: u32,
    ) -> oxideav_core::Result<Box<dyn Voice>> {
        self.soundfont
            .make_voice(program, key, velocity, sample_rate)
            .or_else(|_| {
                self.fallback
                    .make_voice(program, key, velocity, sample_rate)
            })
    }

    fn make_voice_banked(
        &self,
        bank_msb: u8,
        bank_lsb: u8,
        program: u8,
        key: u8,
        velocity: u8,
        sample_rate: u32,
    ) -> oxideav_core::Result<Box<dyn Voice>> {
        self.soundfont
            .make_voice_banked(bank_msb, bank_lsb, program, key, velocity, sample_rate)
            .or_else(|_| {
                self.fallback
                    .make_voice(program, key, velocity, sample_rate)
            })
    }
}

fn decode_midi_with_decoder(
    mut decoder: MidiDecoder,
    bytes: &[u8],
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> Result<(u32, u16)> {
    decoder
        .send_packet(&Packet::new(
            0,
            TimeBase::from_rate(oxideav_midi::OUTPUT_SAMPLE_RATE),
            bytes.to_vec(),
        ))
        .map_err(|error| anyhow::anyhow!("MIDI: {error}"))?;
    loop {
        match decoder.receive_frame() {
            Ok(Frame::Audio(frame)) => {
                let samples = s16_frame_to_f32(frame)?;
                if !samples.is_empty() && !on_chunk(samples) {
                    break;
                }
            }
            Ok(_) => {}
            Err(oxideav_core::Error::Eof) => break,
            Err(error) => return Err(anyhow::anyhow!("MIDI: {error}")),
        }
    }
    Ok((oxideav_midi::OUTPUT_SAMPLE_RATE, CHANNELS))
}

fn decode_mod(bytes: &[u8], on_chunk: &mut impl FnMut(Vec<f32>) -> bool) -> Result<(u32, u16)> {
    let header = oxideav_mod::header::parse_header(bytes)
        .map_err(|error| anyhow::anyhow!("MOD: {error}"))?;
    let samples = oxideav_mod::samples::extract_samples(&header, bytes);
    let patterns = oxideav_mod::player::parse_patterns(&header, bytes);
    let mut player = oxideav_mod::player::PlayerState::new(&header, samples, patterns, SAMPLE_RATE);
    render_tracker(&mut player, on_chunk);
    Ok((SAMPLE_RATE, CHANNELS))
}

fn decode_s3m(bytes: &[u8], on_chunk: &mut impl FnMut(Vec<f32>) -> bool) -> Result<(u32, u16)> {
    let header = oxideav_s3m::header::parse_header(bytes)
        .map_err(|error| anyhow::anyhow!("S3M: {error}"))?;
    let samples = oxideav_s3m::samples::extract_samples(&header, bytes);
    let patterns = oxideav_s3m::pattern::unpack_all(&header, bytes);
    let mut player = oxideav_s3m::player::PlayerState::new(&header, samples, patterns, SAMPLE_RATE);
    render_tracker(&mut player, on_chunk);
    Ok((SAMPLE_RATE, CHANNELS))
}

fn decode_xm(bytes: &[u8], on_chunk: &mut impl FnMut(Vec<f32>) -> bool) -> Result<(u32, u16)> {
    let header =
        oxideav_mod::xm::parse_header(bytes).map_err(|error| anyhow::anyhow!("XM: {error}"))?;
    let (patterns, instruments_offset) = oxideav_mod::xm::parse_patterns(&header, bytes)
        .map_err(|error| anyhow::anyhow!("XM: {error}"))?;
    let mut instruments = oxideav_mod::xm::parse_instruments(&header, bytes, instruments_offset)
        .map_err(|error| anyhow::anyhow!("XM: {error}"))?;
    oxideav_mod::xm::extract_sample_bodies(&mut instruments, bytes);
    let mut player =
        oxideav_mod::xm_player::XmPlayerState::new(&header, instruments, patterns, SAMPLE_RATE);
    render_tracker(&mut player, on_chunk);
    Ok((SAMPLE_RATE, CHANNELS))
}

fn decode_it(bytes: &[u8], on_chunk: &mut impl FnMut(Vec<f32>) -> bool) -> Result<(u32, u16)> {
    let module =
        oxideav_mod::it::parse_module(bytes).map_err(|error| anyhow::anyhow!("IT: {error}"))?;
    let mut player = oxideav_mod::it_player::ItPlayerState::new(module, SAMPLE_RATE);
    render_tracker(&mut player, on_chunk);
    Ok((SAMPLE_RATE, CHANNELS))
}

/// Maximum number of times a row may be replayed by a pattern loop (E6x in
/// MOD/XM, SBx in S3M/IT). The trackers allow at most 15 repeats, so a finite
/// loop gives at most 16 visits. Anything beyond that is a pattern loop that
/// re-arms itself forever (for example an E60/E61/E61 column).
const PATTERN_LOOP_VISIT_LIMIT: u32 = 16;

/// Number of interleaved stereo f32 samples per chunk handed to callers.
const CHUNK_SAMPLES: usize = 2048;

type TrackerPosition = (usize, u16);

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoopSource {
    None,
    PatternDelay,
    PatternLoop,
    SongJump,
}

/// The common surface needed to render a tracker player while watching for
/// the end of a song loop.
trait TrackerPlayer {
    fn is_ended(&self) -> bool;
    fn song_position(&self) -> TrackerPosition;
    fn current_tick(&self) -> u8;
    fn tick_cursor(&self) -> u32;
    fn frames_per_tick(&self) -> u32;
    fn render_pcm(&mut self, dst: &mut [i16]) -> usize;
    fn row_loop_source(&self, position: TrackerPosition) -> LoopSource;
    fn pattern_has_loop(&self, order_index: usize) -> bool;
    fn song_restarts(&self) -> u16 {
        0
    }
}

impl TrackerPlayer for oxideav_mod::player::PlayerState {
    fn is_ended(&self) -> bool {
        self.ended
    }

    fn song_position(&self) -> TrackerPosition {
        (self.order_index as usize, self.row as u16)
    }

    fn current_tick(&self) -> u8 {
        self.tick
    }

    fn tick_cursor(&self) -> u32 {
        self.tick_sample_cursor
    }

    fn frames_per_tick(&self) -> u32 {
        oxideav_mod::player::PlayerState::samples_per_tick(self)
    }

    fn render_pcm(&mut self, dst: &mut [i16]) -> usize {
        self.render(dst)
    }

    fn row_loop_source(&self, position: TrackerPosition) -> LoopSource {
        let Some(pattern_index) = self.order.get(position.0) else {
            return LoopSource::None;
        };
        let Some(row) = self
            .patterns
            .get(*pattern_index as usize)
            .and_then(|pattern| pattern.rows.get(position.1 as usize))
        else {
            return LoopSource::None;
        };
        let mut has_loop = false;
        let mut has_delay = false;
        for note in row {
            if note.effect == 0xB {
                return LoopSource::SongJump;
            }
            if note.effect == 0xE {
                match note.effect_param >> 4 {
                    0x6 if note.effect_param & 0x0F != 0 => has_loop = true,
                    0xE if note.effect_param & 0x0F != 0 => has_delay = true,
                    _ => {}
                }
            }
        }
        if has_loop {
            LoopSource::PatternLoop
        } else if has_delay {
            LoopSource::PatternDelay
        } else {
            LoopSource::None
        }
    }

    fn pattern_has_loop(&self, order_index: usize) -> bool {
        let Some(pattern_index) = self.order.get(order_index) else {
            return false;
        };
        let Some(pattern) = self.patterns.get(*pattern_index as usize) else {
            return false;
        };
        pattern.rows.iter().any(|row| {
            row.iter().any(|note| {
                note.effect == 0xE && note.effect_param >> 4 == 0x6 && note.effect_param & 0x0F != 0
            })
        })
    }
}

impl TrackerPlayer for oxideav_s3m::player::PlayerState {
    fn is_ended(&self) -> bool {
        self.ended
    }

    fn song_position(&self) -> TrackerPosition {
        // S3M order markers (0xFE) are skipped when a pattern is entered;
        // report the playable slot so the visited-row key matches the pattern
        // actually being played.
        let mut order_index = self.order_index as usize;
        while let Some(&order) = self.order.get(order_index) {
            if order != 0xFE {
                break;
            }
            order_index = order_index.saturating_add(1);
        }
        (order_index, self.row as u16)
    }

    fn current_tick(&self) -> u8 {
        self.tick
    }

    fn tick_cursor(&self) -> u32 {
        self.tick_sample_cursor
    }

    fn frames_per_tick(&self) -> u32 {
        oxideav_s3m::player::PlayerState::samples_per_tick(self)
    }

    fn render_pcm(&mut self, dst: &mut [i16]) -> usize {
        self.render(dst)
    }

    fn row_loop_source(&self, position: TrackerPosition) -> LoopSource {
        let Some(pattern) = s3m_pattern(self, position.0) else {
            return LoopSource::None;
        };
        let Some(row) = pattern.rows.get(position.1 as usize) else {
            return LoopSource::None;
        };
        let mut has_loop = false;
        let mut has_delay = false;
        for cell in row {
            if cell.command == oxideav_s3m::player::cmd::B_POS_JUMP {
                return LoopSource::SongJump;
            }
            if cell.command == oxideav_s3m::player::cmd::S_EXTENDED {
                let subcommand = cell.info >> 4;
                let parameter = cell.info & 0x0F;
                if subcommand == 0xB && parameter != 0 {
                    has_loop = true;
                } else if subcommand == 0xE && parameter != 0 {
                    has_delay = true;
                }
            }
        }
        if has_loop {
            LoopSource::PatternLoop
        } else if has_delay {
            LoopSource::PatternDelay
        } else {
            LoopSource::None
        }
    }

    fn pattern_has_loop(&self, order_index: usize) -> bool {
        let Some(pattern) = s3m_pattern(self, order_index) else {
            return false;
        };
        pattern.rows.iter().any(|row| {
            row.iter().any(|cell| {
                cell.command == oxideav_s3m::player::cmd::S_EXTENDED
                    && cell.info >> 4 == 0xB
                    && cell.info & 0x0F != 0
            })
        })
    }
}

fn s3m_pattern(
    player: &oxideav_s3m::player::PlayerState,
    order_index: usize,
) -> Option<&oxideav_s3m::pattern::Pattern> {
    let pattern_index = (*player.order.get(order_index)?) as usize;
    if pattern_index >= 0xFE {
        return None;
    }
    player.patterns.get(pattern_index)
}

impl TrackerPlayer for oxideav_mod::xm_player::XmPlayerState {
    fn is_ended(&self) -> bool {
        self.ended
    }

    fn song_position(&self) -> TrackerPosition {
        (self.order_index, self.row)
    }

    fn current_tick(&self) -> u8 {
        self.tick
    }

    fn tick_cursor(&self) -> u32 {
        self.tick_sample_cursor
    }

    fn frames_per_tick(&self) -> u32 {
        oxideav_mod::xm_player::XmPlayerState::samples_per_tick(self)
    }

    fn render_pcm(&mut self, dst: &mut [i16]) -> usize {
        self.render(dst)
    }

    fn row_loop_source(&self, position: TrackerPosition) -> LoopSource {
        let Some(pattern) = xm_pattern(self, position.0) else {
            return LoopSource::None;
        };
        let Some(row) = pattern.rows.get(position.1 as usize) else {
            return LoopSource::None;
        };
        let mut has_loop = false;
        let mut has_delay = false;
        for cell in row {
            if cell.effect_type == 0x0B {
                return LoopSource::SongJump;
            }
            if cell.effect_type == 0x0E {
                match cell.effect_param >> 4 {
                    0x6 if cell.effect_param & 0x0F != 0 => has_loop = true,
                    0xE if cell.effect_param & 0x0F != 0 => has_delay = true,
                    _ => {}
                }
            }
        }
        if has_loop {
            LoopSource::PatternLoop
        } else if has_delay {
            LoopSource::PatternDelay
        } else {
            LoopSource::None
        }
    }

    fn pattern_has_loop(&self, order_index: usize) -> bool {
        let Some(pattern) = xm_pattern(self, order_index) else {
            return false;
        };
        pattern.rows.iter().any(|row| {
            row.iter().any(|cell| {
                cell.effect_type == 0x0E
                    && cell.effect_param >> 4 == 0x6
                    && cell.effect_param & 0x0F != 0
            })
        })
    }

    fn song_restarts(&self) -> u16 {
        self.loops
    }
}

fn xm_pattern(
    player: &oxideav_mod::xm_player::XmPlayerState,
    order_index: usize,
) -> Option<&oxideav_mod::xm::XmPattern> {
    let pattern_index = *player.order.get(order_index)? as usize;
    player.patterns.get(pattern_index)
}

impl TrackerPlayer for oxideav_mod::it_player::ItPlayerState {
    fn is_ended(&self) -> bool {
        self.ended
    }

    fn song_position(&self) -> TrackerPosition {
        // IT order markers (+++) are skipped when a pattern is entered; report
        // the playable slot so the visited-row key matches the pattern actually
        // being played.
        let mut order_index = self.order_index;
        let orders = &self.module.header.orders;
        while let Some(&order) = orders.get(order_index) {
            if order != oxideav_mod::it::IT_ORDER_SKIP {
                break;
            }
            order_index = order_index.saturating_add(1);
        }
        (order_index, self.row)
    }

    fn current_tick(&self) -> u8 {
        self.tick
    }

    fn tick_cursor(&self) -> u32 {
        self.tick_sample_cursor
    }

    fn frames_per_tick(&self) -> u32 {
        oxideav_mod::it_player::ItPlayerState::samples_per_tick(self)
    }

    fn render_pcm(&mut self, dst: &mut [i16]) -> usize {
        self.render(dst)
    }

    fn row_loop_source(&self, position: TrackerPosition) -> LoopSource {
        let Some(pattern) = it_pattern(self, position.0) else {
            return LoopSource::None;
        };
        let Some(row) = pattern.rows.get(position.1 as usize) else {
            return LoopSource::None;
        };
        let mut has_loop = false;
        let mut has_delay = false;
        for cell in row {
            if !cell.has_command() {
                continue;
            }
            match cell.command {
                2 => return LoopSource::SongJump,
                19 => match cell.param >> 4 {
                    0xB if cell.param & 0x0F != 0 => has_loop = true,
                    0xE if cell.param & 0x0F != 0 => has_delay = true,
                    _ => {}
                },
                _ => {}
            }
        }
        if has_loop {
            LoopSource::PatternLoop
        } else if has_delay {
            LoopSource::PatternDelay
        } else {
            LoopSource::None
        }
    }

    fn pattern_has_loop(&self, order_index: usize) -> bool {
        let Some(pattern) = it_pattern(self, order_index) else {
            return false;
        };
        pattern.rows.iter().any(|row| {
            row.iter().any(|cell| {
                cell.has_command()
                    && cell.command == 19
                    && cell.param >> 4 == 0xB
                    && cell.param & 0x0F != 0
            })
        })
    }
}

fn it_pattern(
    player: &oxideav_mod::it_player::ItPlayerState,
    order_index: usize,
) -> Option<&oxideav_mod::it::ItPattern> {
    let pattern_index = *player.module.header.orders.get(order_index)? as usize;
    if pattern_index >= oxideav_mod::it::IT_ORDER_SKIP as usize {
        return None;
    }
    player.module.patterns.get(pattern_index)
}

#[derive(Default)]
struct LoopGuard {
    previous: Option<TrackerPosition>,
    visits: HashMap<TrackerPosition, u32>,
}

impl LoopGuard {
    /// Records entry into a row and returns true when playback has entered a
    /// song loop that should end the finite decode.
    fn enter_row<P: TrackerPlayer>(&mut self, player: &P) -> bool {
        let position = player.song_position();
        let origin = self
            .previous
            .map(|previous| player.row_loop_source(previous))
            .unwrap_or(LoopSource::None);
        let Some(previous) = self.previous else {
            self.previous = Some(position);
            self.visits.insert(position, 1);
            return false;
        };
        // A pattern delay replays the same row on purpose (up to 15 times);
        // that is not a loop.
        if position == previous && origin == LoopSource::PatternDelay {
            return false;
        }
        if let Some(&visits) = self.visits.get(&position) {
            let is_pattern_loop = position.0 == previous.0
                && origin != LoopSource::SongJump
                && player.pattern_has_loop(position.0);
            if !is_pattern_loop || visits >= PATTERN_LOOP_VISIT_LIMIT {
                return true;
            }
            self.visits.insert(position, visits + 1);
        } else {
            self.visits.insert(position, 1);
        }
        self.previous = Some(position);
        false
    }
}

/// Renders a tracker player until its natural end, a song loop, or caller
/// cancellation. Modules that jump back to an earlier order (Bxx) or loop a
/// pattern forever would otherwise render indefinitely and grow the decoded
/// audio buffer without bound.
fn render_tracker<P: TrackerPlayer>(player: &mut P, on_chunk: &mut impl FnMut(Vec<f32>) -> bool) {
    let mut guard = LoopGuard::default();
    let mut pending = Vec::with_capacity(CHUNK_SAMPLES);
    let mut one_frame = [0i16; 2];
    let mut tick_buf = vec![0i16; 2048];
    let mut cancelled = false;
    let initial_restarts = player.song_restarts();

    'outer: while !player.is_ended() {
        if player.song_restarts() != initial_restarts {
            break;
        }
        if player.current_tick() == 0 && player.tick_cursor() == 0 && guard.enter_row(player) {
            break;
        }

        // Render one frame first so the player enters the tick and applies
        // any speed/tempo change before the rest of the tick is sized.
        one_frame.fill(0);
        let produced = player.render_pcm(&mut one_frame);
        if produced == 0 {
            break;
        }
        if !push_pcm(
            &mut pending,
            &one_frame[..produced * CHANNELS as usize],
            on_chunk,
        ) {
            cancelled = true;
            break;
        }

        while player.tick_cursor() != 0 {
            let frames_per_tick = player.frames_per_tick().max(1);
            let remaining = frames_per_tick.saturating_sub(player.tick_cursor()) as usize;
            if remaining == 0 {
                break;
            }
            let frames = remaining.min(tick_buf.len() / CHANNELS as usize);
            let slice = &mut tick_buf[..frames * CHANNELS as usize];
            slice.fill(0);
            let produced = player.render_pcm(slice);
            if produced == 0 {
                break 'outer;
            }
            if !push_pcm(
                &mut pending,
                &slice[..produced * CHANNELS as usize],
                on_chunk,
            ) {
                cancelled = true;
                break 'outer;
            }
            if produced < frames || player.is_ended() {
                break 'outer;
            }
        }
    }

    if !cancelled && !pending.is_empty() {
        let _ = on_chunk(pending);
    }
}

fn push_pcm(
    pending: &mut Vec<f32>,
    samples: &[i16],
    on_chunk: &mut impl FnMut(Vec<f32>) -> bool,
) -> bool {
    pending.extend(samples.iter().map(|&sample| sample as f32 / 32_768.0));
    while pending.len() >= CHUNK_SAMPLES {
        let rest = pending.split_off(CHUNK_SAMPLES);
        let chunk = std::mem::replace(pending, rest);
        if !on_chunk(chunk) {
            return false;
        }
    }
    true
}

fn s16_frame_to_f32(frame: AudioFrame) -> Result<Vec<f32>> {
    let data = frame
        .data
        .first()
        .context("MIDI: decoder returned an empty audio frame")?;
    if data.len() % 2 != 0 {
        anyhow::bail!("MIDI: decoder returned an incomplete S16 sample");
    }
    Ok(data
        .chunks_exact(2)
        .map(|sample| i16::from_le_bytes([sample[0], sample[1]]) as f32 / 32_768.0)
        .collect())
}

/// Returns the SoundFont files found in the `sf2` directory next to the
/// running executable, sorted by display name.  The directory is scanned on
/// every call so files added while the application is running show up.
pub(crate) fn soundfonts_next_to_executable() -> Vec<PathBuf> {
    let Some(directory) = std::env::current_exe()
        .ok()
        .and_then(|executable| executable.parent().map(|parent| parent.join("sf2")))
    else {
        return Vec::new();
    };
    soundfonts_in_directory(&directory)
}

fn soundfonts_in_directory(directory: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut fonts: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("sf2"))
        })
        .collect();
    fonts.sort_by_key(|path| {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    fonts
}

fn soundfont_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("OXIDEAV_SOUNDFONT_PATH") {
        let path = PathBuf::from(path);
        if path.is_dir() {
            candidates.push(path.join("FluidR3_GM.sf2"));
        } else {
            candidates.push(path);
        }
    }
    if let Ok(executable) = std::env::current_exe() {
        if let Some(directory) = executable.parent() {
            candidates.push(directory.join("sf2/FluidR3_GM.sf2"));
        }
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("sf2/FluidR3_GM.sf2"));
    candidates.push(PathBuf::from("/usr/share/sounds/sf2/FluidR3_GM.sf2"));
    candidates.extend(
        oxideav_midi::paths::find_soundfonts()
            .into_iter()
            .filter(|path| {
                path.extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("sf2"))
            }),
    );
    let mut unique = Vec::new();
    for candidate in candidates {
        if candidate.is_file() && !unique.contains(&candidate) {
            unique.push(candidate);
        }
    }
    unique
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_tracker_extensions() {
        for extension in ["mid", "midi", "mod", "s3m", "xm", "it"] {
            assert!(is_source(Path::new(&format!("track.{extension}"))));
        }
        assert!(!is_source(Path::new("track.ogg")));
    }

    #[test]
    fn decodes_minimal_mod_module() {
        let mut bytes = vec![0u8; 1084 + 1024];
        bytes[950] = 1;
        bytes[1080..1084].copy_from_slice(b"M.K.");

        let mut sample_count = 0;
        let (sample_rate, channels) = decode_mod(&bytes, &mut |samples| {
            sample_count += samples.len();
            false
        })
        .unwrap();

        assert_eq!((sample_rate, channels), (44_100, 2));
        assert!(sample_count > 0);
    }

    #[test]
    fn decodes_empty_s3m_module() {
        let mut bytes = vec![0u8; 0x60];
        bytes[0x1D] = 0x10;
        bytes[0x20..0x22].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x2C..0x30].copy_from_slice(b"SCRM");
        bytes[0x30] = 64;
        bytes[0x31] = 6;
        bytes[0x32] = 125;
        bytes[0x33] = 0x30;
        bytes[0x40..0x60].fill(0xFF);
        bytes.push(0xFF);

        let mut sample_count = 0;
        let (sample_rate, channels) = decode_s3m(&bytes, &mut |samples| {
            sample_count += samples.len();
            true
        })
        .unwrap();

        assert_eq!((sample_rate, channels), (44_100, 2));
        assert_eq!(sample_count, 0);
    }

    fn mod_fixture(patterns: &[[[u8; 4]; 2]]) -> Vec<u8> {
        let mut bytes = vec![0u8; 1084 + 1024];
        bytes[950] = 1;
        bytes[1080..1084].copy_from_slice(b"M.K.");
        for (row, cells) in patterns.iter().enumerate() {
            for (channel, cell) in cells.iter().enumerate() {
                let offset = 1084 + (row * 4 + channel) * 4;
                bytes[offset..offset + 4].copy_from_slice(cell);
            }
        }
        bytes
    }

    fn mod_cell(effect: u8, parameter: u8) -> [u8; 4] {
        [0, 0, effect, parameter]
    }

    #[test]
    fn stops_mod_after_a_backward_position_jump_loop() {
        let bytes = mod_fixture(&[[mod_cell(0x0B, 0x00), [0; 4]]]);

        let mut sample_count = 0;
        decode_mod(&bytes, &mut |samples| {
            sample_count += samples.len();
            true
        })
        .unwrap();

        // One row at the default speed (6 ticks of 882 stereo frames).
        assert_eq!(sample_count, 6 * 882 * 2);
    }

    #[test]
    fn preserves_finite_mod_pattern_loops() {
        let bytes = mod_fixture(&[
            [mod_cell(0x0E, 0x60), [0, 0, 0x0F, 0x01]], // E60 + F01 (speed 1)
            [mod_cell(0x0E, 0x61), [0; 4]],
        ]);

        let mut sample_count = 0;
        decode_mod(&bytes, &mut |samples| {
            sample_count += samples.len();
            true
        })
        .unwrap();

        // Rows 0..=63 plus the extra pass of rows 0..=1 from E61, all at
        // speed 1 (882 stereo frames per row).
        assert_eq!(sample_count, 66 * 882 * 2);
    }

    #[test]
    fn stops_mod_with_a_self_rearming_pattern_loop() {
        let bytes = mod_fixture(&[
            [mod_cell(0x0E, 0x60), [0, 0, 0x0F, 0x01]],
            [mod_cell(0x0E, 0x61), [0; 4]],
            [mod_cell(0x0E, 0x61), [0; 4]],
        ]);

        let mut sample_count = 0;
        decode_mod(&bytes, &mut |samples| {
            sample_count += samples.len();
            true
        })
        .unwrap();

        assert!(sample_count > 0);
        assert!(sample_count <= 17 * 3 * 882 * 2);
    }

    #[test]
    fn stops_s3m_after_a_backward_position_jump_loop() {
        let mut bytes = vec![0u8; 0x80];
        bytes[0x1D] = 0x10;
        bytes[0x20..0x22].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x24..0x26].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x2C..0x30].copy_from_slice(b"SCRM");
        bytes[0x30] = 64;
        bytes[0x31] = 1;
        bytes[0x32] = 125;
        bytes[0x33] = 0x30;
        bytes[0x40..0x60].fill(0xFF);
        bytes[0x60] = 0;
        bytes[0x61..0x63].copy_from_slice(&7u16.to_le_bytes());
        bytes[0x70..0x76].copy_from_slice(&[6, 0, 0x80, 0x02, 0x00, 0x00]);

        let mut sample_count = 0;
        decode_s3m(&bytes, &mut |samples| {
            sample_count += samples.len();
            true
        })
        .unwrap();

        // One row at speed 1 and tempo 125.
        assert_eq!(sample_count, 882 * 2);
    }

    fn xm_fixture(rows: u16, effects: &[(u16, u8, u8)]) -> Vec<u8> {
        let mut bytes = vec![0u8; oxideav_mod::xm::XM_MIN_HEADER_LEN];
        bytes[0..17].copy_from_slice(oxideav_mod::xm::XM_BANNER);
        bytes[17..37].copy_from_slice(b"test                ");
        bytes[oxideav_mod::xm::XM_ID_BYTE_OFFSET] = 0x1A;
        bytes[38..58].copy_from_slice(b"test                ");
        bytes[58..60].copy_from_slice(&oxideav_mod::xm::XM_VERSION_0104.to_le_bytes());
        bytes[60..64].copy_from_slice(&0x114u32.to_le_bytes());
        bytes[64..66].copy_from_slice(&1u16.to_le_bytes()); // song_length
        bytes[66..68].copy_from_slice(&0u16.to_le_bytes()); // restart_position
        bytes[68..70].copy_from_slice(&1u16.to_le_bytes()); // num_channels
        bytes[70..72].copy_from_slice(&1u16.to_le_bytes()); // num_patterns
        bytes[72..74].copy_from_slice(&0u16.to_le_bytes()); // num_instruments
        bytes[74..76].copy_from_slice(&0u16.to_le_bytes()); // flags
        bytes[76..78].copy_from_slice(&1u16.to_le_bytes()); // default tempo
        bytes[78..80].copy_from_slice(&125u16.to_le_bytes()); // default bpm
        for entry in bytes
            .iter_mut()
            .skip(oxideav_mod::xm::XM_ORDER_TABLE_OFFSET + 1)
            .take(oxideav_mod::xm::XM_ORDER_TABLE_SIZE - 1)
        {
            *entry = 0xFF;
        }
        bytes[oxideav_mod::xm::XM_ORDER_TABLE_OFFSET] = 0;

        let mut packed = Vec::new();
        for row in 0..rows {
            if let Some(&(_, effect_type, effect_param)) =
                effects.iter().find(|(effect_row, _, _)| *effect_row == row)
            {
                packed.push(0x80 | 0x08 | 0x10);
                packed.push(effect_type);
                packed.push(effect_param);
            } else {
                packed.push(0x80);
            }
        }
        bytes.extend_from_slice(&9u32.to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&rows.to_le_bytes());
        bytes.extend_from_slice(&(packed.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&packed);
        bytes
    }

    fn it_fixture(rows: u16, commands: &[(u16, char, u8)]) -> Vec<u8> {
        let mut bytes = vec![0u8; oxideav_mod::it::IT_HEADER_FIXED_SIZE];
        bytes[0..4].copy_from_slice(oxideav_mod::it::IT_MAGIC);
        bytes[0x20..0x22].copy_from_slice(&1u16.to_le_bytes()); // order count
        bytes[0x26..0x28].copy_from_slice(&1u16.to_le_bytes()); // pattern count
        bytes[0x28..0x2A].copy_from_slice(&0x0214u16.to_le_bytes());
        bytes[0x2A..0x2C].copy_from_slice(&0x0200u16.to_le_bytes());
        bytes[0x2C..0x2E]
            .copy_from_slice(&(oxideav_mod::it::IT_FLAG_LINEAR_SLIDES as u16).to_le_bytes());
        bytes[0x30] = 128;
        bytes[0x31] = 48;
        bytes[0x32] = 1; // initial speed
        bytes[0x33] = 125; // initial tempo
        bytes[0x34] = 128;
        for channel in 0..oxideav_mod::it::IT_MAX_CHANNELS {
            bytes[0x40 + channel] = 32;
            bytes[0x80 + channel] = 64;
        }
        bytes.push(0); // order table: pattern 0
        let pattern_offset = (bytes.len() + 4) as u32;
        bytes.extend_from_slice(&pattern_offset.to_le_bytes());

        let mut data = Vec::new();
        for row in 0..rows {
            if let Some(&(_, command, param)) = commands
                .iter()
                .find(|(command_row, _, _)| *command_row == row)
            {
                data.push(0x81); // channel 0
                data.push(0x08); // command present
                data.push(command as u8 - b'@');
                data.push(param);
            }
            data.push(0);
        }
        bytes.extend_from_slice(&(data.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&rows.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&data);
        bytes
    }

    #[test]
    fn stops_xm_after_a_backward_position_jump_loop() {
        let bytes = xm_fixture(4, &[(0, 0x0B, 0x00)]);

        let mut sample_count = 0;
        decode_xm(&bytes, &mut |samples| {
            sample_count += samples.len();
            true
        })
        .unwrap();

        // One row at speed 1 and tempo 125.
        assert_eq!(sample_count, 882 * 2);
    }

    #[test]
    fn preserves_finite_xm_pattern_loops() {
        let bytes = xm_fixture(4, &[(0, 0x0E, 0x60), (1, 0x0E, 0x61)]);

        let mut sample_count = 0;
        decode_xm(&bytes, &mut |samples| {
            sample_count += samples.len();
            true
        })
        .unwrap();

        // Rows 0..=3 plus the extra pass of rows 0..=1 from E61.
        assert_eq!(sample_count, 6 * 882 * 2);
    }

    #[test]
    fn stops_xm_with_a_self_rearming_pattern_loop() {
        let bytes = xm_fixture(4, &[(0, 0x0E, 0x60), (1, 0x0E, 0x61), (2, 0x0E, 0x61)]);

        let mut sample_count = 0;
        decode_xm(&bytes, &mut |samples| {
            sample_count += samples.len();
            true
        })
        .unwrap();

        assert!(sample_count > 0);
        assert!(sample_count <= 17 * 3 * 882 * 2);
    }

    #[test]
    fn stops_it_after_a_backward_position_jump_loop() {
        let bytes = it_fixture(4, &[(0, 'B', 0x00)]);

        let mut sample_count = 0;
        decode_it(&bytes, &mut |samples| {
            sample_count += samples.len();
            true
        })
        .unwrap();

        assert_eq!(sample_count, 882 * 2);
    }

    #[test]
    fn preserves_finite_it_pattern_loops() {
        let bytes = it_fixture(4, &[(0, 'S', 0xB0), (1, 'S', 0xB1)]);

        let mut sample_count = 0;
        decode_it(&bytes, &mut |samples| {
            sample_count += samples.len();
            true
        })
        .unwrap();

        assert_eq!(sample_count, 6 * 882 * 2);
    }

    #[test]
    fn converts_interleaved_s16_frames() {
        let frame = AudioFrame {
            samples: 2,
            pts: None,
            data: vec![vec![0, 128, 0, 64, 0, 192, 0, 32]],
        };
        assert_eq!(
            s16_frame_to_f32(frame).unwrap(),
            vec![-1.0, 0.5, -0.5, 0.25]
        );
    }

    #[test]
    fn decodes_midi_with_the_selected_instrument_bank() {
        let track = [0, 0x90, 60, 100, 0x60, 0x80, 60, 0, 0, 0xFF, 0x2F, 0];
        let mut midi = Vec::from(*b"MThd");
        midi.extend_from_slice(&6u32.to_be_bytes());
        midi.extend_from_slice(&0u16.to_be_bytes());
        midi.extend_from_slice(&1u16.to_be_bytes());
        midi.extend_from_slice(&96u16.to_be_bytes());
        midi.extend_from_slice(b"MTrk");
        midi.extend_from_slice(&(track.len() as u32).to_be_bytes());
        midi.extend_from_slice(&track);

        let mut sample_count = 0;
        let mut peak = 0.0f32;
        let mut nonzero_samples = 0;
        let (sample_rate, channels) = decode_midi(&midi, &mut |samples| {
            sample_count += samples.len();
            for sample in samples {
                peak = peak.max(sample.abs());
                nonzero_samples += usize::from(sample.abs() > 0.001);
            }
            true
        })
        .unwrap();

        assert_eq!((sample_rate, channels), (44_100, 2));
        assert!(sample_count > 0);
        assert!(nonzero_samples > 0, "MIDI decoded to silent PCM");
        assert!(peak > 0.01, "MIDI PCM peak is too quiet: {peak}");
    }

    #[test]
    fn lists_only_sf2_files_sorted_by_name() {
        let directory = std::env::temp_dir().join(format!(
            "tems-player-sf2-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        for name in ["zeta.sf2", "Alpha.SF2", "notes.txt"] {
            std::fs::write(directory.join(name), b"x").unwrap();
        }
        std::fs::create_dir_all(directory.join("folder.sf2")).unwrap();

        let fonts = soundfonts_in_directory(&directory);
        std::fs::remove_dir_all(&directory).unwrap();

        let names: Vec<String> = fonts
            .iter()
            .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Alpha", "zeta"]);
    }
}
