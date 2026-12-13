# RusSSH

**An SSH client for Linux with a vault of hosts and keys, written in Rust with [GPUI Kit](https://github.com/longbridge/gpui-kit).**

RusSSH keeps your servers, groups and keys in one place and opens each connection in a tab
with a GPU-rendered terminal. It does SSH and only SSH: no SFTP, Telnet, Mosh or serial.

![The host vault](docs/images/vault.png)

## Features

- **Host vault.** Save hosts with a label, address, port, user, tags and key. Click a card to
  connect, or right-click to edit, duplicate or delete. Switch between grid and list views.
- **Groups.** Nest hosts in groups. A group can set a default user and key for the hosts inside
  it, and subgroups inherit from their parents.
- **Quick connect.** Type `user@host:port` (or `ssh -p 2222 user@host`) in the search bar and
  press Enter. The same works from the command line: `russsh deploy@web-1`.
- **Keychain.** Generate Ed25519, ECDSA P-256 or RSA-4096 keys, or import existing OpenSSH,
  PEM/PKCS#8 and PuTTY keys. Copy the public key for `authorized_keys` from the key's details.
- **Authentication like OpenSSH.** RusSSH tries the host's keychain key, then ssh-agent keys,
  then unencrypted `~/.ssh/id_*` keys, then the password and keyboard-interactive prompts
  (one-time codes included).
- **Host key checking.** On a first connection RusSSH shows the key fingerprint and asks before
  trusting it. A changed key gets a red warning. Keys already in `~/.ssh/known_hosts` are trusted.
  The Known Hosts screen lists every key you accepted and lets you remove them.
- **A full terminal.** Built on `alacritty_terminal`: 256 colors and true color, bold, italic,
  underline styles, wide CJK and emoji characters, IME input, mouse reporting for `tmux`, `htop`
  and `vim`, bracketed paste, alternate-scroll for `less`, synchronized updates and 10,000 lines
  of scrollback.
- **Tabs.** Each session is a tab with a status dot: yellow when it needs your input, green for
  unread output, red when it has ended. Closed sessions keep their scrollback and offer Reconnect.
- **Settings & live terminal panel.** Dark, light or system app theme; terminal font, size,
  cursor style and 17 color schemes (RusSSH Dark/Light, Flexoki Dark/Light, Kanagawa
  Wave/Dragon/Lotus, Hacker Blue/Green/Red, Everforest Dark/Light, Night Owl, Light Owl, Solarized
  Dark, Dracula, Nord). Toggle the right-hand Appearance & Session panel (`Ctrl+Shift+B`) inside
  any session to preview and switch themes or fonts live.

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| Ctrl+Shift+T | New connection (opens the vault with the search focused) |
| Ctrl+Shift+W | Close the current tab |
| Ctrl+Tab, Ctrl+Shift+Tab | Next or previous tab (also Ctrl+PageDown, Ctrl+PageUp) |
| Ctrl+Shift+C, Ctrl+Shift+V | Copy and paste in the terminal (Shift+Insert pastes too) |
| Middle click | Paste the primary selection |
| Shift+PageUp, Shift+PageDown | Scroll back through the terminal history |
| Ctrl+=, Ctrl+-, Ctrl+0 | Larger, smaller or default terminal font |
| Ctrl+Shift+B | Toggle the right-hand Appearance & session panel |
| Ctrl+Shift+Q | Quit |

Tab, Shift+Tab and Ctrl+C always go to the program running in the terminal. On the connection
card, Tab moves between the buttons and Enter presses the focused one. Hold Shift to select text
while a program is capturing the mouse.

## Where things are stored

| What | Where |
| --- | --- |
| Hosts, groups, keychain list, settings | `~/.config/russsh/` (TOML) |
| Private keys | `~/.local/share/russsh/keys/` (OpenSSH format, mode 0600, encrypted if they have a passphrase) |
| Accepted host keys | `~/.local/share/russsh/known_hosts.toml` |
| Passwords and key passphrases | The system keyring (Secret Service: GNOME Keyring, KWallet, KeePassXC) |
| Logs | `~/.local/state/russsh/logs/` |

Passwords are never written to the TOML files. Set `RUSSSH_HOME=/some/dir` to keep everything in
one directory instead, which is handy for testing.

## Building from source

You need a recent stable Rust toolchain (see `rust-toolchain.toml`), a C compiler, `pkg-config`,
and the development files for Wayland, xkbcommon, X11/XCB, fontconfig and FreeType. GPUI renders
with Vulkan, so install the Vulkan driver for your GPU.

```sh
cargo build --release
./target/release/russsh
```

For **Arch Linux (x86_64)** and **Arch Linux ARM (aarch64)**, create a standalone source
package, then build it on the target machine:

```sh
sudo pacman -S --needed base-devel rust python
python3 packaging/arch/prepare.py
cd dist/arch
makepkg -si
```

This installs the desktop entry and icon too. See [Arch packaging](packaging/arch/README.md)
for package filenames, distribution and runtime requirements.

## Tests

```sh
cargo test
```

The tests cover the stores (hosts and group inheritance, keychain, known hosts, TOML
round-trips), key and mouse encoding, color schemes and the terminal grid. End-to-end session
tests run against an in-process SSH server: password retries, saved passwords, encrypted keys,
keyboard-interactive codes, trusted, unknown and changed host keys, cancelling, and refused
connections. Headless GPUI tests render every screen, save a host through the editor, check
that Tab and Ctrl+C reach the terminal, and connect for the first time using only the keyboard.

## Not supported yet

- `~/.ssh/config` is not read, so aliases, `ProxyJump` and per-host options there don't apply.
- Port forwarding, jump hosts, agent forwarding, SFTP, OpenSSH certificates and FIDO2 keys.
- Split panes and snippets.

## License

MIT OR Apache-2.0
