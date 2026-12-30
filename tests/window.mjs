// Uses the real window with real clicks and keys, on songs made for the test. Windows only.
// cargo build && node tests/window.mjs
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { open, sleep } from "./driver.mjs"

const folder = mkdtempSync(join(tmpdir(), "music-cleaner-window-")), music = join(folder, "music"), library = join(folder, "library")
process.on("exit", () => rmSync(folder, { recursive: true, force: true }))
mkdirSync(join(music, "Album"), { recursive: true })
mkdirSync(library)
const ffmpeg = (...args) => execFileSync("ffmpeg/ffmpeg.exe", ["-v", "error", "-y", ...args])
const at = name => join(music, name)
ffmpeg("-f", "lavfi", "-i", "anoisesrc=d=12:r=44100:a=0.9,firequalizer=gain='-2.5*f/1000'", "-ac", "2", "-sample_fmt", "s16", at("Real 01.flac"))
ffmpeg("-i", at("Real 01.flac"), "-b:a", "128k", join(folder, "x.mp3"))
ffmpeg("-i", join(folder, "x.mp3"), "-metadata", "title=<b>Fake</b> & a title so long that it can never fit on one line or even on two of them", at("Fake 1.flac"))
ffmpeg("-f", "lavfi", "-i", "anoisesrc=d=12:r=22050", at("Check 1.flac"))
for (let i = 2; i <= 30; i++) copyFileSync(at("Real 01.flac"), at(`Real ${String(i).padStart(2, "0")}.flac`))
for (let i = 2; i <= 5; i++) copyFileSync(at("Fake 1.flac"), at(`Album/Fake ${i}.flac`))
for (let i = 2; i <= 3; i++) copyFileSync(at("Check 1.flac"), at(`Check ${i}.flac`))
writeFileSync(at("Broken.flac"), "x".repeat(900))

const w = await open(folder), { js, click, key, until } = w
let passed = 0
async function check(name, test) {
  try { await test() } catch (e) { console.error("FAILED: " + name); throw e }
  passed++
}
const verdict = file => js(`[...songs.values()].find(s => s.file === ${JSON.stringify(file)}).verdict`)
const becomes = (file, verdict) => until(`[...songs.values()].find(s => s.file === ${JSON.stringify(file)}).verdict === "${verdict}"`)
// Rows out of view do not exist, so scroll there first, like a person
const row = file => js(`(() => {
  const at = list.findIndex(s => s.file === ${JSON.stringify(file)}), view = $("scroll")
  if (at * ROW < view.scrollTop || (at + 1) * ROW + 16 > view.scrollTop + view.clientHeight) view.scrollTop = at * ROW - 100
  drawRows(true)
  return "#song-" + list[at].id
})()`)
const file = () => js("songs.get(shown)?.file")
const settled = () => until("!busy && !working.size && !heard.length")
const counts = () => js("[...document.querySelectorAll('.tab')].map(t => +t.lastChild.textContent)")
// Everything a person can press must be on top at its own middle, inside the window, with its whole label showing
const reachable = () => js(`[...document.querySelectorAll("button, .row .box:not(.none)")].filter(b => b.checkVisibility({ visibilityProperty: true })
  && !b.closest("#welcome, dialog:not([open])")).filter(b => {
    const r = b.getBoundingClientRect(), list = b.closest("#scroll")?.getBoundingClientRect(), x = r.x + r.width / 2, y = r.y + r.height / 2
    if (list && (y < list.top || y > list.bottom)) return false
    return !b.contains(document.elementFromPoint(x, y)) || b.tagName === "BUTTON" && b.scrollWidth > b.clientWidth || r.right > innerWidth || r.bottom > innerHeight
  }).map(b => b.id || b.className)`)

await check("a scan can be used while it runs", async () => {
  await key("o", { ctrl: true })
  await until("[...songs.values()].some(s => s.verdict === 'Likely fake') && busy")
  assert.ok(await js("$('rescan').disabled && $('convert').checkVisibility() === false"))
  const song = await js("list.find(s => ['Likely fake', 'Check'].includes(s.verdict)).file")
  await click(await row(song))
  assert.equal(await file(), song)
  await key("k")
  await becomes(song, "Kept")
  assert.ok(await js("busy"), "the scan went on")
  await settled()
  assert.equal(await js("$('status').textContent"), "Scanned 39 songs, nothing has been changed")
  assert.deepEqual((await counts()).toSpliced(1, 2), [39, 30, 1, 1])
})
await check("songs with odd names are shown as text", async () => {
  assert.ok(await js("document.querySelector('#rows b b') === null && [...songs.values()].some(s => s.title.startsWith('<b>'))"))
})
await check("every control can be reached at every size", async () => {
  for (const [width, height] of [[1100, 700], [983, 583], [1180, 660], [1600, 900], [2400, 1200]]) {
    await w.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false })
    for (const tab of "123456") {
      await key(tab)
      await sleep(250)
      assert.deepEqual(await reachable(), [], `${width} x ${height}, tab ${tab}`)
    }
    assert.ok(await js("document.documentElement.scrollWidth <= innerWidth && document.documentElement.scrollHeight <= innerHeight"))
  }
  await w.send("Emulation.clearDeviceMetricsOverride")
})
await check("lists open by mouse and by key", async () => {
  for (let i = 0; i < 6; i++) {
    await click(`.tab[data-i="${i}"]`)
    const byMouse = await js("$('heading').textContent")
    await key("1")
    await key(String(i + 1))
    assert.equal(await js("$('heading').textContent"), byMouse)
    assert.equal(await js("list.length"), (await counts())[i])
  }
})
await check("each row and its box answer a click", async () => {
  await key("1")
  await sleep(300)
  for (const id of await js(`[...rows.values()].filter(r => { const a = r.getBoundingClientRect(), b = $("scroll").getBoundingClientRect(); return a.top >= b.top && a.bottom <= b.bottom }).map(r => r.dataset.id)`)) {
    const before = await js("$('scroll').scrollTop")
    await click(`#song-${id}`)
    assert.equal(await js("shown"), +id)
    assert.equal(await js("$('scroll').scrollTop"), before, "a click never moves the list")
    if (await js(`document.querySelector("#song-${id} .box.none") !== null`)) continue
    const ticked = await js(`ticks.has(${id})`)
    await click(`#song-${id} .box`)
    assert.equal(await js(`ticks.has(${id})`), !ticked)
    await click(`#song-${id} .box`)
  }
})
await check("arrows, Home, End and Space", async () => {
  await key("4")
  await key("Home")
  await key("ArrowDown")
  await key("ArrowDown")
  await key("ArrowUp")
  assert.equal(await js("list.findIndex(s => s.id === shown)"), 1)
  const before = await js("ticks.size")
  await key(" ")
  await click("#explain") // the mouse must not leave the keyboard on a button
  await key("Escape")
  await key(" ")
  assert.equal(await js("ticks.size"), before)
  await key("End")
  await sleep(400)
  assert.ok(await js(`(() => { const a = rows.get(shown).getBoundingClientRect(), b = $("scroll").getBoundingClientRect(); return a.top >= b.top && a.bottom <= b.bottom && list.at(-1).id === shown })()`))
})
const player = () => js("({ at: audio.currentTime, on: !audio.paused, src: audio.src.split('/').at(-1), heard: audio.webkitAudioDecodedByteCount })")
const plays = kind => until(`!audio.paused && audio.currentTime > .2 && audio.webkitAudioDecodedByteCount > 0 && audio.src.endsWith(shown + ".${kind}")`, 5)
await check("the player follows the review", async () => {
  await key("4")
  await key("Home")
  const names = await js("list.slice(0, 3).map(s => s.file)")
  assert.equal((await player()).src, "", "nothing is read before it is asked for")
  await key("p")
  await plays("flac")
  await key("p")
  assert.ok(!(await player()).on)
  const [x, y, width, height] = await js("(() => { const r = $('plot').getBoundingClientRect(); return [r.x, r.y, r.width, r.height] })()")
  await until("$('plot').querySelector('canvas')")
  await click([x + width * .5, y + height / 2])
  await until("!audio.paused && !audio.seeking && audio.currentTime > 6", 5)
  assert.ok((await player()).at < 8)
  await key("p")
  const at = (await player()).at
  await key("ArrowLeft")
  assert.ok(Math.abs((await player()).at - at + 5) < .1)
  await key("ArrowRight")
  await key("ArrowRight")
  assert.ok((await player()).at > at + 4)
  await key("p")
  await key("ArrowDown")
  assert.equal(await file(), names[1])
  await plays("flac")
  assert.ok((await player()).at < 3, "the next song starts at its beginning")
  await click("#seek")
  await until("Math.abs(audio.currentTime - 6) < 2", 5)
  await key("ArrowDown") // the slider must not keep the arrow keys
  assert.equal(await file(), names[2])
  await plays("flac")
  await click("#play")
  assert.ok(!(await player()).on)
})
await check("the volume is remembered", async () => {
  await click("#volume")
  assert.ok(await js("Math.abs(audio.volume - .5) < .05 && Math.abs(localStorage.volume - .5) < .05"))
  await js("audio.volume = localStorage.volume = 1, level($('volume'), 1)")
})
await check("a broken file cannot be played", async () => {
  await key("5")
  await key("Home")
  assert.ok(await js("$('play').disabled && $('seek').disabled"))
  await key("p")
  assert.equal((await player()).src, "")
})
await check("tick all and untick", async () => {
  await key("4")
  await key("a", { ctrl: true })
  assert.equal(await js("list.every(s => ticks.has(s.id))"), true)
  assert.match(await js("$('tick-all').textContent"), /^30 of 30 ticked$/)
  await w.send("Emulation.setDeviceMetricsOverride", { width: 983, height: 583, deviceScaleFactor: 1, mobile: false })
  await sleep(250)
  assert.ok(!await js("$('clear').checkVisibility()"), "the smallest window has no room for this button")
  await key("Escape")
  assert.equal(await js("ticks.size"), 0, "but its key still works")
  await w.send("Emulation.clearDeviceMetricsOverride")
  await sleep(250)
  assert.ok(await js("$('convert').disabled && $('library').disabled"))
  await click("#tick-all")
  assert.ok(await js("ticks.size === 30 && $('convert').disabled"), "originals alone are never converted together")
  await key("Escape")
})
await check("an original is only converted after a yes", async () => {
  await click(await row("Real 25.flac"))
  await key("c")
  assert.ok(await js("$('ask').open"))
  await key("k")
  await key("Enter") // Cancel has the focus
  await sleep(300)
  assert.equal(await verdict("Real 25.flac"), "Looks original")
  await key("c")
  await click("#ask-yes")
  await becomes("Real 25.flac", "Converted")
  assert.ok(existsSync(at("Real 25.mp3")) && existsSync(at("Removed fakes/Real 25.flac")) && !existsSync(at("Real 25.flac")))
})
await check("a fake converts with one key and the next song follows", async () => {
  await key("2")
  await key("Home")
  const [first, second] = await js("list.map(s => s.file)")
  await key("c", { repeat: true })
  await sleep(200)
  assert.equal(await verdict(first), "Likely fake", "a held key does nothing")
  await key("c")
  assert.equal(await file(), second)
  await becomes(first, "Converted")
})
await check("delete asks first", async () => {
  await key("4")
  await click(await row("Real 02.flac"))
  await click("#delete")
  await key("Escape")
  await sleep(300)
  assert.ok(existsSync(at("Real 02.flac")))
  await key("Delete")
  await click("#ask-yes")
  await becomes("Real 02.flac", "Deleted")
  assert.ok(!existsSync(at("Real 02.flac")) && !existsSync(at("Real 02.mp3")) && existsSync(at("Removed fakes/Real 02.flac")))
})
await check("a playing song can be converted and deleted", async () => {
  await key("4")
  await key("End")
  const [last, other] = await js("[list.at(-1).file, list.at(-2).file]")
  await key("p")
  await plays("flac")
  await key("c")
  await click("#ask-yes")
  await becomes(last, "Converted")
  assert.equal(await js("$('status').textContent"), "Converted 1 song")
  await key("6")
  await click(await row(last))
  await js("audio.paused && play()")
  await plays("mp3")
  await key("4")
  await click(await row(other))
  await plays("flac")
  await key("Delete")
  await click("#ask-yes")
  await becomes(other, "Deleted")
  assert.ok(!existsSync(at(other)))
  await js("audio.pause()")
})
await check("the library gets the ticked songs", async () => {
  await click(`${await row("Real 01.flac")} .box`)
  await click(`${await row("Real 03.flac")} .box`)
  await key("l")
  await until("$('status').textContent.startsWith('Added')")
  await settled()
  assert.equal(await js("$('status').textContent"), "Added 2 songs to library")
  assert.deepEqual(readdirSync(library), ["Real 01.mp3", "Real 03.mp3"])
  assert.ok(existsSync(at("Real 01.flac")) && await js("ticks.size === 0"))
})
await check("keep all empties the Check list", async () => {
  await key("3")
  await click("#keep-all")
  await until("list.length === 0")
  assert.ok(await js(" $('nothing').checkVisibility() && $('nothing').textContent.startsWith('Nothing to check')"))
})
await check("many are converted after a yes", async () => {
  await key("2")
  await key("a", { ctrl: true })
  const names = await js("list.map(s => s.file)")
  await key("Enter", { ctrl: true })
  assert.ok(await js("$('ask').open"))
  await key("Enter")
  await until("$('status').textContent.startsWith('Converted')")
  await settled()
  for (const name of names) assert.equal(await verdict(name), "Converted")
  assert.equal(await js("$('nothing').textContent"), "No fakesNo song here carries an MP3, AAC or Ogg pattern.")
})
await check("the sheets open and close", async () => {
  for (const [button, sheet] of [["help", "keys"], ["explain", "guide"]]) {
    await click("#" + button)
    await sleep(250)
    await w.send("Emulation.setDeviceMetricsOverride", { width: 983, height: 560, deviceScaleFactor: 1, mobile: false })
    assert.ok(await js(`$("${sheet}").scrollHeight <= $("${sheet}").clientHeight`), "the sheet fits the smallest window")
    await w.send("Emulation.clearDeviceMetricsOverride")
    await sleep(250)
    await click(`#${sheet} [data-close]`)
    assert.ok(!await js(`$("${sheet}").open`))
  }
})
await check("the window closes only after the work is done", async () => {
  await key("4")
  await click(await row("Real 04.flac"))
  await key("c")
  await click("#ask-yes")
  await until("working.size > 0")
  execFileSync("powershell", ["-NoProfile", "-Command", `(Get-Process -Id ${w.pid}).CloseMainWindow() | Out-Null`])
  await w.closed
  assert.ok(existsSync(at("Real 04.mp3")) && existsSync(at("Removed fakes/Real 04.flac")))
  assert.ok(!readdirSync(music).some(name => name.includes("partial")))
})
assert.deepEqual(w.problems, [])
console.log(`${passed} window checks passed`)
process.exit(0)
