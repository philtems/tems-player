use clap::{Args, Parser, Subcommand};
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use ytdl::{
    Client, DownloadProgress, DownloadSummary, Error, Format, Result, SearchItem, SearchKind,
    VideoInfo,
};

#[derive(Debug, Parser)]
#[command(
    name = "ytdl",
    version,
    about = "Liste les formats et télécharge des vidéos/audio YouTube"
)]
struct Cli {
    /// User-Agent HTTP à utiliser (extraction et téléchargement)
    #[arg(long, global = true, value_name = "UA")]
    user_agent: Option<String>,

    /// Fichier de cookies Netscape (cookies.txt) pour authentifier YouTube
    #[arg(long, global = true, value_name = "FICHIER", conflicts_with = "cookie")]
    cookies: Option<PathBuf>,

    /// En-tête Cookie brut pour authentifier YouTube (ex: "SAPISID=...; __Secure-3PSID=...")
    #[arg(
        long,
        global = true,
        value_name = "COOKIES",
        conflicts_with = "cookies"
    )]
    cookie: Option<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Liste les formats disponibles pour une vidéo
    Formats { url: String },
    /// Liste les éléments d'une playlist sans rien télécharger
    Playlist {
        /// URL YouTube ou identifiant de playlist
        url: String,
        /// Limite le nombre d'éléments récupérés
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Recherche des titres, albums et artistes sur YouTube Music
    Search {
        /// Terme de recherche (titre, album ou artiste)
        query: String,
        /// Filtre les résultats côté client
        #[arg(long = "type", value_name = "TYPE", value_parser = parse_search_kind)]
        kind: Option<SearchKind>,
        /// Limite le nombre de résultats affichés (20 par défaut avec --type)
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Liste tous les albums d'un artiste YouTube Music
    ArtistAlbums {
        /// Nom de l'artiste, identifiant browse (UC.../MPLA...) ou URL
        artist: String,
        /// Limite le nombre d'albums récupérés
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Affiche les pistes d'un album YouTube Music dans l'ordre
    Album {
        /// Identifiant browse MPRE..., URL ou nom d'album à rechercher
        album: String,
    },
    /// Télécharge une vidéo ou l'audio d'une vidéo
    Download(DownloadArgs),
}

#[derive(Debug, Args)]
struct DownloadArgs {
    /// URL YouTube ou identifiant de vidéo
    url: String,

    /// Fichier de sortie (ou dossier existant). Par défaut : <titre>.<ext>
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Télécharge un seul format par son itag, sans fusion ni conversion
    #[arg(
        long,
        conflicts_with_all = ["video_itag", "audio_itag", "audio_only", "video_only"]
    )]
    itag: Option<u32>,

    /// Itag du flux vidéo à utiliser
    #[arg(long)]
    video_itag: Option<u32>,

    /// Itag du flux audio à utiliser
    #[arg(long)]
    audio_itag: Option<u32>,

    /// Conteneur cible pour la sélection automatique vidéo+audio (`auto` privilégie VP9/Opus)
    #[arg(long, default_value = "auto", value_parser = ["auto", "mp4", "webm"])]
    container: String,

    /// Télécharge uniquement le meilleur flux audio (sans vidéo)
    #[arg(
        long,
        alias = "audio",
        conflicts_with_all = ["video_only", "video_itag", "itag"]
    )]
    audio_only: bool,

    /// Télécharge uniquement le meilleur flux vidéo, sans audio
    #[arg(
        long,
        alias = "video",
        conflicts_with_all = ["audio_only", "audio_itag", "audio_format", "itag"]
    )]
    video_only: bool,

    /// Convertit l'audio vers ce format avec ffmpeg (ex: mp3, opus, flac, wav)
    #[arg(long)]
    audio_format: Option<String>,

    /// Conserve les flux vidéo/audio séparés après fusion ou conversion
    #[arg(long)]
    keep_streams: bool,

    /// Chemin de l'exécutable ffmpeg
    #[arg(long, default_value = "ffmpeg")]
    ffmpeg: String,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if let Err(error) = run(cli).await {
        eprintln!("Erreur : {error}");
        if matches!(&error, Error::Unplayable { status, .. } if status == "LOGIN_REQUIRED") {
            eprintln!(
                "Astuce : exportez vos cookies YouTube (format Netscape cookies.txt) puis utilisez --cookies <fichier>."
            );
        }
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<()> {
    let mut client = match cli.user_agent.as_deref() {
        Some(user_agent) => Client::with_user_agent(user_agent)?,
        None => Client::new()?,
    };
    if let Some(path) = cli.cookies.as_deref() {
        client = client.with_cookie_file(path)?;
    }
    if let Some(cookie) = cli.cookie.as_deref() {
        client = client.with_cookies(cookie)?;
    }

    match cli.command {
        Command::Formats { url } => formats_command(&client, &url).await,
        Command::Playlist { url, limit } => playlist_command(&client, &url, limit).await,
        Command::Search { query, kind, limit } => {
            search_command(&client, &query, kind, limit).await
        }
        Command::ArtistAlbums { artist, limit } => {
            artist_albums_command(&client, &artist, limit).await
        }
        Command::Album { album } => album_command(&client, &album).await,
        Command::Download(args) => download_command(&client, args).await,
    }
}

async fn artist_albums_command(client: &Client, artist: &str, limit: Option<usize>) -> Result<()> {
    let list = match limit {
        Some(limit) => client.artist_albums_limited(artist, limit).await?,
        None => client.artist_albums(artist).await?,
    };

    println!("Artiste : {}", list.artist_name.as_deref().unwrap_or("-"));
    println!("ID      : {}", list.artist_browse_id);
    println!("Albums  : {}", list.albums.len());
    println!("Client  : {}", list.client);
    if list.skipped_albums > 0 {
        println!("Éléments ignorés : {}", list.skipped_albums);
    }
    println!();

    println!(
        "{:<8} {:<8} {}  TITRE",
        "TYPE",
        "ANNÉE",
        pad_trunc("ID", 24)
    );
    for album in &list.albums {
        let album_type = album.album_type.as_deref().unwrap_or("-");
        let year = album
            .year
            .map(|year| year.to_string())
            .unwrap_or_else(|| "-".to_string());
        println!(
            "{:<8} {:<8} {}  {}",
            album_type,
            year,
            pad_trunc(&album.browse_id, 24),
            album.title
        );
    }
    Ok(())
}

async fn album_command(client: &Client, album: &str) -> Result<()> {
    let info = client.album_info(album).await?;

    println!("Album    : {}", info.title);
    if !info.artists.is_empty() {
        println!("Artistes : {}", info.artists.join(", "));
    }
    if let Some(album_type) = &info.album_type {
        println!("Type     : {album_type}");
    }
    if let Some(year) = info.year {
        println!("Année    : {year}");
    }
    if let Some(count) = info.track_count {
        println!(
            "Pistes   : {} annoncées, {} récupérées",
            count,
            info.tracks.len()
        );
    } else {
        println!("Pistes   : {} récupérées", info.tracks.len());
    }
    if let Some(duration) = info.duration_seconds {
        println!("Durée    : {}", format_duration(duration));
    }
    println!("Album ID : {}", info.browse_id);
    println!("Client   : {}", info.client);
    if info.skipped_tracks > 0 {
        println!("Pistes ignorées : {}", info.skipped_tracks);
    }
    println!();

    println!(
        "{:>4}  {:<11} {:>8}  {}  TITRE",
        "N°",
        "VIDÉO",
        "DURÉE",
        pad_trunc("ARTISTE", 24)
    );
    for (position, track) in info.tracks.iter().enumerate() {
        let number = track.index.unwrap_or((position + 1) as u64);
        let duration = track
            .duration_seconds
            .map(format_duration)
            .unwrap_or_else(|| "-".to_string());
        let artists = if track.artists.is_empty() {
            "-".to_string()
        } else {
            track.artists.join(", ")
        };
        println!(
            "{:>4}  {:<11} {:>8}  {}  {}",
            number,
            track.video_id,
            duration,
            pad_trunc(&artists, 24),
            track.title
        );
    }
    Ok(())
}

fn parse_search_kind(value: &str) -> std::result::Result<SearchKind, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "song" | "songs" | "titre" | "titres" | "track" | "tracks" => Ok(SearchKind::Song),
        "video" | "videos" => Ok(SearchKind::Video),
        "album" | "albums" => Ok(SearchKind::Album),
        "artist" | "artists" | "artiste" | "artistes" => Ok(SearchKind::Artist),
        "playlist" | "playlists" => Ok(SearchKind::Playlist),
        "other" | "autre" | "autres" => Ok(SearchKind::Other),
        other => Err(format!(
            "type inconnu {other:?} (attendu : song, video, album, artist, playlist, other)"
        )),
    }
}

async fn search_command(
    client: &Client,
    query: &str,
    kind: Option<SearchKind>,
    limit: Option<usize>,
) -> Result<()> {
    let results = match kind {
        Some(kind) => {
            let limit = limit.unwrap_or(20);
            client.search_filtered(query, kind, limit).await?
        }
        None => match limit {
            Some(limit) => client.search_limited(query, limit).await?,
            None => client.search(query).await?,
        },
    };

    let items: Vec<&SearchItem> = results.items.iter().collect();

    println!("Recherche : {}", results.query);
    println!("Résultats : {}", items.len());
    println!("Client    : {}", results.client);
    if results.skipped_items > 0 {
        println!("Éléments ignorés : {}", results.skipped_items);
    }
    println!();

    println!(
        "{:<8} {} {:>8}  {}  TITRE",
        "TYPE",
        pad_trunc("ID", 24),
        "DURÉE",
        pad_trunc("ARTISTE", 24)
    );
    for item in &items {
        let id = item
            .video_id
            .as_deref()
            .or(item.browse_id.as_deref())
            .unwrap_or("-");
        let duration = item
            .duration_seconds
            .map(format_duration)
            .unwrap_or_else(|| "-".to_string());
        let artists = if item.artists.is_empty() {
            "-".to_string()
        } else {
            item.artists.join(", ")
        };
        let mut meta = Vec::new();
        if let Some(album) = &item.album {
            meta.push(album.clone());
        }
        if let Some(year) = item.year {
            meta.push(year.to_string());
        }
        let suffix = if meta.is_empty() {
            String::new()
        } else {
            format!(" [{}]", meta.join(", "))
        };
        println!(
            "{:<8} {} {:>8}  {}  {}{}",
            item.kind.as_str(),
            pad_trunc(id, 24),
            duration,
            pad_trunc(&artists, 24),
            item.title,
            suffix
        );
    }
    Ok(())
}

async fn formats_command(client: &Client, url: &str) -> Result<()> {
    let info = client.video_info(url).await?;
    print_formats(&info);
    Ok(())
}

async fn playlist_command(client: &Client, url: &str, limit: Option<usize>) -> Result<()> {
    let info = match limit {
        Some(limit) => client.playlist_info_limited(url, limit).await?,
        None => client.playlist_info(url).await?,
    };

    println!("Titre    : {}", info.title);
    if let Some(author) = &info.author {
        println!("Auteur   : {author}");
    }
    if let Some(channel_id) = &info.channel_id {
        println!("Chaîne   : {channel_id}");
    }
    println!("Playlist : {}", info.id);
    if let Some(count) = info.video_count {
        println!(
            "Vidéos   : {} annoncées, {} récupérées",
            count,
            info.items.len()
        );
    } else {
        println!("Vidéos   : {} récupérées", info.items.len());
    }
    if let Some(views) = info.view_count {
        println!("Vues     : {views}");
    }
    println!("Client   : {}", info.client);
    if info.skipped_items > 0 {
        println!("Éléments ignorés : {}", info.skipped_items);
    }
    println!();

    println!(
        "{:>4}  {:<11} {:>8}  {}  TITRE",
        "N°",
        "VIDÉO",
        "DURÉE",
        pad_trunc("AUTEUR", 24)
    );
    for (position, item) in info.items.iter().enumerate() {
        let number = item.index.unwrap_or((position + 1) as u64);
        let duration = item
            .duration_seconds
            .map(format_duration)
            .unwrap_or_else(|| "-".to_string());
        let author = item.author.as_deref().unwrap_or("-");
        println!(
            "{:>4}  {:<11} {:>8}  {}  {}",
            number,
            item.video_id,
            duration,
            pad_trunc(author, 24),
            item.title
        );
    }
    Ok(())
}

fn print_formats(info: &VideoInfo) {
    println!("Titre  : {}", info.title);
    println!("Auteur : {}", info.author);
    println!("Vidéo  : {}", info.id);
    if let Some(duration) = info.duration_seconds {
        println!("Durée  : {}", format_duration(duration));
    }
    if let Some(views) = info.view_count {
        println!("Vues   : {views}");
    }
    println!("Client : {}", info.client);
    if info.is_live {
        println!("Direct : oui");
    }
    if info.skipped_formats > 0 {
        println!("Formats ignorés : {}", info.skipped_formats);
    }
    println!();

    println!(
        "{:>5}  {:<6} {:<4} {} {} {:>12} {:>10}  DÉTAILS",
        "ITAG",
        "TYPE",
        "EXT",
        pad_trunc("MIME", 30),
        pad_trunc("CODECS", 24),
        "DÉBIT",
        "TAILLE",
    );
    for format in &info.formats {
        let bitrate = format
            .effective_bitrate()
            .map(|bitrate| format!("{:.0} kbps", bitrate as f64 / 1000.0))
            .unwrap_or_else(|| "-".to_string());
        let size = format
            .content_length
            .map(format_bytes)
            .unwrap_or_else(|| "-".to_string());
        println!(
            "{:>5}  {:<6} {:<4} {} {} {:>12} {:>10}  {}",
            format.itag,
            format.kind(),
            format.ext,
            pad_trunc(&format.mime_type, 30),
            pad_trunc(format.codecs.as_deref().unwrap_or("-"), 24),
            bitrate,
            size,
            format_details(format),
        );
    }
}

fn format_details(format: &Format) -> String {
    let mut parts = Vec::new();
    if format.has_video() {
        match (format.width, format.height) {
            (Some(width), Some(height)) => parts.push(format!("{width}x{height}")),
            (_, Some(height)) => parts.push(format!("{height}p")),
            _ => {
                if let Some(label) = &format.quality_label {
                    parts.push(label.clone());
                }
            }
        }
        if let Some(fps) = format.fps {
            if fps > 1.0 {
                if fps.fract() == 0.0 {
                    parts.push(format!("{fps:.0}fps"));
                } else {
                    parts.push(format!("{fps:.2}fps"));
                }
            }
        }
    }
    if format.has_audio() {
        if let Some(quality) = &format.audio_quality {
            parts.push(
                quality
                    .trim_start_matches("AUDIO_QUALITY_")
                    .to_ascii_lowercase(),
            );
        }
        if let Some(channels) = format.audio_channels {
            parts.push(format!("{channels}ch"));
        }
        if let Some(sample_rate) = format.audio_sample_rate {
            parts.push(format!("{sample_rate}Hz"));
        }
        if let Some(name) = &format.audio_track_name {
            if !name.is_empty() {
                parts.push(name.clone());
            }
        }
    }
    if format.is_drc {
        parts.push("DRC".to_string());
    }
    parts.join(" ")
}

async fn download_command(client: &Client, args: DownloadArgs) -> Result<()> {
    let info = client.video_info(&args.url).await?;
    let container = args.container.to_ascii_lowercase();

    if let Some(itag) = args.itag {
        let format = info
            .format_by_itag(itag)
            .cloned()
            .ok_or(Error::FormatNotFound(itag))?;

        if let Some(target_format) = args.audio_format.as_deref().map(normalize_audio_format) {
            if !format.has_audio() {
                return Err(Error::WrongFormatKind {
                    itag,
                    kind: "audio",
                });
            }
            let output = resolve_output(args.output.clone(), &info.title, &target_format);
            let needs_conversion =
                format.has_video() || !target_format.eq_ignore_ascii_case(&format.ext);
            if needs_conversion {
                let tmp = sibling_with_suffix(&output, &format!(".tmp.{}", format.ext));
                println!(
                    "Téléchargement du format {} ({}) ...",
                    format.itag,
                    format.kind()
                );
                download_with_progress(client, &format, &tmp, "audio").await?;
                eprintln!("Conversion vers {target_format} avec ffmpeg ...");
                let ffmpeg_args = vec![
                    "-y".into(),
                    "-hide_banner".into(),
                    "-loglevel".into(),
                    "error".into(),
                    "-i".into(),
                    tmp.clone().into_os_string(),
                    "-vn".into(),
                    output.clone().into_os_string(),
                ];
                let result = run_ffmpeg(&args.ffmpeg, ffmpeg_args).await;
                if result.is_ok() {
                    if args.keep_streams {
                        println!("Flux conservé : {}", tmp.display());
                    } else {
                        let _ = tokio::fs::remove_file(&tmp).await;
                    }
                } else {
                    eprintln!("Conversion échouée ; flux temporaire : {}", tmp.display());
                }
                result?;
            } else {
                println!(
                    "Téléchargement du format {} ({}) ...",
                    format.itag,
                    format.kind()
                );
                download_with_progress(client, &format, &output, "flux").await?;
            }
            println!("Écrit : {}", output.display());
            return Ok(());
        }

        let output = resolve_output(args.output.clone(), &info.title, &format.ext);
        println!(
            "Téléchargement du format {} ({}) ...",
            format.itag,
            format.kind()
        );
        download_with_progress(client, &format, &output, "flux").await?;
        println!("Écrit : {}", output.display());
        return Ok(());
    }

    if args.video_only {
        return download_video_only(client, &info, &container, args).await;
    }

    if args.audio_only || args.audio_format.is_some() {
        return download_audio_only(client, &info, &container, args).await;
    }

    download_video(client, &info, &container, args).await
}

async fn download_video_only(
    client: &Client,
    info: &VideoInfo,
    container: &str,
    args: DownloadArgs,
) -> Result<()> {
    let format = if let Some(itag) = args.video_itag {
        let format = info
            .format_by_itag(itag)
            .cloned()
            .ok_or(Error::FormatNotFound(itag))?;
        if !format.is_video_only() {
            return Err(Error::WrongFormatKind {
                itag,
                kind: "video-only",
            });
        }
        format
    } else {
        let selected = if container == "auto" {
            info.best_video()
        } else {
            info.best_video_in_container(container)
                .or_else(|| info.best_video())
        };
        selected.cloned().ok_or_else(|| {
            Error::FormatSelection(format!(
                "aucun flux vidéo-only disponible (conteneur demandé : {container})"
            ))
        })?
    };

    let output = resolve_output(args.output.clone(), &info.title, &format.ext);
    println!(
        "Téléchargement de la vidéo seule (itag {}) ...",
        format.itag
    );
    download_with_progress(client, &format, &output, "vidéo").await?;
    println!("Écrit : {}", output.display());
    Ok(())
}

async fn download_audio_only(
    client: &Client,
    info: &VideoInfo,
    _container: &str,
    args: DownloadArgs,
) -> Result<()> {
    let format = if let Some(itag) = args.audio_itag {
        let format = info
            .format_by_itag(itag)
            .cloned()
            .ok_or(Error::FormatNotFound(itag))?;
        if !format.is_audio_only() {
            return Err(Error::WrongFormatKind {
                itag,
                kind: "audio-only",
            });
        }
        format
    } else {
        info.best_audio()
            .cloned()
            .ok_or_else(|| Error::FormatSelection("aucun flux audio-only disponible".to_string()))?
    };

    let target_format = args.audio_format.as_deref().map(normalize_audio_format);
    let output_ext = target_format.clone().unwrap_or_else(|| format.ext.clone());
    let output = resolve_output(args.output.clone(), &info.title, &output_ext);
    let needs_conversion = target_format
        .as_deref()
        .is_some_and(|target| !target.eq_ignore_ascii_case(&format.ext));

    if needs_conversion {
        let tmp = sibling_with_suffix(&output, &format!(".tmp.{}", format.ext));
        println!("Téléchargement de l'audio (itag {}) ...", format.itag);
        download_with_progress(client, &format, &tmp, "audio").await?;
        eprintln!("Conversion vers {output_ext} avec ffmpeg ...");

        let ffmpeg_args = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-i".into(),
            tmp.clone().into_os_string(),
            "-vn".into(),
            output.clone().into_os_string(),
        ];
        let result = run_ffmpeg(&args.ffmpeg, ffmpeg_args).await;
        if result.is_ok() {
            if args.keep_streams {
                println!("Flux conservé : {}", tmp.display());
            } else {
                let _ = tokio::fs::remove_file(&tmp).await;
            }
        } else {
            eprintln!("Conversion échouée ; flux temporaire : {}", tmp.display());
        }
        result?;
    } else {
        println!("Téléchargement de l'audio (itag {}) ...", format.itag);
        download_with_progress(client, &format, &output, "audio").await?;
    }

    println!("Écrit : {}", output.display());
    Ok(())
}

async fn download_video(
    client: &Client,
    info: &VideoInfo,
    container: &str,
    args: DownloadArgs,
) -> Result<()> {
    let video = if let Some(itag) = args.video_itag {
        let format = info
            .format_by_itag(itag)
            .cloned()
            .ok_or(Error::FormatNotFound(itag))?;
        if !format.has_video() {
            return Err(Error::WrongFormatKind {
                itag,
                kind: "video",
            });
        }
        format
    } else {
        let selected = if container == "auto" {
            info.best_video().or_else(|| info.best_muxed())
        } else {
            info.best_video_in_container(container)
                .or_else(|| info.best_video())
                .or_else(|| info.best_muxed())
        };
        selected.cloned().ok_or_else(|| {
            Error::FormatSelection(format!(
                "aucun flux vidéo disponible (conteneur demandé : {container})"
            ))
        })?
    };

    if video.is_muxed() && args.audio_itag.is_none() {
        let output = resolve_output(args.output.clone(), &info.title, &video.ext);
        println!("Téléchargement du format {} (vidéo+audio) ...", video.itag);
        download_with_progress(client, &video, &output, "vidéo").await?;
        println!("Écrit : {}", output.display());
        return Ok(());
    }

    let audio = if let Some(itag) = args.audio_itag {
        let format = info
            .format_by_itag(itag)
            .cloned()
            .ok_or(Error::FormatNotFound(itag))?;
        if !format.has_audio() {
            return Err(Error::WrongFormatKind {
                itag,
                kind: "audio",
            });
        }
        format
    } else {
        let selected = if container == "auto" {
            info.best_audio()
        } else {
            info.best_audio_in_container(&video.container)
                .or_else(|| info.best_audio())
        };
        selected
            .cloned()
            .ok_or_else(|| Error::FormatSelection("aucun flux audio disponible".to_string()))?
    };

    let output_ext = if video.container.eq_ignore_ascii_case(&audio.container) {
        match video.container.as_str() {
            "mp4" => "mp4",
            "webm" => "webm",
            _ => "mkv",
        }
    } else {
        "mkv"
    };
    let output = resolve_output(args.output.clone(), &info.title, output_ext);
    let video_tmp = sibling_with_suffix(&output, &format!(".video.{}", video.ext));
    let audio_tmp = sibling_with_suffix(&output, &format!(".audio.{}", audio.ext));

    println!(
        "Téléchargement de la vidéo (itag {}, {}) ...",
        video.itag, video.ext
    );
    download_with_progress(client, &video, &video_tmp, "vidéo").await?;
    println!(
        "Téléchargement de l'audio (itag {}, {}) ...",
        audio.itag, audio.ext
    );
    download_with_progress(client, &audio, &audio_tmp, "audio").await?;

    eprintln!("Fusion avec ffmpeg ...");
    let mut ffmpeg_args: Vec<OsString> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        video_tmp.clone().into_os_string(),
        "-i".into(),
        audio_tmp.clone().into_os_string(),
        "-map".into(),
        "0:v:0".into(),
        "-map".into(),
        "1:a:0".into(),
        "-c".into(),
        "copy".into(),
    ];
    if output
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mp4"))
    {
        ffmpeg_args.push("-movflags".into());
        ffmpeg_args.push("+faststart".into());
    }
    ffmpeg_args.push(output.clone().into_os_string());

    let result = run_ffmpeg(&args.ffmpeg, ffmpeg_args).await;
    match result {
        Ok(()) => {
            if args.keep_streams {
                println!("Flux conservé : {}", video_tmp.display());
                println!("Flux conservé : {}", audio_tmp.display());
            } else {
                let _ = tokio::fs::remove_file(&video_tmp).await;
                let _ = tokio::fs::remove_file(&audio_tmp).await;
            }
            println!("Écrit : {}", output.display());
            Ok(())
        }
        Err(error) => {
            eprintln!(
                "Fusion échouée ; flux temporaires conservés : {} et {}",
                video_tmp.display(),
                audio_tmp.display()
            );
            Err(error)
        }
    }
}

async fn download_with_progress(
    client: &Client,
    format: &Format,
    path: &Path,
    label: &str,
) -> Result<DownloadSummary> {
    let mut last_print: Option<Instant> = None;
    let summary = client
        .download_format_with_progress(format, path, |progress| {
            let now = Instant::now();
            let complete = progress
                .total_bytes
                .is_some_and(|total| progress.downloaded_bytes >= total);
            if !complete
                && last_print
                    .is_some_and(|last| now.duration_since(last) < Duration::from_millis(120))
            {
                return;
            }
            last_print = Some(now);
            render_progress(label, progress);
        })
        .await?;
    eprintln!();
    Ok(summary)
}

fn render_progress(label: &str, progress: DownloadProgress) {
    let speed = progress.bytes_per_second().unwrap_or(0.0);
    match progress.total_bytes {
        Some(total) if total > 0 => {
            let percent = (progress.downloaded_bytes as f64 / total as f64 * 100.0).min(100.0);
            eprint!(
                "\r  {label:<6} {:5.1}%  {} / {}  {}/s",
                percent,
                format_bytes(progress.downloaded_bytes),
                format_bytes(total),
                format_bytes_f64(speed)
            );
        }
        _ => {
            eprint!(
                "\r  {label:<6} {}  {}/s",
                format_bytes(progress.downloaded_bytes),
                format_bytes_f64(speed)
            );
        }
    }
    let _ = std::io::stderr().flush();
}

async fn run_ffmpeg(ffmpeg: &str, args: Vec<OsString>) -> Result<()> {
    let output = tokio::process::Command::new(ffmpeg)
        .args(&args)
        .output()
        .await
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Error::FfmpegNotFound(ffmpeg.to_string())
            } else {
                Error::Io(error)
            }
        })?;

    if !output.status.success() {
        return Err(Error::FfmpegFailed {
            status: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(())
}

fn resolve_output(output: Option<PathBuf>, title: &str, ext: &str) -> PathBuf {
    let default_name = format!("{}.{}", sanitize_filename(title), ext);
    match output {
        Some(path) if path.is_dir() => path.join(default_name),
        Some(path) => path,
        None => PathBuf::from(default_name),
    }
}

fn sibling_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut value = path.as_os_str().to_os_string();
    value.push(suffix);
    PathBuf::from(value)
}

fn normalize_audio_format(value: &str) -> String {
    value.trim().trim_start_matches('.').to_ascii_lowercase()
}

fn sanitize_filename(title: &str) -> String {
    let mut cleaned = String::with_capacity(title.len());
    for character in title.chars() {
        if character.is_control()
            || matches!(
                character,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
            )
        {
            cleaned.push('_');
        } else {
            cleaned.push(character);
        }
    }
    let cleaned: String = cleaned.chars().take(120).collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    if cleaned.is_empty() {
        "video".to_string()
    } else {
        cleaned.to_string()
    }
}

fn pad_trunc(value: &str, width: usize) -> String {
    let truncated: String = value.chars().take(width).collect();
    let length = truncated.chars().count();
    format!("{truncated}{}", " ".repeat(width.saturating_sub(length)))
}

fn format_bytes(bytes: u64) -> String {
    format_bytes_f64(bytes as f64)
}

fn format_bytes_f64(bytes: f64) -> String {
    if !bytes.is_finite() || bytes < 0.0 {
        return "0 o".to_string();
    }
    const UNITS: [&str; 5] = ["o", "Kio", "Mio", "Gio", "Tio"];
    let mut value = bytes;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.2} {}", UNITS[unit])
    }
}

fn format_duration(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let secs = seconds % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_filenames() {
        assert_eq!(sanitize_filename("a/b:c*d?e\"f<g>h|i"), "a_b_c_d_e_f_g_h_i");
        assert_eq!(sanitize_filename("  ...  "), "video");
        assert_eq!(
            sanitize_filename("Rick Astley - Never Gonna Give You Up"),
            "Rick Astley - Never Gonna Give You Up"
        );
    }

    #[test]
    fn formats_durations_and_bytes() {
        assert_eq!(format_duration(65), "1:05");
        assert_eq!(format_duration(3665), "1:01:05");
        assert_eq!(format_bytes(1024), "1.00 Kio");
        assert_eq!(format_bytes(0), "0 o");
    }

    #[test]
    fn parses_user_agent_and_download_modes() {
        let cli = Cli::try_parse_from([
            "ytdl",
            "--user-agent",
            "MonAgent/1.0",
            "--cookies",
            "/tmp/cookies.txt",
            "download",
            "dQw4w9WgXcQ",
            "--video-only",
        ])
        .unwrap();
        assert_eq!(cli.user_agent.as_deref(), Some("MonAgent/1.0"));
        assert_eq!(
            cli.cookies.as_deref(),
            Some(std::path::Path::new("/tmp/cookies.txt"))
        );
        match cli.command {
            Command::Download(args) => assert!(args.video_only),
            other => panic!("unexpected command: {other:?}"),
        }
        assert!(Cli::try_parse_from([
            "ytdl",
            "download",
            "dQw4w9WgXcQ",
            "--cookies",
            "/tmp/cookies.txt",
            "--cookie",
            "SAPISID=abc",
        ])
        .is_err());

        let cli = Cli::try_parse_from([
            "ytdl",
            "formats",
            "dQw4w9WgXcQ",
            "--user-agent",
            "MonAgent/2.0",
        ])
        .unwrap();
        assert_eq!(cli.user_agent.as_deref(), Some("MonAgent/2.0"));

        assert!(Cli::try_parse_from([
            "ytdl",
            "download",
            "dQw4w9WgXcQ",
            "--audio-only",
            "--video-only",
        ])
        .is_err());

        let cli = Cli::try_parse_from([
            "ytdl",
            "playlist",
            "https://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI",
            "--limit",
            "5",
        ])
        .unwrap();
        match cli.command {
            Command::Playlist { limit, .. } => assert_eq!(limit, Some(5)),
            other => panic!("unexpected command: {other:?}"),
        }

        let cli = Cli::try_parse_from([
            "ytdl",
            "search",
            "wonderwall",
            "--type",
            "album",
            "--limit",
            "3",
        ])
        .unwrap();
        match cli.command {
            Command::Search { query, kind, limit } => {
                assert_eq!(query, "wonderwall");
                assert_eq!(kind, Some(SearchKind::Album));
                assert_eq!(limit, Some(3));
            }
            other => panic!("unexpected command: {other:?}"),
        }
        assert!(
            Cli::try_parse_from(["ytdl", "search", "wonderwall", "--type", "inconnu"]).is_err()
        );

        let cli =
            Cli::try_parse_from(["ytdl", "artist-albums", "Pink Floyd", "--limit", "5"]).unwrap();
        match cli.command {
            Command::ArtistAlbums { artist, limit } => {
                assert_eq!(artist, "Pink Floyd");
                assert_eq!(limit, Some(5));
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let cli = Cli::try_parse_from(["ytdl", "album", "MPREb_dsotm"]).unwrap();
        match cli.command {
            Command::Album { album } => assert_eq!(album, "MPREb_dsotm"),
            other => panic!("unexpected command: {other:?}"),
        }
    }
}
