# ytdl

Crate Rust indépendant pour lister les formats disponibles et télécharger des vidéos ou de l'audio depuis YouTube, en bibliothèque asynchrone (`tokio`) et en CLI console.

Le crate ne dépend pas de `yt-dlp` et ne l'invoque pas. Il implémente directement l'appel InnerTube `player` avec des profils de clients non authentifiés (`visionos`, puis `ios_producer` en repli), et un profil authentifié (`tv_downgraded`) lorsque des cookies sont fournis. Les formats chiffrés (`signatureCipher`) ou soumis au paramètre `n` sont résolus avec le solveur JavaScript vendu dans `src/assets/` (issu de `yt-dlp/ejs`), exécuté par un runtime externe (Deno recommandé, Node.js ou Bun en repli).

## Limites du MVP

- Vidéos publiques uniquement par défaut ; l'authentification par cookies permet de contourner la vérification « Sign in to confirm you're not a bot » et d'accéder à son propre contenu (voir [Authentification par cookies](#authentification-par-cookies)).
- Pas de playlists, chaînes, live, sous-titres ni chapitres.
- Les formats SABR sans URL, DRM ou OTF sont ignorés et comptés dans `VideoInfo::skipped_formats`. Les formats `signatureCipher` et `n` sont résolus si un runtime JavaScript est disponible (voir [Challenges JavaScript](#challenges-javascript)).
- Pas de reprise de téléchargement ; la progression est exposée par callback.
- La bibliothèque fournit les flux séparés (vidéo seule, audio seul, muxé). La fusion et la conversion audio sont faites par le CLI via `ffmpeg`.

## Bibliothèque

```rust
use ytdl::{Client, Result};

#[tokio::main]
async fn main() -> Result<()> {
    let client = Client::new()?;
    // Ou avec un User-Agent personnalisé :
    // let client = Client::with_user_agent("MonAgent/1.0")?;
    let info = client.video_info("https://www.youtube.com/watch?v=dQw4w9WgXcQ").await?;

    println!("{} — {} ({} formats)", info.title, info.author, info.formats.len());
    for format in &info.formats {
        println!("{format}");
    }

    let video = info.best_video_in_container("mp4").expect("vidéo mp4");
    let audio = info.best_audio_in_container("mp4").expect("audio m4a");

    client
        .download_format_with_progress(video, "video.mp4", |p| {
            if let Some(ratio) = p.fraction() {
                eprintln!("{:>5.1}%", ratio * 100.0);
            }
        })
        .await?;
    client.download_format(audio, "audio.m4a").await?;
    Ok(())
}
```

Sélecteurs utiles sur `VideoInfo` : `format_by_itag`, `best_video`, `best_video_in_container`, `best_audio`, `best_audio_in_container`, `best_muxed`, `audio_formats`, `video_formats`, `muxed_formats`.

### Playlists

```rust
let playlist = client
    .playlist_info("https://www.youtube.com/playlist?list=PL...")
    .await?;

println!("{} — {} éléments", playlist.title, playlist.items.len());
for item in &playlist.items {
    println!("{} {} ({:?}s)", item.index.unwrap_or(0), item.title, item.duration_seconds);
    // Plus tard, pour télécharger un élément précis :
    // let info = client.video_info(&item.watch_url()).await?;
}

// Ou seulement les N premiers éléments :
let first_five = client.playlist_info_limited(url, 5).await?;
```

`PlaylistInfo` expose `id`, `title`, `author`, `channel_id`, `description`, `video_count`, `view_count`, `thumbnail_url`, `items`, `skipped_items`, `client`. Chaque `PlaylistItem` expose `video_id`, `title`, `author`, `channel_id`, `duration_seconds`, `index`, `view_count`, `thumbnail_url`, `is_playable`, ainsi que `watch_url()`. `playlist_info` suit automatiquement les pages de continuation ; aucun média n'est téléchargé.

### Recherche YouTube Music

```rust
let results = client.search("wonderwall").await?;

for song in results.songs() {
    println!("Titre    : {} — {}", song.title, song.artists.join(", "));
    if let Some(url) = song.watch_url() {
        println!("Vidéo    : {url}");
    }
    if let Some(album) = &song.album {
        println!("Album    : {album}");
    }
}
for album in results.albums() {
    println!("Album    : {} ({:?}) — {}", album.title, album.year, album.artists.join(", "));
}
for artist in results.artists() {
    println!("Artiste  : {} ({:?})", artist.title, artist.browse_id);
}

// Filtre générique :
let only_albums: Vec<_> = results.filter(SearchKind::Album).collect();

// Pour obtenir davantage de résultats d'un type précis (ex. 20 albums) :
let albums = client.search_filtered("Pink Floyd", SearchKind::Album, 20).await?;
```

`Client::search` effectue une recherche mixte unique sur `music.youtube.com` (client InnerTube `WEB_REMIX`, endpoint `search`) et renvoie la première page ; tous les types sont classés côté client dans `SearchResults::items` via `SearchItem::kind` (`SearchKind::Song`, `Video`, `Album`, `Artist`, `Playlist`, `Other`). Les helpers `songs()`, `videos()`, `albums()`, `artists()`, `playlists()` et `filter(kind)` filtrent localement sans nouvelle requête réseau.

La recherche mixte YouTube Music ne pagine pas et ne renvoie que quelques éléments par catégorie (par exemple 4 albums). `search_filtered(query, kind, n)` commence par cette recherche mixte, filtre côté client, puis suit les jetons de continuation du rayon concerné ; s'il en manque encore, il effectue une requête avec le paramètre `params` du type (comme les onglets de la page web) et continue de classer/filtrer côté client jusqu'à `n` éléments. `search_limited(query, n)` suit les continuations des rayons disponibles dans la recherche mixte.

Chaque `SearchItem` expose `kind`, `title`, `video_id`, `browse_id`, `artists`, `album`, `duration_seconds`, `year`, `thumbnail_url`, ainsi que `watch_url()` et `browse_url()`. Aucun média n'est téléchargé ; un titre ou une vidéo peut être passé à `video_info`/`download_format`.

### Albums d'un artiste et pistes d'un album

```rust
// Tous les albums d'un artiste (nom, browseId UC.../MPLA... ou URL de chaîne)
let albums = client.artist_albums("Pink Floyd").await?;
println!("{} — {} albums", albums.artist_name.as_deref().unwrap_or("-"), albums.albums.len());
for album in &albums.albums {
    println!("{} {} {:?} {}", album.browse_id, album.title, album.year, album.album_type.as_deref().unwrap_or("-"));
}

// Les albums suivent les pages de continuation YouTube Music ; on peut aussi
// enchaîner depuis un identifiant déjà obtenu :
let limited = client.artist_albums_by_id_limited(&albums.artist_browse_id, 10).await?;

// Toutes les pistes d'un album, dans l'ordre (id MPRE..., URL /browse/MPRE... ou nom)
let album = client.album_info(&albums.albums[0].browse_id).await?;
for track in &album.tracks {
    println!("{:>2}. {} ({}) — {}", track.index.unwrap_or(0), track.title, track.watch_url(), track.artists.join(", "));
}
```

`ArtistAlbums` expose `artist_browse_id`, `artist_name`, `albums` (`AlbumSummary` avec `browse_id`, `title`, `artists`, `album_type`, `year`, `thumbnail_url`), `skipped_albums` et `client`. `AlbumInfo` expose `browse_id`, `title`, `artists`, `album_type`, `year`, `track_count`, `duration_seconds`, `thumbnail_url`, `description`, `tracks`, `skipped_tracks` et `client`. Chaque `AlbumTrack` expose `video_id`, `index`, `title`, `artists`, `duration_seconds`, `thumbnail_url` et `watch_url()` ; les pistes sont dans l'ordre de l'album et les continuations sont suivies automatiquement. Les variantes `*_by_id` permettent d'enchaîner avec les `browse_id` de `SearchResults`/`ArtistAlbums` sans refaire de recherche.

`Client::with_user_agent(ua)` configure le User-Agent utilisé pour les requêtes InnerTube et les téléchargements. YouTube pouvant refuser un User-Agent incompatible avec le profil client utilisé pour l'extraction, les User-Agent par défaut des profils restent recommandés.

## Authentification par cookies

Lorsque YouTube répond `LOGIN_REQUIRED` / « Sign in to confirm you're not a bot », le client peut envoyer les cookies d'une session YouTube connectée :

```rust
let client = Client::new()?
    .with_cookie_file("cookies.txt")?; // format Netscape exporté par un navigateur
// ou directement :
let client = Client::new()?
    .with_cookies("SAPISID=...; __Secure-3PSID=...; SID=...")?;
assert!(client.is_authenticated());
```

En CLI, `--cookies` et `--cookie` sont des options globales :

```bash
# Fichier Netscape cookies.txt exporté depuis le navigateur
cargo run --offline -- --cookies cookies.txt download URL -o out.webm

# En-tête Cookie brut
cargo run --offline -- --cookie 'SAPISID=...; __Secure-3PSID=...; SID=...' formats URL
```

Les cookies ne sont envoyés qu'aux origines `youtube.com` (y compris `music.youtube.com`). Si un cookie `SAPISID` ou `__Secure-3PAPISID` est présent, un en-tête `Authorization: SAPISIDHASH ...` est généré automatiquement par origine pour les requêtes InnerTube. Dans ce cas, l'extraction utilise le profil client compatible avec les cookies (`tv_downgraded`) au lieu des profils anonymes (`visionos`, `ios_producer`), qui renvoient `400 Bad Request` lorsqu'on leur envoie une session connectée. Si les profils authentifiés échouent (par exemple sans runtime JavaScript), le client réessaie les profils anonymes sans cookies pour les vidéos publiques. Pour `tv_downgraded`, le crate résout à chaque extraction l'URL du player JavaScript (`tcl`) depuis la page TV, récupère son `signatureTimestamp` et l'envoie dans la requête `player` ; le JS et le script préprocessé sont mis en cache par URL de player (et non par simple profil, car YouTube fait tourner rapidement plusieurs versions du player). Si YouTube répond `UNPLAYABLE` / « The page needs to be reloaded », le cache du profil est invalidé et la requête est rejouée automatiquement avec un player frais. Le fichier contient des identifiants sensibles : conservez-le avec des permissions restrictives (`chmod 600`).

### Challenges JavaScript

YouTube renvoie pour les clients authentifiés des URLs protégées par `signatureCipher` ou un paramètre `n`. Le crate embarque le solveur de `yt-dlp/ejs` (`yt.solver.core.js`, `meriyah` et `astring`) et l'exécute dans le runtime JavaScript disponible, dans cet ordre de préférence :

1. **Deno** (recommandé, choix par défaut de yt-dlp) : exécuté sans aucune permission système (ni fichiers, ni réseau, ni variables d'environnement).
2. **Node.js** : avec `--permission` / `--experimental-permission` si la version le supporte (Node 20+ ; les anciennes versions n'ont pas de bac à sable).
3. **Bun** : en repli.

Installez `deno` dans le `PATH` (ou définissez `YTDL_JS_RUNTIME=/chemin/vers/deno`) pour bénéficier du mode le plus sûr. Le runtime est appelé uniquement lorsqu'un format nécessite la résolution d'un challenge ; le script joueur préprocessé est mis en cache en mémoire par URL de player. Le code du joueur YouTube n'est jamais exécuté dans le processus de l'application.

### Login par WebView (`ytdl-login`)

Le crate séparé `ytdl-login` (membre du workspace) ouvre une fenêtre WebView système (`wry` + `tao`) sur la page de connexion YouTube, attend la fin du login utilisateur, puis récupère les cookies de session (y compris `HttpOnly`) et renvoie un `Auth` :

```rust
let auth = ytdl_login::login_youtube()?; // bloque le thread courant
let client = ytdl::Client::new()?.with_auth(auth);
let info = client.video_info(url).await?;
```

Options personnalisables avec `LoginOptions` :

```rust
use std::time::Duration;
use ytdl_login::{login_youtube_with, LoginOptions};

let auth = login_youtube_with(
    LoginOptions::default()
        .with_title("Connexion YouTube")
        .with_size(1100.0, 800.0)
        .with_timeout(Some(Duration::from_secs(300)))
        // Optionnel si Google refuse le User-Agent par défaut de la WebView :
        // .with_user_agent("Mozilla/5.0 ...")
)?;
let client = ytdl::Client::new()?.with_auth(auth);
```

`login_youtube` doit être appelé sur le thread principal de l'application et bloque jusqu'à la connexion, la fermeture de la fenêtre ou le timeout. Par défaut la session WebView est éphémère (`incognito: true`) afin que les cookies ne soient pas ensuite utilisés/rotationnés par une fenêtre restée ouverte. Le CLI conserve le fallback `--cookies` / `--cookie`, sans dépendance WebView.

Pour une application hôte sans dépendance GTK (par exemple `egui`), utiliser le binaire dédié qui écrit les cookies au format Netscape et se termine :

```bash
cargo run --offline -p ytdl-login --bin ytdl-login -- /chemin/vers/cookies.txt
```

L'application hôte lance ce binaire dans un processus séparé puis charge le fichier avec `Client::with_cookie_file` : fermer la fenêtre de login ne peut pas fermer l'application hôte, et les boucles d'événements GTK et `egui`/`winit` ne partagent pas le même processus. En cas d'échec ou d'annulation, le binaire renvoie un code non nul et l'application ne doit pas remplacer le fichier existant. Le fichier est écrit avec des permissions `0600` sous Unix.

Prérequis système de la WebView : WebKitGTK + GTK3 sous Linux (paquets de développement pour la compilation), WebView2 sous Windows, WKWebView sous macOS.

## CLI

```bash
cargo run --offline -- formats 'https://www.youtube.com/watch?v=dQw4w9WgXcQ'

# Lister les éléments d'une playlist (sans téléchargement), avec limite optionnelle
cargo run --offline -- playlist 'https://www.youtube.com/playlist?list=PL...'
cargo run --offline -- playlist 'https://www.youtube.com/playlist?list=PL...' --limit 10

# Rechercher sur YouTube Music (résultats mixtes, filtrage côté client)
cargo run --offline -- search 'wonderwall'
cargo run --offline -- search 'oasis' --type album --limit 5
cargo run --offline -- search 'oasis' --type song --limit 10
cargo run --offline -- search 'oasis' --type artist

# Lister tous les albums d'un artiste (nom, browseId ou URL)
cargo run --offline -- artist-albums 'Pink Floyd'
cargo run --offline -- artist-albums 'Pink Floyd' --limit 5

# Afficher les pistes d'un album dans l'ordre (nom, browseId MPRE... ou URL)
cargo run --offline -- album 'Pink Floyd The Dark Side of the Moon'
cargo run --offline -- album MPREb_...

# Meilleure vidéo + meilleur audio (défaut : VP9/Opus prioritaires), fusionnée avec ffmpeg
cargo run --offline -- download 'https://www.youtube.com/watch?v=dQw4w9WgXcQ' -o out.webm

# Paire webm (vp9 + opus)
cargo run --offline -- download URL --container webm -o out.webm

# Paire mp4 (h264 + aac)
cargo run --offline -- download URL --container mp4 -o out.mp4

# Meilleure vidéo seule (sans audio, aucun ffmpeg nécessaire)
cargo run --offline -- download URL --video-only -o video.mp4

# Meilleur audio seul dans son conteneur natif (Opus prioritaire, repli AAC)
cargo run --offline -- download URL --audio-only -o audio.webm

# Extraction du meilleur audio puis conversion mp3 via ffmpeg
cargo run --offline -- download URL --audio-format mp3 -o audio.mp3

# Formats explicites par itag
cargo run --offline -- download URL --video-itag 137 --audio-itag 140 -o out.mp4
cargo run --offline -- download URL --itag 18 -o video.mp4

# Conserver les flux séparés téléchargés
cargo run --offline -- download URL --keep-streams

# Définir le User-Agent (valable pour formats et download)
cargo run --offline -- --user-agent 'MonAgent/1.0' download URL -o out.mp4
cargo run --offline -- --user-agent 'MonAgent/1.0' formats URL
```

Sélection automatique :
- sans option : meilleure vidéo (VP9 prioritaire, repli H.264) + meilleur audio (Opus prioritaire, repli AAC), fusionnés par `ffmpeg` ; la sortie est `.webm` si les deux flux sont WebM, `.mkv` sinon ;
- `--video-only` (alias `--video`) : meilleur flux vidéo seul, sans audio ;
- `--audio-only` (alias `--audio`) : meilleur flux audio seul ;
- `--container auto|mp4|webm` (`auto` par défaut) choisit le conteneur préféré pour la sélection automatique ; `mp4` force H.264/AAC et `webm` force VP9/Opus quand ils sont disponibles ;
- `--video-itag`, `--audio-itag` ou `--itag` permettent de forcer des formats précis.

Options principales : `--user-agent`, `--cookies`, `--cookie`, `-o/--output`, `--itag`, `--video-itag`, `--audio-itag`, `--container auto|mp4|webm`, `--video-only`, `--audio-only`, `--audio-format`, `--keep-streams`, `--ffmpeg`.

Pour `search`, `--type` accepte `song`, `video`, `album`, `artist`, `playlist` ou `other` (le filtrage reste fait localement ; avec `--type`, 20 résultats sont récupérés par défaut et la commande va chercher les pages suivantes si besoin) et `--limit` limite le nombre de lignes affichées. Sans `--type`, la recherche mixte renvoie les résultats de sa première page, YouTube ne paginant pas ce mode.

`--audio-format` fonctionne aussi avec `--itag` (un format audio ou muxé) et `--audio-itag`.

## Tests

```bash
cargo test --offline
```

Les tests unitaires couvrent l'extraction d'identifiant, le parsing des réponses `player`, la classification des codecs et la sélection des formats. Le téléchargement réseau n'est pas testé automatiquement.
