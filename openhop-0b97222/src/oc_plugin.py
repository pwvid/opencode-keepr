"""openhop's plugin for OpenCode 2.6 and later (OpenCode's own plugin system; older versions: desktop_brand.py).

It lives in OpenCode's plugins folder and has two parts:
- the server part (index.js) keeps a request that hit the free limit waiting until openhop has an address that works,
  and passes the window part's questions on to openhop's local helper (opencode_extras.py);
- the window part (gui/) draws the bar above the message box and "Edit project" in a chat's right-click menu.

OpenCode asks the user to allow the window part the first time, and again whenever one of its files changes, so those
files only change when they have to.
"""

from __future__ import annotations

import json
import os
import re
import shutil
from pathlib import Path

from ouc_common import DEST_DIR, desktop_kind, find_opencode_desktop

PLUGIN_ID = "openhop"
SETTING = "opencode_plugin"   # app_settings.json, on by default
MARK = "openhop-plugin"     # in package.json: a folder without it isn't ours and is never touched

PACKAGE = """{
  "name": "openhop-plugin",
  "version": "1.0.0",
  "description": "openhop inside OpenCode (https://openhop.cfd)",
  "type": "module",
  "exports": { ".": "./index.js", "./gui-experimental": "./gui/plugin.toml" }
}
"""

SERVER_JS = r"""// openhop: keeps a chat going when OpenCode's free limit cuts it off. https://openhop.cfd
import fs from "node:fs"
import net from "node:net"
import os from "node:os"
import path from "node:path"

const DATA = process.env.OPENHOP_DATA || path.join(process.platform === "win32"
  ? process.env.LOCALAPPDATA || path.join(os.homedir(), "AppData", "Local")
  : process.env.XDG_DATA_HOME || path.join(os.homedir(), ".local", "share"), "openhop")
const PORT = Number(process.env.OUC_EXTRAS_PORT || 41993)
const POLL_MS = 2000
const GIVE_UP = 20 // questions in a row without an answer: openhop isn't running

const sleep = (ms) => new Promise((done) => setTimeout(done, ms))

// A plain socket: fetch would send this through openhop's own proxy.
function ask(method, url, body, timeout = 5000) {
  return new Promise((resolve, reject) => {
    const token = fs.readFileSync(path.join(DATA, "extras_token"), "utf8").trim()
    const data = body === undefined ? Buffer.alloc(0) : Buffer.isBuffer(body) ? body : Buffer.from(JSON.stringify(body))
    const socket = net.connect(PORT, "127.0.0.1")
    const chunks = []
    socket.setTimeout(timeout, () => socket.destroy(new Error("timeout")))
    socket.on("connect", () => {
      socket.write(`${method} ${url} HTTP/1.0\r\nHost: 127.0.0.1\r\nX-Openhop-Token: ${token}\r\n` +
        `Content-Length: ${data.length}\r\n\r\n`)
      if (data.length) socket.write(data)
    })
    socket.on("data", (chunk) => chunks.push(chunk))
    socket.on("error", reject)
    socket.on("close", () => {
      const all = Buffer.concat(chunks)
      const cut = all.indexOf("\r\n\r\n")
      if (cut < 0) return reject(new Error("no answer"))
      try {
        const answer = JSON.parse(all.subarray(cut + 4).toString("utf8"))
        if (all.subarray(0, 20).toString().includes(" 200 ")) resolve(answer)
        else reject(new Error(answer.error || "failed"))
      } catch (error) {
        reject(error)
      }
    })
  })
}

const NOTE = {
  en: "Free limit reached on this address (openhop).",
  es: "Límite gratis alcanzado en esta dirección (openhop).",
}
const isLimit = (error) => error?.type === "provider.free-limit" ||
  (error?.type === "provider.quota" && Object.values(NOTE).includes(error.message))

const any = { type: "object" }
const rpc = {
  id: "openhop",
  events: {},
  methods: {
    state: { input: any, output: any },
    stop: { input: any, output: any },
    move: { input: any, output: any },
    renew: { input: any, output: any },
    project: { input: any, output: any },
    editProject: { input: any, output: any },
  },
}

export default {
  id: "openhop",
  async setup(ctx) {
    const version = String(ctx.app?.version || "")

    // Chats stopped in OpenCode while they were on hold: {chat: when}.
    const stopped = new Map()
    const closing = new AbortController()
    void (async () => {
      try {
        const events = ctx.event.subscribe({ types: ["session.execution.interrupted"], signal: closing.signal })
        for await (const event of events) {
          const chat = (event.data || event.properties || {}).sessionID
          if (chat) stopped.set(chat, Date.now())
        }
      } catch {}
    })()

    // With its own name, OpenCode Desktop puts a card about this error over the chat.
    await ctx.session.hook("http.response", async (event) => {
      if (event.response?.status !== 429) return
      const body = await event.response.clone().text().catch(() => "")
      if (!body.includes("FreeUsageLimitError")) return
      const state = await ask("GET", "/chat/state?v=" + encodeURIComponent(version)).catch(() => ({}))
      if (!state.hide || state.phase === "off") return
      const headers = new Headers(event.response.headers)
      headers.delete("content-length")
      headers.delete("content-encoding")
      event.response = Response.json({ type: "error", error: { type: "insufficient_quota", code: "insufficient_quota",
        message: NOTE[state.lang] || NOTE.en } }, { status: 429, headers })
    })

    await ctx.session.hook("retry", async (event) => {
      if (!isLimit(event.error)) return
      const chat = event.sessionID
      const began = Date.now()
      for (let missed = 0; missed < GIVE_UP; ) {
        let answer
        try {
          answer = await ask("POST", "/chat/wait", { session: chat, attempt: event.attempt, opencode: version })
          missed = 0
        } catch {
          missed++
        }
        if (answer?.do === "go") {
          event.decision = { retry: true, delay: 0 }
          return
        }
        if (answer?.do === "stop") return
        await sleep(POLL_MS)
        if (stopped.get(chat) >= began) {
          await ask("POST", "/chat/stop", { session: chat, ended: true }).catch(() => {})
          return
        }
      }
    })

    const safe = (run) => async (input) => {
      try {
        return await run(input || {})
      } catch {
        return { ok: false, phase: "gone", held: [] }
      }
    }
    await ctx.rpc.register(rpc, {
      state: safe(() => ask("GET", "/chat/state?v=" + encodeURIComponent(version))),
      stop: safe((input) => ask("POST", "/chat/stop", { session: String(input.session || "") })),
      move: safe((input) => ask("POST", "/chat/move", { session: String(input.session || "") }, 60000)),
      renew: safe(() => ask("POST", "/chat/renew", {})),
      project: safe((input) => ask("POST", "/project/get", input, 30000)),
      editProject: safe((input) => ask("POST", "/project/set", input, 30000)),
    })
    return () => closing.abort()
  }
}
"""

GUI_TOML = """id = "openhop"
name = "openhop"
version = "1.0.0"
contract = "1.22"
entry = "init.js"
description = "Keeps your chats going at the free limit."
capabilities = ["server-rpc"]
"""

GUI_JS = r"""// openhop inside OpenCode. https://openhop.cfd
const plugin = require("@opencode/plugin")
const ui = require("@opencode/ui")

const AMBER = ui.hex("#f2b318")

module.exports = plugin.defineWindow((ctx) => {
  const { Server, I18n, Composer, Dialog, Sessions, Tabs, Toast, Images } = ctx.services
  const t = (key, values) => I18n.T(key, values)

  // Calls openhop through the server part. OpenCode starts that part the first time a folder is used, so the first
  // answer may not come.
  async function call(method, input, timeout = 30) {
    const directory = Composer.Directory() || undefined
    for (let i = 0; i < 3; i++) {
      const res = await Server.RpcAsync("openhop", method, input || {}, { directory, timeout })
      if (res.ok) return (res.json && res.json.output) || res.json || {}
      await task.wait(0.7)
    }
    return { ok: false, phase: "gone", held: [] }
  }

  const mark = (color = AMBER, size = 14) => ui.icon("openhop:mark", { size, color })

  // ------------------------------------------------------------------ the bar above the message box
  const changed = ctx.CreateSignal()
  let state = { phase: "gone", held: [] }
  let shown = ""
  let brand = true // the switch in openhop's settings
  let moving = "" // the chat being moved to a new one
  let asked = 0 // when "New IP" was pressed, until a newer address arrives

  async function refresh() {
    if (!Server.IsLive() || !Server.IsLocal() || !Composer.Active()) return
    const got = await call("state")
    state = got.phase ? got : { phase: "gone", held: [] }
    if (got.phase) brand = got.brand !== false
    if (asked && (state.ip_at * 1000 > asked || Date.now() - asked > 90000)) asked = 0
    redraw()
  }

  function redraw() {
    const now = JSON.stringify([state.phase, state.held, state.closed, moving, state.n, state.max, state.back, asked > 0, brand,
      state.phase === "ok" ? age() : ""])
    if (now === shown) return
    shown = now
    changed.Fire()
  }

  task.spawn(async () => {
    for (;;) {
      try {
        await refresh()
      } catch {}
      await task.wait(state.phase === "search" || asked ? 1.5 : 4)
    }
  })

  function age() {
    const minutes = Math.floor((Date.now() / 1000 - state.ip_at) / 60)
    if (!state.ip_at || minutes >= 1440) return t("on")
    if (minutes < 1) return t("fresh")
    return minutes < 60 ? t("minutes", { n: minutes }) : t("hours", { n: Math.floor(minutes / 60) })
  }

  function act(name, input) {
    task.spawn(async () => {
      await call(name, input)
      await refresh()
    })
  }

  function move(session) {
    moving = session
    redraw()
    task.spawn(async () => {
      const got = await call("move", { session }, 70)
      moving = ""
      await refresh()
      if (got.session) Tabs.Open({ sessionId: got.session })
      else tell("moveFailed")
    })
  }

  // One small block per address: used up (dim), being tried (amber), still to come (outline).
  function steps(n, max) {
    const blocks = []
    for (let i = 1; i <= Math.min(max, 15); i++) {
      blocks.push(ui.box({ key: "s" + i, w: 10, h: 4, radius: 1,
        fill: i < n ? "text-weaker" : i === n ? AMBER : "surface-3" }))
    }
    return ui.row({ gap: 3, align: "center" }, blocks)
  }

  const row = (children) => ui.row({ w: "full", h: 30, px: 10, gap: 8, align: "center" }, children.filter(Boolean))
  const button = (key, text, onPress, disabled) =>
    ui.button({ key, text, size: "small", variant: "ghost-muted", disabled, onPress })

  ctx.AddSlot({
    id: "bar",
    at: "composer.before",
    render: (view, props) => view.Memo("bar", [props.sessionId || "", changed.Version(), t("on"), props.draft, view.dark,
      props.draft ? Images.State(word(view.dark)).status : ""].join(), () => {
      const line = status(view, props)
      if (!props.draft || !brand) return line
      const up = line ? 30 : 0
      return ui.box({ w: "full", h: up }, [cover(view, up), line].filter(Boolean))
    }),
  })

  function status(view, props) {
    if (state.phase === "gone") return null
    if (state.phase === "off") {
      return row([mark("icon-weaker"), ui.text(t("off"), { size: 12, color: "text-weaker" })])
    }
    if (props.sessionId && state.held.includes(props.sessionId)) {
      const paused = state.phase === "paused"
      return row([mark(),
        ui.text(paused ? t("paused", { time: state.back }) : t("search"), { size: 12, color: "text-strong" }),
        paused ? null : steps(state.n, state.max),
        ui.spacer(),
        button("stop", t("stop"), view.Handler(() => act("stop", { session: props.sessionId })))])
    }
    const next = (state.closed || {})[props.sessionId]
    if (next !== undefined) {
      const busy = moving === props.sessionId
      return row([mark(),
        ui.text(t(next ? "moved" : "closed"), { size: 12, color: "text-strong" }),
        ui.spacer(),
        button("move", t(next ? "open" : busy ? "moving" : "move"), view.Handler(() =>
          next ? Tabs.Open({ sessionId: next }) : move(props.sessionId)), busy)])
    }
    return row([mark(),
      ui.text(asked ? t("changing") : age(), { size: 12, color: "text-weak" }),
      ui.spacer(),
      state.mode === "vpn" ? null : button("renew", t("renew"), view.Handler(() => {
        asked = Date.now()
        redraw()
        act("renew")
      }), asked > 0)])
  }

  // The start screen: openhop.cfd over OpenCode's own big word. That word always sits right above the message box, so
  // a patch with the window's background covers it and ours is drawn there, as faint as theirs.
  const WORD = "/*WORDMARK*/"
  const words = {}
  const word = (dark) => words[dark] || (words[dark] = Images.FromSvg(WORD.replace(/INK/g, dark ? "#fff" : "#000")))
  const cover = (view, up) => ui.col({ key: "word", pin: { left: 0, right: 0, bottom: up }, h: 124, pb: 18, fill: "bg-base",
    align: "center", justify: "end" }, [
    ui.image({ image: word(view.dark), w: "78%", maxW: 546, h: 98, fit: "contain", label: "openhop.cfd" })])

  // ------------------------------------------------------------------ "Edit project" in a chat's right-click menu
  // OpenCode's own page can't be opened by a plugin, so this edits the same things in a small dialog.
  const tell = (key) => Toast.Show({ title: t(key) })
  const COLORS = ["orange", "yellow", "cyan", "green", "red", "pink", "blue", "purple"]
  const projectChanged = ctx.CreateSignal()
  const name = ctx.CreateEditor("")
  const script = ctx.CreateEditor("")
  let project = { color: "", folder: "" } // the one in the dialog
  let saving = false

  async function editProject(chat) {
    const session = Sessions.Get(chat)
    if (!session) return
    const got = await call("project", { id: session.projectId || "", directory: session.directory })
    if (!got.ok) return tell(got.error === "no_project" ? "noProject" : "noOpenhop")
    project = { id: got.id, color: got.color, folder: got.folder }
    saving = false
    name.SetText(got.name)
    script.SetText(got.start)
    projectChanged.Fire()
    Dialog.Open("project")
  }

  async function save() {
    if (saving) return
    saving = true
    projectChanged.Fire()
    const got = await call("editProject", { id: project.id, name: name.Text().trim(), color: project.color, start: script.Text().trim() })
    saving = false
    projectChanged.Fire()
    if (got.ok) Dialog.Close()
    else tell("projectFailed")
  }

  const label = (key, node) => ui.col({ key, w: "full", gap: 6, align: "stretch" }, [
    ui.text(t(key), { size: 12, color: "text-weak" }), node])

  ctx.AddDialog({
    id: "project",
    title: t("editProject"),
    render: (view) => view.Memo("project", `${projectChanged.Version()}:${name.Version()}:${script.Version()}`, () =>
      ui.col({ w: "full", px: 16, pt: 16, pb: 16, gap: 16, align: "stretch" }, [
        ui.text(t("editProject"), { size: 15, weight: 600, color: "text-strong" }),
        label("projectName", ui.field({ key: "name", w: "full", editor: name, placeholder: project.folder,
          onSubmit: view.Handler(() => task.spawn(save)) })),
        label("projectColor", ui.row({ gap: 8, align: "center" }, COLORS.map((color) =>
          ui.box({ key: color, w: 28, h: 28, radius: 6, center: true, cursor: "pointer", role: "button", label: color,
            fill: `avatar-${color}`, onPress: view.Handler(() => {
              project.color = color
              projectChanged.Fire()
            }) }, project.color === color ? [ui.icon("check", { size: 16, color: "avatar-text" })] : [])))),
        label("projectStart", ui.field({ key: "start", w: "full", editor: script, multiline: true, mono: true,
          placeholder: "npm install" })),
        ui.row({ w: "full", justify: "end", gap: 8 }, [
          button("cancel", t("cancel"), view.Handler(() => Dialog.Close())),
          ui.button({ key: "save", text: t("save"), variant: "contrast", loading: saving, onPress: view.Handler(() => task.spawn(save)) }),
        ]),
      ])),
  })
  ctx.AddMenuItem({
    menu: "session.row",
    id: "project",
    title: t("editProject"),
    when: (chat) => !!Sessions.Get(chat)?.directory,
    run: (chat) => task.spawn(() => editProject(chat)),
  })
})
"""

LOCALES = {
    "en": """{
  "on": "Protected",
  "fresh": "Protected · new IP just now",
  "minutes": "Protected · new IP {{n}} min ago",
  "hours": "Protected · new IP {{n}} h ago",
  "off": "openhop is off",
  "search": "Free limit reached. Trying another IP",
  "paused": "All IPs are used up. Free messages come back around {{time}}",
  "changing": "Changing IP…",
  "renew": "New IP",
  "stop": "Stop",
  "closed": "OpenCode closed this chat on the free plan",
  "move": "Continue in a new chat",
  "moving": "Opening…",
  "moved": "The work goes on in another chat",
  "open": "Open it",
  "moveFailed": "The new chat couldn't be opened.",
  "noOpenhop": "openhop isn't running. Open it and try again.",
  "editProject": "Edit project",
  "projectName": "Name",
  "projectColor": "Color",
  "projectStart": "Script for each new worktree",
  "projectFailed": "The project couldn't be saved.",
  "noProject": "This folder isn't a project.",
  "cancel": "Cancel",
  "save": "Save"
}
""",
    "es": """{
  "on": "Protegido",
  "fresh": "Protegido · IP nueva ahora mismo",
  "minutes": "Protegido · IP nueva hace {{n}} min",
  "hours": "Protegido · IP nueva hace {{n}} h",
  "off": "openhop está apagado",
  "search": "Límite gratis. Probando otra IP",
  "paused": "Todas las IP están gastadas. Los mensajes gratis vuelven sobre las {{time}}",
  "changing": "Cambiando de IP…",
  "renew": "IP nueva",
  "stop": "Parar",
  "closed": "OpenCode ha cerrado este chat en el plan gratis",
  "move": "Seguir en un chat nuevo",
  "moving": "Abriendo…",
  "moved": "El trabajo sigue en otro chat",
  "open": "Abrirlo",
  "moveFailed": "No se ha podido abrir el chat nuevo.",
  "noOpenhop": "openhop no está en marcha. Ábrelo y prueba otra vez.",
  "editProject": "Editar proyecto",
  "projectName": "Nombre",
  "projectColor": "Color",
  "projectStart": "Script al crear cada worktree",
  "projectFailed": "No se ha podido guardar el proyecto.",
  "noProject": "Esta carpeta no es un proyecto.",
  "cancel": "Cancelar",
  "save": "Guardar"
}
""",
}


ICON_MARK = """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><path fill="currentColor" d="M20 12h17v76H20z\
M43 38h9q28 0 28 28v22H63V66q0-11-11-11h-9z"/></svg>
"""


def _wordmark() -> str:
    """The same drawing as in older versions of OpenCode (desktop_brand), as one picture. INK = white or black."""
    from desktop_brand import wordmark_svgs
    base, strong, width = wordmark_svgs()
    inner = [re.sub(r"^<svg[^>]*>|</svg>$", "", svg) for svg in (base, strong)]
    return (f"<svg xmlns='http://www.w3.org/2000/svg' width='{width * 6}' height='252' viewBox='0 0 {width} 42' fill='INK'>"
            f"<g opacity='.075'>{inner[0]}</g><g opacity='.15'>{inner[1]}</g></svg>").replace('"', "'")


def files() -> dict[str, str]:
    out = {"package.json": PACKAGE, "index.js": SERVER_JS, "gui/plugin.toml": GUI_TOML, "gui/init.js": GUI_JS.replace("/*WORDMARK*/", _wordmark()),
           "gui/icons/mark.svg": ICON_MARK}
    out.update({f"gui/locales/{lang}.json": text for lang, text in LOCALES.items()})
    return out


def plugin_dir() -> Path:
    base = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    return base / "opencode" / "plugins" / PLUGIN_ID


def _ours(d: Path) -> bool:
    try:
        return MARK in (d / "package.json").read_text(encoding="utf-8")
    except (OSError, ValueError):
        return False


def installed(d: Path | None = None) -> bool:
    """True when the folder holds exactly this version's files."""
    d = d or plugin_dir()
    try:
        return all((d / name).read_bytes() == text.encode("utf-8") for name, text in files().items())
    except OSError:
        return False


def install(d: Path | None = None) -> bool:
    """Write the plugin (only the files that differ). False when a folder with that name isn't ours."""
    d = d or plugin_dir()
    if d.exists() and any(d.iterdir()) and not _ours(d):
        return False
    wanted = files()
    for name in sorted(wanted, key=lambda n: n != "package.json"):   # first, so a half-written folder is still ours
        path, data = d / name, wanted[name].encode("utf-8")
        if path.is_file() and path.read_bytes() == data:
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp = path.with_name(path.name + ".tmp")
        tmp.write_bytes(data)
        os.replace(tmp, path)
    return True


def remove(d: Path | None = None) -> bool:
    d = d or plugin_dir()
    if not d.exists():
        return True
    if not _ours(d):
        return False
    shutil.rmtree(d, ignore_errors=True)
    return not d.exists()


def wanted() -> bool:
    """The setting is on and OpenCode Desktop is 2.6 or later (the first one with these plugins)."""
    try:
        raw = json.loads((DEST_DIR / "app_settings.json").read_text(encoding="utf-8"))
        if isinstance(raw, dict) and raw.get(SETTING) is False:
            return False
    except (OSError, ValueError):
        pass
    return desktop_kind(find_opencode_desktop()) == "native"


def sync() -> str:
    """Put the plugin in or take it out, as the setting says. Returns what was done ('' = nothing to do)."""
    d = plugin_dir()
    if wanted():
        if installed(d):
            return ""
        return "installed" if install(d) else "not installed: another plugin uses the folder"
    if d.exists() and _ours(d):
        return "removed" if remove(d) else "couldn't be removed"
    return ""
