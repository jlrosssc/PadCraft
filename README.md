# PadCraft

<img src="assets/app-icon/hicolor/128x128/apps/io.github.jlrosssc.padcraft.png" width="96" alt="The PadCraft icon: an owl holding a pencil">

A notes app written in Rust, in the style of the [Craft apps](https://github.com/storytold). Your notes are plain files in a folder you choose. Put that folder in OneDrive, Nextcloud, Dropbox or any other synced drive and every computer signed in to that account sees the same notes.

This is an independent project. It is not made or endorsed by ArtCraft or by any cloud provider.

![The PadCraft window: folders, note list and editor](docs/images/main.png)

> **Status: first release (0.1).** Built and tried on Fedora Linux. The macOS and Windows builds come from CI and have not been tried by hand.

**[User manual](docs/USER_GUIDE.md)**: installing, syncing and sharing.

## What it does

- Many notes, in folders, with pinned notes, search, sorting by date or title, and `#tags`
- Titles, headings, bold, italic, underline, strikethrough, bulleted, numbered and tick-box lists, tables. The editor is Markdown with live styling: the markers stay visible
- Attach files, or drop them on the window; pictures show under the note
- Password-locked notes (Argon2id and ChaCha20-Poly1305)
- Recently Deleted, kept for 30 days
- **Sync** through any folder a sync client mirrors
- **Share one note with an outsider**, read-only or editable, by link
- Updates itself from GitHub releases with one click
- A command line and an MCP server for scripts and AI agents

Not there yet: drawing, document scanning, a rendered (marker-free) view, a grid of thumbnails, real bold type, phone apps, and import from other notes apps beyond text and Markdown files.

## Install

Downloads are on the [Releases page](https://github.com/jlrosssc/PadCraft/releases). They are not code-signed, so macOS and Windows will warn before the first run. On macOS: try to open the app once, then choose **Open Anyway** in System Settings → Privacy & Security.

From source on Linux with Flatpak only (no system compiler needed once Rust is installed with rustup):

```sh
flatpak install flathub org.freedesktop.Sdk//26.08
flatpak run --filesystem=home --share=network --command=sh org.freedesktop.Sdk//26.08 -c '$HOME/.cargo/bin/cargo build --release'
packaging/linux/flatpak-install.sh
```

Elsewhere: `cargo build --release`.

## Using it on several computers

1. Install your provider's sync client and sign in on each computer.
2. In PadCraft, open **Settings**, pick the provider's folder (detected ones are offered as buttons), and Apply.
3. Choose the same folder on the other computers.

Each note is its own file. If two computers edit the same note, PadCraft combines changes to different lines. If the same lines changed, both versions are kept. If the sync client itself makes a "conflicted copy" file, it shows in the list marked **sync copy**.

If your client downloads files only when opened, mark the PadCraft folder "always keep on this device".

## Sharing with someone outside your account

Open a note, press **Share…**, type who it is for, choose *Can read* or *Can edit*, and press **Create link and copy message**. Paste the message to them. By default the other person uses PadCraft (**More options** has browser links). **Stop sharing** revokes it.

**The link works only while a computer of yours is answering it**: PadCraft open with sharing on, or `padcraft-cli serve` on an always-on machine that syncs the same folder.

- On your network or VPN (including Tailscale) the default link works as is, if the firewall allows the port (8787).
- For someone on the internet you need an HTTPS front, for example [Tailscale Funnel](https://tailscale.com/kb/1223/funnel): run `tailscale funnel 8787`, then paste the `https://…` address into **Settings → Public address**.

### Security

- A link holds a random 256-bit token. **Anyone who has the link has its access.**
- The built-in server speaks plain HTTP. Do not forward its port to the internet without HTTPS in front.
- The default link is for another PadCraft: encrypted, tied to the first one that uses it, added with **Add shared…**. The points above and below about the web page apply to *Web browser* links; see the [manual](docs/USER_GUIDE.md#adding-a-shared-note-to-padcraft).
- Pages run no scripts and load nothing from other sites. A link reaches one note and that note's own attachments.
- Before an outsider's change is saved, the earlier text is kept in the library's `history/` folder.
- Share records are files in your library, so anyone who can read the folder can read the links.
- Locking a note turns its web links off; PadCraft links stay and show the last saved text. Locking encrypts the text, not the title; notes with attachments cannot be locked. Your sync provider may keep older, unlocked versions of the file.
- Unlocked notes are not encrypted on disk. A guest can lock their own copy of a shared note.

## Command line and agents

```sh
padcraft-cli new "Groceries"
padcraft-cli list
padcraft-cli share <id> --write --days 7        # add --web for a browser link
padcraft-cli serve
padcraft-cli mcp --automation-read-root DIR --automation-write-root DIR
```

With the Flatpak: `flatpak run --command=padcraft-cli io.github.jlrosssc.padcraft …`. `padcraft-cli --help` lists everything. The MCP server can read and change every note in the library; only file import and export are confined to the two folders.

## Layout

| Path | What |
|---|---|
| `crates/core` | The library on disk, merging, locking, share records, settings |
| `crates/share` | The web server for share links |
| `crates/mcp` | MCP server |
| `crates/update` | Checking for and installing new releases |
| `crates/ui-egui` | The window |
| `apps/` | `padcraft` and `padcraft-cli` |

Tests: `cargo test --workspace`.

## Licence

PadCraft is free software under the [GNU General Public License](LICENSE), version 3 or, at your option, any later version. It comes with no warranty. Copyright (C) 2026 PadCraft contributors.

Versions up to 0.1.8 were released under MIT or Apache-2.0, and those copies keep those terms. Libraries and fonts built into PadCraft keep their own licences.
