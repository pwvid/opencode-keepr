<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://openhop.cfd/assets/img/openhop-wordmark-dark.svg">
    <img src="https://openhop.cfd/assets/img/openhop-wordmark.svg" alt="openhop" width="360">
  </picture>
</p>

<p align="center">
  <b>Keep OpenCode working when you hit the free limit.</b><br>
  openhop gives OpenCode a fresh internet address the moment the limit appears and tells it to continue, so your chat keeps going.
</p>

<p align="center">
  <a href="https://openhop.cfd"><img alt="Download" src="https://img.shields.io/badge/Download-Windows-f2b318?style=for-the-badge&labelColor=1f2125"></a>
  <a href="https://openhop.cfd"><img alt="Website: openhop.cfd" src="https://img.shields.io/badge/Web-openhop.cfd-efede6?style=for-the-badge&labelColor=1f2125"></a>
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/License-MIT-efede6?style=for-the-badge&labelColor=1f2125"></a>
</p>

![openhop](https://openhop.cfd/assets/img/ui-preview.png)

---

## What it does

[OpenCode](https://opencode.ai/) has a free tier with a usage limit, counted per internet address. When you reach it,
OpenCode stops answering and shows a "free usage limit" message.

openhop runs quietly next to OpenCode and:

1. **Watches** OpenCode's log for the limit message.
2. **Hops** to a fresh internet address (through Cloudflare's free WARP app) in about 10 seconds.
3. **Continues** your chat: it clears the limit banner, sends "continue" for you and checks that it arrived.

Your chats and history are never changed or uploaded. You just keep working.

It's free and open source (MIT). It never asks for money or an account.

## What you need

| | |
|---|---|
| **Windows 10 or 11** (64-bit) | Linux works too (see [For advanced users](#for-advanced-users)). |
| **OpenCode** | The Desktop app or the `opencode` command. [Get OpenCode](https://opencode.ai/) |
| **Cloudflare WARP** (free) | The "1.1.1.1" app. openhop uses it to get fresh addresses. [Get WARP](https://one.one.one.one/) |
| **Microsoft Edge WebView2** | Windows 10 and 11 normally have it already. |

You do **not** need Python or any coding knowledge.

## Install (a few minutes)

1. **Install OpenCode** and open it once so it sets itself up.
2. **Install Cloudflare WARP** and open it once to accept its terms. No account needed, and you don't have to switch it on.
3. **Download `openhop.exe`** from **[openhop.cfd](https://openhop.cfd)** and open it. Nothing to install: it runs from
   anywhere. The first start can take up to a minute while Windows checks the file. The first screen checks that WARP
   and OpenCode are there and sets everything up.
4. **Use OpenCode as usual.** That's it. openhop updates itself.

> **"Windows protected your PC"?** openhop isn't signed with a paid certificate yet, so Windows may warn you the first
> time. Click **More info → Run anyway**. Every line of code is in this repository, and openhop.cfd shows each
> download's SHA-256 so you can check the file.

## Everyday use

openhop lives in the **tray** (the icons by the clock). The dot on its icon tells you how things are:

| Dot | Meaning |
|---|---|
| 🟢 Green | Everything is working. |
| 🟡 Amber | Working, but something needs a look (or openhop is switching to a new address). |
| 🔴 Red | OpenCode can't work right now. Open openhop and press **Fix everything**. |

**Click the icon** to open openhop. **Right-click it** for quick actions: **Get a new IP** (switch address right
now), **Fix everything** (checks every part and repairs what it can) and **Quit openhop**.

Closing the window with **X** keeps openhop running in the tray. Use **Quit openhop** to close it completely.
openhop starts with Windows (you can turn that off under **Advanced → openhop app**).

You get a small notification when something needs you, and when openhop switched to a new address for you.

### The window

- **Simple**: is it working, launch OpenCode, get a new IP, protection on/off, token usage.
- **Advanced**: connection type, logs, error history, repair tools and settings.
- **Ranking** *(optional)*: a leaderboard of openhop users. Nothing is sent unless you join.
- **Report a problem** (top bar): sends logs and settings (never your chats) to the openhop team. You see the report
  before it's sent.

### Connection type

- **Only OpenCode** *(recommended)*: only OpenCode goes through Cloudflare. Your browser, games and calls stay on
  your normal internet and are never interrupted when openhop switches address.
- **Whole PC**: everything on your computer goes through Cloudflare WARP.
- **Other routes:** Tor (openhop downloads it if you pick it), your own proxy list, or "clean endpoints" for networks
  where Cloudflare is slow or blocked. When WARP's addresses run out, openhop can switch to Tor by itself.

### Extras in OpenCode Desktop

openhop adds a few small things to OpenCode Desktop (each one can be turned off under **Advanced → openhop app**):
voice typing in the chat box (turned into text on your PC), a website or icon for each project, and the
"openhop.cfd" mark on the start screen.

## Something isn't working?

Press **Fix everything** first. It solves most problems. If it doesn't, find your message below.

<details>
<summary><b>openhop doesn't open, or opens and closes by itself</b></summary>

1. Wait a minute. The first start can be slow while Windows checks the file. Opening it again doesn't help.
2. Click the `^` arrow by the clock: openhop may already be running there.
3. Check your antivirus: **Windows Security → Virus & threat protection → Protection history**. If openhop is there,
   allow or restore it. Antivirus programs often stop apps that aren't signed yet.
4. If it says WebView2 or .NET is missing, it tells you what to install.
5. Still nothing? Paste `%LOCALAPPDATA%\openhop\logs` into File Explorer and share `startup.log` (and `crash.log`).
</details>

<details>
<summary><b>OpenCode says "Unable to connect" / <code>ECONNREFUSED</code></b></summary>

openhop's background service isn't running, so OpenCode can't connect. Open openhop and press **Fix everything**.
It usually takes a couple of seconds.
</details>

<details>
<summary><b>The "free usage limit" banner is still there, or the chat didn't continue</b></summary>

Wait about 10 seconds. openhop needs a moment to switch address and send "continue". If openhop says
"The 'continue' didn't reach your chat", press **Send again**. You can also press **Get a new IP**, or type
`continue` yourself.
</details>

<details>
<summary><b>WARP keeps "Connecting…" or shows <code>CF_HAPPY_EYEBALLS_MITM_FAILURE</code></b></summary>

Your network is blocking or slowing Cloudflare. Press **Fix everything**. If it keeps happening, go to **Advanced →
Connection type → Clean endpoints**, press **Test**, and apply the fastest one. In very restricted countries, try **Tor**.
</details>

<details>
<summary><b>"Port already in use"</b></summary>

An old copy of openhop (or of "Opencode Unlimited") is still holding it. Press **Fix everything**, and delete old
`.exe` versions you no longer use: an old version can replace the background service with its older code.
</details>

<details>
<summary><b>Still stuck?</b></summary>

Press **Report a problem** in openhop and describe what you see. Screenshots help a lot.
</details>

## What openhop changes on your PC

Everything runs on your computer. To do its job, openhop:

- switches Cloudflare WARP's settings (mode and protocol) when you pick a connection type;
- points OpenCode at openhop's local connection (`127.0.0.1:41987`) through OpenCode's own settings;
- runs two background helpers (one keeps the connection healthy, one watches for the limit), plus a "start with
  Windows" entry you can turn off;
- clears OpenCode Desktop's "free limit" lock after switching address, without touching your chats;
- patches OpenCode Desktop's `app.asar` so the "free limit" card doesn't hide the chat box, and for the extras above
  (a backup is kept and restored on uninstall);
- checks openhop.cfd for new versions every few hours (signed and verified before installing; can be turned off) and
  for announcements from the openhop team.

The full list, with every internet connection and the file in the code that does each thing, is in
**[SECURITY.md](SECURITY.md)**.

**Uninstall:** open openhop, switch to **Advanced** and press **Uninstall** (under Setup). That stops the background
helpers, removes the startup entry and puts OpenCode back as it was. Then delete `openhop.exe`.
On Linux, run `bash uninstall.sh` from the source folder.

---

## For advanced users

<details>
<summary><b>How it works</b></summary>

OpenCode's free limit is counted per internet address (an IPv6 `/64` block on WARP). openhop routes OpenCode through a
small local proxy on `127.0.0.1:41987` and sends that traffic out through Cloudflare WARP. When the limit appears in
OpenCode's log, it asks WARP for a new address, removes OpenCode Desktop's local free-limit lock from
`drafts.sqlite` (history tables are never modified) and sends `continue` with `opencode run --session <id> continue`,
then checks OpenCode's database that it arrived.

```
OpenCode Desktop / CLI
        │  HTTPS via 127.0.0.1:41987 (openhop proxy)
        ▼
 ┌─ Only OpenCode (default) ─▶ WARP local SOCKS5 :40000 (MASQUE) ─▶ Cloudflare ─▶ fresh IPv6 /64
 ├─ Whole PC ───────────────▶ WARP system tunnel (WireGuard)
 ├─ Clean endpoint ─────────▶ WARP pinned to an unthrottled Cloudflare IP
 ├─ Tor ────────────────────▶ 127.0.0.1:9050 / 9150 ─▶ new circuit per hop
 └─ Custom proxies ─────────▶ your SOCKS5/HTTP pool, round-robin
```
</details>

<details>
<summary><b>Command line (Windows)</b></summary>

`openhop.exe --doctor` runs a health check in the terminal, `openhop.exe --hop` gets a new address, and
`openhop.exe --tray` starts in the tray. After setup, the `opencode` command is routed through openhop automatically,
and these commands work in any new terminal: `openhop` (open the app), `openhop-hop` and `openhop-doctor`.
</details>

<details>
<summary><b>Linux (desktop, server or VPS)</b></summary>

```bash
bash install.sh
```

Works on Debian/Ubuntu, Fedora, Arch, openSUSE and NixOS. Installs two systemd services (keeper + guard), runs WARP
in local-proxy mode so your normal routing and SSH are never touched, and sends "continue" by itself after a hop.
It adds `opencode-unlimited-hop` and `opencode-unlimited-doctor` (the Linux side still uses the old internal name, so
existing installs keep working).
</details>

<details>
<summary><b>Run or build from source</b></summary>

Get the source zip from [openhop.cfd](https://openhop.cfd) (Downloads), then:

```powershell
pip install -r requirements.txt
python src\openhop_app.py                                   # run
powershell -ExecutionPolicy Bypass -File .\build.ps1        # build the .exe
```
</details>

---

## Disclaimer

openhop is an independent, unofficial project. It isn't affiliated with or endorsed by OpenCode or Cloudflare. It works
around OpenCode's free-tier limit; use it at your own risk and follow the terms of the services you use.

## Credits

**openhop** · [openhop.cfd](https://openhop.cfd) · based on the original
[Opencode Unlimited](https://github.com/ShadowySphinX/Opencode-Unlimited-Limit-Bypass-) by **Avatar (ShadowySphinX)**.

## License

[MIT](LICENSE). Copyright (c) 2026 Avatar (ShadowySphinX). Modifications Copyright (c) 2026 openhop (https://openhop.cfd).
