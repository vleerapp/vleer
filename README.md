<div align="center">

<img width="128px" src="assets/images/icon-512.png" />
<h1><b>Vleer</b></h1>

A fast, native, open-source music player that keeps your music library clean. Designed by an actual human.

<a href="https://docs.vleer.app">Docs</a> · <a href="https://discord.gg/8qUzCBydmC">Discord</a> · <a href="https://vleer.app/stats">Stats</a>

</div>
<br>

![hero](https://github.com/user-attachments/assets/ee0d8fa2-ec7b-4871-99a9-ff65b8e15da6)

## Features

- GPU-rendered UI running at monitor Hz
- FLAC, MP3, OGG Vorbis, Opus, AAC, and WAV
- Deduplication & Metadata tagging with [OpenMusicMetadata](https://docs.vleer.app/openmusicmetadata)
- Songs identified by audio hash
- Fuzzy search across whole library
- Embedded lyrics or synced from LRCLIB
- Fast scanner that indexes about 60,000 songs in 10 seconds
- Loudness normalization
- 10 band Parametric equalizer
- Last.fm & ListenBrainz API scrobbling
- Discord RPC
- Spectrum visualizer

## Roadmap

- [x] OpenSubsonic
- [ ] Apple Music integration
- [ ] Soulseek integration
- [ ] Recommendations based on your listening habits

## Installation

Stable is what you want for everyday use. Nightly builds are made automatically from the latest changes and may be less polished. Every version is listed with its release notes on the [stable](https://vleer.app/releases/stable) and [nightly](https://vleer.app/releases/nightly) release pages, and you can also grab builds from [vleer.app/download](https://vleer.app/download).

<h3>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/microsoft_dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="./assets/readme/microsoft_light.svg">
    <img src="./assets/readme/microsoft_light.svg" width="24px" align="top" alt="">
  </picture>
  <span>Windows</span>
</h3>

|       | Stable                                                                | Nightly                                                                            |
| ----- | --------------------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| x64   | [Download](https://api.vleer.app/download/v1?os=windows&arch=x86_64)  | [Download](https://api.vleer.app/download/v1?os=windows&arch=x86_64&nightly=true)  |
| ARM64 | [Download](https://api.vleer.app/download/v1?os=windows&arch=aarch64) | [Download](https://api.vleer.app/download/v1?os=windows&arch=aarch64&nightly=true) |

> [!NOTE]
> If Microsoft Defender SmartScreen appears, select **More info**, then **Run anyway**.

<h3>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/apple_dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="./assets/readme/apple_light.svg">
    <img src="./assets/readme/apple_light.svg" width="24px" align="top" alt="">
  </picture>
  <span>macOS</span>
</h3>

|               | Stable                                                              | Nightly                                                                          |
| ------------- | ------------------------------------------------------------------- | -------------------------------------------------------------------------------- |
| Apple silicon | [Download](https://api.vleer.app/download/v1?os=macos&arch=aarch64) | [Download](https://api.vleer.app/download/v1?os=macos&arch=aarch64&nightly=true) |
| Intel         | [Download](https://api.vleer.app/download/v1?os=macos&arch=x86_64)  | [Download](https://api.vleer.app/download/v1?os=macos&arch=x86_64&nightly=true)  |

> [!IMPORTANT]
> After copying Vleer to Applications, open Terminal and run:
>
> ```sh
> xattr -dr com.apple.quarantine /Applications/Vleer.app
> ```
>
> This is required because Vleer isn't signed yet. Otherwise, macOS will refuse to open the app.

**Homebrew**

```sh
brew install --cask vleerapp/vleer/vleer          # stable
brew install --cask vleerapp/vleer/vleer-nightly  # nightly
```

<h3>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/linux_dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="./assets/readme/linux_light.svg">
    <img src="./assets/readme/linux_light.svg" width="24px" align="top" alt="">
  </picture>
  <span>Linux</span>
</h3>

**Install script**

```sh
curl -fsS https://vleer.app/install.sh | sh                          # stable
curl -fsS https://vleer.app/install.sh | sh -s -- --channel nightly  # nightly
```

It installs to `~/.local`. Pass `--system` to install to `/usr/local` instead.

**AUR**

|                   | Stable             | Nightly                    |
| ----------------- | ------------------ | -------------------------- |
| Prebuilt binary   | `yay -S vleer-bin` | `yay -S vleer-nightly-bin` |
| Built from source | `yay -S vleer`     | `yay -S vleer-git`         |

**Homebrew**

```sh
brew install vleerapp/vleer/vleer          # stable
brew install vleerapp/vleer/vleer-nightly  # nightly
```

**AppImage**

|       | Stable                                                              | Nightly                                                                          |
| ----- | ------------------------------------------------------------------- | -------------------------------------------------------------------------------- |
| x64   | [Download](https://api.vleer.app/download/v1?os=linux&arch=x86_64)  | [Download](https://api.vleer.app/download/v1?os=linux&arch=x86_64&nightly=true)  |
| ARM64 | [Download](https://api.vleer.app/download/v1?os=linux&arch=aarch64) | [Download](https://api.vleer.app/download/v1?os=linux&arch=aarch64&nightly=true) |

AppImages do not self-update.

<h3>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/android_dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="./assets/readme/android_light.svg">
    <img src="./assets/readme/android_light.svg" width="24px" align="top" alt="">
  </picture>
  <span>Android</span>
</h3>

|           | Stable                                              | Nightly                                             |
| --------- | --------------------------------------------------- | --------------------------------------------------- |
| Universal | [Download](https://cdn.vleer.app/release/Vleer.apk) | [Download](https://cdn.vleer.app/nightly/Vleer.apk) |

Stable and nightly are separate apps and install side by side.

**Obtainium**

Select **Add App** and enter the URL in [Obtainium](https://github.com/ImranR98/Obtainium). For nightly, also set **Override source** to **F-Droid Third-Party Repo**.

```sh
https://github.com/vleerapp/vleer                                   # stable
https://cdn.vleer.app/fdroid/repo?appId=app.vleerapp.vleer.nightly  # nightly
```

**F-Droid**

In [F-Droid](https://f-droid.org), open **Settings**, then **Repositories**, and add this repository. It provides both **Vleer** and **Vleer Nightly**.

```sh
https://cdn.vleer.app/fdroid/repo  # stable and nightly
```

<h3>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/readme/apple_dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="./assets/readme/apple_light.svg">
    <img src="./assets/readme/apple_light.svg" width="24px" align="top" alt="">
  </picture>
  <span>iOS</span>
</h3>

|        | Stable                                              | Nightly                                             |
| ------ | --------------------------------------------------- | --------------------------------------------------- |
| iPhone | [Download](https://cdn.vleer.app/release/Vleer.ipa) | [Download](https://cdn.vleer.app/nightly/Vleer.ipa) |

> [!IMPORTANT]
> The IPA is unsigned. Install it with a sideloading tool such as [AltStore](https://altstore.io), [SideStore](https://sidestore.io) or [Feather](https://github.com/khcrysalis/Feather). Feather needs an Apple developer certificate.

Stable and nightly are separate apps and install side by side.

**AltStore source**

Add a source to get updates in AltStore, SideStore or Feather.

```sh
https://cdn.vleer.app/release/altstore.json  # stable
https://cdn.vleer.app/nightly/altstore.json  # nightly
```

## Verifying downloads

Optional. Every release is signed with [minisign](https://jedisct1.github.io/minisign/). Download the `.minisig` file that sits next to your download on the GitHub release, keep it in the same folder, and run:

```sh
minisign -Vm <file> -P RWRh5nLZjKooTcjP0/fbHq6xIgU9c+QhLjaVPg6gqWv1MuNRV1RWgu28
```

The public key is also available at [vleer.app/minisign.pub](https://vleer.app/minisign.pub). The Linux install script runs this check for you and needs minisign installed. It stops if the signature cannot be checked, unless you pass `--skip-signature-check`.
