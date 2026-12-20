# Voicermail

Voicermail is a personal fork of [Omamail](https://github.com/huacnlee/omamail) by Jason Lee, used under its MIT License (see [LICENSE](LICENSE)). It is not affiliated with or endorsed by the Omamail project.

What differs from Omamail:

- **Recipient suggestions:** Up / Down (and Ctrl+N / P, Ctrl+J / K) walk the matches and Return takes the highlighted one; a touchpad tap on a match chooses it ([huacnlee/omamail#637](https://github.com/huacnlee/omamail/issues/637)).
- **Sent list:** after a send is confirmed, the list on screen is read again, so the message appears in Sent at once instead of at the next periodic check.
- **No usage statistics:** no consent prompt, no tracking, and the send path is cut in both TSX and Rust, even if an Omamail install recorded an opt-in.
- **Identity:** app name Voicermail, app id `dev.mrvoicer.voicermail`, no in-app updater (it would install Omamail's releases). Mail data, accounts and keyring entries stay in Omamail's locations (`~/.config/omamail` and so on), so the two apps share accounts; run one at a time.

## Install Voicermail on Linux

Use a local build of this checkout with the NSH nightly, Node and Rust installed. Quit any running copy of Omamail or Voicermail first. The commands below are for a first install. They stop if an installation already exists.

```bash
(
  set -eu
  export MISE_RUST_VERSION=1.98.0
  package="$(mktemp -d)"
  nsh package --target linux -o "$package"
  app="$HOME/.local/share/voicermail"
  id=dev.mrvoicer.voicermail
  mkdir -p "$HOME/.local/share/applications" "$HOME/.local/share/icons" "$HOME/.local/bin"
  mkdir "$app"
  cp -a "$package/Voicermail/." "$app/"
  ln -s "$app/Voicermail" "$HOME/.local/bin/voicermail"
  install -m644 "$app/$id.png" "$HOME/.local/share/icons/$id.png"
  sed 's/^Exec=Voicermail$/Exec=voicermail/' "$app/$id.desktop" > "$HOME/.local/share/applications/$id.desktop"
)
```

Make sure `~/.local/bin` is on your desktop session’s PATH. Launch with `voicermail`. To update, build into a new directory and replace the contents of `~/.local/share/voicermail` with the new package while the app is closed. Keep the old directory until the new build works.

The root `install.sh` and `install.ps1` download **Omamail**. Its publishing workflow and website are disabled on this fork. The following overview describes upstream Omamail.

---

Omamail is a native email and calendar app with multiple accounts and keyboard navigation, for macOS, Linux and Windows.

It is built with [NSH (Native Shell)](https://nsh.dev): the interface is TSX drawn with native views, and the Rust mail library runs in the same process. One small package per platform, no web view, no bundled UI toolkit and no separate backend to install.

<img width="800" alt="Omamail — reading demo mail in the dark theme" src="docs/images/full-mail.webp" />

Screenshots show the native Linux app in its dark theme, using fictional demo mailboxes and messages.

**If this helps you, please [sponsor me](https://github.com/sponsors/huacnlee).**

For upstream Omamail, see [its installation guide](https://github.com/huacnlee/omamail#install).

## Features

- **Multiple mailboxes:** Gmail, Outlook, Microsoft 365, HEY, JMAP and IMAP/SMTP, including Fastmail, iCloud and self-hosted servers.
- **Mail and calendar:** read, search, compose, manage attachments and respond to meeting invitations. Available actions depend on your provider.
- **Keyboard navigation:** `j`/`k` to move, `r` to reply, `c` to compose, `/` to search and `?` for all shortcuts. See the [keyboard guide](docs/KEYS.md).
- **AI assistance:** ask about selected messages and review suggested drafts with Claude, OpenCode V2 or Codex. On Omarchy it follows your default agent; anywhere, you can select an agent and optional model in Settings. An unsupported system default disables the AI action with a setup explanation. Conversations retain follow-ups and draft proposals; `/clear`, `/history` and `/diagnose` manage the chat.
- **Desktop integration:** native notifications and a compact layout for smaller windows; on Linux, Omamail can also be the default `mailto:` handler.
- **Privacy controls:** credentials stored in the system keyring and remote images fetched only through a checked public-network path, never by the window.

<img width="265" alt="Omamail calendar" src="docs/images/full-calendar.webp" /> <img width="265" alt="Writing a message" src="docs/images/full-compose.webp" /> <img width="265" alt="Compact message list" src="docs/images/mini-list.webp" />

## Search and label mail with AI

Press **Alt+G** with no message open or choose **Mailbox…** in a message chat. In the unified inbox, choose one account. Try “Find invoices from last month.” Voicermail runs the suggested query through the mail provider and shows up to 20 matches at a time. The AI receives your request, the date, provider type and selection count. To ask about email content, check the messages you want, choose **Ask about selected…** and send a question.

For Gmail, try “Create a Receipts label” or “Label invoices from last month Receipts.” Review the label and checked messages before applying. Each page needs its own approval. **Undo** removes the assignments Voicermail added and keeps the label, existing assignments and Inbox placement.

You can also ask “Automatically label new mail with invoice in the subject Receipts.” After approval, Voicermail checks newly detected unread Gmail Inbox messages for a case-insensitive substring in the sender address or subject. This runs locally until you choose **Stop rule** or quit. No further AI requests are needed.

## Add your mailbox

Choose a provider in Settings. Released builds of Gmail sign in with an included Google OAuth client, and you can use your own instead; Outlook and Microsoft 365 need a Microsoft app registration. HEY uses the official [HEY CLI](https://github.com/basecamp/hey-cli). JMAP and IMAP usually use an app password or API token.

See [mailbox setup](docs/MAILBOXES.md) for provider instructions and limitations, including Microsoft 365 and Proton Mail Bridge.

## Make Omamail the default mail client

Omarchy opens HEY's web app on `SUPER+SHIFT+E`. On Omarchy (Linux), choose **Settings → Default mail client → Set as default** to make Omamail open `mailto:` links, `SUPER+SHIFT+E`, and `SUPER+SHIFT+ALT+E` for a new message.

The key bindings go in a clearly marked block in `~/.config/hypr/bindings.lua`; Omarchy's own files are never changed. **Undo** removes the block and leaves the file as it was. Setting Omamail as the default mail client is Linux-only for now.

## Text size

On Omarchy, Omamail follows the Omarchy font settings, so the whole window (text, icons and spacing) scales with `base-size` in `~/.config/omarchy/shell.toml`:

```toml
[font]
base-size = 14
```

The change applies without a restart. Elsewhere the base size is 14. To enlarge only the message body, use `Ctrl+=` / `Ctrl+-` / `Ctrl+0` in the reader; the zoom is remembered.

## Help and contributing

- [How the app links its mail library, the standalone CLI and releases](docs/BACKEND-RUNTIME.md)
- [Contributing](CONTRIBUTING.md): run from source, the repository layout, tests and pull request rules

Omamail is an independent project and is not affiliated with Google, Microsoft or 37signals. Gmail, Outlook and HEY belong to their respective trademark owners.

Licensed under the [MIT License](LICENSE).

## More projects

- [NSH](https://nsh.dev) — The cross-platform native GUI framework Omamail is built with: TSX or Rust, native views, small binaries and fast start-up.
- [Disktree](https://huacnlee.github.io/disktree/) — A native disk-space explorer for macOS and Linux. See what fills your disk as a nested treemap, and review every path before removing anything.
- [Omasend](https://huacnlee.github.io/omasend/) — A native LocalSend client. Share files, folders, screenshots, and text over your local network, with no account or cloud upload.
- [Noop](https://huacnlee.github.io/noop/) — Your own AI team. Claude Code and Codex agents on your own computers do the daily work and only ask when something really needs you.
- [huacnlee/cargo](https://huacnlee.github.io/cargo/) — A drop-in Cargo fork: every git worktree of a project shares one build directory, which stays under a size limit on its own.
- [omarchy-mihoro](https://github.com/huacnlee/omarchy-mihoro) — An Omarchy bar panel for Mihoro. Monitor your proxy, switch between Rule, Global, and Direct modes, and manage subscriptions.
- [omarchy-which-key](https://github.com/huacnlee/omarchy-which-key) — Which Key for the desktop. Hold Super to see a shortcut guide drawn from your active Omarchy and Hyprland keybindings.
