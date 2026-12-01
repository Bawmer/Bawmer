import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// Built files go into the backend package so the daemon serves the UI at http://127.0.0.1:47800/
export default defineConfig({
  plugins: [react()],
  base: './',
  build: { outDir: '../backend/bubleon/ui', emptyOutDir: true },
  server: { proxy: { '/api': 'http://127.0.0.1:47800', '/ws': { target: 'ws://127.0.0.1:47800', ws: true } } },
})
