# Downloads

One file for each system. These links always give the latest version.

| System | Download | What it needs |
|---|---|---|
| **Windows** | [**Kebitx-windows-x64.exe**](https://github.com/Brashkie/kebitx/releases/latest/download/Kebitx-windows-x64.exe) | Windows 10 or 11, 64 bits |
| **Android** | [**Kebitx-android.apk**](https://github.com/Brashkie/kebitx/releases/latest/download/Kebitx-android.apk) | Android 7 or newer, 64 bits: phones, tablets, Chromebooks |
| **macOS** | [**Kebitx-macos.dmg**](https://github.com/Brashkie/kebitx/releases/latest/download/Kebitx-macos.dmg) | macOS 11 or newer, Apple Silicon or Intel |
| **Debian, Ubuntu, Mint** | [**Kebitx-linux-x64.deb**](https://github.com/Brashkie/kebitx/releases/latest/download/Kebitx-linux-x64.deb) | Ubuntu 22.04, Debian 12 or newer |
| **Linux on ARM64** | [**Kebitx-linux-arm64.deb**](https://github.com/Brashkie/kebitx/releases/latest/download/Kebitx-linux-arm64.deb) | Ubuntu 22.04, Debian 12 or newer |
| **Any other Linux, and the terminal** | [All the files of the latest release](https://github.com/Brashkie/kebitx/releases/latest) | see [below](#the-terminal) |

There is no version for iPhone or iPad: Apple only lets apps in through its store.

The app is the same everywhere, in seven languages. It works with no connection, and sends nothing.

## Windows

Open `Kebitx-windows-x64.exe`. There is nothing to install: it is one file, and can be kept anywhere.

The first time, Windows may say that it protected your PC, because the file is not signed by a company:
press **More info**, then **Run anyway**.

## Android

1. Open `Kebitx-android.apk` from the notification of the download, or from the Files app.
2. Android asks whether that app may install others: allow it, go back, and press **Install**.
3. Open Kebitx and press **Allow access**. That is a switch in the system's settings, which lets it read
   your packs and worlds and write the repaired ones. Kebitx has no permission for the network.

To check a pack, open its `.mcpack`, `.mcaddon` or `.mcworld` with Kebitx from any app, or choose it with
**File**. What you open is never changed: repairs go to a copy, and **Package...** saves it as a new file,
which Minecraft opens.

Since Android 11 no app can look inside Minecraft's own folder, Kebitx included: export the world or the
pack from the game first. A world: **Edit**, then **Export world**.

## macOS

1. Open `Kebitx-macos.dmg` and drag Kebitx to **Applications**.
2. The first time, macOS does not open it, because it is not signed with an Apple account. Go to **System
   Settings**, **Privacy & Security**, and press **Open Anyway** next to Kebitx. It asks only once.

## Linux

```bash
sudo apt install ./Kebitx-linux-x64.deb
```

Kebitx is then in the applications menu, and `kebitx` in the terminal. On other distributions, use the
`.tar.gz` of the [latest release](https://github.com/Brashkie/kebitx/releases/latest): extract it and run
`kebitx-app`, with `libkebitx_ffi.so` beside it.

## The terminal

The [latest release](https://github.com/Brashkie/kebitx/releases/latest) also has the `kebitx` command in an
archive for each system: Windows, macOS, Linux, and Android with Termux (the `aarch64-unknown-linux-musl`
one). [README.md](README.md#commands) has what it does.

## Is it the real file?

Every release has `SHA256SUMS`, with the sum of each file:

```powershell
Get-FileHash .\Kebitx-windows-x64.exe        # Windows
```

```bash
sha256sum --ignore-missing -c SHA256SUMS     # Linux
shasum -a 256 Kebitx-macos.dmg               # macOS
```

Only download Kebitx from <https://github.com/Brashkie/kebitx>.
