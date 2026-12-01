import { useEffect, useRef, useState } from 'react'
import { api, StatusBadge } from '../api'

const CATS = ['kick', 'clap', 'snare', 'closed_hat', 'open_hat', 'shaker', 'percussion', 'tom', 'cymbal', 'drum_loop',
  'bass_loop', 'melodic_loop', 'vocal', 'riser', 'downlifter', 'impact', 'atmosphere', 'fx']

type Props = { status: any; events: any[]; onChange: () => void }

export default function Samples({ status, events, onChange }: Props) {
  const [folder, setFolder] = useState('')
  const [query, setQuery] = useState('')
  const [category, setCategory] = useState('')
  const [bpm, setBpm] = useState('')
  const [favOnly, setFavOnly] = useState(false)
  const [rows, setRows] = useState<any[]>([])
  const [scanJob, setScanJob] = useState<any>(null)
  const [msg, setMsg] = useState<string | null>(null)
  const [selected, setSelected] = useState<any>(null)
  const stats = status?.library

  async function search() {
    const args: Record<string, unknown> = { query, favorites_only: favOnly, limit: 100 }
    if (category) args.category = category
    if (bpm) args.bpm = Number(bpm)
    const r = await api.tool('search_samples', args)
    setRows(r.samples ?? [])
  }
  useEffect(() => { search() }, [category, favOnly])  // eslint-disable-line

  useEffect(() => {
    const ev = events.find((e) => e.type === 'job' && e.job.id === scanJob?.id)
    if (ev) { setScanJob(ev.job); if (ev.job.status !== 'running') { onChange(); search() } }
  }, [events])  // eslint-disable-line

  async function addFolder() {
    setMsg(null)
    try {
      await api.post('/api/permissions/grant', { folder, kind: 'samples' })
      const r = await api.tool('scan_sample_library', { folder, background: true })
      if (r.status === 'started') setScanJob(r.job)
      else setMsg(r.message ?? r.status)
      onChange()
    } catch (e: any) { setMsg(e.message) }
  }

  async function flag(s: any, f: { favorite?: boolean; excluded?: boolean }) {
    const r = await api.tool('set_sample_flags', { sample_id: s.id, ...f })
    setRows((rs) => rs.map((x) => (x.id === s.id ? { ...x, ...r.sample } : x)))
  }

  return (
    <div className="grid two">
      <div className="panel">
        <h2>Sample Browser</h2>
        <p className="muted small">Your folders are scanned locally into a SQLite index. Originals are never modified,
          moved or uploaded.</p>
        <div className="cmd">
          <input value={folder} onChange={(e) => setFolder(e.target.value)} placeholder="D:\\Samples\\My Packs" />
          <button onClick={addFolder} disabled={!folder}>Grant &amp; scan</button>
        </div>
        {scanJob && (
          <div className="job small">
            <StatusBadge status={scanJob.status} /> {scanJob.detail} ({scanJob.step}/{scanJob.total_steps})
            <div className="progress"><div style={{ width: `${Math.round(scanJob.progress * 100)}%` }} /></div>
            {scanJob.status === 'running' && <button className="ghost" onClick={() => api.tool('cancel_job', { job_id: scanJob.id })}>Cancel</button>}
            {scanJob.result && <div className="muted">{JSON.stringify(scanJob.result)}</div>}
          </div>
        )}
        {msg && <div className="alert">{msg}</div>}
        <div className="chips">
          <button className={`chip ${!category ? 'on' : ''}`} onClick={() => setCategory('')}>All ({stats?.total ?? 0})</button>
          {CATS.map((c) => (
            <button key={c} className={`chip ${category === c ? 'on' : ''}`} onClick={() => setCategory(c)}>
              {c.replace('_', ' ')} {stats?.by_category?.[c] ? `(${stats.by_category[c]})` : ''}</button>))}
        </div>
        <form className="cmd" onSubmit={(e) => { e.preventDefault(); search() }}>
          <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search name or pack" />
          <input value={bpm} onChange={(e) => setBpm(e.target.value)} placeholder="BPM" style={{ maxWidth: 80 }} />
          <label className="check small"><input type="checkbox" checked={favOnly} onChange={(e) => setFavOnly(e.target.checked)} /> ★ only</label>
          <button>Search</button>
        </form>
        <table className="table samples">
          <thead><tr><th /><th>Name</th><th>Category</th><th>BPM</th><th>Key</th><th>Len</th><th /></tr></thead>
          <tbody>{rows.map((s) => (
            <tr key={s.id} className={selected?.id === s.id ? 'sel' : s.excluded ? 'excluded' : ''} onClick={() => setSelected(s)}>
              <td><button className="icon" onClick={(e) => { e.stopPropagation(); flag(s, { favorite: !s.favorite }) }}>{s.favorite ? '★' : '☆'}</button></td>
              <td>{s.name}<div className="muted small">{s.pack}</div></td>
              <td>{s.category}<div className="muted small">{Math.round((s.confidence ?? 0) * 100)}% · {s.class_source}</div></td>
              <td>{s.bpm ? s.bpm.toFixed(1) : '—'}</td><td className="small">{s.musical_key ?? '—'}</td>
              <td>{s.duration ? `${s.duration.toFixed(2)}s` : '—'}</td>
              <td><button className="icon" title={s.excluded ? 'Include' : 'Exclude from auto-selection'}
                onClick={(e) => { e.stopPropagation(); flag(s, { excluded: !s.excluded }) }}>{s.excluded ? '⊘' : '○'}</button></td>
            </tr>))}</tbody>
        </table>
        {!rows.length && <div className="muted small">No samples match. Grant and scan a folder first.</div>}
      </div>
      <div className="panel">
        {selected ? <SampleDetail s={selected} /> : <div className="empty">Select a sample to preview it.</div>}
        {stats?.packs?.length > 0 && (
          <div>
            <h3>Packs</h3>
            {stats.packs.map((p: any) => <div key={p.name} className="small row between"><span>{p.name}</span>
              <span>{p.preferred ? 'preferred' : ''}{p.excluded ? 'excluded' : ''}</span></div>)}
          </div>)}
      </div>
    </div>
  )
}

function SampleDetail({ s }: { s: any }) {
  const canvas = useRef<HTMLCanvasElement>(null)
  const [detail, setDetail] = useState<any>(null)
  useEffect(() => {
    let cancelled = false
    setDetail(null)
    api.tool('analyze_sample', { sample_id: s.id }).then((r) => { if (!cancelled) setDetail(r) })
    ;(async () => {   // waveform from the real audio file
      const buf = await (await fetch(api.sampleUrl(s.id))).arrayBuffer()
      const ctx = new AudioContext()
      try {
        const audio = await ctx.decodeAudioData(buf)
        const data = audio.getChannelData(0)
        const c = canvas.current
        if (!c || cancelled) return
        const g = c.getContext('2d')!
        const w = (c.width = c.clientWidth * devicePixelRatio), h = (c.height = 120 * devicePixelRatio)
        g.clearRect(0, 0, w, h)
        const grad = g.createLinearGradient(0, 0, w, 0)
        grad.addColorStop(0, '#22e1ff'); grad.addColorStop(1, '#9b4dff')
        g.fillStyle = grad
        const step = Math.max(1, Math.floor(data.length / w))
        for (let x = 0; x < w; x++) {
          let mx = 0
          for (let i = x * step; i < Math.min(data.length, (x + 1) * step); i++) mx = Math.max(mx, Math.abs(data[i]))
          g.fillRect(x, h / 2 - (mx * h) / 2, 1, Math.max(1, mx * h))
        }
      } catch { /* undecodable in browser (e.g. AIFF) – the analysis still works */ } finally { ctx.close() }
    })()
    return () => { cancelled = true }
  }, [s.id])
  const f = detail?.features
  return (
    <div>
      <h3>{s.name}</h3>
      <canvas ref={canvas} className="wave" />
      <audio controls src={api.sampleUrl(s.id)} className="audio" />
      {f && (
        <table className="table small"><tbody>
          <tr><td>Category</td><td>{detail.category} ({Math.round(detail.confidence * 100)}%, {detail.classified_by})</td></tr>
          <tr><td>Duration</td><td>{f.duration_s.toFixed(3)} s · {f.sample_rate} Hz · {f.channels} ch</td></tr>
          <tr><td>Peak / RMS</td><td>{f.peak_db.toFixed(1)} / {f.rms_db.toFixed(1)} dBFS</td></tr>
          <tr><td>Spectral centroid</td><td>{Math.round(f.centroid_hz)} Hz · low energy {Math.round(f.low_ratio * 100)}%</td></tr>
          <tr><td>Transient / decay</td><td>{f.transient.toFixed(2)} · {(f.decay_s * 1000).toFixed(0)} ms</td></tr>
          <tr><td>Tempo</td><td>{f.bpm ? `${f.bpm} BPM (conf ${f.bpm_confidence})` : '—'}</td></tr>
          <tr><td>Key</td><td>{f.key ? `${f.key} (conf ${f.key_confidence})` : '—'}</td></tr>
        </tbody></table>)}
      {detail?.similar?.length > 0 && (<>
        <h4>Similar</h4>
        {detail.similar.map((x: any) => <div key={x.id} className="small">{x.name} <span className="muted">d={x.distance}</span></div>)}
      </>)}
    </div>
  )
}
