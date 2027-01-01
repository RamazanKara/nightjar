/** Films the website's own racing game for the README's pictures: film-0000.png and on, and one large still.png. */

// node scripts/demo/readme_game.mjs <www folder of a Rubylight checkout> <out folder> <frames a second>
// PLAYWRIGHT=<folder of playwright-core>, else the one of scripts/demo/package.json; CHROME=<Chrome or Chromium>
import { mkdirSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const [www, out, rate] = process.argv.slice(2)
if (!rate) throw new Error('node scripts/demo/readme_game.mjs <www folder> <out folder> <frames a second>')
const here = createRequire(process.env.PLAYWRIGHT ? path.join(process.env.PLAYWRIGHT, 'package.json') : fileURLToPath(import.meta.url))
const { chromium } = here(process.env.PLAYWRIGHT ? './index.js' : 'playwright-core')
const { createServer } = await import(pathToFileURL(createRequire(path.join(path.resolve(www), 'package.json')).resolve('vite')).href)

// Where on the road the film begins, which cars are about, and how many seconds are driven before the first frame.
const START = 400, SEED = 3, BEFORE = 2, SECONDS = 6

const server = await createServer({ root: path.resolve(www), configFile: false, logLevel: 'error', server: { host: '127.0.0.1', port: 0, hmr: false } })
await server.listen()
const base = `http://127.0.0.1:${server.httpServer.address().port}`
const fast = process.platform === 'linux' ? ['--use-angle=vulkan', '--enable-features=Vulkan'] : []
const browser = await chromium.launch({ headless: true, args: ['--ignore-gpu-blocklist', ...fast], ...(process.env.CHROME ? { executablePath: process.env.CHROME } : {}) })

/** The same drive at this size and frame rate; `take` gets every frame as a PNG. */
async function drive(width, height, perSecond, count, take) {
  const page = await browser.newPage({ viewport: { width: 800, height: 600 } })
  page.on('pageerror', (error) => console.log('error in the page:', error.message))
  await page.route(`${base}/`, (route) => route.fulfill({ contentType: 'text/html', body: '<canvas></canvas>' }))
  await page.goto(`${base}/`)
  await page.evaluate(async ({ width, height, perSecond, START, SEED, BEFORE }) => {
    const [{ Drive }, { Game }] = await Promise.all(['drive', 'game'].map((name) => import(`/src/engine/${name}.ts`)))
    const canvas = document.querySelector('canvas')
    const gl = canvas.getContext('webgl2', { alpha: false, antialias: false, depth: false, stencil: false, preserveDrawingBuffer: true })
    const game = new Game(gl, await (await fetch('/world/car.bin')).arrayBuffer(), 640, 360, 4)
    for (let i = 0; i < 400 && !game.ready(); i++) await new Promise((done) => setTimeout(done, 16))
    const twice = width * 2 <= gl.getParameter(gl.MAX_RENDERBUFFER_SIZE) ? 2 : 1
    ;[canvas.width, canvas.height] = [width * twice, height * twice]
    game.size(canvas.width, canvas.height)
    const small = new OffscreenCanvas(width, height), pen = small.getContext('2d')
    pen.imageSmoothingQuality = 'high'
    const drive = new Drive(SEED)
    for (const other of drive.others) other.s += START - drive.s
    drive.s = START
    for (let i = 0; i < BEFORE * 60; i++) drive.step(1 / 60, null)
    Object.assign(game, { cameraX: null, clock: 0 })
    window.next = async (first) => {
      if (!first) for (let i = 0; i < 60 / perSecond; i++) drive.step(1 / 60, null)
      game.draw(drive, first ? 0 : 1 / perSecond, 0, 0, 0)
      const frame = gl.createFramebuffer()
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, frame)
      gl.framebufferTexture2D(gl.READ_FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, game.texture, 0)
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null)
      gl.blitFramebuffer(0, 0, canvas.width, canvas.height, 0, 0, canvas.width, canvas.height, gl.COLOR_BUFFER_BIT, gl.NEAREST)
      gl.deleteFramebuffer(frame)
      pen.drawImage(canvas, 0, 0, width, height)
      const bytes = new Uint8Array(await (await small.convertToBlob({ type: 'image/png' })).arrayBuffer())
      let text = ''
      for (let i = 0; i < bytes.length; i += 32768) text += String.fromCharCode(...bytes.subarray(i, i + 32768))
      return btoa(text)
    }
  }, { width, height, perSecond, START, SEED, BEFORE })
  for (let i = 0; i < count; i++) take(i, Buffer.from(await page.evaluate((first) => window.next(first), i === 0), 'base64'))
  await page.close()
}

try {
  mkdirSync(out, { recursive: true })
  const perSecond = Number(rate)
  await drive(1280, 720, perSecond, perSecond * SECONDS, (i, png) => writeFileSync(path.join(out, `film-${String(i).padStart(4, '0')}.png`), png))
  await drive(2560, 1440, 2, 1, (_, png) => writeFileSync(path.join(out, 'still.png'), png))
} finally {
  await browser.close()
  await server.close()
}
