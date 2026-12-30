"use strict"
const $ = id => document.getElementById(id)
const FAKE = "Likely fake", CHECK = "Check", ORIGINAL = "Looks original", ERROR = "Error"
const DONE = ["Converted", "Kept", "Deleted"], GONE = ["Converted", "Deleted"], WAITING = "Waiting"
const ORDER = [FAKE, CHECK, ERROR, ORIGINAL, ...DONE, WAITING]
const TICKABLE = [FAKE, CHECK, ORIGINAL, "Kept", "Converted"]  // all of these can go to the MP3 library
const REPLACEABLE = [FAKE, CHECK]
const TABS = [
  ["All songs", ORDER, "Every song in this folder", ["No FLAC files in this folder", "Choose another one in the top left corner."]],
  [FAKE, [FAKE], "An MP3, AAC or Ogg pattern was found in these", ["No fakes", "No song here carries an MP3, AAC or Ogg pattern."]],
  [CHECK, [CHECK], "Unproven, so look and listen first", ["Nothing to check", "Songs that need your ear or eye wait here."]],
  [ORIGINAL, [ORIGINAL], "No traces of MP3, AAC or Ogg found", ["No originals", "Songs without any traces are listed here."]],
  ["Errors", [ERROR], "These could not be read or converted", ["No errors", "Every song could be read."]],
  ["Done", DONE, "Songs you have dealt with", ["Nothing done yet", "Songs you convert, keep or delete move here."]]]
const MAC = navigator.platform.startsWith("Mac"), BIN = MAC ? "Trash" : "Recycle Bin"
const ROW = 56
let songs = new Map(), ticks = new Set(), tab = TABS[0], shown = null, place = 0, busy = false, list = []
let untouched = false, began = 0  // untouched: until the person does something, the list follows the scan
const panel = document.querySelector("section")
const rows = new Map(), covers = new Map(), art = new Map(), spectra = new Map(), working = new Set()
const calm = matchMedia("(prefers-reduced-motion: reduce)")
const { invoke, Channel, convertFileSrc } = window.__TAURI__.core
const many = n => n === 1 ? "1 song" : n + " songs"
const time = s => Math.floor(s / 60) + ":" + String(Math.floor(s % 60)).padStart(2, "0")

const put = (node, text) => { if (node.textContent !== text) node.textContent = text }

// Song names come from strangers' files: they only ever go in through textContent, never as HTML
function el(tag, name, text) {
  const node = document.createElement(tag)
  if (name) node.className = name
  if (text !== undefined) node.textContent = text
  return node
}

function icon(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg"), use = document.createElementNS(svg.namespaceURI, "use")
  use.setAttribute("href", "#" + name)
  svg.append(use)
  return svg
}

function dot(verdict) {
  const node = el("span", "dot")
  node.dataset.v = verdict
  return node
}

function bars() {
  const node = el("span", "bars")
  node.append(el("i"), el("i"), el("i"))
  return node
}

// List

function render(still) {
  const all = [...songs.values()]
  list = all.filter(s => tab[1].includes(s.verdict))
  for (const node of document.querySelectorAll(".tab")) {
    const [name, wanted] = TABS[node.dataset.i]
    put(node.lastChild, String(all.filter(s => wanted.includes(s.verdict)).length))
    node.setAttribute("aria-current", name === tab[0])
    if (name === tab[0]) $("slide").style.transform = `translateY(${node.offsetTop}px)`
  }
  put($("heading"), tab[0])
  put($("about"), tab[2])
  put($("fact"), tab === TABS[0] || tab[0] === "Done" ? "Verdict" : "Folder")
  $("keep-all").hidden = tab[0] !== CHECK
  $("keep-all").disabled = !list.length
  $("rescan").disabled = busy || working.size > 0

  const tickable = list.filter(s => TICKABLE.includes(s.verdict)), on = tickable.filter(s => ticks.has(s.id)).length
  const full = on > 0 && on === tickable.length
  $("tick-all").style.visibility = tickable.length ? "" : "hidden"
  check($("tick-all").firstChild, full ? "on" : on ? "some" : "")
  $("tick-all").setAttribute("aria-checked", full ? "true" : on ? "mixed" : "false")
  put($("tick-all").lastChild, on ? `${on} of ${tickable.length} ticked` : "Tick all " + tickable.length)
  $("tick-all").setAttribute("aria-label", "Tick all " + tickable.length)

  const replace = replaceable().length
  document.querySelector("main").classList.toggle("busy", busy)
  $("clear").hidden = !ticks.size
  put($("clear"), "Untick " + ticks.size)
  $("library").disabled = busy || !ticks.size
  $("convert").disabled = busy || !replace
  put($("convert").firstChild, replace ? `Convert ${replace} to MP3` : "Convert to MP3")
  $("convert").title = ticks.size > replace ? "Only songs marked Likely fake or Check are converted. The others keep their FLAC." : ""
  $("nothing").hidden = list.length > 0
  const [title, text] = songs.size ? busy && tab !== TABS[5] ? ["None so far", ""] : tab[3] : busy ? ["Looking for FLAC files", ""] : TABS[0][3]
  put($("nothing").firstChild, title)
  put($("nothing").lastChild, text)
  $("rows").style.height = list.length * ROW + "px"
  drawRows(still)
  drawActions()
}

const replaceable = () => [...ticks].filter(id => REPLACEABLE.includes(songs.get(id).verdict))

function check(box, state) {
  box.className = "box " + state
  const wanted = state === "some" ? "#dash" : "#tick", use = box.querySelector("use")
  if (!use) box.append(icon(wanted.slice(1)))
  else if (use.getAttribute("href") !== wanted) use.setAttribute("href", wanted)
}

// Only the rows in view exist, so a list of thousands stays quick
// Rows glide to a new place when the list changes, but never while scrolling
function drawRows(still) {
  const top = $("scroll").scrollTop, first = Math.max(0, Math.floor(top / ROW) - 3)
  const visible = list.slice(first, Math.ceil((top + $("scroll").clientHeight) / ROW) + 3)
  const wanted = new Set(visible.map(s => s.id))
  for (const [id, node] of rows) if (!wanted.has(id)) {
    rows.delete(id)
    if (still === true) node.remove()
    else { node.classList.add("leaving"); setTimeout(() => node.remove(), 160) }
  }
  const at = list.findIndex(s => s.id === shown)
  $("pick").style.opacity = at < 0 ? 0 : 1
  if (at >= 0) $("pick").style.transform = `translateY(${at * ROW}px)`
  visible.forEach((song, i) => {
    let node = rows.get(song.id)
    if (!node) {
      node = el("div", still === true ? "row" : "row fresh")
      node.id = "song-" + song.id
      node.dataset.id = song.id
      node.setAttribute("role", "option")
      const box = el("span", "box"), sleeve = el("div", "sleeve"), name = el("div", "name")
      sleeve.append(icon("note"))
      name.append(el("b", "cut"), el("small", "cut"))
      node.append(box, sleeve, name, el("span", "fact"), el("span", "time number"))
      rows.set(song.id, node)
      $("rows").append(node)
      if (art.has(song.id)) picture(sleeve, art.get(song.id)?.src, true)  // seen before: there at once, no second fade
      else thumb(song.id).then(found => rows.get(song.id) === node && picture(sleeve, found?.src))
    }
    const [box, , name, fact, length] = node.children, on = ticks.has(song.id)
    node.style.transform = `translateY(${(first + i) * ROW}px)`
    node.setAttribute("aria-selected", song.id === shown)
    node.setAttribute("aria-label", `${song.title}, ${song.artist || "unknown artist"}, ${song.verdict}${on ? ", ticked" : ""}`)
    check(box, !TICKABLE.includes(song.verdict) ? "none" : on ? "on" : "")
    put(name.firstChild, song.title)
    put(name.lastChild, song.artist || song.file)
    name.title = song.file
    node.classList.toggle("waiting", song.verdict === WAITING && !working.has(song.id))
    const says = $("fact").textContent !== "Verdict" ? "folder" : working.has(song.id) ? "working" : song.verdict
    if (fact.dataset.says !== says) {
      fact.dataset.says = says
      if (says === "folder") fact.replaceChildren(el("span", "cut", song.folder))
      else if (says === "working") fact.replaceChildren(bars(), song.verdict === WAITING ? "Listening" : "Working")
      else fact.replaceChildren(dot(says), says)
    }
    fact.title = song.folder
    put(length, song.length ? time(song.length) : "")
  })
  $("scroll").setAttribute("aria-activedescendant", rows.has(shown) ? "song-" + shown : "")
}

function picture(sleeve, src, atOnce) {
  if (!src) return
  const image = new Image()
  if (atOnce) image.style.animation = "none"
  image.alt = ""
  image.onerror = () => image.remove()
  image.src = src
  sleeve.append(image)
  setTimeout(() => { while (sleeve.querySelectorAll("img").length > 1) sleeve.querySelector("img").remove() }, 300)
}

// The cover's strongest colour, dark enough that white text stays easy to read on it
function tintOf(canvas) {
  const pen = el("canvas").getContext("2d", { willReadFrequently: true })
  pen.drawImage(canvas, 0, 0, 24, 24)
  const { data } = pen.getImageData(0, 0, 24, 24), hues = Array.from({ length: 12 }, () => [0, 0, 0, 0])
  for (let i = 0; i < data.length; i += 4) {
    const [r, g, b] = [data[i], data[i + 1], data[i + 2]], high = Math.max(r, g, b), spread = high - Math.min(r, g, b)
    if (spread < 24) continue
    const turn = high === r ? (g - b) / spread + 6 : high === g ? (b - r) / spread + 2 : (r - g) / spread + 4
    const hue = hues[Math.floor(turn * 2) % 12]
    hue[0] += r * spread; hue[1] += g * spread; hue[2] += b * spread; hue[3] += spread
  }
  const best = hues.reduce((a, b) => b[3] > a[3] ? b : a)
  if (best[3] < 2500) return "#242427"  // a black and white cover stays neutral
  let color = best.slice(0, 3).map(c => c / best[3])
  const light = c => ((c /= 255) <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4)
  while (.2126 * light(color[0]) + .7152 * light(color[1]) + .0722 * light(color[2]) > .06) color = color.map(c => c * .95)
  return `rgb(${color.map(Math.round).join(" ")})`
}

function move(node, from, duration = 260) {
  if (!calm.matches) node.animate([from, {}], { duration, easing: "cubic-bezier(.22, 1, .36, 1)" })
}

// Covers can be megabytes each, so the list keeps only a small copy
function thumb(id) {
  if (!covers.has(id)) covers.set(id, invoke("cover", { id }).then(async bytes => {
    if (!bytes.byteLength) return null
    const image = await createImageBitmap(new Blob([bytes])), side = Math.min(image.width, image.height), canvas = el("canvas")
    canvas.width = canvas.height = 256
    const pen = canvas.getContext("2d")
    pen.imageSmoothingQuality = "high"
    pen.drawImage(image, (image.width - side) / 2, (image.height - side) / 2, side, side, 0, 0, 256, 256)
    image.close()
    return { src: canvas.toDataURL("image/jpeg", .9), tint: tintOf(canvas) }
  }).catch(() => null).then(found => { art.set(id, found); return found }))
  return covers.get(id)
}

function setTicks(ids, on) {
  for (const id of ids) if (TICKABLE.includes(songs.get(id).verdict)) on ? ticks.add(id) : ticks.delete(id)
  render()
}

function openTab(next) {
  untouched = false
  if (next === tab) return $("scroll").scrollTo({ top: 0, behavior: calm.matches ? "auto" : "smooth" })
  tab = next
  arrange()
  for (const [id, node] of rows) { node.remove(); rows.delete(id) }
  $("scroll").scrollTop = 0
  render(true)
  move($("rows"), { opacity: .5 }, 180)
  if (!list.some(s => s.id === shown)) select(list[0]?.id ?? null)
}

// Suspects first. Only while nobody is reaching for a row: when a tab opens, or after a scan that was left alone
function arrange() {
  songs = new Map([...songs].sort(([, a], [, b]) => ORDER.indexOf(a.verdict) - ORDER.indexOf(b.verdict) || a.file.localeCompare(b.file)))
}

// Review

// The song after this one, so a decision leads straight to the next
function following(id) {
  const at = list.findIndex(s => s.id === id)
  return (list[at + 1] ?? list[at - 1] ?? list[at])?.id ?? null
}

function select(id, quick, clicked) {
  place = Math.max(0, list.findIndex(s => s.id === id))
  if (id !== null && !clicked) {  // a click never moves the list under the pointer
    const top = place * ROW, view = $("scroll")
    const to = top < view.scrollTop ? top : top + ROW + 16 > view.scrollTop + view.clientHeight ? top + ROW + 16 - view.clientHeight : null
    if (to !== null) view.scrollTo({ top: to, behavior: quick || Math.abs(to - view.scrollTop) > 600 || calm.matches ? "auto" : "smooth" })
  }
  if (id === shown) return drawRows()
  shown = id
  cue()
  drawRows()
  drawSong()
  const song = songs.get(id)
  clearTimeout(select.wait)
  clearTimeout(select.slow)
  if (!song) {
    $("cover").replaceChildren(icon("note"))
    fill($("plot"))
    panel.style.removeProperty("--tint")
    return
  }
  if (!spectra.has(id)) $("plot").classList.add("waiting")
  select.slow = setTimeout(() => $("plot").append(el("div", "message", "Reading the song")), 400)
  thumb(id).then(found => {
    if (shown !== id) return
    if (found) picture($("cover"), found.src)
    else $("cover").replaceChildren(icon("note"))
    panel.style.setProperty("--tint", found ? found.tint : "#242427")
  })
  select.wait = setTimeout(() => readSpectrum(id), spectra.has(id) ? 0 : 80)  // skip songs passed over with the arrow keys
}

function fill(plot, ...parts) {
  clearTimeout(select.slow)
  const old = plot.classList.contains("waiting") ? null : [...plot.querySelectorAll("canvas")].at(-1)
  plot.classList.remove("waiting")
  if (old && old !== parts[0] && parts[0]?.tagName === "CANVAS") {  // the new spectrum draws itself over the old one, never over black
    plot.replaceChildren(old, ...parts)
    setTimeout(() => old.remove(), 440)
  } else plot.replaceChildren(...parts)
}

function drawSong() {
  const song = songs.get(shown)
  $("title").textContent = $("title").title = song ? song.title : "No song selected"
  $("artist").textContent = $("artist").title = song?.artist ?? ""
  $("album").textContent = $("album").title = song?.album ?? ""
  $("meta").textContent = song?.meta ?? ""
  $("where").textContent = $("where").title = song ? "In " + song.folder : ""
  $("dot").dataset.v = song?.verdict ?? ""
  $("dot").hidden = !song
  panel.classList.toggle("empty", !song)
  const waiting = song?.verdict === WAITING, now = working.has(shown)
  $("verdict").textContent = waiting && now ? "Listening" : song?.verdict ?? "Spectrum"
  $("why").textContent = !song ? "" : waiting ? now ? "Looking for MP3, AAC and Ogg patterns" : "Not scanned yet" : [song.problem, song.reason].filter(Boolean).join("\n")
  drawActions()
}

function drawActions() {
  const song = songs.get(shown), open = song && !working.has(shown) && ![...GONE, WAITING].includes(song.verdict)
  $("convert-one").disabled = !open || song.verdict === ERROR
  $("keep").disabled = !open || song.verdict === "Kept"
  $("delete").disabled = !open
  $("play").disabled = $("seek").disabled = !song?.length || song.verdict === "Deleted"
}

function spectrum(id) {
  const plot = $("plot"), scale = window.devicePixelRatio || 1
  if (!spectra.has(id)) {
    spectra.set(id, invoke("spectrum", { id, width: Math.round(plot.clientWidth * scale), height: Math.round(plot.clientHeight * scale) })
      .then(bytes => paint(bytes, Math.round(plot.clientWidth * scale)), problem => ({ error: "No spectrum. " + problem })))
    if (spectra.size > 16) spectra.delete(spectra.keys().next().value)
  }
  return spectra.get(id)
}

async function readSpectrum(id) {
  const found = await spectrum(id)
  if (shown !== id) return
  drawSpectrum(songs.get(id), found)
  const next = list[list.findIndex(s => s.id === id) + 1]
  if (next && !busy) spectrum(next.id)
}

// Quiet to loud: black, deep teal, teal, amber, cream
const HEAT = [[10, 10, 11], [15, 47, 54], [31, 122, 116], [217, 147, 47], [255, 237, 201]]
function heat(level) {  // 0 to 1
  const at = Math.min(3.999, level * 4), i = Math.floor(at)
  return HEAT[i].map((c, n) => c + (HEAT[i + 1][n] - c) * (at - i))
}
const PALETTE = Uint32Array.from({ length: 256 }, (_, i) => { const [r, g, b] = heat(i / 255); return (255 << 24 | b << 16 | g << 8 | r) >>> 0 })

// Two numbers in kHz, then one loudness per pixel
function paint(bytes, width) {
  const [top, cutoff] = new Float32Array(bytes, 0, 2), levels = new Uint8Array(bytes, 8), canvas = el("canvas")
  canvas.width = width
  canvas.height = levels.length / width
  const pen = canvas.getContext("2d"), image = pen.createImageData(width, canvas.height), pixels = new Uint32Array(image.data.buffer)
  for (let i = 0; i < levels.length; i++) pixels[i] = PALETTE[levels[i]]
  pen.putImageData(image, 0, 0)
  return { canvas, top, cutoff }
}

function drawSpectrum(song, found) {
  if (found.error) return fill($("plot"), el("div", "message", song.verdict === ERROR ? "No spectrum" : found.error))
  const marks = []
  found.canvas.setAttribute("role", "img")
  found.canvas.setAttribute("aria-label", `Spectrum of ${song.title}` + (found.cutoff ? `, treble stops at ${found.cutoff.toFixed(1)} kHz` : ""))
  for (const khz of [5, 10, 15, 20]) if (khz < found.top) {
    const mark = el("em", "number", khz + "k")
    mark.style.cssText = `right: calc(100% + 8px); top: calc(${100 - 100 * khz / found.top}% - 6px)`
    marks.push(mark)
  }
  if (found.cutoff) {
    const line = el("div"), high = 100 - 100 * found.cutoff / found.top
    line.id = "ceiling"
    line.style.top = high + "%"
    if (high < 12) line.classList.add("low")
    line.append(el("span", "number", `Treble stops at ${found.cutoff.toFixed(1)} kHz`))
    marks.push(line)
  }
  fill($("plot"), found.canvas, ...marks, head)
}

// Listen. The player always belongs to the shown song; while it plays, the next song you open plays too

const audio = new Audio(), head = el("div")
head.id = "head"
audio.volume = localStorage.volume ?? 1

function level(slider, value) {
  slider.value = value
  slider.style.setProperty("--at", value)
}

function drawPlayer() {
  const length = songs.get(shown)?.length ?? 0, at = length && Math.min(1, audio.currentTime / length), use = $("play").querySelector("use")
  level($("seek"), at)
  head.style.transform = `translateX(${at * 100}%)`
  head.hidden = !at
  put($("clock"), audio.error ? "This song cannot be played" : `${time(audio.currentTime)} / ${time(length)}`)
  const wanted = audio.paused ? "#play-icon" : "#pause-icon"
  if (use.getAttribute("href") !== wanted) {
    use.setAttribute("href", wanted)
    $("play").title = (audio.paused ? "Play" : "Pause") + " (P)"
    $("play").setAttribute("aria-label", audio.paused ? "Play" : "Pause")
  }
  cancelAnimationFrame(drawPlayer.next)
  if (!audio.paused) drawPlayer.next = requestAnimationFrame(drawPlayer)
}

// Loads the song from `at` seconds. After a conversion that is the MP3
function load(at) {
  const song = songs.get(shown)
  audio.src = convertFileSrc(shown + (song.verdict === "Converted" ? ".mp3" : ".flac"), "song")
  audio.currentTime = at
  if (navigator.mediaSession) navigator.mediaSession.metadata = new MediaMetadata({ title: song.title, artist: song.artist, album: song.album })
}

function play(at) {
  if (!songs.get(shown)?.length || $("play").disabled) return
  if (!audio.src || audio.error) load(at ?? 0)
  else if (at !== undefined) audio.currentTime = at
  audio.play().catch(() => {})  // moved on before it began, or audio.error says why
}

function unload() {
  clearTimeout(cue.wait)
  audio.pause()
  audio.removeAttribute("src")
  audio.load()
}

function cue() {
  const on = !audio.paused || cue.waiting
  unload()
  cue.waiting = on && shown !== null
  if (cue.waiting) cue.wait = setTimeout(() => { cue.waiting = false; play() }, 150)  // not for songs passed over with the arrow keys
  drawPlayer()
}

// The file behind the player was replaced by an MP3, or is gone
function changed(song, before) {
  if (song.verdict === before || !GONE.includes(song.verdict) || !audio.src) return
  const at = audio.currentTime, on = !audio.paused
  unload()
  if (song.verdict === "Converted") {
    load(at)
    if (on) play()
  }
  drawPlayer()
}

for (const kind of ["play", "pause", "seeked", "ended", "error", "emptied"]) audio.addEventListener(kind, drawPlayer)
$("play").append(icon(""))
drawPlayer()
level($("volume"), audio.volume)
$("volume").oninput = () => {
  audio.volume = localStorage.volume = $("volume").value
  level($("volume"), audio.volume)
}
$("seek").oninput = () => seek($("seek").value)
for (const slider of [$("seek"), $("volume")]) slider.onpointerup = () => $("scroll").focus({ preventScroll: true })  // so the arrow keys go on with the songs

function seek(part) {
  const at = Math.min(.999, Math.max(0, part)) * songs.get(shown).length
  if (!audio.src) load(at)
  else audio.currentTime = at
  drawPlayer()
}

// A click in the spectrum plays from there, and dragging moves along
$("plot").onpointerdown = event => {
  if (event.button || $("play").disabled || !$("plot").querySelector("canvas")) return
  untouched = false
  $("plot").setPointerCapture(event.pointerId)
  $("plot").onpointermove(event)
  play()
}
$("plot").onpointermove = event => {
  if (!$("plot").hasPointerCapture(event.pointerId)) return
  const box = $("plot").getBoundingClientRect()
  seek((event.clientX - box.left) / box.width)
}

// Decide

// With `safe` the Enter key means Cancel
function ask(title, text, yes, safe) {
  $("ask-title").textContent = title
  $("ask-text").textContent = text
  $("ask-yes").textContent = yes || "OK"
  $("ask-no").hidden = !yes
  $("ask").returnValue = ""
  $("ask").showModal()
  $(safe ? "ask-no" : "ask-yes").focus()
  return new Promise(done => $("ask").addEventListener("close", () => done($("ask").returnValue === "yes"), { once: true }))
}

const actions = {
  "play": () => audio.paused ? play() : audio.pause(),
  "choose": () => invoke("choose"),
  "rescan": () => invoke("choose"),
  "clear": () => setTicks([...ticks], false),
  "tick-all": () => {
    const ids = list.filter(s => TICKABLE.includes(s.verdict)).map(s => s.id)
    setTicks(ids, !ids.every(id => ticks.has(id)))
  },
  "keep-all": () => invoke("keep", { ids: list.map(s => s.id) }),
  "keep": () => { const id = shown; select(following(id)); return invoke("keep", { ids: [id] }) },
  "convert-one": async () => {
    const song = songs.get(shown)
    if (song.verdict === ORIGINAL && !await ask("Convert an original?", `${song.file} looks original. Its FLAC goes to the ${BIN}.`, "Convert to MP3", true)) return
    if (shown === song.id) select(following(song.id))
    return invoke("convert_one", { id: song.id })
  },
  "delete": async () => {
    const song = songs.get(shown)
    if (!await ask("Delete without making an MP3?", `${song.file} goes to the ${BIN}, or to a "Removed fakes" folder if the drive has none.`, "Delete", true)) return
    if (shown === song.id) select(following(song.id))
    return invoke("delete", { id: song.id })
  },
  "convert": async () => {
    const ids = replaceable(), unsure = ids.filter(id => songs.get(id).verdict === CHECK).length, spared = ticks.size - ids.length
    const text = [`Each FLAC goes to the ${BIN}, or to a "Removed fakes" folder if the drive has none, once its 320 kbps MP3 has been checked.`,
      unsure && `${many(unsure)} marked Check could be genuine.`, spared && `${many(spared)} you also ticked will keep the FLAC.`]
    if (await ask(`Convert ${many(ids.length)} to MP3?`, text.filter(Boolean).join("\n\n"), "Convert to MP3")) return invoke("convert_many", { ids })
  },
  "library": () => invoke("library", { ids: [...ticks] }).catch(problem => { ask("MP3 library", problem) }),
  "explain": () => $("guide").showModal(),
  "help": () => $("keys").showModal(),
  "ask-yes": () => $("ask").close("yes"),
  "ask-no": () => $("ask").close("")
}
for (const [id, action] of Object.entries(actions)) $(id).onclick = () => { untouched = false; action() }
for (const button of document.querySelectorAll("[data-close]")) button.onclick = () => button.closest("dialog").close()

$("rows").onclick = event => {
  const row = event.target.closest(".row")
  if (!row) return
  const id = +row.dataset.id
  if (event.target.closest(".box")) setTicks([id], !ticks.has(id))
  else select(id, false, true)
}
// Resting on a row is a good hint: its spectrum is ready by the time of the click
$("rows").onpointerover = event => {
  const row = event.target.closest(".row")
  clearTimeout(spectrum.hint)
  if (row && !busy) spectrum.hint = setTimeout(() => songs.has(+row.dataset.id) && spectrum(+row.dataset.id), 120)
}
$("rows").onpointerleave = () => clearTimeout(spectrum.hint)
$("scroll").onscroll = () => drawRows(true)
$("scroll").onwheel = $("scroll").onpointerdown = () => { untouched = false }

// Every key presses the button that shows it, so a key can never do what its button would refuse
const KEYS = { p: "play", c: "convert-one", k: "keep", Delete: "delete", Backspace: "delete", l: "library", "?": "help", Escape: "clear" }
const WITH_MOD = { o: "rescan", a: "tick-all", Enter: "convert" }
document.onkeydown = event => {
  const mod = MAC ? event.metaKey : event.ctrlKey, key = event.key.length === 1 ? event.key.toLowerCase() : event.key
  if (event.altKey || document.querySelector("dialog[open]")) return
  if ($("app").hidden) { if (mod && key === "o") $("choose").click(); return }
  const step = mod ? 0 : { ArrowLeft: -5, ArrowRight: 5 }[key], at = list.findIndex(s => s.id === shown), page = Math.floor($("scroll").clientHeight / ROW) - 1
  if (step && event.target.type === "range") return  // the slider moves by itself
  const to = mod ? undefined : { ArrowDown: at + 1, ArrowUp: at - 1, PageDown: at + page, PageUp: at - page, Home: 0, End: list.length - 1 }[key]
  const button = mod ? WITH_MOD[key] : KEYS[key]
  if (to !== undefined) {
    untouched = false
    if (list.length) select(list[Math.min(list.length - 1, Math.max(0, to))].id, event.repeat)
  } else if (step) {
    if (!$("play").disabled) seek((audio.currentTime + step) / songs.get(shown).length)
  } else if (button) {
    // a narrow window has no room for the untick button, but its key still works
    if (!event.repeat && (button === "clear" || $(button).checkVisibility({ visibilityProperty: true }))) $(button).click()  // holding a key down decides one song, not many
  } else if (!mod && TABS[key - 1]) openTab(TABS[key - 1])
  else if (key === " " && event.target.tagName !== "BUTTON") {
    untouched = false
    if (shown !== null && !event.repeat) setTicks([shown], !ticks.has(shown))
  } else return
  event.preventDefault()
}
// The mouse leaves the focus where it is, so Space keeps ticking songs after a click on a button
document.onmousedown = event => { if (event.target.closest("button")) event.preventDefault() }
new ResizeObserver(() => drawRows(true)).observe($("scroll"))

// What the Rust side reports

function hear(event) {
  if (event.kind === "scan") {
    songs = new Map(); ticks = new Set(); tab = TABS[0]; busy = true
    began = 0
    for (const kept of [covers, art, spectra, working]) kept.clear()
    rows.forEach(node => node.remove())
    rows.clear()
    $("folder").textContent = event.name
    $("path").textContent = $("path").title = event.path
    $("status").textContent = ""
    $("welcome").classList.add("gone")
    $("app").hidden = false
    $("scroll").focus({ preventScroll: true })
    $("scroll").scrollTop = 0
    render()
    shown = undefined
    select(null)
    untouched = true
  } else if (event.kind === "working") {
    working.add(event.id)
    if (event.id === shown) drawSong()
  } else if (event.kind === "song") {
    const before = songs.get(event.id)?.verdict
    songs.set(event.id, event)
    if (event.id === shown) changed(event, before)
    working.delete(event.id)
    if (!event.new) spectra.delete(event.id)
    if (event.new ? event.verdict === FAKE : event.problem) ticks.add(event.id)
    else ticks.delete(event.id)  // so a later Convert does not bin FLACs ticked only for the library
    if (event.id === shown) drawSong()
  } else if (event.kind === "progress") {
    if (!busy || !event.count) $("status").textContent = ""
    busy = true
    $("job").textContent = event.total ? `${event.doing} ${event.count} of ${event.total}` : event.doing
    $("track").style.transform = `scaleX(${event.total ? event.count / event.total : 0})`
    began ||= event.count ? performance.now() : 0
    const seconds = event.count > 8 ? (performance.now() - began) / 1000 / (event.count - 1) * (event.total - event.count) : 0
    $("left").textContent = seconds > 90 ? `about ${Math.round(seconds / 60)} min left` : seconds > 10 ? `about ${Math.ceil(seconds / 10) * 10} s left` : ""
  } else {
    $("status").textContent = event.status
    if (!event.alone) {
      busy = false
      began = 0
      $("track").style.transform = "scaleX(0)"
    }
    const settled = !event.alone && untouched && !reaching()
    if (settled) arrange()
    if (event.failed.length) tab = TABS[0]
    render(settled)
    if (settled) {
      untouched = false
      $("scroll").scrollTop = 0
      move($("rows"), { opacity: .3 }, 180)
    }
    if (event.failed.length) select(event.failed[0])
    else if (settled) select(list[0]?.id ?? null)
    else if (!list.some(s => s.id === shown)) select(list[Math.min(place, list.length - 1)]?.id ?? null)
  }
}

// The pointer just moved over the list, so nothing may move under it. A resting pointer does not count
let reached = -9999
$("scroll").onpointermove = event => { if (event.movementX || event.movementY) reached = performance.now() }
const reaching = () => performance.now() - reached < 3000

// During a scan nobody has touched, the list rolls along with the songs being listened to
function follow() {
  if (!busy || !untouched || !list.length) return
  const first = shown === null && list.find(s => s.length)  // not a damaged file
  if (first) select(first.id)
  const last = list.findLastIndex(s => working.has(s.id)), view = $("scroll")
  const to = (last + 1) * ROW + 16 - view.clientHeight
  if (last >= 0 && to > view.scrollTop + 1 && !reaching()) view.scrollTo({ top: to, behavior: calm.matches ? "auto" : "smooth" })
}

const heard = []
function hearAll() {
  // songs finish in bursts: take a share of what waits each time, so they arrive in a stream
  heard.splice(0, busy ? Math.ceil(heard.length / 5) : heard.length).forEach(hear)
  render()
  follow()
  hearAll.next = heard.length ? setTimeout(hearAll, 50) : null
}

// The two example spectra: a real recording fades unevenly, an MP3 stops at a ceiling

function example(title, text, ceiling) {
  const figure = el("figure"), canvas = el("canvas"), caption = el("figcaption"), w = canvas.width = 640, h = canvas.height = 320
  const pen = canvas.getContext("2d"), image = pen.createImageData(w, h), pixels = new Uint32Array(image.data.buffer)
  let seed = 7
  const random = () => (seed = seed * 16807 % 2147483647) / 2147483647
  let loud = .7
  for (let x = 0; x < w; x += 2) {
    loud += (.72 + .16 * Math.sin(x / 47) + .1 * Math.sin(x / 13) - loud) * .3 + (random() - .5) * .12
    const reach = 17.5 + loud * 4 + (random() - .5) * 2.5
    for (let y = 0; y < h; y++) {
      const khz = 23 * (1 - y / h), level = khz > (ceiling || reach) ? 0 : Math.max(0, loud * 1.25 - khz / 26 + (random() - .5) * .16) * Math.min(1, (reach + 3 - khz) / 5)
      pixels.fill(PALETTE[Math.round(Math.min(1, level) * 255)], y * w + x, y * w + x + 2)
    }
  }
  pen.putImageData(image, 0, 0)
  if (ceiling) { pen.fillStyle = "#e0a43a"; pen.fillRect(0, h * (1 - ceiling / 23) - 2, w, 4) }
  caption.append(el("b", "", title), text)
  figure.append(canvas, caption)
  return figure
}
for (const pair of document.querySelectorAll(".pair")) pair.append(
  example("A real recording", "High sounds fade out unevenly", 0), example("Made from an MP3", "Everything stops at one flat ceiling", 16))

TABS.forEach(([name, wanted], i) => {
  const node = el("button", "tab" + (i === 1 || i === 5 ? " apart" : "")), mark = el("i")
  mark.append(i ? dot(i === 5 ? "Done" : wanted[0]) : icon("note"))
  node.title = "Key " + (i + 1)
  node.dataset.i = i
  node.append(mark, name, el("span", "number", "0"))
  node.onclick = () => openTab(TABS[i])
  $("tabs").append(node)
})
for (const key of document.querySelectorAll("[data-mod]")) key.textContent = MAC ? "⌘ " + key.textContent.replace("Enter", "↩") : "Ctrl " + key.textContent
document.oncontextmenu = event => event.preventDefault()

const channel = new Channel()
channel.onmessage = events => {
  heard.push(...events)
  if (!hearAll.next) hearAll()
}
invoke("listen", { page: channel })
