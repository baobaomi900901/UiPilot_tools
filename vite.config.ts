import { resolve } from 'node:path'
import { defineConfig } from 'vite'
import { preserveBuildOutput } from './scripts/preserve-build-output.mjs'

export default defineConfig(({ mode }) => ({
  plugins: [preserveBuildOutput()],
  test: {
    include: ['src/**/*.test.{ts,tsx}', 'examples/plugins/**/*.test.js'],
    exclude: ['**/.worktrees/**'],
  },
  server: {
    host: '127.0.0.1',
    port: 14321,
    strictPort: true,
    watch: {
      ignored: ['**/src-tauri/target/**'],
    },
  },
  build: {
    rollupOptions:
      mode === 'g0-validator'
        ? { input: { main: resolve(import.meta.dirname, 'index.html'), g0: resolve(import.meta.dirname, 'g0.html'), g0Overlay: resolve(import.meta.dirname, 'g0-overlay.html') } as Record<string, string> }
        : mode === 'macos-screenshot'
        ? { input: { main: resolve(import.meta.dirname, 'index.html'), macScreenshot: resolve(import.meta.dirname, 'macos-screenshot.html') } as Record<string, string> }
        : mode === 'security-probe'
        ? {
            input: {
              main: resolve(import.meta.dirname, 'index.html'),
              securityProbe: resolve(import.meta.dirname, 'security-probe.html'),
            } as Record<string, string>,
          }
        : undefined,
  },
}))
