# TeMS Player

**TeMS Player** is a Rust audio player with a native desktop interface built with **eframe/egui** and an interactive **terminal (CLI) mode**. The GUI is the default; use `--console` to start terminal playback. The GUI includes multiple playlists, playlist editing, drag-and-drop, and an adjustable crossfade.

## Features

- **Desktop GUI:** Native eframe/egui window with playback controls, track information, playlist search, and a position slider.
- **Terminal player:** Interactive CLI with playback, seeking, volume, shuffle, repeat, track lookup, and file information controls.
- **Audio decoding:** Symphonia (enabled with its `all` feature) for its containers and codecs, plus dedicated readers for Ogg/Opus, AAC (pure-Rust `fdk-aac-rs`), Monkey's Audio (APE), WavPack, VQF/TwinVQ, Bonk (pure-Rust `bonk` crate), DSD (DSF/DFF), NihAV for RealAudio/RealMedia, the local `oac` crate for OAC, the local `celt-rs` crate for Ogg-CELT, the local `taa` crate for TeMS Advanced Audio, the local `openfrog` crate for OptimFROG (OFR/OFS), the local `tems-mp3` crate for MP3 and mp3PRO (detection and SBR decoding), the local `blr` crate for balrogg archives, and OxideAV readers for TTA, MP1/MP2, Speex, AC-3, E-AC-3, AC-4, DTS Core, WMA v1/v2, Musepack, Shorten, MIDI and tracker modules. Recognized extensions are `.mp1`, `.mp2`, `.mp3`, `.mp3pro`, `.flac`, `.aac`, `.adif`, `.loas`, `.latm`, `.m4a`, `.m4b`, `.mp4`, `.opus`, `.ogg`, `.oga`, `.oac`, `.wav`, `.wave`, `.alac`, `.aiff`, `.aif`, `.caf`, `.mkv`, `.mka`, `.webm`, `.ape`, `.wv`, `.vqf`, `.vql`, `.vqe`, `.bonk`, `.dsf`, `.dff`, `.tta`, `.taa`, `.ofr`, `.ofs`, `.blr`, `.celt`, `.spx`, `.ac3`, `.eac3`, `.ec3`, `.ac4`, `.dts`, `.dtshd`, `.wma`, `.asf`, `.mpc`, `.mpp`, `.mp+`, `.shn`, `.ra`, `.rm`, `.rmvb`, `.rma`, `.ivr`, `.mid`, `.midi`, `.mod`, `.s3m`, `.xm`, and `.it`. For containers that may also hold video (WebM, MKV, MP4, ASF, RealMedia), only the first audio track is decoded. Playback still depends on the file being valid and containing a supported audio stream.
- **Codec support:** AAC (AAC-LC, HE-AAC, HE-AAC v2, AAC-LD, AAC-ELD, ELDv2 and xHE-AAC/USAC; ADTS, ADIF, LATM/LOAS, MP4/MKV access units and RealMedia `raac`/`racp`), ALAC, FLAC, MP1/MP2/MP3/mp3PRO, Vorbis, PCM/ADPCM (WAV, AIFF, CAF), Opus (Ogg, WebM, MKV), OAC (native `.oac` and Ogg `OacHead`), Monkey's Audio APE (version 3950 and later), WavPack lossless (16/24/32-bit integer and 32-bit float, mono/stereo), VQF/TwinVQ (mono/stereo), Bonk lossy/lossless, TTA lossless, TAA (TeMS Advanced Audio), OptimFROG (OFR/OFS, 8/16/24/32-bit integer PCM, mono/stereo), balrogg `.blr` archives (Opus, MP3 and Vorbis payloads), Ogg-CELT, Speex (Ogg, narrowband/wideband/ultra-wideband), AC-3/E-AC-3 (including RealMedia `dnet`), AC-4, DTS Core, WMA v1/v2, Musepack SV7/SV8, Shorten, RealAudio 1.0 (14.4), RealAudio 2.0 (28.8), RealAudio Cook, RealAudio Lossless, RealAudio SIPR, ATRAC3, MIDI and MOD/S3M/XM/IT tracker modules, and DSD playback from uncompressed DSF and DFF containers via PCM conversion. The DSD reader supports DSD64/128/256/512 rates and 1–6 channels. The current OxideAV DTS decoder covers DTS Core only: the EXSS/XCH/XXCH/X96/XLL extension substreams are skipped, so DTS-HD lossless extension data is not decoded. The WMA decoder supports v1 and v2; WMA Pro and WMA Lossless are not decoded. DST-compressed DFF and raw DSD streams are also not supported. See [FORMATS.md](FORMATS.md) for the full format-to-decoder mapping.
- **Playlist input:** Individual audio files, recursively scanned directories, extended M3U, M3U8 and XSPF playlists, HTTP(S) radio streams, YouTube videos and playlists (`youtube://`), and audio files hosted on SFTP or WebDAV servers.
- **Remote sources:** SFTP (`sftp://`) and WebDAV (`webdav://`, `webdavs://`) URLs can be opened directly, added to the playlist, or listed in M3U files. A remote directory URL is scanned recursively when explicitly added, so a whole remote music tree can be appended at once. Basic authentication is supported with credentials embedded in the URL or entered in the Open URL dialog. Remote files are fetched lazily during playback: only the previous, current, and upcoming tracks are opened, never the whole playlist at startup.
- **Playlist editing in the GUI:** Multiple queues/playlists are available as tabs, with a **+** button to create an empty playlist and a right-click menu on each tab to rename it (20 characters maximum) or close it. Unnamed playlists are numbered. Menus act on the active tab; switching tabs keeps the current playback running, while starting a track in another tab stops the previous queue so only one playlist can play at a time. Replace, append, or prepend files, folders, or playlists; select and remove tracks; move selected tracks after the current track; reorder tracks; clear the list; move tracks to another playlist from the context menu (without creating a second copy of the same file); remove duplicate tracks from the active playlist; and save the active playlist as extended M3U, M3U8 or XSPF.
- **Drag-and-drop:** Drop supported audio files, folders, or extended M3U, M3U8 and XSPF playlists onto the GUI to append their tracks.
- **No gap:** Enabled by default, with a 0.05-second transition fade between tracks. Disable it to use the adjustable GUI crossfade from 0 to 30 seconds.
- **Smart auto-mix:** **Audio → Auto-mix…** opens a small settings window that enables or disables auto-mix, sets its transition window from 15 to 30 seconds, and offers an optional **Crossfade at the end of each track** with a duration from 1 to 5 seconds. When enabled, the current and next tracks are analyzed in the background (loudness curves, BPM, beats and key) using a vendored subset of the `automix` crate. For a ready pair, the matcher chooses the outgoing fade-out point, the incoming start offset, the overlap duration and the fade curves from the loudness curves around the selected window. The end-of-track crossfade option overlays a standard fade-out / fade-in envelope of the chosen duration on the last seconds of every loudness-planned transition, in addition to keeping the smart plan's fade points, incoming offset and curves; if the loudness plan is missing or would be an abrupt cut, the same crossfade is used for the whole transition. With the **Smart auto-mix priority** checkbox enabled, the loudness plan is kept unchanged and the 1–5 second crossfade is used only when that plan is unavailable or would be an abrupt cut. Auto-mix is an additional option and leaves the regular No gap / Crossfade controls untouched: whenever it is disabled, unavailable, still analyzing, or no suitable point is found, playback falls back to the existing transition behavior. It does not apply to live streams or single-track repeats.
- **Google Cast output:** **Audio → Output device → TVs and Android devices (Cast)** discovers Chromecast, Android TV and Google TV receivers on the local network via mDNS. Selecting a device casts the player's audio to it: decoded PCM is encoded to a seekable Ogg Opus stream (stereo, 48 kHz, 192 kbit/s, fastest encoder settings) served locally, so every format the player supports (including remote sources, YouTube and tracker modules) can be cast. Play, pause, seek, volume, stop, next/previous and automatic transitions are forwarded to the Cast device. The menu also offers **Refresh Cast devices** and **Stop casting**; stopping casting resumes local playback at the current position. Live radio streams are sent directly to the receiver as a live stream.
- **Normalization:** Optional EBU R128 / ITU-R BS.1770 integrated loudness measurement (target -18 LUFS, peak ceiling -1 dBFS), computed on the decoded PCM and updated when the full track becomes available. Three modes: **Target** adjusts both up and down, **Boost only** only raises quieter tracks and never attenuates, and **Max** amplifies the track as much as possible so its sample peak sits just below saturation at -1 dBFS (attenuating only if the source peak is already above that ceiling).
- **Playback options:** Play/pause, stop, next/previous track, shuffle, playback mode (play through / loop all / loop track / stop after track), seeking, and software volume control. **Stop after track** prepares the next track but waits for the user to press **Play**. **Shuffle** builds one stable randomized order, regenerated when the playlist changes, so the preloaded next track is the one that will actually play.
- **Audio filters:** The **Audio** menu builds an ordered chain of filters, and several filters can be active at once. Classic filters (low-pass, high-pass, band-pass, notch, peaking, low/high shelf) and effects (echo, reverb, chorus, flanger, phaser, tremolo, vibrato, compressor, limiter, noise gate, bitcrusher, tape saturation, stereo widener) come from the `oxideav-audio-filter` crate. A **Vinyl** effect from the `doux` project adds wow/flutter, tone limiting, hiss and saturation. The toolbar shows the active chain (**Filters: …**). Use **Audio → Filter manager…** to add or remove filters, edit their settings, and change the order in which they are applied: drag the handle on a row, or use the arrow buttons. Filters are processed from top to bottom. Each filter has its own settings window with **Reset** and **Remove from chain** buttons, and **Help → Audio filters** lists every filter with a detailed description.
- **MIDI and tracker modules:** `.mid`/`.midi` files are synthesized with a SoundFont 2 (`.sf2`) bank found automatically in the standard search paths, while `.mod`, `.s3m`, `.xm` and `.it` modules use their embedded samples. **Audio → MIDI SoundFont** selects a specific SF2 file for MIDI playback, lists the `.sf2` banks found in the `sf2` folder next to the executable (shown without their extension), and offers **Choose SF2 file…**; **Default (automatic search)** restores automatic discovery.
- **Taste previews:** **Audio → Taste** opens a small non-modal window that samples a selected source playlist in random order. Choose a source playlist and a destination playlist; when both are the same, **I like it** moves the current track to the top of that playlist, and **Not for me** removes it. When they differ, **I like it** adds the track to the destination playlist and continues without removing it from the source, while **Not for me** only skips to the next preview. Each preview plays a 10–30 second excerpt (with a 1–10 second fade that never exceeds one third of the duration) starting at a random position far enough from the end for the excerpt to fit. The next track is decoded in the background while the current excerpt plays, so the outgoing fade-out and the incoming fade-in overlap in a real crossfade instead of leaving a silent gap. The current title is shown in bold with its directory, truncated to fit the window (the full path is available on hover). Play, pause, stop, minimize and close control the session; minimizing collapses the window to its title bar without stopping the preview. During the outgoing fade the buttons still apply to the track that is fading out, not to the incoming one. **Loop the whole source playlist** reshuffles and starts a new pass once every track has been previewed; it can be enabled before or during a session. Changing the queue contents closes the Taste window and stops the preview; volume, equalizer and filter changes keep it running.

## Remote sources (SFTP and WebDAV)

Remote audio files can be used anywhere a local audio file can be used: directly on the command line, in the GUI's Open URL dialog, or as entries in an M3U/M3U8/XSPF playlist.

```text
sftp://user:password@host[:port]/path/to/song.flac
webdav://user:password@host[:port]/path/to/song.mp3
webdavs://user:password@host[:port]/path/to/song.mp3
```

- `webdav://` uses plain HTTP; `webdavs://` uses HTTPS.
- Use the GUI's **File → Open URL or remote folder…** dialog to open or add a link. The dialog also accepts a username and password separately, so they do not have to be written in the URL.
- A URL that points to a directory is scanned recursively for supported audio files. The scan runs in the background in the GUI so the window stays responsive. Remote directories can also be passed to the CLI with `--directory`.
- M3U entries are not expanded when the playlist is loaded: a remote directory listed in an M3U stays a single entry, preserving lazy loading. Explicitly add the directory URL (or use `--directory`) when recursive scanning is wanted.
- Special characters in credentials (for example `@`, `:` or `/`) should be percent-encoded when they are embedded in the URL (for example `p%40ss`). The GUI credential fields handle this automatically.
- SFTP currently uses password authentication. SSH host keys are accepted without a known-hosts check; use a trusted network and prefer `webdavs://` when credentials would otherwise travel unencrypted.
- Playlists are only parsed when loaded. A remote track is downloaded only when it becomes the previous, current, or upcoming track, so a large playlist containing many remote links does not trigger a burst of connections at startup.

## YouTube sources

YouTube audio is supported through the local `ytdl` crate (`crates/ytdlp`). Links use the portable `youtube://` scheme where `https://` is implied, for example:

```text
youtube://www.youtube.com/watch?v=dQw4w9WgXcQ
youtube://youtu.be/dQw4w9WgXcQ
youtube://www.youtube.com/playlist?list=PL...
```

- A YouTube link is detected automatically as either a direct video or a playlist.
- Direct videos are resolved lazily when decoded; the best available audio-only stream is selected (with a muxed fallback). When a direct link is added to the playlist, its metadata is fetched so it is displayed as `Artist - Title` (falling back to the video title or id if unavailable).
- Playlist links are expanded into individual `youtube://` video entries, displayed as `Artist - Title` using the playlist metadata. A watch link that also contains a `list=` parameter is treated as a direct video.
- `youtube://` links can be used directly on the command line, in M3U/M3U8/XSPF playlists, or in the GUI's **File → Open URL or remote folder…** dialog. Standard `https://youtube.com/...`, `https://www.youtube.com/...`, `https://m.youtube.com/...` and `https://youtu.be/...` links (with or without `https://`) are also accepted and converted to the `youtube://` form; `music.youtube.com` is rewritten to `www.youtube.com`. Shorts, live, embed and youtube-nocookie links are recognised too. Playlists are expanded when the playlist is loaded.
- As with SFTP/WebDAV remote files, a video's audio is downloaded into memory when it becomes the previous, current, or upcoming track.
- The GUI provides a **YouTube → Search…** window to search YouTube Music by title, album or artist. Album results open their ordered track list, artist results list the artist's albums and offer an "All tracks of this artist" view, and selected tracks can replace, prepend, append or be inserted after the current track in the active playlist or another queue.

## Choosing an interface

The application uses one executable for the GUI and CLI; there are no separate Cargo features or binaries for the two modes.

- The GUI starts by default, whether or not media arguments are provided.
- Pass **`--console`** to start the terminal player with files, a directory, or a playlist.
- Graphical mode is not selected based on environment variables or display-server detection.

## Build and installation

### Requirements

- A supported Rust toolchain and Cargo (the project uses Rust edition 2021 and requires Rust 1.95 or newer).
- A working audio output device and the native audio, windowing, and dialog components required by your operating system and Rust target.

For source builds, platform development prerequisites typically include:

- **Linux:** a C toolchain and `pkg-config`; ALSA development headers/libraries for `cpal`; and the X11 and/or Wayland development packages needed by the enabled eframe backends. Package names vary by distribution. Ensure a graphical session is available to run the GUI.
- **macOS:** Xcode Command Line Tools (or Xcode) for the compiler and Apple SDK. The repository's `build.rs` links Apple system frameworks.
- **Windows:** the Rust MSVC toolchain and its corresponding Visual Studio C++ Build Tools/Windows SDK components.

The exact native prerequisites can differ between distributions and toolchain setups. The GUI dependencies are regular Cargo dependencies, not optional features, so a normal build compiles the GUI as well as the CLI.

### Build from source

```sh
git clone https://github.com/philtems/tems-player.git
cd tems-player
cargo build --release
```

The release executable is written under `target/release/` (`tems-player` on Unix-like systems; `tems-player.exe` on Windows).

To run directly from the checkout:

```sh
cargo run --release
cargo run --release --
cargo run --release -- --console ./song.flac
```

The repository also contains specialized `scripts/build-macos.sh` and `scripts/build-windows.sh` scripts for particular cross/portable build setups. These are not the standard build path and have additional toolchain and SDK/container prerequisites; consult each script before using it.

`scripts/build-windows.sh` builds the Windows executable and the YouTube login helper (`ytdl-login.exe`) for `x86_64-pc-windows-gnu`, compresses them with `lxp --good`, and packages them with the bundled SoundFont banks into an English NSIS installer under `dist/windows/`. The installer offers a per-user installation or a global installation for all users of the computer (`/AllUsers` and `/CurrentUser` can also be passed on the command line). It requires Cargo, `lxp`, ImageMagick (`convert`), and an NSIS `makensis` launcher (`makensis` or `nsis-linux-makensis`). Set `WIN_EXE=/path/to/tems-player.exe` to package an existing Windows executable instead of building it; the helper is then taken from `WIN_YTDL_LOGIN_EXE` or from `ytdl-login.exe` next to `WIN_EXE`.

## Command-line usage

```text
tems-player [OPTIONS] [FILES]...
```

`FILES` may contain audio-file paths, extended M3U/M3U8/XSPF playlist paths, or directory paths. Playlist files are detected automatically even without `--m3u`. Directories are scanned recursively. Command-line audio files, directories and playlists start playback automatically in both the GUI and the terminal player. The available options are:

| Option | Description |
| --- | --- |
| `-d`, `--directory <DIRECTORY>` | Recursively add audio files found in a local, SFTP, or WebDAV directory. May be supplied more than once. |
| `-m`, `--m3u <M3U>` | Load tracks from an extended M3U, M3U8 or XSPF playlist. May be supplied more than once. |
| `--console` | Start the terminal player instead of the graphical interface. |
| `-h`, `--help` | Show command-line help (provided by Clap). |
| `-V`, `--version` | Show the version reported by the package/command metadata. |

Examples:

```sh
# Launch the GUI (default)
tems-player

# Play one or more files in the terminal player
tems-player --console ./song.flac ./another-track.mp3

# Recursively scan a directory in the terminal player
tems-player --console --directory ./Music

# Load an M3U playlist in the terminal player (playlist detected automatically)
tems-player --console ./playlist.m3u

# The same playlist can also be passed explicitly
tems-player --console --m3u ./playlist.m3u

# Open an M3U8 or XSPF playlist
tems-player --console ./playlist.m3u8
tems-player --console ./playlist.xspf

# Start the GUI with an audio file, directory or playlist (playback starts automatically)
tems-player ./song.flac
tems-player ./Music
tems-player ./playlist.m3u

# Combine inputs in the terminal player
tems-player --console -d ./Albums -m ./favorites.m3u ./intro.wav

# Play a remote SFTP or WebDAV file in the terminal player
tems-player --console 'sftp://user:password@host/music/song.flac'
tems-player --console 'webdavs://user:password@host/share/song.mp3'

# Recursively add a remote SFTP or WebDAV directory
tems-player --console -d 'sftp://user:password@host/music'
tems-player --console -d 'webdavs://user:password@host/share/music'

# Play a YouTube video or expand a YouTube playlist
tems-player --console 'youtube://www.youtube.com/watch?v=dQw4w9WgXcQ'
tems-player --console 'youtube://www.youtube.com/playlist?list=PL...'
```

Extended M3U and M3U8 playlists preserve `#EXTINF` display names (UTF-8 BOMs are accepted). XSPF playlists support `<track>` entries with `<location>` (including `file://` URIs) and `<title>`. Entries are read as paths and checked for existence; relative local entries are resolved relative to the playlist file. SFTP and WebDAV entries are kept without being contacted until playback, and remote directories inside a playlist are not expanded automatically. YouTube `youtube://` entries are accepted in playlists: direct video links stay as single entries, while playlist links are expanded into their video entries when the playlist is loaded.

## Keyboard shortcuts (CLI)

These keys apply to the interactive terminal player, **not** to the GUI. The GUI is controlled through its buttons, menus, sliders, playlist selection, and context menu; the reviewed source does not define matching global keyboard shortcuts for it.

| Key | Action |
| --- | --- |
| `Space` | Play / pause |
| `n` or `↓` | Next track |
| `p` or `↑` | Previous track |
| `←` / `→` | Seek backward / forward by 5 seconds |
| `+` or `=` / `-` | Increase / decrease volume by 0.1 |
| `s` | Toggle shuffle |
| `r` | Cycle playback mode: play through → loop all → loop track → stop after track |
| `g` | Go to a track number |
| `/` | Search the playlist |
| `i` | Show information about the current file |
| `l` | List playlist tracks |
| `h` | Show help |
| `q` | Quit |

## GUI overview

Use the playlist tabs to switch between queues. Each tab is a separate queue; the **+** button creates an empty one, and right-clicking a tab lets you rename it (20 characters maximum) or close it. Unnamed playlists are numbered, and menus affect the active tab. Right-click a track and use **Copy to playlist** to add the selected tracks to another queue without removing them from the current one, or **Move to playlist** to transfer them; if that queue already contains the same file, no duplicate entry is created. Use **Playlist → Remove duplicate tracks** to clean up an existing playlist. Use the **File** menu to open or add files, folders, and playlists, choosing whether to replace the current list or prepend/append tracks. The **Playlist** menu saves the current list as extended M3U, M3U8 or XSPF, and **Browse playlist…** inspects an M3U/M3U8/XSPF file without confusing it with the built-in playlists. Drag tracks to reorder them; use selection (including modifier-assisted multi-selection), the context menu, or the available playlist actions to play, remove, or move tracks. Search filters the displayed playlist by filename or path. A **Paths only** checkbox restricts matching to directory paths (excluding filenames), and **Case sensitive** makes both the main search and **Refine** respect letter case. For playlists with up to 10,000 tracks the query is applied while typing; above that limit it is applied when **Search** is pressed, avoiding a full scan on every keystroke. A **Refine** field filters the current results further, and **Reset** clears both searches. Opening a playlist, folder, remote collection or web-radio list loads it without starting playback; opening individual files starts playback. Switching tabs keeps the current audio playing; starting a track in another tab stops the previous queue first, so only one playlist is audible at a time. Playback controls include a seek bar and ±5-second buttons, volume, crossfade, shuffle, and repeat. **Stop** fades out when crossfade is enabled; pressing it again cuts the sound immediately.

