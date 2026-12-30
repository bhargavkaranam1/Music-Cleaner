// Starts the real app on Windows and uses it like a person: clicks land on whatever is on top at that spot.
import { spawn } from "node:child_process"
import { writeFileSync } from "node:fs"
import { setTimeout as sleep } from "node:timers/promises"

export { sleep }

export async function open(folder, port = 9333) {
  const app = spawn("target/debug/music-cleaner.exe", { stdio: "inherit", env: { ...process.env, MUSIC_CLEANER_TEST: folder,
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --mute-audio` } })
  process.on("exit", () => app.kill())
  const closed = new Promise(done => app.on("exit", done))
  let page, seen
  for (const end = Date.now() + 60_000; !page && Date.now() < end && app.exitCode === null;) { // the first start of a new build is slow
    await sleep(100)
    seen = await fetch(`http://127.0.0.1:${port}/json`).then(r => r.json()).catch(error => [String(error.cause ?? error)])
    page = seen.find(p => p.type === "page" && p.url.includes("tauri"))
  }
  if (!page) throw Error(`the window did not open: ${JSON.stringify({ exit: app.exitCode, seen })}`)
  const socket = new WebSocket(page.webSocketDebuggerUrl), waiting = new Map(), problems = []
  await new Promise(done => { socket.onopen = done })
  let count = 0
  socket.onmessage = ({ data }) => {
    const { id, result, error, method, params } = JSON.parse(data)
    if (id) { waiting.get(id)[error ? 1 : 0](error ? Error(error.message) : result); waiting.delete(id) }
    if (method === "Runtime.exceptionThrown") problems.push(params.exceptionDetails.exception?.description ?? params.exceptionDetails.text)
    if (method === "Log.entryAdded" && params.entry.level === "error") problems.push(params.entry.text)
  }
  const send = (method, params = {}) => new Promise((...both) => { waiting.set(++count, both); socket.send(JSON.stringify({ id: count, method, params })) })
  await send("Runtime.enable")
  await send("Log.enable")

  const js = async code => {
    const { result, exceptionDetails } = await send("Runtime.evaluate", { expression: code, awaitPromise: true, returnByValue: true })
    if (exceptionDetails) throw Error(code + "\n" + (exceptionDetails.exception?.description ?? exceptionDetails.text))
    return result.value
  }
  while (!await js("document.readyState === 'complete' && location.host === 'tauri.localhost'").catch(() => false)) await sleep(50)
  const mouse = (type, x, y) => send("Input.dispatchMouseEvent", { type, x, y, ...(type === "mouseMoved" ? {} : { button: "left", clickCount: 1 }) })
  const spot = target => js(`(() => { const r = document.querySelector(${JSON.stringify(target)}).getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2] })()`)
  return {
    js, send, closed, problems, pid: app.pid,
    point: async target => mouse("mouseMoved", ...await spot(target)),
    click: async target => {
      const at = typeof target === "string" ? await spot(target) : target
      for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) await mouse(type, ...at)
    },
    key: async (key, { ctrl, repeat } = {}) => {
      const code = { Enter: 13, Escape: 27, " ": 32, Delete: 46, ArrowUp: 38, ArrowDown: 40, Home: 36, End: 35, Tab: 9 }[key] ?? key.toUpperCase().charCodeAt(0)
      const press = { key, windowsVirtualKeyCode: code, modifiers: ctrl ? 2 : 0, ...(ctrl ? {} : key === "Enter" ? { text: "\r" } : key.length === 1 ? { text: key } : {}) }
      await send("Input.dispatchKeyEvent", { type: "keyDown", ...press, autoRepeat: repeat ?? false })
      await send("Input.dispatchKeyEvent", { type: "keyUp", ...press, text: undefined })
    },
    until: async (code, seconds = 30) => {
      for (const end = Date.now() + seconds * 1000; Date.now() < end; await sleep(50)) if (await js(code)) return
      throw Error("never happened: " + code)
    },
    shot: async name => writeFileSync(name, Buffer.from((await send("Page.captureScreenshot", { format: "png" })).data, "base64")),
    close: async () => { app.kill(); await closed },
  }
}
