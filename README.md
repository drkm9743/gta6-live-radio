# GTA VI Live Radio

**An internet radio stream, played by the game as one of its own stations.** Get in a car, tune to the
station and the stream plays inside the game's own audio. The game still treats it as its radio: volume,
muffled sound inside the car, and it pauses when you change station or leave the car. Optionally, the
station's logo on the radio wheel can be swapped too.

For **VIctory and its forks** (the compatibility layer that runs your own Xbox Series dump of GTA VI on
Windows). Tested on VIcious-Scarlett (RTX 3060 Laptop) with a station built on AzuraCast. The patch also
applies cleanly to Marvisak/VIctory, scarlet-fps, foxhound and VIctory-Slim_Shady: their audio decoder file
is identical. Not run on those yet.

Also for **[bandaid](https://github.com/dasidk/bandaid)** and **[VODKA](https://github.com/skuza-oss/vodka)**: see
[bandaid](#bandaid) and [VODKA](#vodka) below.

> This package holds no game files, audio or keys. Everything is read from **your own** dump.

## How it works

The game's Opus audio packets go through the layer's own audio decoder (`victory-hle/src/modules/apu.rs`).

- **The index.** `radioindex` reads every clip of the chosen station out of your `audio.rpf` (its songs,
  idents and ads, from SixFM's station data) and writes a 64-bit hash of each packet. Most stations share the
  same ads, so those are kept apart: they count as the station only straight after its own audio, and other
  stations' ad breaks are left alone.
- **Spotting the station.** When a decoder stream gives 4 matching packets in a row, it is the station
  playing. From then on, its decoded audio is replaced frame by frame with the stream, which `ffmpeg`
  reads in the background. After 24 non-matching packets in a row, the stream goes back to normal.
- **Off by default.** Nothing changes unless the `VICTORY_LIVE_RADIO_*` variables are set. No game file
  is modified for the audio.

| Variable | Meaning |
|---|---|
| `VICTORY_LIVE_RADIO_INDEX` | the station's `.vrix` index (made by `radioindex`) |
| `VICTORY_LIVE_RADIO_URL` | the audio stream (mp3 / aac / m3u8 / Icecast...) |
| `VICTORY_LIVE_RADIO_FFMPEG` | path to `ffmpeg.exe` (default: `ffmpeg` on PATH) |
| `VICTORY_LIVE_RADIO_GAIN` | volume, default `1.0` |
| `VICTORY_LIVE_RADIO_BUFFER_MS` | audio kept ahead, default `3000` |
| `VICTORY_LIVE_RADIO_TRACE` | `1`: log the other sounds that play beside the station |

## Requirements

- A working VIctory fork, built from source (Rust + Visual Studio C++ Build Tools, as the fork needs anyway)
- Your own GTA VI Xbox dump (the folder with `audio.rpf` and `game_scarlett_master.exe`)
- `git`, internet for the first build (cargo fetches SixFM's `radio-core` crate), `ffmpeg` (installed by the script)

## Install

```powershell
# from this package's folder, with the game closed
.\scripts\Install-LiveRadio.ps1 -Repo 'D:\path\to\your\VIctory-fork'
```

The script applies `patch\live-radio.patch`, builds `tools\radioindex`, downloads SixFM's
`app_stations.json` next to it, installs ffmpeg with winget if needed, and rebuilds `victory.exe`.

## Play

```powershell
. .\scripts\Set-LiveRadio.ps1 -Game 'D:\GTA6' -Station radio_vice_city_fm -Url 'https://dagstreaming.com/public/kultura_breakz'
```

Mind the leading `. ` (dot and space): it keeps the variables in your PowerShell window. The first time it
indexes the station (a few minutes: `audio.rpf` is ~28 GB). It prints `stream: <url>`. An AzuraCast page
(`https://host/public/<name>`) is turned into its audio URL by itself. Then start the game **from the same
window**.

- **Station ids:** `tools\radioindex\target\release\radioindex.exe --list` lists them (`radio_flash_fm`,
  `radio_v_rock`, `radio_wwfm`...).
- **Launchers that clear `VICTORY_*` variables.** Many fork launchers do this before starting the game
  (VIcious' `play-3070-launcher.ps1`, for one). Pass the line the script printed (also in
  `$LiveRadioExtra`) through the launcher's extra-switch option:
  - VIcious-Scarlett: `.\scripts\play-3070-launcher.ps1 -Game '...\game_scarlett_master.exe' -Prewarm -Hooks -Extra $LiveRadioExtra`
  - Slim_Shady-style launchers take a hashtable (`-More @{ ... }`): add the four variables there.
  - Or run the layer directly: `target\release\victory.exe run '...\game_scarlett_master.exe' --execute`.

**Is it working?** In the game's log you should see:

```
live radio: on (VICTORY_LIVE_RADIO_*) ... hashes=986532 shared=140881
live radio: the station plays on this stream; the live stream takes its place stream=39
live radio: stream opened url="https://..."
live radio: packets decoded so far packets=... matched=... frames_from_stream=... frames_starved=...
```

- `matched=0` with the station on: your fork's audio doesn't go through `apu.rs`.
- `frames_starved` growing fast: the stream is too slow or dropping. Try `VICTORY_LIVE_RADIO_BUFFER_MS=6000`.

**Updating from 1.0:** run the install script again, then `Set-LiveRadio.ps1` once with `-Reindex`. An index made by
1.0 still works, but without the fix for other stations' ads.

## bandaid

[bandaid](https://github.com/dasidk/bandaid) has the same decoder under other names, runs it on a thread of its own,
and starts the game with only its own settings. So it has its own patch, `patch\bandaid.patch` (made against its
commit `efa018b`), with its settings in `options.ini` and a *Live radio* row in its launcher (GAME page).

```powershell
# from this package's folder, with the game closed
.\scripts\Install-LiveRadio.ps1 -Repo 'D:\path\to\bandaid'

# then, in bandaid's folder (configure.cmd first, if it never ran)
.\live-radio.cmd -List
.\live-radio.cmd -Station radio_vice_city_fm -Url https://dagstreaming.com/public/kultura_breakz
```

Start the game as always (`series-x.cmd` or the launcher): nothing has to be set in the shell. `live-radio.cmd -Off`
and `-On` switch it. Its log is `logs\play.log`, with the lines shown above. The variables have the same names with
`LARP_` in place of `VICTORY_`.

Tested with the decoder's own calls, on real packets of two stations and on both of its ways to run commands; not yet
in the game.

## VODKA

[VODKA](https://github.com/skuza-oss/vodka) is a larp fork, like bandaid, but its decoder is laid out differently: it
decodes on threads of its own (`larp-apu-N`, one fixed thread per stream, so a stream's packets stay in order) and keeps
one decoder per stream. So it has its own patch, `patch\vodka.patch` (it applies to v0.7.0 to v0.7.3). Its launcher
needs no change: it clears only its own `LARP_*` settings before starting the game and lets any other `LARP_*`
variable through, so `LARP_LIVE_RADIO_*` reach `vodka.exe`.

VODKA's releases are prebuilt, so the patched `vodka.exe` has to be built from its source (Rust and the Visual Studio
C++ Build Tools; the right Rust version is fetched by itself from its `rust-toolchain.toml`).

```powershell
git clone https://github.com/skuza-oss/vodka D:\src\vodka

# from this package's folder, with the game closed. -Install is your VODKA folder (the one with vodka-launcher.exe):
# the new vodka.exe goes there, and the original is kept as vodka.exe.orig.
.\scripts\Install-LiveRadio.ps1 -Repo 'D:\src\vodka' -Install 'D:\VODKA'

# the station and the stream, saved for your Windows user (no dot needed)
.\scripts\Set-LiveRadio.ps1 -Vodka -Game 'D:\GTA6' -Station radio_vice_city_fm -Url 'https://dagstreaming.com/public/kultura_breakz'
```

Then close and reopen the VODKA launcher and play as always. The launcher's **Console** page shows the lines listed in
[Play](#play). `Set-LiveRadio.ps1 -Vodka -Off` turns it off (then reopen the launcher). The variables have the same
names with `LARP_` in place of `VICTORY_`.

- **VODKA updates replace `vodka.exe`.** After each update, `git pull` in `D:\src\vodka` and run `Install-LiveRadio.ps1`
  again. If the pull conflicts in `apu.rs`, `git checkout -- crates` first, pull, then run the script.
- Instead of `-Install` you can leave VODKA's `vodka.exe` alone and point **Settings -> Game & Paths -> VODKA
  Executable** at `D:\src\vodka\target\release\vodka.exe`.
- `LARP_OPUS=pure` (the other Opus decoder) and `LARP_AUDIO_ASYNC=0` (decoding on the game's own thread) both still work
  with the live radio: the hook is after the decode, the same for both.

Tested by building VODKA's real `apu.rs` and `live_radio.rs` against stand-ins for Windows and for the Opus decoder, and
calling the decoder as the game does: the station's stream is replaced from its fourth packet on, another sound playing
alongside and a reused stream are left untouched, inline and on VODKA's decoding threads. Not yet run in the game.

### VODKA without rebuilding it: the native mod

Since v0.7, VODKA loads every `.dll` in the `mods` folder beside `vodka.exe` before it starts the game. `mod\` builds
the live radio as one: **`kultura-breakz.dll`**. It keeps the **official** `vodka.exe`, so VODKA updates from its
launcher as usual and the radio keeps working, with nothing to rebuild.

```powershell
# from this package's folder, with the game and the launcher closed (Rust and the Visual Studio C++ Build Tools)
.\scripts\Install-VodkaMod.ps1 -Vodka "$env:LOCALAPPDATA\VODKA"
# the station and the stream, once (the same settings as the patch; skip if already set)
.\scripts\Set-LiveRadio.ps1 -Vodka -Game 'D:\GTA6' -Station radio_vice_city_fm -Url 'https://dagstreaming.com/public/kultura_breakz'
```

How: the mod waits for the game's image (VODKA maps it as `larp-image-<hash>.dll`), and once VODKA has bound its
imports, before the game runs, it points three of its `xapu.dll` import slots (`XApuConnect`, `XApuDequeueResult`,
`XApuDisconnect`: the console's Opus decoder, which VODKA implements) at functions of its own. Each calls VODKA's; each
decoded packet then goes through the same live radio as the patch (`mod\src\live_radio.rs` is the patch's file, byte for
byte), DJ lines included, before the game reads its samples. What it does goes to
`%LOCALAPPDATA%\gta6-live-radio\kultura-breakz.log`.

- **One or the other.** Under a `vodka.exe` built with the patch the mod stays off (it says so in its log);
  `Install-VodkaMod.ps1` puts back the official `vodka.exe` (`vodka.exe.orig`) when it finds the patched one.
- The launcher's **Mods** page lists it: switch it off there, or `Install-VodkaMod.ps1 -Vodka ... -Remove`.
- **Adverts.** The game draws a station's adverts from more than its list in SixFM's data shows, so `radioindex` hashes
  every station's clips of the station's advert categories (its spoken pools that other stations share), as shared
  clips (the station's only right after it). An index made before this misses those: rebuild it with
  `Set-LiveRadio.ps1 ... -Reindex` (and `-Schedule` again for the DJ lines). An advert that is the first thing heard
  when the radio comes on still plays as it is, until the station's own sound.
- **Cuts and crackles while driving.** The game decodes in bursts (more so at a low frame rate) and the stream arrives
  in bursts: the station now plays `LARP_LIVE_RADIO_LEAD_MS` (2000) behind what has been read, waits for that much
  again if it ever runs dry, and fades in and out instead of clicking; `ffmpeg` runs above normal priority, so a
  CPU-bound game does not starve the stream. The buffer (`LARP_LIVE_RADIO_BUFFER_MS`) is 6000 by default.
- If the game connects to the decoder before the mod is in place, the radio plays as usual and the log says so.
- Tested on Linux: finding the import slots in a mapped image (prepared by VODKA or not, bound or not, with or without
  lookup tables), and the results' samples (interleaved, deinterleaved, mono, unaligned) going through the live radio
  in place. The Windows side builds; not yet run in the game.

## The DJ's lines (VODKA)

The title plays its DJ's lines (song intros and outros, time of day, weather, the way into the adverts) as sounds of
their own, over the station, so they are heard over the stream. With VODKA's patch they are silenced: their packets
are added to the index, and a sound that plays them while the station is on is muted.

The station's DJ lines are listed by [GTA-VI-RadioSimulator](https://github.com/CherryXIV/GTA-VI-RadioSimulator)
(it reads them from your own files and changes nothing). Install the .NET 10 Desktop Runtime, unzip its release, and:

```powershell
.\RadioSim.exe --game 'E:\GTA6' --export 'E:\radiowork\schedule.json'
.\scripts\Set-LiveRadio.ps1 -Vodka -Game 'E:\GTA6' -Station radio_vice_city_fm -Url '...' -Schedule 'E:\radiowork\schedule.json'
```

(`radioindex mute <audio.rpf> <index> <schedule.json> <station>` is the step on its own.) An index with lines to
silence is of version 3: only the layer of `patch\vodka.patch` reads it so far, so leave `-Schedule` out with VIctory
or bandaid.

## The station's name and its songs' texts (optional)

The radio wheel shows the station's name and the artist and title of the song the game thinks it plays. Both come
from the game's text tables in `data.rpf`; `Set-RadioText.ps1` changes them there, in place, with the game closed:

```powershell
.\scripts\Set-RadioText.ps1 -Game 'E:\GTA6' -Schedule 'E:\radiowork\schedule.json' -Station radio_vice_city_fm `
    -Name 'Kultura Breakz' -Artist 'DJ KULTÜR' -Title 'Kultura Breakz'
.\scripts\Set-RadioText.ps1 -Game 'E:\GTA6' -Restore      # puts the original texts back
```

How, without touching the archive's encrypted index (see `tools\radioindex\src\text.rs`): the text tables are zlib
pages; every changed page is compressed again with libdeflate (which gives Rockstar's own pages back byte for byte)
and filled with empty deflate blocks to its exact old length, and no string moves. All the station's songs are pointed
at one artist and one title. The new name goes in a string the table keeps twice (one copy is kept, both its labels
point at it, the other copy is free), so no other text of the game changes. Every page is inflated and compared before
it is written; the originals go to `data.rpf.radio-text.bak`, and `-Restore` puts them back byte for byte.

- The name is changed in the English and Spanish tables (`-AllLanguages`: every one it fits back in; Polish does not
  so far). The songs are changed in every language.
- The texts are fixed: the game cannot show the stream's own "now playing".
- Made and checked against the Xbox build 1.0.2.1's `data.rpf`. A game update brings new pages: run it again.

## The station logo (optional)

The logos are 256x256 textures named `radio_<station>` in the loose file `data\ttdb\ui\ttdb_ui.ttpf`. Inside
the file the names are stored as hashes, so tools show them as `tex_NNNNN`.

1. Find the texture: `.\logo\Find-RadioLogo.ps1 -Game 'D:\GTA6' -Station radio_vice_city_fm` gives e.g.
   `tex_07524  256x256`.
2. Make the image: `pip install pillow numpy etcpak`, then `python logo\make_logo.py my_logo.png --circle`.
   It writes `my_logo_256.png` and `my_logo_BC7.dds`.
3. In [TTPF Studio](https://github.com/woreksami/ttpf-studio/releases/latest): open `ttdb_ui.ttpf` and pick
   that `tex_NNNNN`. If its format is BC7, use **Import DDS**; if BC1, use **Import PNG**. Then
   **Save modded pack...** as `ttdb_ui_mod.ttpf` in the same folder.
4. Swap it in, keeping the original (with the game closed):

```powershell
$ui = 'D:\GTA6\data\ttdb\ui'
Copy-Item "$ui\ttdb_ui.ttpf" "$ui\ttdb_ui.ttpf.orig"
Move-Item "$ui\ttdb_ui_mod.ttpf" "$ui\ttdb_ui.ttpf" -Force
# undo: Move-Item "$ui\ttdb_ui.ttpf.orig" "$ui\ttdb_ui.ttpf" -Force
```

Kultura Breakz's logo, the example station of this page, is ready made: `logo\example\kultura_breakz_BC7.dds` (import
it as DDS in step 3; `radio_vice_city_fm`'s texture is BC7).

## Known limits

- **The station's original DJ lines can still be heard over the stream** with VIctory and bandaid: their
  silencing (see [The DJ's lines](#the-djs-lines-vodka)) is in VODKA's patch only so far.
- The station keeps its name on the wheel unless [its texts are changed](#the-stations-name-and-its-songs-texts-optional).
- Tuning in during an ad break plays the game's own ads until the station's next clip. Leaving the station for another
  one less than 5 s before its ad break can carry the stream into those ads.
- The first ~0.1 s after tuning in is silent while the stream fills.
- A `git pull` of your fork may conflict with the patch in `apu.rs` / `mod.rs`. Stash, pull and re-apply.

## Applying by hand

If `git apply` refuses (a fork that changed `apu.rs`):

1. Copy `patch\live_radio.rs` to `crates\victory-hle\src\modules\`.
2. Add `pub(crate) mod live_radio;` to `crates\victory-hle\src\modules\mod.rs`.
3. In `apu.rs`:
   - Add `live: Vec<super::live_radio::StreamLive>` to `State`, filled with `vec![Default::default(); streams]`.
   - On ACTIVATE, DEACTIVATE and RESET, call `super::live_radio::reset(live, stream, channels)`.
   - In `process()`, right after the Opus decode and before the frames are copied out, call
     `super::live_radio::after_decode(live, stream, packet, &mut pcm[..decoded * channels], channels)`.

   `patch\live-radio.patch` shows the exact lines.

## Credits and licence

- [VIctory](https://github.com/Marvisak/VIctory) and its forks: the layer this patches.
- [SixFM](https://github.com/jaylikesbunda/SixFM): `radio-core` (AWC/Opus reading) and the station clip
  offsets. Fetched at build time, not included.
- [GTA-VI-RadioSimulator](https://github.com/CherryXIV/GTA-VI-RadioSimulator): where the logos live and how
  their names are hashed.
- [TTPF Studio](https://github.com/woreksami/ttpf-studio): texture replacement.
- [bandaid](https://github.com/dasidk/bandaid): the layer `patch\bandaid.patch` patches.
- Kultura Breakz: the example logo.

The patch is a change to VIctory, so it is licensed like VIctory: **GPL-3.0-or-later** (see `LICENSE`).
Unofficial, not affiliated with Rockstar Games or Take-Two Interactive. Use only with a dump of a game you
own.

---

### Resumen en español

Mod de radio en directo para GTA VI (dump de Xbox) en VIctory y sus forks. Subes a un coche, sintonizas
la emisora elegida y suena una radio de internet dentro del propio juego.

1. `.\scripts\Install-LiveRadio.ps1 -Repo 'ruta\al\fork'` aplica el parche y lo compila todo.
2. `. .\scripts\Set-LiveRadio.ps1 -Game 'ruta\al\juego' -Station radio_vice_city_fm -Url 'URL del stream'`
   prepara la emisora. Luego arranca el juego desde esa misma ventana. Si tu launcher borra las variables
   `VICTORY_*`, pásale lo que imprime el script con su opción de switches extra (`-Extra`/`-More`).
3. Opcional: cambia el logo de la emisora con `logo\Find-RadioLogo.ps1`, `logo\make_logo.py` y TTPF Studio
   (instrucciones arriba).

**VODKA:** `.\scripts\Install-LiveRadio.ps1 -Repo 'ruta\al\código\de\vodka' -Install 'carpeta\de\VODKA'` compila y
copia un `vodka.exe` con la radio (guarda el original como `vodka.exe.orig`). Después,
`.\scripts\Set-LiveRadio.ps1 -Vodka -Game 'ruta\al\juego' -Station radio_vice_city_fm -Url 'URL del stream'` guarda
las variables `LARP_LIVE_RADIO_*` para tu usuario de Windows: cierra y vuelve a abrir el launcher de VODKA y juega
como siempre. `-Vodka -Off` lo desactiva. Cada actualización de VODKA reemplaza `vodka.exe`: vuelve a ejecutar
`Install-LiveRadio.ps1` tras actualizar.

**VODKA sin recompilarlo (mod):** `.\scripts\Install-VodkaMod.ps1 -Vodka "$env:LOCALAPPDATA\VODKA"` compila
`kultura-breakz.dll` y lo pone en la carpeta `mods` de VODKA, con el `vodka.exe` oficial (si estaba el parcheado, vuelve
a poner `vodka.exe.orig`). Así VODKA se actualiza desde su launcher y la radio sigue funcionando sin compilar nada. Usa
las mismas variables `LARP_LIVE_RADIO_*`; su registro está en `%LOCALAPPDATA%\gta6-live-radio\kultura-breakz.log`.

**Frases del DJ (VODKA):** exporta la programación con GTA-VI-RadioSimulator (`RadioSim.exe --game <juego> --export
schedule.json`) y añade `-Schedule schedule.json` a `Set-LiveRadio.ps1`: las frases del DJ de la emisora se silencian.
**Nombre y textos:** `Set-RadioText.ps1 -Game <juego> -Schedule schedule.json -Name 'Kultura Breakz' -Artist 'DJ KULTÜR'
-Title 'Kultura Breakz'` cambia el nombre de la emisora (inglés y español) y el artista y título de sus canciones en
`data.rpf`, con el juego cerrado; `-Restore` lo deja como estaba.

Limitación conocida: las frases del locutor original pueden seguir oyéndose por encima del stream.
