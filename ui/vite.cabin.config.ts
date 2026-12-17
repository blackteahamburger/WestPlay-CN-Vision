/// <reference types="vite/client" />
import { fileURLToPath } from 'node:url'
import base from './vite.config'

/** Rebuild both vehicle pages and their shared map chunks together. Keep the prebuilt companion. */
const at = (path: string) => fileURLToPath(new URL(path, import.meta.url))
const config = base as unknown as { build: Record<string, unknown>; [key: string]: unknown }

export default {
  ...config,
  build: {
    ...config.build,
    emptyOutDir: false,
    rollupOptions: {
      ...(config.build.rollupOptions as Record<string, unknown>),
      input: { cabin: at('./cabin.html'), cluster: at('./cluster.html') },
    },
  },
}
