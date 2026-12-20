// Small vanilla JS for the server-rendered pages: theme toggle, mobile nav,
// code highlighting, kudos, the page-view beacon and "reading now"
// heartbeat, the Sea's page boot and minimap, and the glue that starts the
// Elm app on /admin and the games (window.startElm).
//
// Turbo Drive makes links between the content pages fetch the next page
// and swap in its <body> instead of doing a full reload, so this script
// (and the <head>) stays loaded and `boot` runs again after every visit.
// The Elm pages, the Sea and /rpsb always get a full page load.
import * as Turbo from "@hotwired/turbo"
import hljs from "highlight.js/lib/common"
import {seaBus} from "./sea/bus.js"

const $ = (sel, root = document) => root.querySelector(sel)
const sailorId = () => window.SAILOR_ID || ""

// -------------------------------------------------------------- turbo

// Pages that own their lifecycle (Elm + websockets, three.js, inline boot
// scripts) are left to the browser. Keep in step with `turbo_drive` in
// src/web.rs, which also marks those pages so Turbo reloads them and
// never takes over their links.
const fullLoad = (path) =>
  path === "/admin" || path.startsWith("/admin/") || path.startsWith("/games/") || path === "/sea" || path === "/rpsb"

// Forms stay plain browser submissions (login, the newsletter popup).
Turbo.config.forms.mode = "off"

document.addEventListener("turbo:click", (e) => {
  if (fullLoad(new URL(e.detail.url).pathname)) e.preventDefault() // a normal navigation
})
// Hover prefetch: the event's target is the link.
document.addEventListener("turbo:before-prefetch", (e) => {
  if (fullLoad(new URL(e.target.href, location.href).pathname)) e.preventDefault()
})

// Snapshots are kept for back/forward; leave out the one-off bits.
document.addEventListener("turbo:before-cache", () => {
  document.querySelectorAll("#flash, .kudos-confetti-field").forEach((el) => el.remove())
  const nav = $("#mobile-nav")
  if (nav) nav.classList.add("hidden")
})

function postJSON(url, body, opts = {}) {
  return fetch(url, {
    method: "POST",
    headers: {"Content-Type": "application/json"},
    body: JSON.stringify(body),
    credentials: "same-origin",
    ...opts
  })
}

// ------------------------------------------------------------ page chrome

function themeToggle() {
  const el = $("#theme-toggle")
  if (!el) return
  // The label names the theme you'd switch TO.
  const sync = () => {
    el.textContent = document.documentElement.dataset.theme === "dark" ? "Light" : "Dark"
  }
  sync()
  el.addEventListener("click", () => {
    const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark"
    document.documentElement.dataset.theme = next
    localStorage.theme = next
    sync()
  })
}

function mobileNav() {
  const toggle = $("#mobile-nav-toggle")
  const nav = $("#mobile-nav")
  if (!toggle || !nav) return
  toggle.addEventListener("click", () => nav.classList.toggle("hidden"))
}

function flash() {
  const el = $("[data-dismiss-flash]")
  if (!el) return
  el.addEventListener("click", () => el.remove())
  setTimeout(() => el.remove(), 6000)
}

// A way back into the sea, on every page but /sea once a sea session has
// docked somewhere. Dismissing hides it until the next dock.
function seaBanner() {
  const el = $("#sea-banner")
  if (!el) return
  const sync = () => {
    const show = sessionStorage.seaActive === "1" && sessionStorage.seaBannerDismissed !== "1"
    el.style.display = show ? "flex" : "none"
  }
  sync()
  const dismiss = $("[data-dismiss]", el)
  if (dismiss) {
    dismiss.addEventListener("click", () => {
      sessionStorage.seaBannerDismissed = "1"
      sync()
    })
  }
}

// Rendered markdown has <pre><code class="rust">…</code></pre>.
function highlight() {
  document.querySelectorAll(".markdown-content pre code:not([data-highlighted])").forEach((block) => hljs.highlightElement(block))
}

// ------------------------------------------------------ beacon + presence

const HEARTBEAT_MS = 20000

function setViewers(n) {
  if (typeof n !== "number") return
  document.querySelectorAll("[data-viewers]").forEach((el) => (el.textContent = n))
  const box = $("#viewer-count")
  if (box) box.style.display = n > 0 ? "" : "none"
}

const tracked = () => document.body.dataset.track === "1"
// The page before this one in this tab: after a Turbo visit
// document.referrer still names the first page loaded.
let lastUrl = null
let presence = false

// One page view per page, full load or Turbo visit (only browsers running
// JS are counted, as before), then a heartbeat so this tab shows up in
// "reading now".
function track() {
  const referrer = lastUrl || document.referrer || null
  lastUrl = location.href
  if (!tracked()) return
  postJSON("/e", {path: location.pathname, referrer, sid: sailorId()})
    .then((r) => r.json())
    .then((d) => setViewers(d.viewers))
    .catch(() => {})
  startPresence()
}

// Once per tab; each beat reports whatever page is showing now.
function startPresence() {
  if (presence) return
  presence = true
  const beat = () => {
    if (document.visibilityState === "hidden" || !tracked()) return
    postJSON("/e/ping", {path: location.pathname, sid: sailorId()})
      .then((r) => r.json())
      .then((d) => setViewers(d.viewers))
      .catch(() => {})
  }
  setInterval(beat, HEARTBEAT_MS)
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") beat()
  })
  window.addEventListener("pagehide", () => {
    postJSON("/e/ping", {path: location.pathname, sid: sailorId(), leave: true}, {keepalive: true}).catch(() => {})
  })
}

// ------------------------------------------------------------------ kudos

// Hold the thumbs-up for 3 seconds. All client-side, so the fill and the
// confetti never wait on the server; it hears about it once, at the end.
function kudos() {
  const el = $("#kudos")
  if (!el) return
  const HOLD_MS = 3000
  const HOLD_SCALE = 1.5
  const button = $("[data-kudos-button]", el)
  const fill = $("[data-kudos-fill]", el)
  const countEl = $("[data-kudos-count]", el)
  const labelEl = $("[data-kudos-label]", el)
  let given = el.dataset.given === "true"
  let timer = null

  const setFill = (fraction, animate) => {
    const transition = animate
      ? `height ${animate}ms linear, color ${animate}ms ${fraction > 0 ? "ease-in" : "ease"}`
      : "none"
    fill.style.transition = transition
    fill.style.height = `${fraction * 100}%`
    button.style.transition = animate ? `${transition}, transform ${animate}ms ease` : "none"
    button.style.color = fraction > 0 ? "var(--on-lime)" : ""
  }

  const markGiven = () => {
    el.dataset.given = "true" // so a back/forward snapshot comes back given
    el.classList.remove("is-holding")
    el.classList.add("is-given")
    button.style.transform = "scale(1)"
    setFill(1, false)
    if (labelEl) labelEl.textContent = "thanks!"
    button.disabled = true
  }

  const complete = () => {
    timer = null
    given = true
    markGiven()
    confetti()
    postJSON("/kudos", {path: el.dataset.path, session_id: sailorId()})
      .then((r) => r.json())
      .then((d) => {
        if (countEl && typeof d.kudos === "number") countEl.textContent = d.kudos
      })
      .catch(() => {}) // best-effort: the hold already happened
  }

  const startHold = () => {
    if (given || timer) return
    el.classList.add("is-holding")
    setFill(1, HOLD_MS)
    button.style.transform = `scale(${HOLD_SCALE})`
    timer = setTimeout(complete, HOLD_MS)
  }

  const cancelHold = () => {
    if (!timer) return
    clearTimeout(timer)
    timer = null
    el.classList.remove("is-holding")
    setFill(0, 250)
    button.style.transform = "scale(1)"
  }

  setFill(0, false)
  if (given) {
    markGiven()
  } else {
    button.addEventListener("pointerenter", startHold)
    button.addEventListener("pointerleave", cancelHold)
    button.addEventListener("pointerdown", (e) => e.preventDefault())
  }
}

function confetti() {
  const colors = ["var(--color-lime)", "var(--color-signal)", "var(--color-ink)", "#f97316", "#e879f9"]
  const field = document.createElement("div")
  field.className = "kudos-confetti-field"
  document.body.appendChild(field)
  for (let i = 0; i < 110; i++) {
    const piece = document.createElement("span")
    piece.className = "kudos-confetti-piece"
    piece.style.left = `${Math.random() * 100}vw`
    piece.style.background = colors[i % colors.length]
    piece.style.setProperty("--drift", `${(Math.random() - 0.5) * 160}px`)
    piece.style.setProperty("--spin", `${(Math.random() - 0.5) * 900}deg`)
    piece.style.animationDuration = `${1.8 + Math.random() * 1.4}s`
    piece.style.animationDelay = `${Math.random() * 0.35}s`
    field.appendChild(piece)
  }
  setTimeout(() => field.remove(), 3600)
}

// -------------------------------------------------------------------- sea

// The three.js bundle only loads on /sea (a variable, so esbuild leaves
// the import alone).
const SEA_BUNDLE = "/assets/js/sea/index.js"
function sea() {
  const root = $("#sea-root")
  if (!root) return
  Promise.all([import(SEA_BUNDLE), fetch("/sea/islands.json").then((r) => r.json())])
    .then(([mod, {islands}]) => {
      mod.startSea({el: root, sailorId: sailorId(), islands})
      window.addEventListener("pagehide", () => mod.stopSea())
    })
    .catch((e) => console.error("sea failed to start", e))
  minimap($("#sea-minimap"))
  // Leaving on purpose ends the session: no "continue exploring" banner.
  const leave = $("[data-leave-sea]")
  if (leave) leave.addEventListener("click", () => sessionStorage.removeItem("seaActive"))
}

// Islands and other sailors from the scene's "sea:tick" events; a click
// steers the boat there via "sea:navigate".
function minimap(canvas) {
  if (!canvas) return
  const ctx = canvas.getContext("2d")
  const w = canvas.width
  const h = canvas.height
  let state = null
  const color = (name) => getComputedStyle(document.documentElement).getPropertyValue(name).trim()

  const bounds = () => {
    const pts = [{x: 0, z: 0}, ...state.islands, ...state.boats, state.self]
    const xs = pts.map((p) => p.x)
    const zs = pts.map((p) => p.z)
    const pad = 20
    return {minX: Math.min(...xs) - pad, maxX: Math.max(...xs) + pad, minZ: Math.min(...zs) - pad, maxZ: Math.max(...zs) + pad}
  }
  const toScreen = (x, z, b) => ({px: ((x - b.minX) / (b.maxX - b.minX)) * w, py: ((z - b.minZ) / (b.maxZ - b.minZ)) * h})
  const dot = (x, y, r) => {
    ctx.beginPath()
    ctx.arc(x, y, r, 0, Math.PI * 2)
    ctx.fill()
  }

  const draw = () => {
    ctx.clearRect(0, 0, w, h)
    const b = bounds()
    const ink = color("--color-ink-3")
    const lime = color("--color-lime")
    for (const isl of state.islands) {
      const {px, py} = toScreen(isl.x, isl.z, b)
      ctx.fillStyle = isl.trending ? lime : ink
      dot(px, py, isl.trending ? 4 : 2.5)
    }
    ctx.fillStyle = color("--color-signal")
    for (const boat of state.boats) {
      const {px, py} = toScreen(boat.x, boat.z, b)
      dot(px, py, 3.5)
    }
    const self = toScreen(state.self.x, state.self.z, b)
    ctx.fillStyle = lime
    ctx.strokeStyle = color("--color-ink")
    ctx.lineWidth = 1.5
    dot(self.px, self.py, 4.5)
    ctx.stroke()
  }

  seaBus.addEventListener("sea:tick", (e) => {
    state = e.detail
    draw()
  })
  canvas.addEventListener("click", (e) => {
    if (!state) return
    const rect = canvas.getBoundingClientRect()
    const px = ((e.clientX - rect.left) / rect.width) * w
    const py = ((e.clientY - rect.top) / rect.height) * h
    const b = bounds()
    const x = b.minX + (px / w) * (b.maxX - b.minX)
    const z = b.minZ + (py / h) * (b.maxZ - b.minZ)
    seaBus.dispatchEvent(new CustomEvent("sea:navigate", {detail: {x, z}}))
  })
}

// -------------------------------------------------------------------- elm

// Reconnecting websocket for a game page, wired to Elm ports.
function gameSocket(path, onOpen, onMessage) {
  let ws = null
  let retry = 500
  let closed = false
  const connect = () => {
    const proto = location.protocol === "https:" ? "wss:" : "ws:"
    ws = new WebSocket(`${proto}//${location.host}${path}`)
    ws.binaryType = "arraybuffer"
    ws.onopen = () => {
      retry = 500
      onOpen()
    }
    ws.onmessage = (e) => onMessage(e.data)
    ws.onclose = () => {
      if (closed) return
      setTimeout(connect, retry)
      retry = Math.min(retry * 2, 10000)
    }
  }
  connect()
  window.addEventListener("pagehide", () => {
    closed = true
    ws.close()
  })
  return {
    send: (obj) => {
      if (ws && ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify(obj))
    }
  }
}

const SAND_COLORS = [
  [0x18, 0x18, 0x1b], // empty
  [0xe6, 0xc0, 0x7b], // sand
  [0x38, 0xbd, 0xf8], // water
  [0x71, 0x71, 0x7a], // stone
  [0x92, 0x64, 0x0f], // wood
  [0xf9, 0x73, 0x16] // fire
]

// The sand grid is drawn here, not in Elm: 9,600 cells every 66 ms is a
// canvas job. Elm owns the palette and buttons, and says what to paint.
function sandCanvas(app, socket) {
  let canvas = null
  let ctx = null
  let w = 0
  let h = 0
  let last = null
  let selected = 1
  let painting = false

  const draw = () => {
    if (!ctx || !last) return
    const img = ctx.createImageData(w, h)
    for (let i = 0; i < last.length; i++) {
      const c = SAND_COLORS[last[i]] || SAND_COLORS[0]
      const o = i * 4
      img.data[o] = c[0]
      img.data[o + 1] = c[1]
      img.data[o + 2] = c[2]
      img.data[o + 3] = 255
    }
    ctx.putImageData(img, 0, 0)
  }

  const paintAt = (e) => {
    const rect = canvas.getBoundingClientRect()
    const gx = Math.floor(((e.clientX - rect.left) / rect.width) * w)
    const gy = Math.floor(((e.clientY - rect.top) / rect.height) * h)
    const r = 2
    const cells = []
    for (let dy = -r; dy <= r; dy++) {
      for (let dx = -r; dx <= r; dx++) {
        const x = gx + dx
        const y = gy + dy
        if (x >= 0 && x < w && y >= 0 && y < h && dx * dx + dy * dy <= r * r) cells.push(y * w + x)
      }
    }
    if (cells.length) socket.send({t: "paint", cells, element: selected})
  }

  const attach = () => {
    canvas = document.getElementById("sand-canvas")
    if (!canvas || canvas.dataset.attached) return
    canvas.dataset.attached = "1"
    w = parseInt(canvas.dataset.w, 10)
    h = parseInt(canvas.dataset.h, 10)
    canvas.width = w
    canvas.height = h
    canvas.style.touchAction = "none"
    ctx = canvas.getContext("2d")
    canvas.addEventListener("pointerdown", (e) => {
      painting = true
      paintAt(e)
    })
    canvas.addEventListener("pointermove", (e) => {
      if (painting) paintAt(e)
    })
    window.addEventListener("pointerup", () => (painting = false))
    draw()
  }

  app.ports.sandSelect.subscribe((code) => (selected = code))
  app.ports.sandClear.subscribe(() => socket.send({t: "clear"}))
  return {
    frame: (buf) => {
      last = new Uint8Array(buf)
      requestAnimationFrame(() => {
        attach()
        draw()
      })
    }
  }
}

function localDate() {
  const d = new Date()
  const pad = (n) => String(n).padStart(2, "0")
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`
}

// <markdown-preview html="…">: the editor's preview. Elm can't set
// innerHTML, so it sets this attribute; the HTML is the server's own
// markdown rendering of the admin's draft.
if (window.customElements && !customElements.get("markdown-preview")) {
  customElements.define(
    "markdown-preview",
    class extends HTMLElement {
      static get observedAttributes() {
        return ["html"]
      }
      attributeChangedCallback() {
        this.innerHTML = this.getAttribute("html") || ""
        this.querySelectorAll("pre code").forEach((b) => hljs.highlightElement(b))
      }
    }
  )
}

window.startElm = function ({page, id, search}) {
  // Elm replaces the node it mounts on; mount on a child so #elm (and its
  // layout classes) stays.
  const host = document.getElementById("elm")
  const node = document.createElement("div")
  host.appendChild(node)
  const app = window.Elm.Main.init({
    node,
    flags: {page, id: id || 0, search: search || "", today: localDate()}
  })
  if (page === "snake") {
    const socket = gameSocket(
      "/ws/snake",
      () => app.ports.gameStatus.send(true),
      (data) => {
        try {
          app.ports.gameIn.send(JSON.parse(data))
        } catch (_) {}
      }
    )
    app.ports.gameOut.subscribe((msg) => socket.send(msg))
  } else if (page === "sand") {
    let sand = null
    const socket = gameSocket(
      "/ws/sand",
      () => app.ports.gameStatus.send(true),
      (data) => {
        if (data instanceof ArrayBuffer && sand) sand.frame(data)
      }
    )
    sand = sandCanvas(app, socket)
  }
  if (app.ports.navigate) {
    app.ports.navigate.subscribe(({url, replace}) => {
      if (replace) history.replaceState(null, "", url)
      else location.href = url
    })
  }
  if (app.ports.confirmDelete) {
    app.ports.confirmDelete.subscribe(({id, title}) => {
      // A native confirm keeps "delete" two deliberate steps.
      if (window.confirm(`Delete "${title}"? This can't be undone.`)) app.ports.deleteConfirmed.send(id)
    })
  }
}

// ------------------------------------------------------------------- boot

// Each page's <body> is booted once: on the first load, and after each
// Turbo visit or back/forward restore (a snapshot is a fresh <body>).
const booted = new WeakSet()
let worklet = false

function boot() {
  if (booted.has(document.body)) return
  booted.add(document.body)
  themeToggle()
  mobileNav()
  flash()
  seaBanner()
  highlight()
  kudos()
  track()
  sea()
  if (!worklet && typeof CSS !== "undefined" && CSS.paintWorklet) {
    worklet = true
    CSS.paintWorklet.addModule("/assets/js/paintWorklet.js")
  }
}

document.addEventListener("turbo:load", boot)
if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", boot)
else boot()
