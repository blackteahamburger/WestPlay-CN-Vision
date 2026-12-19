/// <reference types="vitest/config" />
import { createReadStream, existsSync, readFileSync, readdirSync } from 'node:fs'
import { extname, resolve, sep } from 'node:path'
import react from '@vitejs/plugin-react'
import { type Plugin, defineConfig } from 'vite'

/**
 * Development-only folders (never shipped): Apple's/YouTube's own icons and wallpapers, and map data
 * exported from the developer's own game (players' maps come from their own games).
 */
const PLACEHOLDER_FOLDERS = [
  'public/placeholder-icons',
  'public/placeholder-icons-dark',
  'public/placeholder-wallpapers',
  'public/dev-map',
]

/**
 * Release builds (WESTPLAY_RELEASE=1, used by `tauri build`) must not contain the development placeholders
 * (see src/shared/icons.ts and src/shared/wallpapers.ts). Vite copies public/ into the build, so those
 * folders must be gone or empty before a release can be built.
 */
function noPlaceholders(): Plugin {
  return {
    name: 'westplay-no-placeholders',
    apply: 'build',
    buildStart() {
      if (process.env.WESTPLAY_RELEASE !== '1') return
      for (const relative of PLACEHOLDER_FOLDERS) {
        const folder = resolve(import.meta.dirname, relative)
        if (existsSync(folder) && readdirSync(folder).length > 0) {
          this.error(
            `Release build blocked: ${relative} still contains placeholders. Replace them with WestPlay's own assets first.`,
          )
        }
      }
    },
  }
}

/**
 * The development map (public/dev-map, see src/cabin/maps/mapData.ts), served straight from disk: Vite
 * doesn't watch it (see `server.watch`), so it wouldn't know of an export made after it started. A tile
 * the export left out holds nothing (open sea, drawn as the map's ground), so it's answered empty rather
 * than with the page Vite gives unknown addresses.
 */
/**
 * Marks cabin.html as the companion's demo screen (`<meta name="westplay-demo">`).
 *
 * The companion's window shows WestPlay in an iframe (`?demo&power`), but where WestPlay's pages are
 * served from a folder — the installed app, WebView2's virtual host — that query never reaches the
 * page: `https://westplay.cabin/cabin.html`, nothing more. The iframe's `name` and localStorage
 * can't carry it either (the frame is another WebView2 profile). So the page itself says it, in its
 * own head, and `shared/host.ts` reads it there.
 *
 * The host's own cabin page is this same file, so both get the mark; `IS_DEMO` only matters where
 * nothing else does — a plain browser preview, and this demo — and the host's page is the one the
 * host tells its window about (`hostScripts`).
 */


function devMap(): Plugin {
  const ROOT = resolve(import.meta.dirname, 'public/dev-map')
  const TILE = /\/tiles(?:-\d+)?\/\d+\/\d+\/\d+\.pbf$/
  const TYPES: Record<string, string> = {
    '.pbf': 'application/x-protobuf',
    '.json': 'application/json',
    '.png': 'image/png',
  }
  return {
    name: 'westplay-dev-map',
    apply: 'serve',
    configureServer(server) {
      server.middlewares.use((request, response, next) => {
        const path = decodeURIComponent(request.url?.split('?')[0] ?? '')
        if (!path.startsWith('/dev-map/')) return next()
        const file = resolve(ROOT, `.${path.slice('/dev-map'.length)}`)
        const type = TYPES[extname(file)]
        if (!file.startsWith(ROOT + sep) || !type) return next()
        if (!existsSync(file)) {
          response.statusCode = TILE.test(path) ? 204 : 404
          response.end()
          return
        }
        response.setHeader('Content-Type', type)
        // A new export is a new folder, but the manifest naming it is rewritten in place.
        response.setHeader('Cache-Control', 'no-cache')
        createReadStream(file).pipe(response)
      })
    },
  }
}

// The native setup and host consume scripts, model allowlists and glass geometry.
// Ship only the profile overrides the cabin reads from the shared screen files.
function screenProfiles(): Plugin {
  return {
    name: 'westplay-screen-profiles',
    apply: 'build',
    enforce: 'pre',
    transform(source, id) {
      if (!/\/crates\/shared\/screens\/(stock|addons)\.json$/.test(id)) return
      type Screen = { scripts?: string[]; models?: Record<string, { profile?: object; glass?: object }> }
      const layouts: Record<string, Screen> = JSON.parse(source)
      for (const layout of Object.values(layouts)) {
        delete layout.scripts
        if (!layout.models) continue
        for (const [id, model] of Object.entries(layout.models)) {
          if (model.profile) delete model.glass
          else delete layout.models[id]
        }
        if (!Object.keys(layout.models).length) delete layout.models
      }
      return JSON.stringify(layouts)
    },
  }
}

// Two pages: the companion window (index.html, shown by Tauri) and the in-cabin screen
// (cabin.html, rendered offscreen by the WestPlay host and streamed onto the truck's GPS screen).
/** WestPlay's version: the workspace's (Cargo.toml), for the page outside the app (the preview). */
const VERSION = /^version = "([^"]+)"/m.exec(readFileSync(resolve(import.meta.dirname, '../Cargo.toml'), 'utf8'))?.[1]

export default defineConfig({
  define: { __WESTPLAY_VERSION__: JSON.stringify(VERSION ?? '') },
  plugins: [react(), noPlaceholders(), devMap(), screenProfiles()],
  clearScreen: false,
  test: {
    include: ['src/**/*.test.ts'],
    environment: 'node',
  },
  server: {
    proxy: {
      '/__radio-api': {
        target: 'https://mobile.ximalaya.com',
        changeOrigin: true,
        rewrite: (path) => path.replace('/__radio-api', '/radio-first-page-app'),
      },
    },
    port: 5173,
    strictPort: true,
    // The development map's tiles are tens of thousands of files (and more with each export kept): watching
    // them only slows the server's start. They're served from disk all the same.
    watch: { ignored: ['**/public/dev-map/**'] },
  },
  build: {
    target: 'es2023',
    rollupOptions: {
      input: {
        companion: resolve(import.meta.dirname, 'index.html'),
        cabin: resolve(import.meta.dirname, 'cabin.html'),
        // The instrument cluster's page (the host's second WebView, on the frame's bottom half): read-only, told
        // what to draw by the cabin page through `localStorage` (`westplay-cluster`).
        cluster: resolve(import.meta.dirname, 'cluster.html'),
      },
    },
  },
})
