// Thin client for the BUB LEON daemon. The token is injected into index.html by the daemon (same origin only).
import { useEffect, useRef, useState } from 'react'

const meta = document.querySelector('meta[name="bubleon-token"]') as HTMLMetaElement | null
let token = meta?.content && !meta.content.startsWith('__') ? meta.content : localStorage.getItem('bubleon-token') ?? ''

export function setToken(t: string) {
  token = t
  try { localStorage.setItem('bubleon-token', t) } catch { /* storage unavailable */ }
}
export const getToken = () => token

export type Result = { status: string; message?: string; [k: string]: any }

async function req(method: string, path: string, body?: unknown): Promise<any> {
  const r = await fetch(path, {
    method,
    headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token}` },
    body: body === undefined ? undefined : JSON.stringify(body),
  })
  if (r.status === 401) throw new Error('Not authorised: the API token is missing or wrong (Settings → Token).')
  if (!r.ok) throw new Error(`${r.status} ${await r.text()}`)
  return r.json()
}

export const api = {
  get: (p: string) => req('GET', p),
  post: (p: string, b?: unknown) => req('POST', p, b ?? {}),
  tool: (name: string, args: Record<string, unknown> = {}): Promise<Result> => req('POST', `/api/tools/${name}`, args),
  fileUrl: (path: string) => `/api/files?path=${encodeURIComponent(path)}&token=${encodeURIComponent(token)}`,
  sampleUrl: (id: number) => `/api/samples/${id}/audio?token=${encodeURIComponent(token)}`,
}

export type Tick = { type: 'tick'; midi_remote: boolean; meters: any; position: string | null; clients: Record<string, any> }

/** Live events over WebSocket: ticks (connection + meters) and job/project/host events. */
export function useLive() {
  const [tick, setTick] = useState<Tick | null>(null)
  const [events, setEvents] = useState<any[]>([])
  const wsRef = useRef<WebSocket | null>(null)
  useEffect(() => {
    let closed = false
    let retry: number | undefined
    const connect = () => {
      const proto = location.protocol === 'https:' ? 'wss' : 'ws'
      const ws = new WebSocket(`${proto}://${location.host}/ws?token=${encodeURIComponent(token)}`)
      wsRef.current = ws
      ws.onmessage = (e) => {
        const ev = JSON.parse(e.data)
        if (ev.type === 'tick') setTick(ev)
        else setEvents((prev) => [ev, ...prev].slice(0, 200))
      }
      ws.onclose = () => { if (!closed) retry = window.setTimeout(connect, 1500) }
    }
    connect()
    return () => { closed = true; window.clearTimeout(retry); wsRef.current?.close() }
  }, [])
  return { tick, events }
}

export function fmt(v: number | null | undefined, digits = 1, unit = ''): string {
  if (v === null || v === undefined || !isFinite(v) || v <= -119) return '—'
  return `${v.toFixed(digits)}${unit ? ' ' + unit : ''}`
}

export function StatusBadge({ status }: { status: string }) {
  return <span className={`badge st-${status}`}>{status.replace('_', ' ')}</span>
}
