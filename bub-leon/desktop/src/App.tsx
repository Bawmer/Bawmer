import { useCallback, useEffect, useState } from 'react'
import { api, useLive } from './api'
import Producer from './modules/Producer'
import Arrangement from './modules/Arrangement'
import Samples from './modules/Samples'
import Mixer from './modules/Mixer'
import Analyzer from './modules/Analyzer'
import Settings from './modules/Settings'

const MODULES = [
  { id: 'producer', label: 'AI Producer', icon: '✦' },
  { id: 'arrangement', label: 'Arrangement Studio', icon: '▤' },
  { id: 'samples', label: 'Sample Browser', icon: '◉' },
  { id: 'mixer', label: 'AI Mixer', icon: '☰' },
  { id: 'analyzer', label: 'Mix Analyzer', icon: '∿' },
  { id: 'settings', label: 'Settings', icon: '⚙' },
] as const
type ModuleId = (typeof MODULES)[number]['id']

export default function App() {
  const [mod, setMod] = useState<ModuleId>(() => (localStorage.getItem('bubleon-module') as ModuleId) || 'producer')
  const [status, setStatus] = useState<any>(null)
  const [error, setError] = useState<string | null>(null)
  const live = useLive()

  const refresh = useCallback(async () => {
    try {
      setStatus(await api.get('/api/status'))
      setError(null)
    } catch (e: any) {
      setError(e.message)
    }
  }, [])

  useEffect(() => { refresh() }, [refresh])
  useEffect(() => {
    const last = live.events[0]
    if (last && (last.type === 'project' || (last.type === 'job' && last.job.status !== 'running'))) refresh()
  }, [live.events, refresh])
  useEffect(() => { try { localStorage.setItem('bubleon-module', mod) } catch { /* ignore */ } }, [mod])

  const clients = Object.keys(live.tick?.clients ?? status?.clients ?? {})
  const codex = clients.some((c) => c.toLowerCase().includes('codex'))
  const claude = clients.some((c) => c.toLowerCase().includes('claude'))
  const cubase = live.tick?.midi_remote ?? status?.host?.midi_remote?.online ?? false
  const plugin = Boolean(live.tick?.meters) || Boolean(status?.host?.plugin?.online)
  const p = status?.project

  return (
    <div className="app">
      <aside className="sidebar">
        <div className="brand">
          <div className="brand-mark">BL</div>
          <div>
            <div className="brand-name">BUB LEON</div>
            <div className="brand-sub">AI PLUGIN PRODUCER</div>
          </div>
        </div>
        <nav>
          {MODULES.map((m) => (
            <button key={m.id} className={`nav ${mod === m.id ? 'active' : ''}`} onClick={() => setMod(m.id)}>
              <span className="nav-icon">{m.icon}</span>{m.label}
            </button>
          ))}
        </nav>
        <div className="conn">
          <Conn label="Cubase (MIDI Remote)" on={cubase} />
          <Conn label="BUB LEON Link plugin" on={plugin} />
          <Conn label="Codex (MCP)" on={codex} />
          <Conn label="Claude Code (MCP)" on={claude} />
        </div>
        <div className="tagline">Imagine. Command. Produce.</div>
      </aside>
      <main className="main">
        <header className="topbar">
          {p ? (
            <div className="project-chip">
              <strong>{p.name}</strong>
              <span>{p.genre}</span><span>{p.bpm} BPM</span><span>{p.key}</span>
              <span>{p.total_bars} bars</span><span>v{p.version}</span>
            </div>
          ) : <div className="project-chip muted">No project yet — start in AI Producer</div>}
          {live.tick?.position && <div className="position">⏱ {live.tick.position}</div>}
        </header>
        {error && <div className="alert">{error}</div>}
        <section className="content">
          {mod === 'producer' && <Producer status={status} events={live.events} onChange={refresh} />}
          {mod === 'arrangement' && <Arrangement status={status} onChange={refresh} />}
          {mod === 'samples' && <Samples status={status} events={live.events} onChange={refresh} />}
          {mod === 'mixer' && <Mixer connected={cubase} meters={live.tick?.meters} />}
          {mod === 'analyzer' && <Analyzer status={status} meters={live.tick?.meters} />}
          {mod === 'settings' && <Settings status={status} onChange={refresh} />}
        </section>
      </main>
    </div>
  )
}

function Conn({ label, on }: { label: string; on: boolean }) {
  return (
    <div className="conn-row">
      <span className={`dot ${on ? 'on' : ''}`} />
      <span>{label}</span>
      <span className="conn-state">{on ? 'connected' : 'offline'}</span>
    </div>
  )
}
