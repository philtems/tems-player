# taa — TeMS Advanced Audio

Codec audio MDCT expérimental (`.taa`), sans dépendance et sans `unsafe`.
Le format est décrit dans [`docs/taa-format-v1.md`](docs/taa-format-v1.md).

## État

Version du crate : **2026.1.2**.

- musique 44,1 / 48 kHz, mono et stéréo, PCM 16 bits ;
- CBR 64, 96, 128 (défaut), 192, 256 et 384 kb/s ;
- blocs longs 1024 et blocs courts 128, fenêtres AAC (alignement centré) ;
- modèle psychoacoustique dans le domaine MDCT : pré-écho temporel long et
  court, ATH ajustée par loudness, analyse des blocs courts sur les 8 fenêtres
  et correction M/S des seuils ;
- M/S total, intensité stéréo, tilt spectral, lissage des scalefactors et
  réallocation par bande en stéréo ;
- PNS disponible mais désactivé par défaut (moins bon à l'écoute à 64/96) ;
- range coder binaire adaptatif ;
- TNS d'ordre 4 sur les trames longues, actif par défaut ;
- profil 3 « léger » (`--light`) : 128 kb/s et plus, trames longues
  uniquement, M/S pleine bande, TNS optionnel, codage scalaire, sans PNS,
  intensité, réservoir, PVQ ni post-traitements décodeur ;
- profil 4 « stéréo paramétrique » (`--ps`) : 64 kb/s stéréo uniquement, PS
  sur trames longues (ILD/ICC par groupe de bandes, side décorrélé
  synthétisé), repli stéréo scalaire sur trames courtes ;
- profil 5 « SBR » (`--sbr`) : 64/96/128 kb/s mono ou stéréo, cœur à demi
  fréquence (22,05/24 kHz) et extension QMF de bande haute inspirée de
  mp3PRO.
- Le format est en version 1 ; les flux v0 ne sont pas décodés.

Un comparatif de fidélité par débit (extraits d'une minute) est disponible
dans [`docs/benchmark-2026.1.0.md`](docs/benchmark-2026.1.0.md). Un comparatif
des modes et profils à 64 kb/s, dont le profil 4 PS, sur quatre extraits réels
de 30 s est dans [`docs/benchmark-64-ps.md`](docs/benchmark-64-ps.md). Un
comparatif du profil 5 SBR à 64/96/128 kb/s est dans
[`docs/benchmark-sbr.md`](docs/benchmark-sbr.md).

### Nouveautés 2026.1.0

- post-traitements décodeur par défaut à 64 et 96 kb/s : spreading, folding,
  anti-collapse, sur trames longues et courtes ;
- options expérimentales `--hole-fill`, `--spread`, `--fold`,
  `--anti-collapse`, `--short-post` et profil 1 `--pvq` ;
- `taa import` pour MP3/AAC/FLAC/Opus/Vorbis via `ffmpeg`/`ffprobe` ;
- PVQ gain/forme étudié (voir [`docs/pvq-rd-study.md`](docs/pvq-rd-study.md)) ;
  les essais n'ont pas dépassé le scalaire et ne sont pas activés par défaut.

### Nouveautés 2026.1.1

- profil 3 léger (`--light`, `EncodeConfig::with_lightweight`) pour les
  systèmes aux ressources limitées : 128..384 kb/s, trames longues uniquement,
  M/S pleine bande, TNS optionnel, codage scalaire, sans PNS/intensité/PVQ/
  réservoir ni post-traitements décodeur ;
- encodeur léger simplifié (pas de réparation par bande ni de réallocation
  stéréo) ;
- profil 4 stéréo paramétrique expérimental (`--ps`,
  `EncodeConfig::with_parametric_stereo`) : 64 kb/s stéréo uniquement, cues
  ILD/ICC au-dessus de 3 kHz, side basse fréquence codé explicitement,
  repli stéréo scalaire pour les trames courtes et les contenus inadaptés ;
- profil 5 SBR expérimental (`--sbr`, `EncodeConfig::with_sbr`) : 64, 96 et
  128 kb/s mono/stéréo, cœur TAA à demi fréquence et SBR QMF 32/64 bandes
  inspiré de mp3PRO (enveloppes, bruit, rotation de phase par groupes).

## Bibliothèque

Le crate accepte soit un flux WAV, soit du PCM brut entrelacé (`i16`). Les deux
chemins produisent exactement le même bitstream.

### WAV

```rust
use taa::{decode_wav, encode_wav};

let mut taa = Vec::new();
encode_wav(&wav_bytes[..], &mut taa, 128_000).expect("encode");

let mut wav = Vec::new();
decode_wav(&taa[..], &mut wav).expect("decode");
```

### PCM brut

`encode_pcm` prend des échantillons entrelacés `L, R, L, R, ...` et un
`PcmFormat` (fréquence et nombre de canaux). `decode_pcm` écrit du PCM 16 bits
signé little-endian entrelacé et renvoie un `PcmInfo` :

```rust
use taa::{decode_pcm, encode_pcm, PcmFormat};

let format = PcmFormat::new(48_000, 2);
let mut taa = Vec::new();
encode_pcm(&samples, format, 192_000, &mut taa).expect("encode");

let mut pcm = Vec::new();
let info = decode_pcm(&taa[..], &mut pcm).expect("decode");
assert_eq!(info.sample_rate, 48_000);
assert_eq!(info.channels, 2);
assert_eq!(info.total_samples(), samples.len() as u64);
```

### Paramètres d'encodage

`EncodeConfig` regroupe les réglages. Les valeurs par défaut sont 128 kb/s,
détection d'attaque, essai M/S, intensité, TNS et réallocation par bande
activés. Un tilt spectral et un lissage des scalefactors sont appliqués
automatiquement à 64/96/128 kb/s ; le PNS est disponible mais désactivé par
défaut. `with_lightweight(true)` sélectionne le profil 3 (128 kb/s minimum) :
les blocs courts, le PNS, l'intensité, la réallocation par bande, le PVQ, le
réservoir et les post-traitements sont alors désactivés ou ignorés.
`with_parametric_stereo(true)` sélectionne le profil 4 (64 kb/s stéréo
uniquement) : PS sur les trames longues, repli stéréo scalaire sur les trames
courtes. `with_sbr(true)` sélectionne le profil 5 (64, 96 ou 128 kb/s, mono
ou stéréo) : cœur à demi fréquence et SBR QMF. Un simple `u32` est accepté
comme raccourci pour le débit.

```rust
use taa::{encode_wav, EncodeConfig};

let config = EncodeConfig::new(96_000)
    .with_block_switching(false)
    .with_stereo_ms(false)
    .with_pns(true)
    .with_intensity_stereo(false);
encode_wav(&wav_bytes[..], &mut taa, config).expect("encode");
```

Les fréquences d'échantillonnage sont limitées à 44,1 et 48 kHz, les canaux à
1 ou 2, et les débits à 64, 96, 128, 192, 256 ou 384 kb/s. Une valeur hors
plage est rejetée avant l'écriture.

### Progression

Les variantes `*_with_progress` appellent une fermeture après chaque trame :

```rust
use taa::{encode_pcm_with_progress, EncodeStatus, PcmFormat};

encode_pcm_with_progress(
    &samples,
    PcmFormat::new(44_100, 2),
    128_000,
    &mut taa,
    |s: &EncodeStatus| eprintln!("{:.1} %", s.percent()),
).expect("encode");
```

`EncodeStatus` et `DecodeStatus` fournissent `progress`/`percent`,
`samples_encoded`/`samples_decoded`, `frames_encoded`/`frames_decoded`,
`bytes_written`/`bytes_read`, `duration_seconds`, `bitrate_kbps`,
`compression_ratio` et `is_complete`. Un rappel initial (0 %) précède la
première trame et un rappel final (100 %) suit la dernière.

## Ligne de commande

```text
taa encode entree.wav sortie.taa [-b 128] [--no-short-blocks] [--no-ms]
                                   [--pns] [--no-intensity] [--no-per-band] [--no-tns]
                                   [--pvq] [--reservoir] [--light] [--ps] [--sbr]
taa encode entree.pcm sortie.taa --raw 48000 2 [-b 192]
taa decode entree.taa sortie.wav [--no-spread] [--no-fold] [--no-anti-collapse]
taa decode entree.taa sortie.wav [--short-post]
taa decode entree.taa sortie.pcm --raw
taa import entree.mp3 sortie.taa [--auto|--manual] [-b 192]
```

## Import MP3 / AAC / FLAC / Opus / Vorbis

`taa import` décode la source par `ffmpeg`/`ffprobe`, puis l'encode en TAA.
Le crate reste sans dépendance : les outils externes ne servent qu'à cette
commande.

```text
taa import entree.flac sortie.taa
taa import entree.mp3 sortie.taa --auto
taa import entree.opus sortie.taa --manual -b 192 --tilt 12 --no-tns
taa import entree.m4a sortie.taa --dry-run
```

Le mode **auto** (défaut) :

- conserve 44,1 ou 48 kHz (resampling via ffmpeg sinon) ;
- garde le mono, ou passe en mono si les deux canaux sont identiques ;
- choisit le débit : FLAC/ALAC → 192 kb/s stéréo ou 128 kb/s mono ; source
  lossy → un cran au-dessus du débit source (64→96, 96→128, 128→192,
  192→256, au-delà→384) pour limiter la perte de génération ;
- active blocs courts, M/S, intensité (≤ 96 kb/s), TNS et allocation par
  bande ; PNS désactivé.

Le mode **manuel** accepte tous les réglages :

```text
--sample-rate 44100|48000   --channels 1|2
-b/--bitrate 64|96|128|192|256|384
--no-short-blocks  --no-ms  --pns  --no-intensity  --no-per-band  --no-tns
--pvq  --reservoir  --light  --tilt N  --smoothing none|median7|median7round2
--manual  --auto  --dry-run
```

`--dry-run` affiche les paramètres choisis sans encoder. La source complète
est décodée en mémoire avant l'encodage.

### Hole filling fin (expérimental)

Le décodeur peut remplir les trous spectraux **entre** coefficients non nuls
avec un bruit de faible niveau, sans coût binaire. Désactivé par défaut :

```text
taa decode entree.taa sortie.wav --hole-fill 0.10,24,8,0.15
```

Paramètres : `alpha` (fraction du voisin le plus faible, 0..1), `cutoff`
première bande traitée, `max_run` longueur maximale d'un trou, `delta_cap`
plafond en fraction du pas de quantification. Sur le corpus d'une minute,
α=0,05 coûte ~0,05–0,11 point de fidélité, α=0,15 ~0,5–0,9 point.

### Spreading décorrélant

Le décodeur peut étaler les bandes hautes parcimonieuses avec une rotation
orthogonale inspirée de `exp_rotation` de CELT, pour casser les raies isolées
entendues comme des « oiseaux ». Sans changement de format :

Le spreading est **activé par défaut à 64 et 96 kb/s** sur les trames longues
et courtes, avec le réglage `3,8000,0.05`. Il est désactivé au-delà. Pour le
couper ou le régler :

```text
taa decode entree.taa sortie.wav --no-spread
taa decode entree.taa sortie.wav --spread 3,8000,0.05
```

Paramètres : `level` (1..3), `cutoff` en Hz, densité maximale de coefficients
non nuls, puis éventuellement largeur minimale et magnitude quantifiée
maximale (`--spread 3,8000,0.1,8,2`). Les bandes denses ou dominées par une
raie forte sont laissées intactes.

L'écoute A/B sur quatre extraits à 64 kb/s préfère ce traitement : moins
d'« oiseaux », sans souffle ni défaut audible ajouté. Le variant plus large
`3,8000,0.1` avait été préféré en premier, mais `3,8000,0.05` fait aussi bien
à l'écoute pour un coût objectif plus faible. Coût de l'option par défaut :
−0,36 point à 64 kb/s et −0,46 à 96 kb/s.

L'indice de fidélité ne voit pas le gain : il somme l'erreur par bande, alors
que la rotation change sa répartition intra-bande. C'est un post-traitement
perceptif, pas une reconstruction fidèle ; le spreading du futur PVQ, lui,
étalera l'erreur de quantification en laissant le signal proche.

### Folding des bandes à zéro bit

Les bandes inactives (tous les coefficients quantifiés à zéro) peuvent être
remplies avec la forme d'un segment spectral plus grave, copiée avec des
inversions de signe déterministes et renormalisée. C'est l'idée du folding de
CELT, adaptée au fait que TAA ne code pas d'énergie par bande inactive : le
niveau cible est une fraction de l'énergie du donneur, plafonnée par le pas de
quantification de la bande. Il est **activé par défaut à 64 et 96 kb/s** sur
les trames longues et courtes avec `0.1,8000`, et désactivé au-delà :

```text
taa decode entree.taa sortie.wav --no-fold
taa decode entree.taa sortie.wav --fold 0.2,8000
```

Paramètres : `alpha` (fraction d'énergie du donneur, 0..1), `cutoff` en Hz,
puis éventuellement nombre de segments recherchés et largeur minimale
(`--fold 0.1,8000,4,8`). Sur les quatre extraits, le coût objectif est
d'environ 0,15 point à 64 kb/s et 0,16 à 96 kb/s pour `0.1,8000`, et
0,39/0,45 point pour `0.2,8000`, **en plus** du spreading par défaut. L'écoute
A/B a confirmé que `0.1,8000` apporte un gain sur les trous sans défaut
audible ; c'est le réglage retenu. Combiné au spreading, le coût total est
d'environ 0,51 point à 64 kb/s et 0,62 à 96 kb/s.

### Anti-collapse des transitoires

Sur les trames courtes, une fenêtre peut perdre tous ses coefficients dans une
bande alors que les fenêtres voisines gardent de l'énergie. L'anti-collapse
remplit ces créneaux « effondrés » avec un bruit déterministe de faible niveau,
uniquement si la bande reste active dans la majorité des fenêtres. Il est
**activé par défaut à 64 et 96 kb/s** avec `0.3,4000`, et désactivé au-delà :

```text
taa decode entree.taa sortie.wav --no-anti-collapse
taa decode entree.taa sortie.wav --anti-collapse 0.5,4000
```

Paramètres : `alpha` (fraction de l'énergie moyenne des fenêtres actives,
0..1), `cutoff` en Hz, puis éventuellement largeur minimale
(`--anti-collapse 0.3,4000,4`). Sur les quatre extraits, le coût objectif est
d'environ 0,02 point à 64 kb/s et 0,02 à 96 kb/s pour `0.3,4000`, et
0,05/0,04 point pour `0.5,4000`. L'écoute A/B a confirmé un léger mieux sur
les attaques sans défaut audible ; `0.3,4000` est retenu. Combiné au spreading
et au folding, le coût total est d'environ 0,53 point à 64 kb/s et 0,64 à
96 kb/s.

### Extension spreading/folding aux trames courtes

Le spreading et le folding s'appliquent aussi aux trames courtes à 64 et
96 kb/s, en complément de l'anti-collapse. C'est le réglage `both` validé à
l'écoute comme très légèrement supérieur aux variantes séparées :

```text
taa decode entree.taa sortie.wav --no-short-post
taa decode entree.taa sortie.wav --short-post
```

Sur le corpus d'une minute, le coût objectif est très faible : environ
−0,07 point à 64 kb/s et −0,05 à 96 kb/s pour les deux réunis. Avec tous les
post-traitements par défaut, le coût total par rapport à 2026.0.9 est
d'environ 0,60 point à 64 kb/s et 0,69 à 96 kb/s.

### Réservoir de bits (expérimental)

Le profil 2 permet à une trame d'emprunter les octets non utilisés des trames
précédentes. Chaque trame porte un `main_data_begin` de 10 bits (1 octet
d'extension) qui pointe jusqu'à 1023 octets en arrière dans un flux continu de
données principales. Le décodeur conserve une fenêtre glissante de ces octets
et décode chaque trame depuis ce tampon. Désactivé par défaut :

```text
taa encode entree.wav sortie.taa -b 64 --reservoir
```

Le réservoir n'est pas compatible avec le profil 1 (`--pvq`) et produit un
flux en profil 2, non décodable par une version antérieure. Sur le corpus
d'une minute, avec les post-traitements par défaut :

| Débit | Scalaire | Réservoir | Écart |
|---|---:|---:|---:|
| 64 kb/s | 50,10 % | **50,38 %** | +0,28 |
| 96 kb/s | 72,13 % | **72,42 %** | +0,29 |
| 128 kb/s | 87,83 % | **88,02 %** | +0,19 |

Le gain est modeste mais régulier ; l'écoute A/B sur les transitoires doit
confirmer avant une éventuelle activation par défaut. Un flux avec réservoir
demande un pré-roll de décodage (jusqu'à ~1023 octets de données principales)
et n'est plus totalement indépendant trame par trame.

### PVQ-lite (expérimental)

Le profil 1 du conteneur recode les vecteurs `q` déjà quantifiés avec un
codage combinatoire (norme L1, composition des magnitudes, signes), au lieu
du codage scalaire coefficient par coefficient. La reconstruction est
identique ; le mode est choisi par fenêtre et retombe sur le scalaire quand
le vecteur n'est pas représentable. Désactivé par défaut :

```text
taa encode entree.wav sortie.taa -b 64 --pvq
taa import entree.flac sortie.taa --manual -b 96 --pvq
```

Un fichier en profil 1 n'est pas décodable par une version antérieure ; le
profil 0 reste le format par défaut et le seul recommandé. Mesuré sur le
corpus d'une minute, le PVQ-lite est neutre à très légèrement négatif
(−0,05 à −0,06 point de fidélité à 64/96/128 kb/s) : le code scalaire
adaptatif reste meilleur, car il exploite déjà la distribution des
coefficients. Le module est conservé comme base ; les essais de PVQ
gain/forme (profil 2) n'ont pas dépassé le scalaire non plus, voir
[`docs/pvq-rd-study.md`](docs/pvq-rd-study.md).

### Profil 3 — léger

Le profil 3 est un profil de flux supplémentaire destiné aux systèmes avec peu
de ressources ou qui privilégient la simplicité du décodeur. Il n'accepte que
les débits 128, 192, 256 et 384 kb/s, en 44,1/48 kHz, mono ou stéréo :

- trames longues uniquement (pas de blocs courts ni de détection d'attaque) ;
- M/S pleine bande sur un seul bit, sans M/S partiel ;
- quantification scalaire, scalefactors DPCM et range coder binaire adaptatif ;
- TNS d'ordre 4 optionnel sur les trames longues ;
- aucun PNS, intensité stéréo, PVQ, réservoir de bits ni post-traitement
  décodeur (spreading, folding, anti-collapse, hole-fill).

Le bitstream du profil 3 omet les champs et symboles correspondants, afin
qu'un décodeur léger n'ait pas à parser les outils bas débit. Les trames
restent indépendantes et le champ `profile` du conteneur vaut `3`. Les
profils 0, 1 et 2 restent inchangés, le profil 0 restant le format par défaut.

```text
taa encode entree.wav sortie.taa --light -b 128
taa import entree.flac sortie.taa --manual --light -b 192
```

À l'encodage, le profil 3 évite la réparation par bande et la réallocation
stéréo : l'allocation se limite à la forme psychoacoustique et à la recherche
de l'offset global, avec un essai L/R ou M/S pleine bande. Les options
`--pvq` et `--reservoir` sont incompatibles avec `--light`.

## Feuille de route

Les évolutions envisagées sont décrites dans
[`docs/taa-format-v1.md`](docs/taa-format-v1.md), section 19 :

1. remplissage de bruit fin dans les trous spectraux (prototype livré, option
   `--hole-fill`) ;
2. réservoir de bits (format v2) — prototype expérimental en profil 2 livré,
   validation à l'écoute en cours ;
3. PVQ limité sur sous-bandes (v2) — PVQ-lite en profil 1 expérimental et
   essais gain/forme non retenus pour l'instant ;
4. PVQ complet, VBR et mode parole (long terme). Les profils 4 (PS) et 5
   (SBR) sont des prototypes expérimentaux.

La version 2026.1.1 ajoute le profil 3 léger ; le réservoir de bits et le
PVQ-lite restent expérimentaux.

## Licence

GPL-2.0-or-later.
