# PadCraft user manual

For version 0.1.5.

- [Install](#install)
- [Updates](#updates)
- [Writing notes](#writing-notes)
- [Organising](#organising)
- [Locking a note](#locking-a-note)
- [Using several computers](#using-several-computers)
- [Sharing a note with someone else](#sharing-a-note-with-someone-else)
- [Backup and export](#backup-and-export)
- [Problems](#problems)

## Install

Downloads are on the [Releases page](https://github.com/jlrosssc/PadCraft/releases).

### Mac

1. Download `padcraft-<version>-macos-universal.zip`. It runs on Apple silicon and Intel.
2. Double-click the zip, then drag **PadCraft** into **Applications**.
3. Open PadCraft. macOS blocks it because it is not signed with an Apple Developer ID. Close that message.
4. Open **System Settings → Privacy & Security**, scroll down, click **Open Anyway** next to PadCraft, and confirm.

If **Open Anyway** is not offered, run this in Terminal and open the app again:

```sh
xattr -dr com.apple.quarantine /Applications/PadCraft.app
```

Allow access if macOS asks about your Documents or cloud folders.

### Windows

Unzip `padcraft-<version>-windows-x64.zip` and run `padcraft.exe`. If Windows warns you, choose **More info → Run anyway**.

### Linux

Unpack `padcraft-<version>-linux-x86_64.tar.gz` and run `./padcraft`. To build and install a Flatpak instead, see the [README](../README.md#install).

## Updates

From 0.1.5, PadCraft asks GitHub when it starts, and every six hours, whether there is a newer release. If there is, **Update to x.y.z** appears at the bottom left. Click it: PadCraft downloads the release, checks it against the release's checksums, saves your notes, installs and restarts.

- Turn the check off, or press **Check now**, under **Settings… → Updates**.
- Versions before 0.1.5 cannot update themselves: install 0.1.5 or later once by hand.
- If an update fails, a **Download updates** link appears. The old version keeps working.
- On a Mac, PadCraft must be in **Applications** or another folder you can write to.
- The Flatpak has permission to run `flatpak install` outside its sandbox so that it can update itself.

## Writing notes

Press **New note** (Ctrl+N, or ⌘N on a Mac) and type. The first line is the title. Notes save by themselves.

| To do this | Use |
|---|---|
| Title or heading, bulleted or numbered list | **Style** menu |
| Bold, italic, underline | **B**, **I**, **U** (Ctrl/⌘ + B, I, U) |
| Strikethrough | **S** |
| Tick-box list | **Checklist** (Ctrl/⌘+Shift+L); click a box to tick it |
| Table | **Table** |
| Add a picture or file | **Attach…**, or drop it on the window (25 MB limit) |
| Tag a note | type `#word` anywhere in it |

Formatting is stored as Markdown, so symbols such as `**` and `#` stay visible. Pictures appear below the text.

Right-click in the text for Cut, Copy and Paste. Pasting takes text; add pictures with **Attach…**.

Press Enter in a list to start the next item; press Enter on an empty item to end the list.

## Organising

- **Folders:** press **+** next to *Folders*. Right-click a folder to rename or delete it.
- **Move a note:** use the folder menu above the note (it shows *No folder* at first).
- **Pin:** keeps a note at the top.
- **Search:** Ctrl/⌘+F. A note must contain every word you type.
- **Sort:** by *Edited*, *Created* or *Title*.
- **Delete:** the note goes to **Recently Deleted** for 30 days. Open it there to **Recover** it or delete it for good.

## Locking a note

Press **Lock…** and enter a password twice. **A forgotten password cannot be recovered.**

- The text is encrypted; the title stays readable.
- **Lock now** closes an unlocked note again. **Remove lock** turns locking off.
- Locking turns off *Web browser* links. *PadCraft* links stay, and you can make one while the note is unlocked.
- An unlocked note locks again when you switch to another note, press **Lock now**, or quit.

### Sharing a locked note

- Each time it is saved while unlocked, your guest gets a copy that only they can open. They see your last saved text, without your password, while the note is locked.
- Their changes wait on their computer and arrive while you have that note open and unlocked. `padcraft-cli serve` can hand out the last copy but never takes changes.
- If you lock it before they have added the link, they see nothing until you unlock it with PadCraft open.
- Your lock does not make them lock theirs.
- Notes with attachments cannot be locked.

## Using several computers

Your computers see the same notes when they all use the same synced folder.

**On the first computer**

1. Install your provider's sync app (OneDrive, Dropbox, Nextcloud and so on) and sign in.
2. In PadCraft, open **Settings…**
3. Under *Where notes are kept*, click your provider's button, or **Browse…** to a `PadCraft` folder inside it.
4. Leave **Copy my current notes there** ticked, then **Apply**.

**Use the provider's sync app, not a network connection.** The folder must be one that is kept on your computer. A cloud account added in the system's own settings and browsed in the file manager (for example GNOME *Online Accounts*), or a mapped network drive, goes over the network for every read and write: saving is slow and fails when the connection does. PadCraft shows **Slow notes folder** at the bottom left when this happens.

Under the folder box, **Settings…** says how many notes it found there. Check that before pressing **Apply**. Folder names must match exactly, including capitals.

**On each other computer**

1. Sign in to the same account and wait for the `PadCraft` folder to arrive.
2. In **Settings…**, choose that same folder and **Apply**.

Tell your sync app to keep the folder on the device ("always keep on this device" or "available offline").

If two computers change the same note, changes to different lines are combined. If the same lines changed, you get both versions, one marked *conflicted copy* or *sync copy*. Compare them and delete the one you don't want.

## Sharing a note with someone else

There are two kinds of link, chosen when you make it. Neither needs an account.

| | PadCraft (the default) | Web browser |
|---|---|---|
| The other person needs | PadCraft | any browser |
| Encrypted by PadCraft | yes, even over `http://` | no: use a Tailscale address or Funnel (`https://`) |
| Who gets in | the first PadCraft that uses it | anyone with the link |

A PadCraft link is tied to the first notes folder that uses it, so all computers syncing that folder work and nobody else does. The share window shows whether it is in use. If the wrong person got there first, or your guest starts a new folder, press **Stop sharing** and send a new link. Both computers' clocks must agree within 15 minutes. Send the link itself privately: whoever uses it first is let in.

**How it works:** your computer serves the note. The link works only while that computer is on, awake, and running PadCraft with sharing on.

### 1. Share

Open the note, press **Share…**, type who it is for and your own name as they should see it, choose *Can read* or *Can edit*, and press **Create link and copy message**. Sharing is switched on for you. Paste the message into a text or email: it tells them what to do, and they can paste all of it into **Add shared…**.

Links use your Tailscale address if you have one, otherwise your home network address; the window says who they work for. **More options** has browser links and expiry.

### 2. Choose who can reach it

**Someone on your own network (or VPN):** leave *Public address* empty. Nothing else to set up.

**Someone anywhere on the internet:** use [Tailscale Funnel](https://tailscale.com/kb/1223/funnel), which gives your computer an `https://` address.

1. Install Tailscale on the computer that will serve the links, and sign in.
2. In a terminal, run:
   - Linux: `sudo tailscale funnel --bg 8787`
   - Mac: `/Applications/Tailscale.app/Contents/MacOS/Tailscale funnel --bg 8787`
   - Windows: `tailscale funnel --bg 8787`
3. The first time, Tailscale may give you a web page where you allow Funnel. Do that and run the command again.
4. Copy the `https://….ts.net` address it prints.
5. In PadCraft **Settings…**, paste it into **Public address**, then **Apply**.

To stop internet access: the same command with `funnel reset` in place of `funnel --bg 8787`.

Do not forward port 8787 on your router: without Funnel or another HTTPS front, the connection is not encrypted.

### What the other person sees

A web page with the note. With read and write, they click **Edit**, change the text and press **Save**. If you both changed the same lines, they are asked before replacing yours, and their text is set aside for you as a conflicted copy.

### Adding a shared note to PadCraft

The other person presses **Add shared…** and pastes the message or the link. The note appears in their list under **All Notes**, together with their own.

| Mark in the list | Meaning |
|---|---|
| none | Private |
| » Shared | Yours, with a link turned on |
| « From … | Shared with you |

- Your name is the one you type in the share window or **Settings…**. Changing it updates links already made.
- While your computer cannot be reached, they see the last copy, marked *offline*. With write access they can keep editing; the changes are sent when you are back. If you both changed the same lines, yours stays and theirs is saved on your side as a conflicted copy.
- Turning the link off, or deleting the note, removes it from their PadCraft the next time it reaches you, **including changes not yet sent**.
- Attachments (up to 25 MB each) are copied to their PadCraft, encrypted on the way. With *Can edit* they can add files with **Attach…** or by dropping them on the window; one added while you are away is sent when you are back.
- Locked notes have no attachments, and a copy with attachments cannot be locked: the files would not be encrypted.
- Both of you need version 0.1.9 or later for files.
- Their copy is kept in the `received` folder of their notes folder, unencrypted unless they press **Lock…** on it and choose their own password. While their copy is locked, nothing is received or sent; turning your link off still removes it.
- Both of you need version 0.1.7 or later.

### Changing a link

Press **Edit** next to a name in the share window to change the name, read or edit access, or when it expires. The link stays the same, so there is nothing to send again. Taking away edit access discards changes of theirs that have not reached you.

### Stop sharing

Open the note, press **Share…**, and press **Stop sharing** next to their name. Deleting the note also stops its links.

**Anyone who has a link has its access.** Send it only to the person it is for, and set an expiry when you can.

### Sharing while your laptop is off

On a computer that stays on and syncs the same folder, run:

```sh
padcraft-cli --library "/path/to/synced/PadCraft" serve
```

Set up Funnel on that computer, and put **its** address in *Public address* on the computer where you create links. The command does not restart by itself after a reboot.

## Backup and export

- **Export…** saves the open note as a Markdown file.
- `padcraft-cli export <folder>` saves every unlocked note.
- `padcraft-cli import <file>…` turns text or Markdown files into notes.
- Your notes are ordinary files in the notes folder, so backing up that folder backs up everything.

Where `padcraft-cli` is: on a Mac, `/Applications/PadCraft.app/Contents/MacOS/padcraft-cli`; in a Flatpak, `flatpak run --command=padcraft-cli io.github.jlrosssc.padcraft`; otherwise next to the app.

## Problems

| Problem | Check |
|---|---|
| Which version am I running? | It is shown at the bottom left. After an update, close PadCraft and open it again |
| A link does not open | Is the serving computer awake, with PadCraft open and sharing on? Does the status at the bottom left say *Sharing on*? |
| Works at home, not elsewhere | Set up Funnel and fill in *Public address*, then copy the link again |
| *Slow notes folder*, or *Not saved yet* | Choose a folder kept on this computer by your provider's sync app. Unsaved text is retried every few seconds; leave PadCraft open until *Saving…* goes away |
| "Not available" page | The link expired or was turned off, or the note was deleted or locked |
| "Sharing could not start" | Another program uses the port. Change it in Settings, and use the new number with Funnel |
| Notes missing on another computer | Same folder chosen on both? Has the sync app finished? |
| An attachment says "not here yet" | Wait for sync, or mark the folder to be kept on the device |
